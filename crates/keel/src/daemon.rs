use crate::actions::{
    EvdevPassthrough, VirtualKeypad, adjust_volume, read_system_volume, reap_children,
    spawn_hyprctl, spawn_media, spawn_shell, toggle_mute,
};
use crate::compositor::RgbCompositor;
use crate::ipc::{
    DaemonStatus, DeckStatus, DeviceStatus, PulseStyle, Request, Response, ThemeSummary,
};
use crate::watcher::FileWatcher;
use anyhow::{Context, Result};
use chrono::{Local, Timelike};
use keel_bragi::{BragiKeySource, parse_bragi_physical_key};
use keel_core::{
    ActionConfig, Config, DeckConfig, DeckDevice, DeckEvent, OmarchyTheme, Rgb, RgbDevice, RgbKind,
    RgbMode,
};
use keel_render::{
    DialHint, FontSet, KeyTileModel, ScreenModel, encode_for_deck, encode_jpeg, render_key_tile,
    render_screen, screen_shows_clock,
};
use keel_streamdeck::HidrawDeckDevice;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{SigSet, Signal};
use nix::sys::signalfd::{SfdFlags, SignalFd};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FRAME_INTERVAL: Duration = Duration::from_millis(33); // ~30 fps while animating
const JPEG_QUALITY: u8 = 88;
const MAX_IPC_LINE_BYTES: u64 = 16 * 1024;

struct ManagedDeck {
    device: HidrawDeckDevice,
    config: DeckConfig,
    active_page: usize,
    pressed_keys: Vec<bool>,
    held_virtual_keys: HashMap<u8, String>,
    notification: Option<(String, String, Instant)>,
    next_keep_alive: Option<Instant>,
    dirty_all: bool,
    dirty_screen: bool,
    dirty_keys: Vec<u8>,
}

impl ManagedDeck {
    fn new(device: HidrawDeckDevice, config: DeckConfig) -> Self {
        let key_count = device.spec().key_count();
        let next_keep_alive = device.spec().keep_alive_ms.map(|_| Instant::now());
        Self {
            device,
            config,
            active_page: 0,
            pressed_keys: vec![false; key_count],
            held_virtual_keys: HashMap::new(),
            notification: None,
            next_keep_alive,
            dirty_all: true,
            dirty_screen: true,
            dirty_keys: Vec::new(),
        }
    }

    fn has_clock_screen(&self) -> bool {
        self.device
            .spec()
            .screen_size
            .is_some_and(|(w, h)| screen_shows_clock(w, h))
    }

    fn mark_key_dirty(&mut self, key: u8) {
        if !self.dirty_all && !self.dirty_keys.contains(&key) {
            self.dirty_keys.push(key);
        }
    }

    fn current_page_name(&self) -> String {
        self.config
            .pages
            .get(self.active_page)
            .map_or_else(|| "Default".to_string(), |p| p.name.clone())
    }

    fn page_accent(&self, theme: &OmarchyTheme) -> Option<Rgb> {
        self.config
            .pages
            .get(self.active_page)
            .and_then(|p| p.color.as_deref())
            .and_then(|c| theme.resolve_color(c).ok())
    }

    fn step_page(&mut self, delta: isize) {
        let len = self.config.pages.len() as isize;
        if len <= 1 {
            return;
        }
        let next = ((self.active_page as isize + delta) % len + len) % len;
        if next as usize != self.active_page {
            self.active_page = next as usize;
            self.pressed_keys.fill(false);
            self.dirty_all = true;
            self.dirty_screen = true;
        }
    }

    fn set_page_by_target(&mut self, target: &str) -> Result<String> {
        if self.config.pages.is_empty() {
            anyhow::bail!("deck {} has no pages configured", self.device.spec().slug);
        }
        match target.to_ascii_lowercase().as_str() {
            "next" => self.step_page(1),
            "prev" | "previous" => self.step_page(-1),
            other => {
                let Some(idx) = self
                    .config
                    .pages
                    .iter()
                    .position(|p| p.name.eq_ignore_ascii_case(other))
                else {
                    anyhow::bail!("unknown page '{target}' on {}", self.device.spec().slug);
                };
                if idx != self.active_page {
                    self.active_page = idx;
                    self.pressed_keys.fill(false);
                    self.dirty_all = true;
                    self.dirty_screen = true;
                }
            }
        }
        Ok(self.current_page_name())
    }

    fn build_screen_model(
        &self,
        theme: &OmarchyTheme,
        volume: (Option<u8>, bool),
        rgb_brightness: u8,
        now: Instant,
    ) -> ScreenModel {
        let notif = self
            .notification
            .as_ref()
            .filter(|(_, _, exp)| *exp > now)
            .map(|(t, b, _)| (t.clone(), b.clone()));

        let page_name = self.current_page_name();
        let dials = self
            .config
            .dials
            .iter()
            .map(|d| {
                let value = match d.turn.as_ref() {
                    Some(ActionConfig::Page { .. }) => page_name.clone(),
                    Some(ActionConfig::Volume { .. }) => {
                        if volume.1 {
                            "Muted".to_string()
                        } else {
                            volume
                                .0
                                .map_or_else(|| "Audio".to_string(), |v| format!("{v}%"))
                        }
                    }
                    Some(ActionConfig::RgbBrightness { .. }) => format!("{rgb_brightness}%"),
                    Some(ActionConfig::WorkspaceStep) => "Prev / Next".to_string(),
                    _ => d.title.clone(),
                };
                DialHint {
                    title: d.title.clone(),
                    value,
                    accent: None,
                }
            })
            .collect();

        ScreenModel {
            page_name,
            page_accent: self.page_accent(theme),
            volume_percent: volume.0,
            muted: volume.1,
            notification: notif,
            dials,
        }
    }

    fn render_and_flush(
        &mut self,
        theme: &OmarchyTheme,
        fonts: &FontSet,
        volume: (Option<u8>, bool),
        rgb_brightness: u8,
        now: Instant,
    ) {
        let spec = self.device.spec();
        let page_accent = self.page_accent(theme);

        let keys_to_draw: Vec<u8> = if self.dirty_all {
            self.dirty_keys.clear();
            (0..spec.key_count() as u8).collect()
        } else {
            std::mem::take(&mut self.dirty_keys)
        };

        if !keys_to_draw.is_empty() {
            let page = self.config.pages.get(self.active_page);
            for key_idx in keys_to_draw {
                let key_cfg = page.and_then(|p| p.keys.iter().find(|k| k.key == key_idx));
                let custom_accent = key_cfg
                    .and_then(|k| k.color.as_deref())
                    .and_then(|c| theme.resolve_color(c).ok())
                    .or(page_accent);
                let model = KeyTileModel {
                    label: key_cfg.map_or("", |k| k.label.as_str()),
                    sublabel: key_cfg.and_then(|k| k.sublabel.as_deref()),
                    icon_svg: key_cfg.and_then(|k| k.icon.as_deref()),
                    accent_override: custom_accent,
                    pressed: self
                        .pressed_keys
                        .get(usize::from(key_idx))
                        .copied()
                        .unwrap_or(false),
                    active: false,
                };
                let pixmap = render_key_tile(spec.key_px, &model, theme, fonts);
                match encode_for_deck(&pixmap, spec.encoding, JPEG_QUALITY) {
                    Ok(bytes) => {
                        if let Err(err) = self.device.set_key_image(key_idx, &bytes) {
                            eprintln!("keel: key {key_idx} draw failed on {}: {err}", spec.name);
                        }
                    }
                    Err(err) => eprintln!("keel: key encode error: {err}"),
                }
            }
        }

        if (self.dirty_all || self.dirty_screen)
            && let Some((sw, sh)) = spec.screen_size
        {
            let screen_model = self.build_screen_model(theme, volume, rgb_brightness, now);
            let pixmap = render_screen(sw, sh, &screen_model, theme, fonts);
            match encode_jpeg(&pixmap, JPEG_QUALITY) {
                Ok(jpeg) => {
                    if let Err(err) = self.device.set_screen_image(&jpeg) {
                        eprintln!("keel: screen draw failed on {}: {err}", spec.name);
                    }
                }
                Err(err) => eprintln!("keel: screen encode error: {err}"),
            }
        }

        self.dirty_all = false;
        self.dirty_screen = false;
    }
}

pub struct Daemon {
    config_path: PathBuf,
    theme_path: PathBuf,
    config: Config,
    compositor: RgbCompositor,
    rgb_devices: Vec<Box<dyn RgbDevice>>,
    bragi_keys: Option<BragiKeySource>,
    evdev_passthrough: Option<EvdevPassthrough>,
    host_remaps: HashMap<u8, String>,
    forwarded_bragi_keys: HashMap<u8, String>,
    decks: Vec<ManagedDeck>,
    fonts: Option<FontSet>,
    keypad: VirtualKeypad,
    volume: (Option<u8>, bool),
    last_clock_tick: i64,
    rgb_dirty: bool,
    yield_reacquire_pending: bool,
}

impl Daemon {
    pub fn run(
        config_path: PathBuf,
        socket_path: PathBuf,
        exclude_decks: Vec<String>,
    ) -> Result<()> {
        let config = Config::load_or_default(&config_path)?;
        let theme_path = config.theme_file();
        let theme = OmarchyTheme::load(&theme_path).unwrap_or_default();

        // 1. Discover RGB devices (Corsair Bragi keyboards + HID LampArray dial rings).
        let mut rgb_devices: Vec<Box<dyn RgbDevice>> = Vec::new();
        for kb in keel_bragi::discover() {
            eprintln!(
                "keel: rgb {} ({:04x}:{:04x}, {} LEDs, fw {})",
                kb.spec().name,
                kb.spec().vid,
                kb.spec().pid,
                kb.spec().led_count,
                kb.spec().firmware.as_deref().unwrap_or("unknown")
            );
            rgb_devices.push(Box::new(kb));
        }
        if config.rgb.dial_rings {
            for rings in keel_lamparray::discover() {
                eprintln!(
                    "keel: rgb {} ({:04x}:{:04x}, {} lamps)",
                    rings.spec().name,
                    rings.spec().vid,
                    rings.spec().pid,
                    rings.spec().led_count
                );
                rgb_devices.push(Box::new(rings));
            }
        }

        // 2. Discover Stream Deck devices (Galleon 100 SD, Stream Deck+, Stream Deck Mini).
        let mut decks = Vec::new();
        for mut dev in keel_streamdeck::discover(&exclude_decks) {
            let deck_cfg = config.deck_config_for(dev.spec().slug);
            if !deck_cfg.enabled {
                continue;
            }
            if let Err(err) = dev.keep_alive() {
                eprintln!(
                    "keel: keep-alive init warning for {}: {err}",
                    dev.spec().name
                );
            }
            if let Err(err) = dev.set_brightness(deck_cfg.brightness) {
                eprintln!(
                    "keel: brightness init warning for {}: {err}",
                    dev.spec().name
                );
            }
            eprintln!(
                "keel: deck {} ({:04x}:{:04x}, {}x{} keys, {} dials, serial={})",
                dev.spec().name,
                dev.spec().vid,
                dev.spec().pid,
                dev.spec().key_cols,
                dev.spec().key_rows,
                dev.spec().dial_count,
                dev.serial().unwrap_or("-")
            );
            decks.push(ManagedDeck::new(dev, deck_cfg));
        }

        let fonts = if !decks.is_empty() {
            match FontSet::load_system() {
                Ok(f) => Some(f),
                Err(err) => {
                    eprintln!(
                        "keel: warning: could not load system font ({err}); deck rendering disabled"
                    );
                    None
                }
            }
        } else {
            None
        };

        let compositor = RgbCompositor::new(&config.rgb, theme);
        let volume = read_system_volume();
        let host_remaps = compile_host_remaps(&config.rgb.host_key_remaps);
        let bragi_keys = if !rgb_devices.is_empty() {
            BragiKeySource::discover_first()
        } else {
            None
        };
        let evdev_passthrough = rgb_devices
            .iter()
            .find(|d| d.spec().kind == RgbKind::Keyboard)
            .and_then(|kb| EvdevPassthrough::discover_keyboard(kb.spec().vid, kb.spec().pid));
        let mut keypad = VirtualKeypad::new();
        if !host_remaps.is_empty() && bragi_keys.is_some() {
            let extra = evdev_passthrough
                .as_ref()
                .and_then(EvdevPassthrough::supported_keys);
            if let Err(err) = keypad.warm_with_keys(extra) {
                eprintln!(
                    "keel: warning: could not initialize virtual keyboard for host key remaps: {err}"
                );
            } else if let Some(ev) = &evdev_passthrough {
                eprintln!(
                    "keel: bragi host key bridge active ({} remap(s), unified evdev passthrough on {})",
                    host_remaps.len(),
                    ev.name()
                );
            } else {
                eprintln!(
                    "keel: bragi host key bridge active ({} remap(s); install input udev rule for unified modifier sync)",
                    host_remaps.len()
                );
            }
        }
        let mut daemon = Self {
            config_path: config_path.clone(),
            theme_path: theme_path.clone(),
            config,
            compositor,
            rgb_devices,
            bragi_keys,
            evdev_passthrough,
            host_remaps,
            forwarded_bragi_keys: HashMap::new(),
            decks,
            fonts,
            keypad,
            volume,
            last_clock_tick: current_clock_tick(),
            rgb_dirty: true,
            yield_reacquire_pending: false,
        };

        // Block SIGINT/SIGTERM/SIGHUP/SIGCHLD so signalfd handles clean shutdown,
        // reloads, and zero-zombie child reaping inside the poll loop.
        let mut mask = SigSet::empty();
        mask.add(Signal::SIGINT);
        mask.add(Signal::SIGTERM);
        mask.add(Signal::SIGHUP);
        mask.add(Signal::SIGCHLD);
        mask.thread_block()
            .context("failed to block signals for signalfd")?;
        let sigfd = SignalFd::with_flags(&mask, SfdFlags::SFD_NONBLOCK | SfdFlags::SFD_CLOEXEC)
            .context("failed to create signalfd")?;

        let listener = bind_socket(&socket_path)?;
        listener
            .set_nonblocking(true)
            .context("failed to set socket nonblocking")?;

        let mut watcher = FileWatcher::new(&[theme_path, config_path])?;

        eprintln!(
            "keel: listening on {} ({} rgb, {} decks, mode={:?}, brightness={}%)",
            socket_path.display(),
            daemon.rgb_devices.len(),
            daemon.decks.len(),
            daemon.compositor.mode,
            daemon.compositor.brightness
        );

        let res = daemon.event_loop(&sigfd, &listener, &mut watcher);
        daemon.shutdown();
        let _ = fs::remove_file(&socket_path);
        res
    }

    fn event_loop(
        &mut self,
        sigfd: &SignalFd,
        listener: &UnixListener,
        watcher: &mut FileWatcher,
    ) -> Result<()> {
        let mut next_frame_at: Option<Instant> = None;

        loop {
            let now = Instant::now();

            // Flush any deferred Bragi MI_02 suppressed-key releases whose USB grace window elapsed.
            self.flush_pending_bragi_releases(now);

            // Check minute tick for screens that actually display a clock (skips touchstrips).
            // Using epoch-minute handles suspend/resume across hours or days cleanly.
            let cur_tick = current_clock_tick();
            if cur_tick != self.last_clock_tick {
                self.last_clock_tick = cur_tick;
                for deck in &mut self.decks {
                    if deck.has_clock_screen() {
                        deck.dirty_screen = true;
                    }
                }
            }

            // Re-acquire RGB devices once a Corsair Web Hub 60s yield backoff expires.
            if self.yield_reacquire_pending
                && self.rgb_devices.iter().all(|d| d.yield_until().is_none())
            {
                self.yield_reacquire_pending = false;
                self.rgb_dirty = true;
            }

            // Expire RGB overlays & deck toast notifications
            if self.compositor.prune_expired(now) {
                self.rgb_dirty = true;
            }
            for deck in &mut self.decks {
                if deck
                    .notification
                    .as_ref()
                    .is_some_and(|(_, _, exp)| now >= *exp)
                {
                    deck.notification = None;
                    deck.dirty_screen = true;
                }
            }

            // Send keep-alives for decks that require them (e.g. Galleon 100 SD every 500 ms)
            for deck in &mut self.decks {
                if let (Some(due), Some(interval_ms)) =
                    (deck.next_keep_alive, deck.device.spec().keep_alive_ms)
                    && now >= due
                {
                    let _ = deck.device.keep_alive();
                    deck.next_keep_alive =
                        Some(now + Duration::from_millis(u64::from(interval_ms)));
                }
            }

            // Flush RGB frames if dirty or animating
            let animation_due = next_frame_at.is_some_and(|t| now >= t);
            if self.rgb_dirty || animation_due {
                self.sync_rgb(now);
                self.rgb_dirty = false;
                next_frame_at = if self.compositor.has_animation() {
                    let target = now + FRAME_INTERVAL;
                    let after = Instant::now();
                    Some(target.max(after))
                } else {
                    None
                };
            }

            // Flush any dirty Stream Deck keys/screens
            if let Some(fonts) = &self.fonts {
                for deck in &mut self.decks {
                    if deck.dirty_all || deck.dirty_screen || !deck.dirty_keys.is_empty() {
                        deck.render_and_flush(
                            &self.compositor.theme,
                            fonts,
                            self.volume,
                            self.compositor.brightness,
                            now,
                        );
                    }
                }
            }

            // Compute exact sleep duration (zero busy polling!)
            let now = Instant::now();
            let timeout = self.compute_next_timeout(next_frame_at, now);

            let rgb_monitors: Vec<(usize, i32)> = self
                .rgb_devices
                .iter()
                .enumerate()
                .filter_map(|(idx, d)| d.monitor_fd().map(|fd| (idx, fd)))
                .collect();
            let deck_fds: Vec<(usize, i32)> = self
                .decks
                .iter()
                .enumerate()
                .map(|(idx, d)| (idx, d.device.fd()))
                .collect();
            let bragi_key_fd = self
                .bragi_keys
                .as_ref()
                .filter(|_| !self.host_remaps.is_empty())
                .map(BragiKeySource::fd);
            let bragi_kbd_fd = self
                .bragi_keys
                .as_ref()
                .filter(|_| !self.host_remaps.is_empty())
                .and_then(BragiKeySource::kbd_fd);
            let evdev_fd = self
                .evdev_passthrough
                .as_ref()
                .filter(|ev| ev.is_grabbed())
                .map(EvdevPassthrough::fd);

            let (
                sig_ready,
                ipc_ready,
                watch_ready,
                ready_decks,
                dead_decks,
                ready_rgb,
                dead_rgb,
                bragi_kbd_ready,
                bragi_keys_ready,
                bragi_keys_dead,
                evdev_ready,
                evdev_dead,
            ) = {
                let mut pollfds = Vec::with_capacity(
                    3 + deck_fds.len()
                        + rgb_monitors.len()
                        + usize::from(bragi_key_fd.is_some())
                        + usize::from(bragi_kbd_fd.is_some())
                        + usize::from(evdev_fd.is_some()),
                );
                pollfds.push(PollFd::new(sigfd.as_fd(), PollFlags::POLLIN));
                pollfds.push(PollFd::new(listener.as_fd(), PollFlags::POLLIN));
                pollfds.push(PollFd::new(watcher.as_fd(), PollFlags::POLLIN));

                for &(_, fd) in &deck_fds {
                    // SAFETY: owned by `self.decks` which outlives `pollfds`.
                    let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
                    pollfds.push(PollFd::new(borrowed, PollFlags::POLLIN));
                }
                for &(_, fd) in &rgb_monitors {
                    // SAFETY: owned by `self.rgb_devices` which outlives `pollfds`.
                    let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
                    pollfds.push(PollFd::new(borrowed, PollFlags::POLLIN));
                }
                let bragi_kbd_slot = bragi_kbd_fd.map(|fd| {
                    let idx = pollfds.len();
                    // SAFETY: owned by `self.bragi_keys` which outlives `pollfds`.
                    let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
                    pollfds.push(PollFd::new(borrowed, PollFlags::POLLIN));
                    idx
                });
                let bragi_slot = bragi_key_fd.map(|fd| {
                    let idx = pollfds.len();
                    // SAFETY: owned by `self.bragi_keys` which outlives `pollfds`.
                    let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
                    pollfds.push(PollFd::new(borrowed, PollFlags::POLLIN));
                    idx
                });
                let evdev_slot = evdev_fd.map(|fd| {
                    let idx = pollfds.len();
                    // SAFETY: owned by `self.evdev_passthrough` which outlives `pollfds`.
                    let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
                    pollfds.push(PollFd::new(borrowed, PollFlags::POLLIN));
                    idx
                });

                match poll(&mut pollfds, timeout) {
                    Ok(_) => {}
                    Err(nix::errno::Errno::EINTR) => continue,
                    Err(err) => return Err(err).context("poll failed"),
                }

                let sig_ready = is_readable(&pollfds[0]);
                let ipc_ready = is_readable(&pollfds[1]);
                let watch_ready = is_readable(&pollfds[2]);

                let deck_base = 3;
                let mut ready_decks = Vec::new();
                let mut dead_decks = Vec::new();
                for (i, &(idx, _)) in deck_fds.iter().enumerate() {
                    let pfd = &pollfds[deck_base + i];
                    if is_hung_up(pfd) && !is_readable(pfd) {
                        dead_decks.push(idx);
                    } else if is_readable(pfd) {
                        ready_decks.push(idx);
                    }
                }

                let rgb_base = deck_base + deck_fds.len();
                let mut ready_rgb = Vec::new();
                let mut dead_rgb = Vec::new();
                for (i, &(idx, _)) in rgb_monitors.iter().enumerate() {
                    let pfd = &pollfds[rgb_base + i];
                    if is_hung_up(pfd) && !is_readable(pfd) {
                        dead_rgb.push(idx);
                    } else if is_readable(pfd) {
                        ready_rgb.push(idx);
                    }
                }

                let bragi_kbd_ready =
                    bragi_kbd_slot.is_some_and(|slot| is_readable(&pollfds[slot]));
                let bragi_keys_dead = bragi_slot
                    .is_some_and(|slot| is_hung_up(&pollfds[slot]) && !is_readable(&pollfds[slot]));
                let bragi_keys_ready = bragi_slot.is_some_and(|slot| is_readable(&pollfds[slot]));
                let evdev_dead = evdev_slot
                    .is_some_and(|slot| is_hung_up(&pollfds[slot]) && !is_readable(&pollfds[slot]));
                let evdev_ready = evdev_slot.is_some_and(|slot| is_readable(&pollfds[slot]));

                (
                    sig_ready,
                    ipc_ready,
                    watch_ready,
                    ready_decks,
                    dead_decks,
                    ready_rgb,
                    dead_rgb,
                    bragi_kbd_ready,
                    bragi_keys_ready,
                    bragi_keys_dead,
                    evdev_ready,
                    evdev_dead,
                )
            };

            // 1. Signals
            if sig_ready {
                while let Ok(Some(siginfo)) = sigfd.read_signal() {
                    match Signal::try_from(siginfo.ssi_signo as i32) {
                        Ok(Signal::SIGINT | Signal::SIGTERM) => {
                            eprintln!("keel: shutting down cleanly, restoring hardware...");
                            return Ok(());
                        }
                        Ok(Signal::SIGHUP) => {
                            if let Err(err) = self.reload_all(watcher) {
                                eprintln!("keel: reload error: {err:#}");
                            }
                        }
                        Ok(Signal::SIGCHLD) => reap_children(),
                        _ => {}
                    }
                }
            }

            // 2. IPC socket clients
            if ipc_ready {
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => self.handle_client(stream, watcher),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(e) => {
                            eprintln!("keel: accept error: {e}");
                            break;
                        }
                    }
                }
            }

            // 3. Omarchy theme & config changes
            if watch_ready
                && watcher.drain_events()
                && let Err(err) = self.reload_all(watcher)
            {
                eprintln!("keel: reload error: {err:#}");
            }

            // 4. Stream Deck inputs (keys, dials, touchstrip) & clean disconnect detachment
            let mut decks_to_remove = dead_decks;
            for deck_idx in ready_decks {
                let events = match self.decks[deck_idx].device.read_events() {
                    Ok(ev) => ev,
                    Err(err) => {
                        eprintln!(
                            "keel: disconnecting {} after input error: {err}",
                            self.decks[deck_idx].device.spec().name
                        );
                        decks_to_remove.push(deck_idx);
                        continue;
                    }
                };
                for ev in coalesce_dial_rotations(events) {
                    self.handle_deck_event(deck_idx, ev);
                }
            }
            if !decks_to_remove.is_empty() {
                decks_to_remove.sort_unstable();
                decks_to_remove.dedup();
                for idx in decks_to_remove.into_iter().rev() {
                    let removed = self.decks.remove(idx);
                    for (_, kname) in removed.held_virtual_keys {
                        let _ = self.keypad.set_key(&kname, false);
                    }
                    eprintln!("keel: detached deck {}", removed.device.spec().name);
                }
            }

            // 5. Unsolicited Bragi traffic (polite yield to Corsair Web Hub) & disconnect cleanup
            let mut rgb_to_remove = dead_rgb;
            for dev_idx in ready_rgb {
                match self.rgb_devices[dev_idx].check_yield() {
                    Ok(true) => {
                        eprintln!(
                            "keel: yielded {} to another host (backing off 60s)",
                            self.rgb_devices[dev_idx].spec().name
                        );
                        self.yield_reacquire_pending = true;
                        self.release_forwarded_bragi_keys();
                        self.sync_evdev_grab();
                    }
                    Ok(false) => {}
                    Err(err) => {
                        eprintln!(
                            "keel: detaching RGB device {}: {err}",
                            self.rgb_devices[dev_idx].spec().name
                        );
                        rgb_to_remove.push(dev_idx);
                    }
                }
            }
            if !rgb_to_remove.is_empty() {
                rgb_to_remove.sort_unstable();
                rgb_to_remove.dedup();
                for idx in rgb_to_remove.into_iter().rev() {
                    let removed = self.rgb_devices.remove(idx);
                    eprintln!("keel: detached rgb {}", removed.spec().name);
                }
                if !self.keyboard_in_host_mode() {
                    self.release_forwarded_bragi_keys();
                    self.sync_evdev_grab();
                }
            }

            // 6. Bragi MI_02 vendor key bridge FIRST so bridged modifiers (`Cmd`/`Alt`) always
            // land on the unified uinput keyboard before any simultaneous evdev keystroke.
            let key_now = Instant::now();
            if bragi_kbd_ready && let Some(src) = self.bragi_keys.as_mut() {
                src.poll_std_hid(key_now);
            }
            if bragi_keys_dead {
                eprintln!("keel: bragi key bridge disconnected; detaching");
                self.release_forwarded_bragi_keys();
                self.bragi_keys = None;
                self.sync_evdev_grab();
            } else if bragi_keys_ready {
                self.handle_bragi_key_events(key_now);
            }

            // 7. Unified evdev keyboard passthrough (forwards physical Galleon keys to the same
            // uinput device as bridged MI_02 modifiers so Hyprland sees one unified xkb_state).
            if evdev_dead {
                eprintln!("keel: evdev keyboard passthrough disconnected; detaching");
                self.keypad.release_all();
                self.evdev_passthrough = None;
            } else if evdev_ready {
                self.handle_evdev_passthrough();
            }
        }
    }

    fn handle_deck_event(&mut self, deck_idx: usize, event: DeckEvent) {
        let now = Instant::now();
        match event {
            DeckEvent::KeyPressed { key } => {
                if let Some(slot) = self.decks[deck_idx].pressed_keys.get_mut(usize::from(key)) {
                    *slot = true;
                }
                self.decks[deck_idx].mark_key_dirty(key);

                let action = self.decks[deck_idx]
                    .config
                    .pages
                    .get(self.decks[deck_idx].active_page)
                    .and_then(|p| p.keys.iter().find(|k| k.key == key))
                    .map(|k| k.action.clone());
                if let Some(action) = action {
                    if let ActionConfig::Key { key: kname } = &action {
                        if let Err(err) = self.keypad.set_key(kname, true) {
                            eprintln!("keel: virtual key '{kname}' failed: {err}");
                        } else {
                            self.decks[deck_idx]
                                .held_virtual_keys
                                .insert(key, kname.clone());
                        }
                    } else {
                        self.execute_action(deck_idx, &action, 1, now);
                    }
                }
            }
            DeckEvent::KeyReleased { key } => {
                if let Some(slot) = self.decks[deck_idx].pressed_keys.get_mut(usize::from(key))
                    && *slot
                {
                    *slot = false;
                    self.decks[deck_idx].mark_key_dirty(key);
                }

                if let Some(kname) = self.decks[deck_idx].held_virtual_keys.remove(&key) {
                    let _ = self.keypad.set_key(&kname, false);
                }
            }
            DeckEvent::DialRotated { dial, steps } => {
                let action = self.decks[deck_idx]
                    .config
                    .dials
                    .iter()
                    .find(|d| d.dial == dial)
                    .and_then(|d| d.turn.clone());
                if let Some(action) = action {
                    self.execute_action(deck_idx, &action, i32::from(steps), now);
                }
            }
            DeckEvent::DialPressed { dial } => {
                let action = self.decks[deck_idx]
                    .config
                    .dials
                    .iter()
                    .find(|d| d.dial == dial)
                    .and_then(|d| d.press.clone());
                if let Some(action) = action {
                    self.execute_action(deck_idx, &action, 1, now);
                }
            }
            DeckEvent::DialReleased { .. } => {}
            DeckEvent::TouchTap { x, .. } => {
                // Map Stream Deck+ touchstrip tap to the corresponding dial column's press action.
                let spec = self.decks[deck_idx].device.spec();
                if let Some((sw, _)) = spec.screen_size
                    && spec.dial_count > 0
                    && sw > 0
                {
                    let col = ((u32::from(x) * u32::from(spec.dial_count)) / u32::from(sw))
                        .min(u32::from(spec.dial_count - 1)) as u8;
                    let action = self.decks[deck_idx]
                        .config
                        .dials
                        .iter()
                        .find(|d| d.dial == col)
                        .and_then(|d| d.press.clone());
                    if let Some(action) = action {
                        self.execute_action(deck_idx, &action, 1, now);
                    }
                }
            }
            DeckEvent::TouchSwipe { from_x, to_x, .. } => {
                let dx = i32::from(to_x) - i32::from(from_x);
                if dx.abs() >= 60 {
                    self.decks[deck_idx].step_page(if dx < 0 { 1 } else { -1 });
                }
            }
        }
    }

    fn execute_action(&mut self, deck_idx: usize, action: &ActionConfig, steps: i32, now: Instant) {
        match action {
            ActionConfig::None => {}
            ActionConfig::Exec { command } => spawn_shell(command),
            ActionConfig::Hyprland { dispatch } => spawn_hyprctl(dispatch),
            ActionConfig::WorkspaceStep => {
                let dir = if steps >= 0 {
                    "workspace e+1"
                } else {
                    "workspace e-1"
                };
                spawn_hyprctl(dir);
            }
            ActionConfig::Volume { step } => {
                adjust_volume(i32::from(*step) * steps);
                self.volume = read_system_volume();
                for d in &mut self.decks {
                    if d.device.spec().screen_size.is_some() {
                        d.dirty_screen = true;
                    }
                }
            }
            ActionConfig::Mute => {
                toggle_mute();
                self.volume = read_system_volume();
                for d in &mut self.decks {
                    if d.device.spec().screen_size.is_some() {
                        d.dirty_screen = true;
                    }
                }
            }
            ActionConfig::Media { command } => spawn_media(command),
            ActionConfig::Key { key } => {
                // Momentary key tap when invoked from dials/touchstrip (keys track press/release above).
                if let Err(err) = self.keypad.set_key(key, true) {
                    eprintln!("keel: virtual key '{key}' failed: {err}");
                } else {
                    let _ = self.keypad.set_key(key, false);
                }
            }
            ActionConfig::Page { target } => {
                if target.eq_ignore_ascii_case("step") {
                    self.decks[deck_idx].step_page(steps as isize);
                } else {
                    let _ = self.decks[deck_idx].set_page_by_target(target);
                }
            }
            ActionConfig::Rgb { command, color } => match command.to_ascii_lowercase().as_str() {
                "pulse" => {
                    let c = color.as_deref().unwrap_or("green");
                    let led_count = self.keyboard_led_count();
                    let _ = self.compositor.add_pulse(
                        c,
                        PulseStyle::Ripple,
                        None,
                        2.0,
                        2.2,
                        led_count,
                        now,
                    );
                    self.rgb_dirty = true;
                }
                "theme" => {
                    self.compositor.mode = RgbMode::Theme;
                    self.rgb_dirty = true;
                }
                "onboard" => {
                    self.compositor.mode = RgbMode::Onboard;
                    self.rgb_dirty = true;
                }
                "solid" => {
                    if let Some(c) = color
                        && let Ok(rgb) = self.compositor.theme.resolve_color(c)
                    {
                        self.compositor.solid_color = rgb;
                    }
                    self.compositor.mode = RgbMode::Solid;
                    self.rgb_dirty = true;
                }
                "clear" => {
                    self.compositor.clear_overlays();
                    self.rgb_dirty = true;
                }
                _ => {}
            },
            ActionConfig::RgbBrightness { step } => {
                let next = (i32::from(self.compositor.brightness) + i32::from(*step) * steps)
                    .clamp(0, 100) as u8;
                if next != self.compositor.brightness {
                    self.compositor.brightness = next;
                    self.rgb_dirty = true;
                    for d in &mut self.decks {
                        if d.device.spec().screen_size.is_some() {
                            d.dirty_screen = true;
                        }
                    }
                }
            }
        }
    }

    fn keyboard_led_count(&self) -> usize {
        self.rgb_devices
            .iter()
            .find(|d| d.spec().kind == RgbKind::Keyboard)
            .map_or(146, |d| d.spec().led_count)
    }

    fn compute_next_timeout(&self, next_frame_at: Option<Instant>, now: Instant) -> PollTimeout {
        let mut soonest: Option<Duration> = None;
        let mut consider = |d: Duration| {
            soonest = Some(match soonest {
                Some(cur) => cur.min(d),
                None => d,
            });
        };

        if let Some(t) = next_frame_at {
            consider(t.saturating_duration_since(now));
        }
        if let Some(exp) = self.compositor.next_expiry(now) {
            consider(exp);
        }
        for dev in &self.rgb_devices {
            if let Some(until) = dev.yield_until() {
                consider(until.saturating_duration_since(now));
            }
        }
        for deck in &self.decks {
            if let Some(ka) = deck.next_keep_alive {
                consider(ka.saturating_duration_since(now));
            }
            if let Some((_, _, exp)) = &deck.notification {
                consider(exp.saturating_duration_since(now));
            }
        }

        if let Some(deadline) = self
            .bragi_keys
            .as_ref()
            .and_then(BragiKeySource::next_deadline)
        {
            consider(deadline.saturating_duration_since(now));
        }

        // Only wake on minute boundaries if a connected deck actually renders a clock.
        if self.decks.iter().any(ManagedDeck::has_clock_screen) {
            let secs_left = 60u64
                .saturating_sub(u64::from(Local::now().second()))
                .max(1);
            consider(Duration::from_secs(secs_left));
        }

        match soonest {
            None => PollTimeout::NONE,
            Some(dur) => {
                let ms = dur.as_millis().clamp(1, u16::MAX as u128) as u16;
                PollTimeout::from(ms)
            }
        }
    }

    fn reload_all(&mut self, watcher: &mut FileWatcher) -> Result<()> {
        let cfg = Config::load_or_default(&self.config_path)?;
        self.theme_path = cfg.theme_file();
        watcher.set_targets(&[self.theme_path.clone(), self.config_path.clone()]);
        self.compositor.apply_config(&cfg.rgb);
        for deck in &mut self.decks {
            let new_cfg = cfg.deck_config_for(deck.device.spec().slug);
            if new_cfg.brightness != deck.config.brightness {
                let _ = deck.device.set_brightness(new_cfg.brightness);
            }
            deck.config = new_cfg;
            if deck.active_page >= deck.config.pages.len() {
                deck.active_page = 0;
            }
            deck.dirty_all = true;
            deck.dirty_screen = true;
        }
        let new_remaps = compile_host_remaps(&cfg.rgb.host_key_remaps);
        if new_remaps != self.host_remaps {
            self.release_forwarded_bragi_keys();
            self.host_remaps = new_remaps;
            if !self.host_remaps.is_empty() && self.bragi_keys.is_some() {
                let extra = self
                    .evdev_passthrough
                    .as_ref()
                    .and_then(EvdevPassthrough::supported_keys);
                let _ = self.keypad.warm_with_keys(extra);
            }
            self.sync_evdev_grab();
        }
        self.config = cfg;
        self.rgb_dirty = true;

        if let Ok(theme) = OmarchyTheme::load(&self.theme_path)
            && theme != self.compositor.theme
        {
            eprintln!(
                "keel: Omarchy theme updated (mode={:?}, accent={})",
                theme.mode, theme.accent
            );
            self.compositor.set_theme(theme);
            self.rgb_dirty = true;
            for deck in &mut self.decks {
                deck.dirty_all = true;
                deck.dirty_screen = true;
            }
        }
        Ok(())
    }

    fn sync_rgb(&mut self, now: Instant) {
        let want_host = self.compositor.needs_host_control();
        for dev in &mut self.rgb_devices {
            if !want_host {
                if dev.is_acquired()
                    && let Err(err) = dev.release()
                {
                    eprintln!("keel: release failed for {}: {err}", dev.spec().name);
                }
                continue;
            }

            let frame = match dev.spec().kind {
                RgbKind::Keyboard => self.compositor.render_keyboard(dev.spec().led_count, now),
                RgbKind::DialRings | RgbKind::Accessory => {
                    self.compositor.render_dial_rings(dev.spec().led_count, now)
                }
            };
            if let Err(err) = dev.write_frame(&frame) {
                eprintln!("keel: frame write failed for {}: {err}", dev.spec().name);
            }
            if dev.yield_until().is_some() {
                self.yield_reacquire_pending = true;
            }
        }
        if !self.keyboard_in_host_mode() {
            self.release_forwarded_bragi_keys();
        }
        self.sync_evdev_grab();
    }

    fn sync_evdev_grab(&mut self) {
        let want_grab = self.keyboard_in_host_mode()
            && !self.host_remaps.is_empty()
            && self.bragi_keys.is_some();
        let Some(ev) = self.evdev_passthrough.as_mut() else {
            return;
        };
        if ev.is_grabbed() == want_grab {
            return;
        }
        if !want_grab {
            self.keypad.release_all();
        }
        if let Err(err) = ev.set_grabbed(want_grab) {
            eprintln!("keel: evdev grab({want_grab}) failed: {err}");
        }
    }

    fn handle_evdev_passthrough(&mut self) {
        let Some(ev) = self.evdev_passthrough.as_mut() else {
            return;
        };
        let events = match ev.read_key_events() {
            Ok(evs) => evs,
            Err(err) => {
                eprintln!("keel: evdev passthrough error ({err}); detaching");
                self.keypad.release_all();
                self.evdev_passthrough = None;
                return;
            }
        };
        for (code, pressed) in events {
            let _ = self.keypad.emit_key_code(code, pressed);
        }
    }

    fn keyboard_in_host_mode(&self) -> bool {
        self.rgb_devices
            .iter()
            .any(|d| d.spec().kind == RgbKind::Keyboard && d.is_acquired())
    }

    fn apply_bragi_key_events(&mut self, events: Vec<keel_bragi::BragiKeyEvent>) {
        for ev in events {
            if ev.pressed {
                if let Some(target) = self.host_remaps.get(&ev.index).cloned()
                    && self.keypad.set_key(&target, true).is_ok()
                {
                    self.forwarded_bragi_keys.insert(ev.index, target);
                }
            } else if let Some(target) = self.forwarded_bragi_keys.remove(&ev.index) {
                let _ = self.keypad.set_key(&target, false);
            }
        }
    }

    fn flush_pending_bragi_releases(&mut self, now: Instant) {
        let in_host = self.keyboard_in_host_mode();
        let Some(src) = self.bragi_keys.as_mut() else {
            return;
        };
        let events = src.flush_pending_releases(now);
        if in_host && !events.is_empty() {
            self.apply_bragi_key_events(events);
        }
    }

    fn handle_bragi_key_events(&mut self, now: Instant) {
        let in_host = self.keyboard_in_host_mode();
        let Some(src) = self.bragi_keys.as_mut() else {
            return;
        };
        let remaps = &self.host_remaps;
        let events = match src.read_remapped_events(|idx| remaps.contains_key(&idx), now) {
            Ok(ev) => ev,
            Err(err) => {
                eprintln!("keel: bragi key bridge error ({err}); detaching");
                self.release_forwarded_bragi_keys();
                self.bragi_keys = None;
                self.sync_evdev_grab();
                return;
            }
        };
        if !in_host {
            return;
        }
        self.apply_bragi_key_events(events);
    }

    fn release_forwarded_bragi_keys(&mut self) {
        for (_, target) in self.forwarded_bragi_keys.drain() {
            let _ = self.keypad.set_key(&target, false);
        }
        if let Some(src) = self.bragi_keys.as_mut() {
            src.reset();
        }
    }

    fn handle_client(&mut self, mut stream: UnixStream, watcher: &mut FileWatcher) {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
        let mut line = String::new();
        let read_res = BufReader::new((&stream).take(MAX_IPC_LINE_BYTES)).read_line(&mut line);
        let response = match read_res {
            Ok(0) => return,
            Ok(_) => match serde_json::from_str::<Request>(line.trim()) {
                Ok(req) => self.dispatch(req, watcher),
                Err(err) => Response::err(format!("invalid JSON request: {err}")),
            },
            Err(err) => Response::err(format!("read failed: {err}")),
        };
        if let Ok(mut json) = serde_json::to_string(&response) {
            json.push('\n');
            let _ = stream.write_all(json.as_bytes());
        }
    }

    fn dispatch(&mut self, req: Request, watcher: &mut FileWatcher) -> Response {
        let now = Instant::now();
        match req {
            Request::Status => Response::status(self.build_status()),
            Request::Reload => match self.reload_all(watcher) {
                Ok(()) => Response::ok_msg("reloaded config and Omarchy theme"),
                Err(err) => Response::err(format!("reload failed: {err:#}")),
            },
            Request::RgbSet {
                mode,
                color,
                style,
                brightness,
            } => {
                if let Some(c) = color {
                    match self.compositor.theme.resolve_color(&c) {
                        Ok(rgb) => self.compositor.solid_color = rgb,
                        Err(err) => return Response::err(err.to_string()),
                    }
                }
                if let Some(s) = style {
                    self.compositor.style = s;
                }
                if let Some(b) = brightness {
                    if b > 100 {
                        return Response::err("brightness must be 0..100");
                    }
                    self.compositor.brightness = b;
                }
                self.compositor.mode = mode;
                self.rgb_dirty = true;
                for d in &mut self.decks {
                    if d.device.spec().screen_size.is_some() {
                        d.dirty_screen = true;
                    }
                }
                Response::ok_msg(format!(
                    "rgb set: mode={mode:?}, style={:?}, brightness={}%",
                    self.compositor.style, self.compositor.brightness
                ))
            }
            Request::RgbPulse {
                color,
                style,
                origin,
                cycles,
                duration_secs,
            } => {
                let led_count = self.keyboard_led_count();
                match self.compositor.add_pulse(
                    &color,
                    style,
                    origin.as_deref(),
                    cycles,
                    duration_secs,
                    led_count,
                    now,
                ) {
                    Ok(()) => {
                        self.rgb_dirty = true;
                        Response::ok_msg(format!(
                            "pulsing {color} ({style:?}, {cycles} cycles over {duration_secs:.1}s)"
                        ))
                    }
                    Err(err) => Response::err(err.to_string()),
                }
            }
            Request::RgbKey {
                keys,
                color,
                effect,
                duration_secs,
            } => {
                let led_count = self.keyboard_led_count();
                match self.compositor.add_key_highlight(
                    &keys,
                    &color,
                    effect,
                    duration_secs,
                    led_count,
                    now,
                ) {
                    Ok(leds) => {
                        self.rgb_dirty = true;
                        Response::ok_msg(format!(
                            "lit {} key(s) ({leds:?}) {color} ({effect:?}) for {duration_secs:.1}s",
                            leds.len()
                        ))
                    }
                    Err(err) => Response::err(err.to_string()),
                }
            }
            Request::RgbClear => {
                self.compositor.clear_overlays();
                self.rgb_dirty = true;
                Response::ok_msg("cleared active RGB overlays")
            }
            Request::PageSet { device, target } => {
                let mut changed = Vec::new();
                for d in &mut self.decks {
                    if let Some(filter) = &device
                        && d.device.spec().slug != filter
                    {
                        continue;
                    }
                    match d.set_page_by_target(&target) {
                        Ok(name) => changed.push(format!("{} -> {name}", d.device.spec().slug)),
                        Err(err) => return Response::err(err.to_string()),
                    }
                }
                if changed.is_empty() {
                    return Response::err("no matching connected Stream Deck found");
                }
                Response::ok_msg(changed.join(", "))
            }
            Request::ScreenNotify {
                device,
                title,
                body,
                duration_secs,
            } => {
                if !(0.5..=60.0).contains(&duration_secs) {
                    return Response::err("notification duration must be between 0.5 and 60s");
                }
                let exp = now + Duration::from_secs_f32(duration_secs);
                let mut count = 0;
                for d in &mut self.decks {
                    if let Some(filter) = &device
                        && d.device.spec().slug != filter
                    {
                        continue;
                    }
                    if d.device.spec().screen_size.is_some() {
                        d.notification = Some((title.clone(), body.clone(), exp));
                        d.dirty_screen = true;
                        count += 1;
                    }
                }
                Response::ok_msg(format!("notification sent to {count} display(s)"))
            }
        }
    }

    fn build_status(&self) -> DaemonStatus {
        DaemonStatus {
            version: env!("CARGO_PKG_VERSION").to_string(),
            rgb_mode: self.compositor.mode,
            theme_style: self.compositor.style,
            brightness: self.compositor.brightness,
            solid_color: self.compositor.solid_color.to_hex(),
            active_overlays: self.compositor.active_overlay_count(),
            theme: ThemeSummary {
                mode: self.compositor.theme.mode,
                accent: self.compositor.theme.accent.to_hex(),
                base: self.compositor.theme.keyboard_base_color().to_hex(),
                source: self.theme_path.display().to_string(),
            },
            devices: self
                .rgb_devices
                .iter()
                .map(|d| {
                    let s = d.spec();
                    DeviceStatus {
                        id: s.id.0.clone(),
                        name: s.name.clone(),
                        vid: format!("{:04x}", s.vid),
                        pid: format!("{:04x}", s.pid),
                        kind: s.kind,
                        led_count: s.led_count,
                        firmware: s.firmware.clone(),
                        host_control: d.is_acquired(),
                    }
                })
                .collect(),
            decks: self
                .decks
                .iter()
                .map(|d| {
                    let s = d.device.spec();
                    DeckStatus {
                        slug: s.slug.to_string(),
                        name: s.name.to_string(),
                        vid: format!("{:04x}", s.vid),
                        pid: format!("{:04x}", s.pid),
                        serial: d.device.serial().map(ToString::to_string),
                        keys: s.key_count(),
                        dials: s.dial_count,
                        active_page: d.current_page_name(),
                        pages: d.config.pages.iter().map(|p| p.name.clone()).collect(),
                        brightness: d.config.brightness,
                    }
                })
                .collect(),
        }
    }

    fn shutdown(&mut self) {
        self.release_forwarded_bragi_keys();
        self.keypad.release_all();
        if let Some(ev) = self.evdev_passthrough.as_mut() {
            let _ = ev.set_grabbed(false);
        }
        for dev in &mut self.rgb_devices {
            if let Err(err) = dev.release() {
                eprintln!("keel: cleanup release error for {}: {err}", dev.spec().name);
            }
        }
        for deck in &mut self.decks {
            // Reset standalone Elgato decks to standby logo; Galleon returns to onboard mode when keep-alive stops.
            if deck.device.spec().keep_alive_ms.is_none() {
                let _ = deck.device.reset();
            }
        }
    }
}

fn compile_host_remaps(raw: &BTreeMap<String, String>) -> HashMap<u8, String> {
    let mut out = HashMap::new();
    for (src_name, dst_name) in raw {
        match parse_bragi_physical_key(src_name) {
            Some(idx) => {
                out.insert(idx, dst_name.clone());
            }
            None => {
                eprintln!(
                    "keel: ignoring unknown Bragi physical key '{src_name}' in host_key_remaps"
                );
            }
        }
    }
    out
}

fn current_clock_tick() -> i64 {
    Local::now().timestamp().div_euclid(60)
}

/// Coalesce consecutive `DialRotated` events for the same dial within a single HID batch
/// so fast spins trigger one volume/brightness update instead of N blocking subprocesses.
fn coalesce_dial_rotations(events: Vec<DeckEvent>) -> Vec<DeckEvent> {
    let mut out: Vec<DeckEvent> = Vec::with_capacity(events.len());
    for ev in events {
        if let DeckEvent::DialRotated { dial, steps } = ev
            && let Some(DeckEvent::DialRotated {
                dial: prev_dial,
                steps: prev_steps,
            }) = out.last_mut()
            && *prev_dial == dial
        {
            *prev_steps = prev_steps.saturating_add(steps);
            if *prev_steps == 0 {
                out.pop();
            }
            continue;
        }
        out.push(ev);
    }
    out
}

fn is_readable(pfd: &PollFd<'_>) -> bool {
    pfd.revents().is_some_and(|r| r.contains(PollFlags::POLLIN))
}

fn is_hung_up(pfd: &PollFd<'_>) -> bool {
    pfd.revents().is_some_and(|r| {
        r.intersects(PollFlags::POLLHUP | PollFlags::POLLERR | PollFlags::POLLNVAL)
    })
}

fn bind_socket(path: &Path) -> Result<UnixListener> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create socket dir {}", parent.display()))?;
    }
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            anyhow::bail!(
                "another keel daemon is already listening on {}",
                path.display()
            );
        }
        fs::remove_file(path)
            .with_context(|| format!("failed to remove stale socket {}", path.display()))?;
    }
    UnixListener::bind(path)
        .with_context(|| format!("failed to bind Unix socket at {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn coalesces_consecutive_same_dial_rotations() {
        let events = vec![
            DeckEvent::DialRotated { dial: 1, steps: 2 },
            DeckEvent::DialRotated { dial: 1, steps: 3 },
            DeckEvent::DialRotated { dial: 0, steps: -1 },
            DeckEvent::DialRotated { dial: 1, steps: 1 },
            DeckEvent::DialRotated { dial: 1, steps: -1 },
        ];
        assert_eq!(
            coalesce_dial_rotations(events),
            vec![
                DeckEvent::DialRotated { dial: 1, steps: 5 },
                DeckEvent::DialRotated { dial: 0, steps: -1 },
            ]
        );
    }

    #[test]
    fn bind_socket_replaces_stale_socket_and_rejects_live_listener() {
        let tmp = TempDir::new().unwrap();
        let sock = tmp.path().join("keel.sock");

        let listener = bind_socket(&sock).unwrap();
        assert!(bind_socket(&sock).is_err());

        drop(listener);
        // Stale socket file still exists on disk; re-binding should succeed cleanly
        let _rebound = bind_socket(&sock).unwrap();
    }
}

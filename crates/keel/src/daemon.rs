use crate::actions::{
    KeySource, VirtualKeypad, adjust_volume, read_system_volume, reap_children, spawn_agent_launch,
    spawn_agent_panel, spawn_agent_refresh, spawn_hyprctl, spawn_media, spawn_shell, toggle_mute,
};
use crate::agents_ui::{
    build_dashboard_rows, format_context_toast, format_usage_toast, resolve_key_tile,
};
use crate::compositor::RgbCompositor;
use crate::ipc::{
    DaemonStatus, DeckStatus, DeviceStatus, PulseStyle, Request, Response, ThemeSummary,
};
use crate::media::MediaService;
use crate::watcher::{AgentWatcher, FileWatcher};
use anyhow::{Context, Result};
use chrono::{Local, Timelike};
use keel_core::{
    ActionConfig, AgentStore, Config, DeckConfig, DeckDevice, DeckEvent, LowAlertTracker,
    OmarchyTheme, Rgb, RgbDevice, RgbKind, RgbMode, ScreenLayout,
};
use keel_render::{
    DialHint, FontSet, ScreenModel, encode_for_deck, encode_jpeg, render_key_tile, render_screen,
    screen_shows_clock,
};
use keel_streamdeck::HidrawDeckDevice;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{SigSet, Signal};
use nix::sys::signalfd::{SfdFlags, SignalFd};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FRAME_INTERVAL: Duration = Duration::from_millis(33); // ~30 fps while animating
const JPEG_QUALITY: u8 = 88;
const MAX_IPC_LINE_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
enum DeckDirty {
    Clean,
    Partial { keys: Vec<u8>, screen: bool },
    All,
}

impl DeckDirty {
    fn is_dirty(&self) -> bool {
        !matches!(self, Self::Clean)
    }

    fn mark_key(&mut self, key: u8) {
        match self {
            Self::Clean => {
                *self = Self::Partial {
                    keys: vec![key],
                    screen: false,
                };
            }
            Self::Partial { keys, .. } => {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            Self::All => {}
        }
    }

    fn mark_screen(&mut self) {
        match self {
            Self::Clean => {
                *self = Self::Partial {
                    keys: Vec::new(),
                    screen: true,
                };
            }
            Self::Partial { screen, .. } => {
                *screen = true;
            }
            Self::All => {}
        }
    }

    fn mark_all(&mut self) {
        *self = Self::All;
    }
}

#[derive(Debug, Clone)]
struct Toast {
    title: String,
    body: String,
    expires_at: Instant,
}

#[derive(Debug, Clone)]
enum DeckScreen {
    None,
    Touchstrip {
        size: (u16, u16),
        toast: Option<Toast>,
    },
    ClockDisplay {
        size: (u16, u16),
        last_minute_tick: i64,
        toast: Option<Toast>,
    },
}

impl DeckScreen {
    fn from_spec(screen_size: Option<(u16, u16)>, cur_tick: i64) -> Self {
        match screen_size {
            None => Self::None,
            Some((w, h)) if screen_shows_clock(w, h) => Self::ClockDisplay {
                size: (w, h),
                last_minute_tick: cur_tick,
                toast: None,
            },
            Some(size) => Self::Touchstrip { size, toast: None },
        }
    }

    const fn size(&self) -> Option<(u16, u16)> {
        match self {
            Self::None => None,
            Self::Touchstrip { size, .. } | Self::ClockDisplay { size, .. } => Some(*size),
        }
    }

    const fn has_clock(&self) -> bool {
        matches!(self, Self::ClockDisplay { .. })
    }

    fn set_toast(&mut self, toast: Toast) -> bool {
        match self {
            Self::None => false,
            Self::Touchstrip { toast: slot, .. } | Self::ClockDisplay { toast: slot, .. } => {
                *slot = Some(toast);
                true
            }
        }
    }

    fn show_toast(
        &mut self,
        title: String,
        body: String,
        duration: Duration,
        now: Instant,
    ) -> bool {
        self.set_toast(Toast {
            title,
            body,
            expires_at: now + duration,
        })
    }

    fn expire_toast(&mut self, now: Instant) -> bool {
        let slot = match self {
            Self::None => return false,
            Self::Touchstrip { toast, .. } | Self::ClockDisplay { toast, .. } => toast,
        };
        if slot.as_ref().is_some_and(|t| now >= t.expires_at) {
            *slot = None;
            true
        } else {
            false
        }
    }

    fn tick_clock(&mut self, cur_tick: i64) -> bool {
        if let Self::ClockDisplay {
            last_minute_tick, ..
        } = self
            && *last_minute_tick != cur_tick
        {
            *last_minute_tick = cur_tick;
            return true;
        }
        false
    }

    fn next_toast_expiry(&self) -> Option<Instant> {
        match self {
            Self::None => None,
            Self::Touchstrip { toast, .. } | Self::ClockDisplay { toast, .. } => {
                toast.as_ref().map(|t| t.expires_at)
            }
        }
    }

    fn active_toast(&self, now: Instant) -> Option<(String, String)> {
        let toast = match self {
            Self::None => None,
            Self::Touchstrip { toast, .. } | Self::ClockDisplay { toast, .. } => toast.as_ref(),
        };
        toast
            .filter(|t| now < t.expires_at)
            .map(|t| (t.title.clone(), t.body.clone()))
    }
}

#[derive(Debug, Clone, Copy)]
enum KeepAliveState {
    NotRequired,
    Active {
        interval: Duration,
        next_due: Instant,
    },
}

impl KeepAliveState {
    fn from_ms(ms: Option<u32>, now: Instant) -> Self {
        match ms {
            Some(interval_ms) => Self::Active {
                interval: Duration::from_millis(u64::from(interval_ms)),
                next_due: now,
            },
            None => Self::NotRequired,
        }
    }

    const fn next_due(&self) -> Option<Instant> {
        match self {
            Self::NotRequired => None,
            Self::Active { next_due, .. } => Some(*next_due),
        }
    }

    const fn needs_reset_on_exit(&self) -> bool {
        matches!(self, Self::NotRequired)
    }
}

struct ManagedDeck {
    id: u64,
    device: HidrawDeckDevice,
    config: DeckConfig,
    active_page: usize,
    pressed_keys: Vec<bool>,
    held_virtual_keys: HashMap<u8, String>,
    /// Per `(page_idx, key_idx)` selected bucket index for `AgentUsage` keys.
    usage_bucket_cycle: HashMap<(usize, u8), usize>,
    screen: DeckScreen,
    keep_alive: KeepAliveState,
    dirty: DeckDirty,
}

impl ManagedDeck {
    fn new(id: u64, device: HidrawDeckDevice, config: DeckConfig, now: Instant) -> Self {
        let key_count = device.spec().key_count();
        let screen = DeckScreen::from_spec(device.spec().screen_size, current_clock_tick());
        let keep_alive = KeepAliveState::from_ms(device.spec().keep_alive_ms, now);
        Self {
            id,
            device,
            config,
            active_page: 0,
            pressed_keys: vec![false; key_count],
            held_virtual_keys: HashMap::new(),
            usage_bucket_cycle: HashMap::new(),
            screen,
            keep_alive,
            dirty: DeckDirty::All,
        }
    }

    const fn key_source(&self) -> KeySource {
        KeySource::Deck(self.id)
    }

    const fn has_clock_screen(&self) -> bool {
        self.screen.has_clock()
    }

    fn mark_key_dirty(&mut self, key: u8) {
        self.dirty.mark_key(key);
    }

    fn mark_screen_dirty(&mut self) {
        if self.screen.size().is_some() {
            self.dirty.mark_screen();
        }
    }

    fn effective_screen_layout(&self) -> ScreenLayout {
        self.config.effective_screen(self.active_page)
    }

    /// Mark only live AI-agent widget keys on the current page (and the screen when showing
    /// the `Agents` dashboard) dirty so agent telemetry updates never redraw unrelated keys.
    fn mark_agent_widgets_dirty(&mut self) {
        if let Some(page) = self.config.pages.get(self.active_page) {
            for kc in &page.keys {
                if matches!(
                    kc.action,
                    ActionConfig::AgentUsage { .. }
                        | ActionConfig::AgentContext { .. }
                        | ActionConfig::AgentFast { .. }
                ) {
                    self.dirty.mark_key(kc.key);
                }
            }
        }
        if self.effective_screen_layout() == ScreenLayout::Agents {
            self.mark_screen_dirty();
        }
    }

    fn bucket_index_for(&self, key_idx: u8) -> usize {
        self.usage_bucket_cycle
            .get(&(self.active_page, key_idx))
            .copied()
            .unwrap_or(0)
    }

    fn cycle_usage_bucket(&mut self, key_idx: u8, cycle_len: usize) -> usize {
        let len = cycle_len.max(1);
        let entry = self
            .usage_bucket_cycle
            .entry((self.active_page, key_idx))
            .or_insert(0);
        *entry = (*entry + 1) % len;
        let next = *entry;
        self.mark_key_dirty(key_idx);
        next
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

    fn release_held_keys(&mut self, keypad: &mut VirtualKeypad) {
        if !self.held_virtual_keys.is_empty() {
            self.held_virtual_keys.clear();
            keypad.release_source(self.key_source());
        }
        self.pressed_keys.fill(false);
    }

    fn change_page(&mut self, next_idx: usize, keypad: &mut VirtualKeypad) {
        if next_idx != self.active_page {
            self.release_held_keys(keypad);
            self.active_page = next_idx;
            self.dirty.mark_all();
        }
    }

    fn step_page(&mut self, delta: isize, keypad: &mut VirtualKeypad) {
        let len = self.config.pages.len() as isize;
        if len <= 1 {
            return;
        }
        let next = ((self.active_page as isize + delta) % len + len) % len;
        self.change_page(next as usize, keypad);
    }

    fn set_page_by_target(&mut self, target: &str, keypad: &mut VirtualKeypad) -> Result<String> {
        if self.config.pages.is_empty() {
            anyhow::bail!("deck {} has no pages configured", self.device.spec().slug);
        }
        match target.to_ascii_lowercase().as_str() {
            "next" => self.step_page(1, keypad),
            "prev" | "previous" => self.step_page(-1, keypad),
            other => {
                let Some(idx) = self
                    .config
                    .pages
                    .iter()
                    .position(|p| p.name.eq_ignore_ascii_case(other))
                else {
                    anyhow::bail!("unknown page '{target}' on {}", self.device.spec().slug);
                };
                self.change_page(idx, keypad);
            }
        }
        Ok(self.current_page_name())
    }

    fn apply_config(&mut self, new_cfg: DeckConfig, keypad: &mut VirtualKeypad) {
        self.release_held_keys(keypad);
        if new_cfg.brightness != self.config.brightness {
            let _ = self.device.set_brightness(new_cfg.brightness);
        }
        self.config = new_cfg;
        if self.active_page >= self.config.pages.len() {
            self.active_page = 0;
        }
        self.dirty.mark_all();
    }

    fn tick_keep_alive(&mut self, now: Instant) -> Result<()> {
        if let KeepAliveState::Active { interval, next_due } = &mut self.keep_alive
            && now >= *next_due
        {
            self.device.keep_alive()?;
            *next_due = now + *interval;
        }
        Ok(())
    }

    fn build_screen_model(
        &self,
        theme: &OmarchyTheme,
        agents: &AgentStore,
        media: &MediaService,
        volume: (Option<u8>, bool),
        rgb_brightness: u8,
        now: Instant,
    ) -> ScreenModel {
        let notif = self.screen.active_toast(now);
        let layout = self.effective_screen_layout();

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

        let agent_rows = if layout == ScreenLayout::Agents {
            build_dashboard_rows(agents, theme)
        } else {
            Vec::new()
        };
        let media_now = if layout == ScreenLayout::Media {
            Some(media.snapshot())
        } else {
            None
        };

        ScreenModel {
            layout,
            page_name,
            page_accent: self.page_accent(theme),
            volume_percent: volume.0,
            muted: volume.1,
            notification: notif,
            dials,
            agents: agent_rows,
            media: media_now,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_and_flush(
        &mut self,
        theme: &OmarchyTheme,
        fonts: &FontSet,
        agents: &AgentStore,
        media: &MediaService,
        volume: (Option<u8>, bool),
        rgb_brightness: u8,
        now: Instant,
    ) -> Result<()> {
        let dirty = std::mem::replace(&mut self.dirty, DeckDirty::Clean);
        let (keys_to_draw, draw_screen) = match dirty {
            DeckDirty::Clean => return Ok(()),
            DeckDirty::All => ((0..self.device.spec().key_count() as u8).collect(), true),
            DeckDirty::Partial { keys, screen } => (keys, screen),
        };

        let spec = self.device.spec();
        let page_accent = self.page_accent(theme);

        if !keys_to_draw.is_empty() {
            let page = self.config.pages.get(self.active_page);
            for key_idx in keys_to_draw {
                let key_cfg = page.and_then(|p| p.keys.iter().find(|k| k.key == key_idx));
                let bucket_idx = self.bucket_index_for(key_idx);
                let resolved = resolve_key_tile(key_cfg, page_accent, bucket_idx, agents, theme);
                let pressed = self
                    .pressed_keys
                    .get(usize::from(key_idx))
                    .copied()
                    .unwrap_or(false);
                let model = resolved.as_model(pressed);
                let pixmap = render_key_tile(spec.key_px, &model, theme, fonts);
                match encode_for_deck(&pixmap, spec.encoding, JPEG_QUALITY) {
                    Ok(bytes) => {
                        self.device
                            .set_key_image(key_idx, &bytes)
                            .with_context(|| {
                                format!("key {key_idx} draw failed on {}", spec.name)
                            })?;
                    }
                    Err(err) => eprintln!("keel: key encode error: {err}"),
                }
            }
        }

        if draw_screen && let Some((sw, sh)) = self.screen.size() {
            let screen_model =
                self.build_screen_model(theme, agents, media, volume, rgb_brightness, now);
            let pixmap = render_screen(sw, sh, &screen_model, theme, fonts);
            match encode_jpeg(&pixmap, JPEG_QUALITY) {
                Ok(jpeg) => {
                    self.device
                        .set_screen_image(&jpeg)
                        .with_context(|| format!("screen draw failed on {}", spec.name))?;
                }
                Err(err) => eprintln!("keel: screen encode error: {err}"),
            }
        }

        Ok(())
    }
}

pub struct Daemon {
    config_path: PathBuf,
    theme_path: PathBuf,
    config: Config,
    compositor: RgbCompositor,
    rgb_devices: Vec<Box<dyn RgbDevice>>,
    decks: Vec<ManagedDeck>,
    fonts: Option<FontSet>,
    keypad: VirtualKeypad,
    volume: (Option<u8>, bool),
    agents: AgentStore,
    agent_alerts: LowAlertTracker,
    media: MediaService,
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
        let startup_now = Instant::now();
        let mut decks = Vec::new();
        for (deck_seq, mut dev) in keel_streamdeck::discover(&exclude_decks)
            .into_iter()
            .enumerate()
        {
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
            decks.push(ManagedDeck::new(
                (deck_seq as u64) + 1,
                dev,
                deck_cfg,
                startup_now,
            ));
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
        let agent_paths = config.agent_paths();
        let agent_watch_targets = agent_paths.watch_targets();
        let agents = AgentStore::load(agent_paths);
        let mut agent_alerts = LowAlertTracker::new();
        agent_alerts.seed(&agents, config.agents.low_threshold);
        let media = MediaService::new()?;

        let mut daemon = Self {
            config_path: config_path.clone(),
            theme_path: theme_path.clone(),
            config,
            compositor,
            rgb_devices,
            decks,
            fonts,
            keypad: VirtualKeypad::new(),
            volume,
            agents,
            agent_alerts,
            media,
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
        let mut agent_watcher = AgentWatcher::new(&agent_watch_targets)?;

        eprintln!(
            "keel: listening on {} ({} rgb, {} decks, mode={:?}, brightness={}%)",
            socket_path.display(),
            daemon.rgb_devices.len(),
            daemon.decks.len(),
            daemon.compositor.mode(),
            daemon.compositor.brightness()
        );

        let res = daemon.event_loop(&sigfd, &listener, &mut watcher, &mut agent_watcher);
        daemon.shutdown();
        let _ = fs::remove_file(&socket_path);
        res
    }

    fn event_loop(
        &mut self,
        sigfd: &SignalFd,
        listener: &UnixListener,
        watcher: &mut FileWatcher,
        agent_watcher: &mut AgentWatcher,
    ) -> Result<()> {
        loop {
            let now = Instant::now();

            // Check per-deck minute ticks for screens that display a clock (also refreshes
            // reset countdowns on the Agents dashboard).
            let cur_tick = current_clock_tick();
            let mut ticked = false;
            for deck in &mut self.decks {
                if deck.screen.tick_clock(cur_tick) {
                    deck.mark_screen_dirty();
                    ticked = true;
                }
            }
            if ticked && self.agents.refresh() {
                self.on_agents_changed(now);
            }

            // Per-device Corsair Web Hub 60s yield backoff expiry (no cross-device starvation).
            for dev in &mut self.rgb_devices {
                if dev.poll_yield_expired(now) {
                    self.compositor.mark_dirty();
                }
            }

            // Expire RGB overlays & deck toast notifications.
            self.compositor.prune_expired(now);
            for deck in &mut self.decks {
                if deck.screen.expire_toast(now) {
                    deck.mark_screen_dirty();
                }
            }

            // Sync background media/visualizer worker with whether any screen is on ScreenLayout::Media
            let any_media_screen = self.decks.iter().any(|d| {
                d.screen.size().is_some() && d.effective_screen_layout() == ScreenLayout::Media
            });
            self.media.set_active(any_media_screen);

            // Send keep-alives & flush dirty Stream Decks, detaching any deck on fatal I/O error.
            let mut failed_decks = Vec::new();
            for (idx, deck) in self.decks.iter_mut().enumerate() {
                if let Err(err) = deck.tick_keep_alive(now) {
                    eprintln!(
                        "keel: disconnecting {} after keep-alive error: {err}",
                        deck.device.spec().name
                    );
                    failed_decks.push(idx);
                    continue;
                }
                if deck.dirty.is_dirty()
                    && let Some(fonts) = &self.fonts
                    && let Err(err) = deck.render_and_flush(
                        self.compositor.theme(),
                        fonts,
                        &self.agents,
                        &self.media,
                        self.volume,
                        self.compositor.brightness(),
                        now,
                    )
                {
                    eprintln!(
                        "keel: disconnecting {} after draw error: {err}",
                        deck.device.spec().name
                    );
                    failed_decks.push(idx);
                }
            }
            self.detach_decks(failed_decks);

            // Flush RGB frames if compositor is Dirty or Animating and due.
            if self.compositor.should_flush(now) {
                self.sync_rgb(now);
                let any_ready = self.rgb_devices.iter().any(|d| d.can_accept_frames(now));
                self.compositor.finish_flush(now, FRAME_INTERVAL, any_ready);
            }

            // Compute exact sleep duration (zero busy polling!)
            let now = Instant::now();
            let timeout = self.compute_next_timeout(now);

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

            let (
                sig_ready,
                ipc_ready,
                watch_ready,
                agent_watch_ready,
                media_ready,
                ready_decks,
                dead_decks,
                ready_rgb,
                dead_rgb,
            ) = {
                let mut pollfds = Vec::with_capacity(5 + deck_fds.len() + rgb_monitors.len());
                pollfds.push(PollFd::new(sigfd.as_fd(), PollFlags::POLLIN));
                pollfds.push(PollFd::new(listener.as_fd(), PollFlags::POLLIN));
                pollfds.push(PollFd::new(watcher.as_fd(), PollFlags::POLLIN));
                pollfds.push(PollFd::new(agent_watcher.as_fd(), PollFlags::POLLIN));
                pollfds.push(PollFd::new(self.media.wakeup_fd(), PollFlags::POLLIN));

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

                match poll(&mut pollfds, timeout) {
                    Ok(_) => {}
                    Err(nix::errno::Errno::EINTR) => continue,
                    Err(err) => return Err(err).context("poll failed"),
                }

                let sig_ready = is_readable(&pollfds[0]);
                let ipc_ready = is_readable(&pollfds[1]);
                let watch_ready = is_readable(&pollfds[2]);
                let agent_watch_ready = is_readable(&pollfds[3]);
                let media_ready = is_readable(&pollfds[4]);

                let deck_base = 5;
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

                (
                    sig_ready,
                    ipc_ready,
                    watch_ready,
                    agent_watch_ready,
                    media_ready,
                    ready_decks,
                    dead_decks,
                    ready_rgb,
                    dead_rgb,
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
                            if let Err(err) = self.reload_all(watcher, agent_watcher) {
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
                        Ok((stream, _)) => self.handle_client(stream, watcher, agent_watcher),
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
                && let Err(err) = self.reload_all(watcher, agent_watcher)
            {
                eprintln!("keel: reload error: {err:#}");
            }

            // 3b. Omarchy agent usage / live context / fast-mode config changes (inotify)
            if agent_watch_ready && agent_watcher.drain_events() && self.agents.refresh() {
                self.on_agents_changed(Instant::now());
            }

            // 3c. Live Omarchy media status / album art / subtle audio visualizer updates
            if media_ready && self.media.drain_wakeup() {
                for d in &mut self.decks {
                    if d.screen.size().is_some()
                        && d.effective_screen_layout() == ScreenLayout::Media
                    {
                        d.mark_screen_dirty();
                    }
                }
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
            self.detach_decks(decks_to_remove);

            // 5. Unsolicited Bragi traffic (polite yield to Corsair Web Hub) & disconnect cleanup
            let mut rgb_to_remove = dead_rgb;
            for dev_idx in ready_rgb {
                match self.rgb_devices[dev_idx].check_yield() {
                    Ok(true) => {
                        eprintln!(
                            "keel: yielded {} to another host (backing off 60s)",
                            self.rgb_devices[dev_idx].spec().name
                        );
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
            self.detach_rgb_devices(rgb_to_remove);
        }
    }

    fn detach_decks(&mut self, mut indices: Vec<usize>) {
        if indices.is_empty() {
            return;
        }
        indices.sort_unstable();
        indices.dedup();
        for idx in indices.into_iter().rev() {
            let mut removed = self.decks.remove(idx);
            removed.release_held_keys(&mut self.keypad);
            eprintln!("keel: detached deck {}", removed.device.spec().name);
        }
    }

    fn detach_rgb_devices(&mut self, mut indices: Vec<usize>) {
        if indices.is_empty() {
            return;
        }
        indices.sort_unstable();
        indices.dedup();
        for idx in indices.into_iter().rev() {
            let removed = self.rgb_devices.remove(idx);
            eprintln!("keel: detached rgb {}", removed.spec().name);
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
                        let source = self.decks[deck_idx].key_source();
                        if let Err(err) = self.keypad.set_key(source, kname, true) {
                            eprintln!("keel: virtual key '{kname}' failed: {err}");
                        } else {
                            self.decks[deck_idx]
                                .held_virtual_keys
                                .insert(key, kname.clone());
                        }
                    } else {
                        self.execute_action(deck_idx, Some(key), &action, 1, now);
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
                    let source = self.decks[deck_idx].key_source();
                    let _ = self.keypad.set_key(source, &kname, false);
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
                    self.execute_action(deck_idx, None, &action, i32::from(steps), now);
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
                    self.execute_action(deck_idx, None, &action, 1, now);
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
                        self.execute_action(deck_idx, None, &action, 1, now);
                    }
                }
            }
            DeckEvent::TouchSwipe { from_x, to_x, .. } => {
                let dx = i32::from(to_x) - i32::from(from_x);
                if dx.abs() >= 60 {
                    self.decks[deck_idx].step_page(if dx < 0 { 1 } else { -1 }, &mut self.keypad);
                }
            }
        }
    }

    fn execute_action(
        &mut self,
        deck_idx: usize,
        source_key: Option<u8>,
        action: &ActionConfig,
        steps: i32,
        now: Instant,
    ) {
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
                    d.mark_screen_dirty();
                }
            }
            ActionConfig::Mute => {
                toggle_mute();
                self.volume = read_system_volume();
                for d in &mut self.decks {
                    d.mark_screen_dirty();
                }
            }
            ActionConfig::Media { command } => {
                spawn_media(command);
                self.media.kick();
            }
            ActionConfig::Key { key } => {
                // Momentary key tap when invoked from dials/touchstrip (keys track press/release above).
                if let Err(err) = self.keypad.tap_key(key) {
                    eprintln!("keel: virtual key '{key}' failed: {err}");
                }
            }
            ActionConfig::Page { target } => {
                if target.eq_ignore_ascii_case("step") {
                    self.decks[deck_idx].step_page(steps as isize, &mut self.keypad);
                } else {
                    let _ = self.decks[deck_idx].set_page_by_target(target, &mut self.keypad);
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
                }
                "theme" => self.compositor.set_mode(RgbMode::Theme),
                "onboard" => self.compositor.set_mode(RgbMode::Onboard),
                "solid" => self.compositor.set_solid(color.as_deref()),
                "clear" => self.compositor.clear_overlays(),
                _ => {}
            },
            ActionConfig::RgbBrightness { step } => {
                if self.compositor.adjust_brightness(i32::from(*step) * steps) {
                    for d in &mut self.decks {
                        d.mark_screen_dirty();
                    }
                }
            }
            ActionConfig::AgentUsage { agent } => {
                self.agents.refresh();
                let snap = self.agents.get(agent);
                let next_idx = if let Some(k) = source_key {
                    self.decks[deck_idx].cycle_usage_bucket(k, snap.cycle_len())
                } else {
                    0
                };
                let (title, body) = format_usage_toast(&snap, next_idx);
                if self.decks[deck_idx]
                    .screen
                    .show_toast(title, body, Duration::from_secs(3), now)
                {
                    self.decks[deck_idx].mark_screen_dirty();
                }
            }
            ActionConfig::AgentContext { agent } => {
                self.agents.refresh();
                let snap = self.agents.get(agent);
                self.decks[deck_idx].mark_agent_widgets_dirty();
                let (title, body) = format_context_toast(&snap);
                if self.decks[deck_idx]
                    .screen
                    .show_toast(title, body, Duration::from_secs(3), now)
                {
                    self.decks[deck_idx].mark_screen_dirty();
                }
            }
            ActionConfig::AgentFast { agent } => match self.agents.toggle_fast_mode(agent) {
                Ok(enabled) => {
                    for d in &mut self.decks {
                        d.mark_agent_widgets_dirty();
                    }
                    let snap = self.agents.get(agent);
                    let title = format!("{} Fast Mode", snap.display_name);
                    let body = if enabled {
                        "ON (config updated)".to_string()
                    } else {
                        "OFF (config updated)".to_string()
                    };
                    if self.decks[deck_idx].screen.show_toast(
                        title,
                        body,
                        Duration::from_secs(3),
                        now,
                    ) {
                        self.decks[deck_idx].mark_screen_dirty();
                    }
                }
                Err(err) => {
                    eprintln!("keel: fast mode toggle failed for {agent}: {err}");
                    if self.decks[deck_idx].screen.show_toast(
                        "Fast Mode".to_string(),
                        "Unsupported".to_string(),
                        Duration::from_secs(2),
                        now,
                    ) {
                        self.decks[deck_idx].mark_screen_dirty();
                    }
                }
            },
            ActionConfig::AgentRefresh { agent } => {
                spawn_agent_refresh(agent.as_deref());
                let body = agent
                    .as_deref()
                    .map_or_else(|| "All agents".to_string(), |a| format!("Agent: {a}"));
                if self.decks[deck_idx].screen.show_toast(
                    "Refreshing Usage".to_string(),
                    body,
                    Duration::from_secs(2),
                    now,
                ) {
                    self.decks[deck_idx].mark_screen_dirty();
                }
            }
            ActionConfig::AgentPanel => spawn_agent_panel(),
            ActionConfig::AgentLaunch { agent } => spawn_agent_launch(agent),
        }
    }

    fn on_agents_changed(&mut self, now: Instant) {
        for d in &mut self.decks {
            d.mark_agent_widgets_dirty();
        }
        if self.config.agents.rgb_alerts && self.config.agents.low_threshold > 0 {
            let alerts = self
                .agent_alerts
                .evaluate(&self.agents, self.config.agents.low_threshold);
            if let Some(alert) = alerts.first() {
                let color = if alert.critical { "red" } else { "orange" };
                let led_count = self.keyboard_led_count();
                let _ = self.compositor.add_pulse(
                    color,
                    PulseStyle::Ripple,
                    None,
                    2.0,
                    2.0,
                    led_count,
                    now,
                );
                let title = format!("{} {} Low", alert.agent_name, alert.metric);
                let body = format!("{}% remaining", alert.remaining_pct);
                for d in &mut self.decks {
                    if d.effective_screen_layout() == ScreenLayout::Agents
                        && d.screen.show_toast(
                            title.clone(),
                            body.clone(),
                            Duration::from_secs(4),
                            now,
                        )
                    {
                        d.mark_screen_dirty();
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

    fn compute_next_timeout(&self, now: Instant) -> PollTimeout {
        let mut soonest: Option<Duration> = None;
        let mut consider = |d: Duration| {
            soonest = Some(match soonest {
                Some(cur) => cur.min(d),
                None => d,
            });
        };

        if let Some(t) = self.compositor.next_frame_at() {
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
            if let Some(ka) = deck.keep_alive.next_due() {
                consider(ka.saturating_duration_since(now));
            }
            if let Some(exp) = deck.screen.next_toast_expiry() {
                consider(exp.saturating_duration_since(now));
            }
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

    fn reload_all(
        &mut self,
        watcher: &mut FileWatcher,
        agent_watcher: &mut AgentWatcher,
    ) -> Result<()> {
        let cfg = Config::load_or_default(&self.config_path)?;
        self.theme_path = cfg.theme_file();
        watcher.set_targets(&[self.theme_path.clone(), self.config_path.clone()]);
        let agent_paths = cfg.agent_paths();
        agent_watcher.set_targets(&agent_paths.watch_targets());
        self.agents = AgentStore::load(agent_paths);
        self.agent_alerts
            .seed(&self.agents, cfg.agents.low_threshold);
        self.compositor.apply_config(&cfg.rgb);
        for deck in &mut self.decks {
            let new_cfg = cfg.deck_config_for(deck.device.spec().slug);
            deck.apply_config(new_cfg, &mut self.keypad);
        }
        self.config = cfg;

        if let Ok(theme) = OmarchyTheme::load(&self.theme_path)
            && theme != *self.compositor.theme()
        {
            eprintln!(
                "keel: Omarchy theme updated (mode={:?}, accent={})",
                theme.mode, theme.accent
            );
            self.compositor.set_theme(theme);
            for deck in &mut self.decks {
                deck.dirty.mark_all();
            }
        }
        Ok(())
    }

    fn sync_rgb(&mut self, now: Instant) {
        let want_host = self.compositor.needs_host_control();
        let mut disconnected = Vec::new();
        for (idx, dev) in self.rgb_devices.iter_mut().enumerate() {
            if !want_host {
                if dev.is_acquired()
                    && let Err(err) = dev.release()
                {
                    eprintln!("keel: release failed for {}: {err}", dev.spec().name);
                }
                if dev.is_disconnected() {
                    disconnected.push(idx);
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
            if dev.is_disconnected() {
                disconnected.push(idx);
            }
        }
        self.detach_rgb_devices(disconnected);
    }

    fn handle_client(
        &mut self,
        mut stream: UnixStream,
        watcher: &mut FileWatcher,
        agent_watcher: &mut AgentWatcher,
    ) {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
        let mut line = String::new();
        let read_res = BufReader::new((&stream).take(MAX_IPC_LINE_BYTES)).read_line(&mut line);
        let response = match read_res {
            Ok(0) => return,
            Ok(_) => match serde_json::from_str::<Request>(line.trim()) {
                Ok(req) => self.dispatch(req, watcher, agent_watcher),
                Err(err) => Response::err(format!("invalid JSON request: {err}")),
            },
            Err(err) => Response::err(format!("read failed: {err}")),
        };
        if let Ok(mut json) = serde_json::to_string(&response) {
            json.push('\n');
            let _ = stream.write_all(json.as_bytes());
        }
    }

    fn dispatch(
        &mut self,
        req: Request,
        watcher: &mut FileWatcher,
        agent_watcher: &mut AgentWatcher,
    ) -> Response {
        let now = Instant::now();
        match req {
            Request::Status => Response::status(self.build_status()),
            Request::Reload => match self.reload_all(watcher, agent_watcher) {
                Ok(()) => Response::ok_msg("reloaded config and Omarchy theme"),
                Err(err) => Response::err(format!("reload failed: {err:#}")),
            },
            Request::RgbSet {
                mode,
                color,
                style,
                brightness,
            } => {
                match self
                    .compositor
                    .apply_rgb_set(mode, color.as_deref(), style, brightness)
                {
                    Ok(brightness_changed) => {
                        if brightness_changed {
                            for d in &mut self.decks {
                                d.mark_screen_dirty();
                            }
                        }
                        Response::ok_msg(format!(
                            "rgb set: mode={mode:?}, style={:?}, brightness={}%",
                            self.compositor.style(),
                            self.compositor.brightness()
                        ))
                    }
                    Err(err) => Response::err(err.to_string()),
                }
            }
            Request::RgbBrightness { delta, value } => {
                let changed = match (delta, value) {
                    (Some(d), None) => Ok(self.compositor.adjust_brightness(i32::from(d))),
                    (None, Some(v)) => self.compositor.set_brightness(v),
                    _ => Err(anyhow::anyhow!(
                        "expected either brightness delta or absolute value"
                    )),
                };
                match changed {
                    Ok(did_change) => {
                        if did_change {
                            for d in &mut self.decks {
                                d.mark_screen_dirty();
                            }
                        }
                        Response::ok_msg(format!("brightness={}%", self.compositor.brightness()))
                    }
                    Err(err) => Response::err(err.to_string()),
                }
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
                    Ok(()) => Response::ok_msg(format!(
                        "pulsing {color} ({style:?}, {cycles} cycles over {duration_secs:.1}s)"
                    )),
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
                    Ok(leds) => Response::ok_msg(format!(
                        "lit {} key(s) ({leds:?}) {color} ({effect:?}) for {duration_secs:.1}s",
                        leds.len()
                    )),
                    Err(err) => Response::err(err.to_string()),
                }
            }
            Request::RgbClear => {
                self.compositor.clear_overlays();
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
                    match d.set_page_by_target(&target, &mut self.keypad) {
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
                    if d.screen.set_toast(Toast {
                        title: title.clone(),
                        body: body.clone(),
                        expires_at: exp,
                    }) {
                        d.mark_screen_dirty();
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
            rgb_mode: self.compositor.mode(),
            theme_style: self.compositor.style(),
            brightness: self.compositor.brightness(),
            solid_color: self.compositor.solid_color().to_hex(),
            active_overlays: self.compositor.active_overlay_count(),
            theme: ThemeSummary {
                mode: self.compositor.theme().mode,
                accent: self.compositor.theme().accent.to_hex(),
                base: self.compositor.theme().keyboard_base_color().to_hex(),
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
        self.keypad.release_all();
        for dev in &mut self.rgb_devices {
            if let Err(err) = dev.release() {
                eprintln!("keel: cleanup release error for {}: {err}", dev.spec().name);
            }
        }
        for deck in &mut self.decks {
            // Reset standalone Elgato decks to standby logo; Galleon returns to onboard mode when keep-alive stops.
            if deck.keep_alive.needs_reset_on_exit() {
                let _ = deck.device.reset();
            }
        }
    }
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

    #[test]
    fn deck_dirty_and_screen_enums_enforce_invariants() {
        let mut dirty = DeckDirty::Clean;
        assert!(!dirty.is_dirty());
        dirty.mark_key(3);
        dirty.mark_key(3);
        dirty.mark_screen();
        assert_eq!(
            dirty,
            DeckDirty::Partial {
                keys: vec![3],
                screen: true
            }
        );
        dirty.mark_all();
        dirty.mark_key(5);
        assert_eq!(dirty, DeckDirty::All);

        // Screenless deck rejects toasts cleanly by type
        let now = Instant::now();
        let mut mini = DeckScreen::from_spec(None, 10);
        assert!(!mini.set_toast(Toast {
            title: "t".into(),
            body: "b".into(),
            expires_at: now + Duration::from_secs(2),
        }));
        assert!(!mini.has_clock());

        // Clock screen ticks per minute and expires toasts cleanly
        let mut galleon = DeckScreen::from_spec(Some((720, 384)), 10);
        assert!(galleon.has_clock());
        assert!(!galleon.tick_clock(10));
        assert!(galleon.tick_clock(11));
        assert!(galleon.set_toast(Toast {
            title: "Hi".into(),
            body: "Test".into(),
            expires_at: now + Duration::from_secs(2),
        }));
        assert!(galleon.active_toast(now).is_some());
        assert!(!galleon.expire_toast(now + Duration::from_secs(1)));
        assert!(galleon.expire_toast(now + Duration::from_secs(2)));
        assert!(galleon.active_toast(now + Duration::from_secs(2)).is_none());
    }
}

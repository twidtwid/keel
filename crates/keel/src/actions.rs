use anyhow::{Context, Result};
use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, AttributeSetRef, Device, EventType, InputEvent, KeyCode};
use nix::sys::signal::SigSet;
use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const GRAB_WAIT_TIMEOUT: Duration = Duration::from_millis(300);
const GRAB_RETRY_BACKOFF: Duration = Duration::from_secs(5);

/// Identifies which subsystem owns a held virtual key on `VirtualKeypad`, preventing
/// one subsystem's teardown (e.g. evdev ungrab or Stream Deck page switch) from
/// prematurely releasing keys still held by another subsystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeySource {
    Evdev,
    BragiRemap,
    Deck(u64),
}

/// Pure per-source held-key reference tracker (testable without `/dev/uinput`).
#[derive(Debug, Default)]
struct KeyOwnership {
    by_source: BTreeMap<KeySource, BTreeSet<KeyCode>>,
}

impl KeyOwnership {
    const fn new() -> Self {
        Self {
            by_source: BTreeMap::new(),
        }
    }

    fn is_held_anywhere(&self, code: KeyCode) -> bool {
        self.by_source.values().any(|set| set.contains(&code))
    }

    /// Record press/release for `source`. Returns `Some(pressed)` only when the aggregate
    /// physical state of `code` across all sources actually transitions (`0->1` or `1->0`).
    fn set(&mut self, source: KeySource, code: KeyCode, pressed: bool) -> Option<bool> {
        let was_held = self.is_held_anywhere(code);
        if pressed {
            self.by_source.entry(source).or_default().insert(code);
            if !was_held { Some(true) } else { None }
        } else {
            if let Some(set) = self.by_source.get_mut(&source) {
                set.remove(&code);
                if set.is_empty() {
                    self.by_source.remove(&source);
                }
            }
            if was_held && !self.is_held_anywhere(code) {
                Some(false)
            } else {
                None
            }
        }
    }

    /// Release every key owned by `source`, returning only those no longer held by any other source.
    fn release_source(&mut self, source: KeySource) -> Vec<KeyCode> {
        let Some(released) = self.by_source.remove(&source) else {
            return Vec::new();
        };
        released
            .into_iter()
            .filter(|&code| !self.is_held_anywhere(code))
            .collect()
    }

    /// Release all keys across all sources, returning the unique set of codes to emit up.
    fn release_all(&mut self) -> Vec<KeyCode> {
        let all: BTreeSet<KeyCode> = std::mem::take(&mut self.by_source)
            .into_values()
            .flatten()
            .collect();
        all.into_iter().collect()
    }
}

/// Virtual `uinput` keyboard / keypad / modifier bridge.
///
/// Registers the full standard keyboard keycode range so grabbed Galleon evdev passthrough
/// keys, Bragi `MI_02` bridged modifiers, and Stream Deck virtual keys share a single
/// Wayland/Hyprland keyboard device with unified `xkb_state` and isolated per-source ownership.
pub struct VirtualKeypad {
    dev: Option<VirtualDevice>,
    ownership: KeyOwnership,
}

impl Default for VirtualKeypad {
    fn default() -> Self {
        Self::new()
    }
}

impl VirtualKeypad {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            dev: None,
            ownership: KeyOwnership::new(),
        }
    }

    /// Pre-create the virtual uinput device, unioning any extra keycodes from a physical keyboard.
    pub fn warm_with_keys(&mut self, extra: Option<&AttributeSetRef<KeyCode>>) -> Result<()> {
        let _ = self.ensure_open(extra)?;
        Ok(())
    }

    fn ensure_open(
        &mut self,
        extra: Option<&AttributeSetRef<KeyCode>>,
    ) -> Result<&mut VirtualDevice> {
        if self.dev.is_none() {
            let mut keys = AttributeSet::<KeyCode>::new();
            // Full standard Linux keyboard range (KEY_ESC..=KEY_MICMUTE) + keypad/modifiers.
            for code in 1..=248u16 {
                keys.insert(KeyCode::new(code));
            }
            for code in SUPPORTED_KEYS {
                keys.insert(*code);
            }
            if let Some(extra_keys) = extra {
                for code in extra_keys.iter() {
                    keys.insert(code);
                }
            }
            let dev = VirtualDevice::builder()?
                .name("Keel Virtual Keyboard")
                .with_keys(&keys)?
                .build()
                .context("failed to create /dev/uinput virtual keyboard (check uinput module & uaccess rules)")?;
            self.dev = Some(dev);
        }
        Ok(self.dev.as_mut().expect("initialized above"))
    }

    pub fn emit_key_code(&mut self, source: KeySource, code: KeyCode, pressed: bool) -> Result<()> {
        if let Some(edge) = self.ownership.set(source, code, pressed) {
            let dev = self.ensure_open(None)?;
            let ev = InputEvent::new(EventType::KEY.0, code.0, i32::from(edge));
            dev.emit(&[ev])?;
        }
        Ok(())
    }

    pub fn set_key(&mut self, source: KeySource, name: &str, pressed: bool) -> Result<()> {
        let Some(code) = parse_key_code(name) else {
            anyhow::bail!("unsupported virtual key '{name}'");
        };
        self.emit_key_code(source, code, pressed)
    }

    /// Emit a momentary press + release for a named key (e.g. dial rotation or touchstrip tap)
    /// without clobbering keys held by other sources.
    pub fn tap_key(&mut self, name: &str) -> Result<()> {
        let Some(code) = parse_key_code(name) else {
            anyhow::bail!("unsupported virtual key '{name}'");
        };
        if !self.ownership.is_held_anywhere(code) {
            let dev = self.ensure_open(None)?;
            dev.emit(&[InputEvent::new(EventType::KEY.0, code.0, 1)])?;
            dev.emit(&[InputEvent::new(EventType::KEY.0, code.0, 0)])?;
        }
        Ok(())
    }

    pub fn release_source(&mut self, source: KeySource) {
        let to_release = self.ownership.release_source(source);
        self.emit_releases(to_release);
    }

    pub fn release_all(&mut self) {
        let to_release = self.ownership.release_all();
        self.emit_releases(to_release);
    }

    fn emit_releases(&mut self, to_release: Vec<KeyCode>) {
        if to_release.is_empty() {
            return;
        }
        if let Some(dev) = self.dev.as_mut() {
            let evs: Vec<InputEvent> = to_release
                .into_iter()
                .map(|c| InputEvent::new(EventType::KEY.0, c.0, 0))
                .collect();
            let _ = dev.emit(&evs);
        }
    }
}

/// Non-blocking `EVIOCGRAB` lifecycle state for `EvdevPassthrough`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GrabPhase {
    Ungrabbed,
    AwaitingKeysUp { deadline: Instant },
    Grabbed,
    Backoff { retry_at: Instant },
}

/// Exclusive `EVIOCGRAB` passthrough for a Bragi keyboard's standard `evdev` interface.
///
/// Active only while Bragi host mode (`mode 2`) and `[rgb.host_key_remaps]` are both enabled,
/// merging physical keystrokes and bridged `MI_02` modifiers into one `uinput` keyboard so
/// Hyprland keeps a single unified `xkb_state` (fixing repeated `Cmd+Tab`, `Cmd+=`, `Alt+Left`).
pub struct EvdevPassthrough {
    name: String,
    dev: Device,
    phase: GrabPhase,
}

impl EvdevPassthrough {
    pub fn discover_keyboard(vid: u16, pid: u16) -> Option<Self> {
        for (_path, dev) in evdev::enumerate() {
            let id = dev.input_id();
            if id.vendor() != vid || id.product() != pid {
                continue;
            }
            let has_typing_keys = dev
                .supported_keys()
                .is_some_and(|k| k.contains(KeyCode::KEY_A) && k.contains(KeyCode::KEY_TAB));
            if !has_typing_keys {
                continue;
            }
            if let Err(err) = dev.set_nonblocking(true) {
                eprintln!("keel: warning: could not set nonblocking on evdev keyboard: {err}");
                return None;
            }
            let name = dev.name().unwrap_or("Bragi Keyboard").to_string();
            return Some(Self {
                name,
                dev,
                phase: GrabPhase::Ungrabbed,
            });
        }
        None
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn fd(&self) -> RawFd {
        self.dev.as_raw_fd()
    }

    #[must_use]
    pub fn is_grabbed(&self) -> bool {
        self.phase == GrabPhase::Grabbed
    }

    /// True while the daemon should include `fd()` in `poll()` (either forwarding grabbed events
    /// or waiting non-blockingly for currently held physical keys to lift before grabbing).
    #[must_use]
    pub fn needs_poll(&self) -> bool {
        matches!(
            self.phase,
            GrabPhase::Grabbed | GrabPhase::AwaitingKeysUp { .. }
        )
    }

    #[must_use]
    pub const fn next_deadline(&self) -> Option<Instant> {
        match self.phase {
            GrabPhase::AwaitingKeysUp { deadline } => Some(deadline),
            GrabPhase::Backoff { retry_at } => Some(retry_at),
            GrabPhase::Ungrabbed | GrabPhase::Grabbed => None,
        }
    }

    #[must_use]
    pub fn supported_keys(&self) -> Option<&AttributeSetRef<KeyCode>> {
        self.dev.supported_keys()
    }

    fn any_physical_key_held(&self) -> bool {
        self.dev
            .get_key_state()
            .map(|s| s.iter().next().is_some())
            .unwrap_or(false)
    }

    fn try_grab(&mut self, now: Instant) -> Result<()> {
        match self.dev.grab() {
            Ok(()) => {
                self.phase = GrabPhase::Grabbed;
                // Drain any stale buffered events from before the grab.
                let _ = self.read_key_events();
                Ok(())
            }
            Err(err) => {
                self.phase = GrabPhase::Backoff {
                    retry_at: now + GRAB_RETRY_BACKOFF,
                };
                Err(err).with_context(|| format!("EVIOCGRAB failed on {}", self.name))
            }
        }
    }

    /// Advance the non-blocking grab state machine toward `want`.
    /// Returns `Ok(true)` when transitioning out of `Grabbed` so the caller releases
    /// `KeySource::Evdev` on `VirtualKeypad`.
    pub fn reconcile_grab(&mut self, want: bool, now: Instant) -> Result<bool> {
        if !want {
            let was_grabbed = self.phase == GrabPhase::Grabbed;
            if was_grabbed {
                let _ = self.dev.ungrab();
            }
            self.phase = GrabPhase::Ungrabbed;
            return Ok(was_grabbed);
        }

        match self.phase {
            GrabPhase::Grabbed => Ok(false),
            GrabPhase::Backoff { retry_at } if now < retry_at => Ok(false),
            GrabPhase::Ungrabbed | GrabPhase::Backoff { .. } => {
                if self.any_physical_key_held() {
                    // Wait non-blockingly in the main poll loop for held keys (e.g. Enter) to lift.
                    let _ = self.read_key_events();
                    self.phase = GrabPhase::AwaitingKeysUp {
                        deadline: now + GRAB_WAIT_TIMEOUT,
                    };
                    Ok(false)
                } else {
                    self.try_grab(now)?;
                    Ok(false)
                }
            }
            GrabPhase::AwaitingKeysUp { deadline } => {
                // Discard events already delivered to the compositor before grab.
                let _ = self.read_key_events();
                if !self.any_physical_key_held() || now >= deadline {
                    self.try_grab(now)?;
                }
                Ok(false)
            }
        }
    }

    /// Read pending `EV_KEY` press (`1`) and release (`0`) events non-blockingly.
    /// Autorepeat (`2`) is skipped because Wayland compositors generate software repeat.
    pub fn read_key_events(&mut self) -> Result<Vec<(KeyCode, bool)>> {
        let mut out = Vec::new();
        loop {
            match self.dev.fetch_events() {
                Ok(iter) => {
                    for ev in iter {
                        if ev.event_type() == EventType::KEY && (ev.value() == 0 || ev.value() == 1)
                        {
                            out.push((KeyCode::new(ev.code()), ev.value() == 1));
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e).context("evdev keyboard read failed"),
            }
        }
        Ok(out)
    }
}

impl Drop for EvdevPassthrough {
    fn drop(&mut self) {
        if self.phase == GrabPhase::Grabbed {
            let _ = self.dev.ungrab();
        }
    }
}

const SUPPORTED_KEYS: &[KeyCode] = &[
    KeyCode::KEY_KP0,
    KeyCode::KEY_KP1,
    KeyCode::KEY_KP2,
    KeyCode::KEY_KP3,
    KeyCode::KEY_KP4,
    KeyCode::KEY_KP5,
    KeyCode::KEY_KP6,
    KeyCode::KEY_KP7,
    KeyCode::KEY_KP8,
    KeyCode::KEY_KP9,
    KeyCode::KEY_KPDOT,
    KeyCode::KEY_KPENTER,
    KeyCode::KEY_KPPLUS,
    KeyCode::KEY_KPMINUS,
    KeyCode::KEY_KPASTERISK,
    KeyCode::KEY_KPSLASH,
    KeyCode::KEY_ESC,
    KeyCode::KEY_ENTER,
    KeyCode::KEY_SPACE,
    KeyCode::KEY_BACKSPACE,
    KeyCode::KEY_TAB,
    KeyCode::KEY_UP,
    KeyCode::KEY_DOWN,
    KeyCode::KEY_LEFT,
    KeyCode::KEY_RIGHT,
    KeyCode::KEY_F1,
    KeyCode::KEY_F2,
    KeyCode::KEY_F3,
    KeyCode::KEY_F4,
    KeyCode::KEY_F5,
    KeyCode::KEY_F6,
    KeyCode::KEY_F7,
    KeyCode::KEY_F8,
    KeyCode::KEY_F9,
    KeyCode::KEY_F10,
    KeyCode::KEY_F11,
    KeyCode::KEY_F12,
    KeyCode::KEY_F13,
    KeyCode::KEY_LEFTCTRL,
    KeyCode::KEY_RIGHTCTRL,
    KeyCode::KEY_LEFTSHIFT,
    KeyCode::KEY_RIGHTSHIFT,
    KeyCode::KEY_LEFTALT,
    KeyCode::KEY_RIGHTALT,
    KeyCode::KEY_LEFTMETA,
    KeyCode::KEY_RIGHTMETA,
];

fn parse_key_code(name: &str) -> Option<KeyCode> {
    let key = name.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    match key.as_str() {
        "a" => Some(KeyCode::KEY_A),
        "b" => Some(KeyCode::KEY_B),
        "c" => Some(KeyCode::KEY_C),
        "d" => Some(KeyCode::KEY_D),
        "e" => Some(KeyCode::KEY_E),
        "f" => Some(KeyCode::KEY_F),
        "g" => Some(KeyCode::KEY_G),
        "h" => Some(KeyCode::KEY_H),
        "i" => Some(KeyCode::KEY_I),
        "j" => Some(KeyCode::KEY_J),
        "k" => Some(KeyCode::KEY_K),
        "l" => Some(KeyCode::KEY_L),
        "m" => Some(KeyCode::KEY_M),
        "n" => Some(KeyCode::KEY_N),
        "o" => Some(KeyCode::KEY_O),
        "p" => Some(KeyCode::KEY_P),
        "q" => Some(KeyCode::KEY_Q),
        "r" => Some(KeyCode::KEY_R),
        "s" => Some(KeyCode::KEY_S),
        "t" => Some(KeyCode::KEY_T),
        "u" => Some(KeyCode::KEY_U),
        "v" => Some(KeyCode::KEY_V),
        "w" => Some(KeyCode::KEY_W),
        "x" => Some(KeyCode::KEY_X),
        "y" => Some(KeyCode::KEY_Y),
        "z" => Some(KeyCode::KEY_Z),
        "0" => Some(KeyCode::KEY_0),
        "1" => Some(KeyCode::KEY_1),
        "2" => Some(KeyCode::KEY_2),
        "3" => Some(KeyCode::KEY_3),
        "4" => Some(KeyCode::KEY_4),
        "5" => Some(KeyCode::KEY_5),
        "6" => Some(KeyCode::KEY_6),
        "7" => Some(KeyCode::KEY_7),
        "8" => Some(KeyCode::KEY_8),
        "9" => Some(KeyCode::KEY_9),
        "minus" | "-" => Some(KeyCode::KEY_MINUS),
        "equal" | "equals" | "=" => Some(KeyCode::KEY_EQUAL),
        "left-bracket" | "lbracket" | "[" => Some(KeyCode::KEY_LEFTBRACE),
        "right-bracket" | "rbracket" | "]" => Some(KeyCode::KEY_RIGHTBRACE),
        "backslash" | "\\" => Some(KeyCode::KEY_BACKSLASH),
        "semicolon" | ";" => Some(KeyCode::KEY_SEMICOLON),
        "apostrophe" | "quote" | "'" => Some(KeyCode::KEY_APOSTROPHE),
        "grave" | "tilde" | "`" => Some(KeyCode::KEY_GRAVE),
        "comma" | "," => Some(KeyCode::KEY_COMMA),
        "period" | "dot" | "." => Some(KeyCode::KEY_DOT),
        "slash" | "/" => Some(KeyCode::KEY_SLASH),
        "kp0" => Some(KeyCode::KEY_KP0),
        "kp1" => Some(KeyCode::KEY_KP1),
        "kp2" => Some(KeyCode::KEY_KP2),
        "kp3" => Some(KeyCode::KEY_KP3),
        "kp4" => Some(KeyCode::KEY_KP4),
        "kp5" => Some(KeyCode::KEY_KP5),
        "kp6" => Some(KeyCode::KEY_KP6),
        "kp7" => Some(KeyCode::KEY_KP7),
        "kp8" => Some(KeyCode::KEY_KP8),
        "kp9" => Some(KeyCode::KEY_KP9),
        "kpdot" | "kp." => Some(KeyCode::KEY_KPDOT),
        "kpenter" => Some(KeyCode::KEY_KPENTER),
        "kpplus" => Some(KeyCode::KEY_KPPLUS),
        "kpminus" => Some(KeyCode::KEY_KPMINUS),
        "kpasterisk" => Some(KeyCode::KEY_KPASTERISK),
        "kpslash" => Some(KeyCode::KEY_KPSLASH),
        "esc" | "escape" => Some(KeyCode::KEY_ESC),
        "enter" | "return" => Some(KeyCode::KEY_ENTER),
        "space" | "spacebar" => Some(KeyCode::KEY_SPACE),
        "backspace" | "bksp" => Some(KeyCode::KEY_BACKSPACE),
        "tab" => Some(KeyCode::KEY_TAB),
        "caps" | "capslock" | "caps-lock" => Some(KeyCode::KEY_CAPSLOCK),
        "insert" | "ins" => Some(KeyCode::KEY_INSERT),
        "delete" | "del" => Some(KeyCode::KEY_DELETE),
        "home" => Some(KeyCode::KEY_HOME),
        "end" => Some(KeyCode::KEY_END),
        "pageup" | "page-up" | "pgup" => Some(KeyCode::KEY_PAGEUP),
        "pagedown" | "page-down" | "pgdn" => Some(KeyCode::KEY_PAGEDOWN),
        "print" | "prtscn" | "print-screen" | "sysrq" => Some(KeyCode::KEY_SYSRQ),
        "scrolllock" | "scroll-lock" | "scrlk" => Some(KeyCode::KEY_SCROLLLOCK),
        "pause" | "break" => Some(KeyCode::KEY_PAUSE),
        "menu" | "compose" => Some(KeyCode::KEY_COMPOSE),
        "up" => Some(KeyCode::KEY_UP),
        "down" => Some(KeyCode::KEY_DOWN),
        "left" => Some(KeyCode::KEY_LEFT),
        "right" => Some(KeyCode::KEY_RIGHT),
        "f1" => Some(KeyCode::KEY_F1),
        "f2" => Some(KeyCode::KEY_F2),
        "f3" => Some(KeyCode::KEY_F3),
        "f4" => Some(KeyCode::KEY_F4),
        "f5" => Some(KeyCode::KEY_F5),
        "f6" => Some(KeyCode::KEY_F6),
        "f7" => Some(KeyCode::KEY_F7),
        "f8" => Some(KeyCode::KEY_F8),
        "f9" => Some(KeyCode::KEY_F9),
        "f10" => Some(KeyCode::KEY_F10),
        "f11" => Some(KeyCode::KEY_F11),
        "f12" => Some(KeyCode::KEY_F12),
        "f13" => Some(KeyCode::KEY_F13),
        "f14" => Some(KeyCode::KEY_F14),
        "f15" => Some(KeyCode::KEY_F15),
        "f16" => Some(KeyCode::KEY_F16),
        "f17" => Some(KeyCode::KEY_F17),
        "f18" => Some(KeyCode::KEY_F18),
        "f19" => Some(KeyCode::KEY_F19),
        "f20" => Some(KeyCode::KEY_F20),
        "f21" => Some(KeyCode::KEY_F21),
        "f22" => Some(KeyCode::KEY_F22),
        "f23" => Some(KeyCode::KEY_F23),
        "f24" => Some(KeyCode::KEY_F24),
        "left-ctrl" | "lctrl" | "left-control" => Some(KeyCode::KEY_LEFTCTRL),
        "right-ctrl" | "rctrl" | "right-control" => Some(KeyCode::KEY_RIGHTCTRL),
        "left-shift" | "lshift" => Some(KeyCode::KEY_LEFTSHIFT),
        "right-shift" | "rshift" => Some(KeyCode::KEY_RIGHTSHIFT),
        "left-alt" | "lalt" | "left-option" => Some(KeyCode::KEY_LEFTALT),
        "right-alt" | "ralt" | "right-option" => Some(KeyCode::KEY_RIGHTALT),
        "left-meta" | "left-win" | "left-super" | "left-cmd" | "lmeta" | "lwin" => {
            Some(KeyCode::KEY_LEFTMETA)
        }
        "right-meta" | "right-win" | "right-super" | "right-cmd" | "rmeta" | "rwin" => {
            Some(KeyCode::KEY_RIGHTMETA)
        }
        _ => None,
    }
}

fn spawned_children() -> &'static Mutex<Vec<Child>> {
    static CHILDREN: OnceLock<Mutex<Vec<Child>>> = OnceLock::new();
    CHILDREN.get_or_init(|| Mutex::new(Vec::new()))
}

/// Non-blockingly reap any finished fire-and-forget child processes so `keel`
/// never accumulates `<defunct>` zombies across long sessions.
pub fn reap_children() {
    if let Ok(mut list) = spawned_children().lock() {
        list.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
    }
}

fn reset_child_signals(cmd: &mut Command) {
    // SAFETY: `SigSet::empty().thread_set_mask()` invokes only async-signal-safe
    // POSIX `sigemptyset` + `pthread_sigmask` / `sigprocmask`. `keel` blocks
    // SIGINT/SIGTERM/SIGHUP/SIGCHLD for its `signalfd` event loop; child processes
    // (especially `uwsm-app` and GUI apps) must inherit a clean, unblocked signal mask.
    unsafe {
        cmd.pre_exec(|| {
            let _ = SigSet::empty().thread_set_mask();
            Ok(())
        });
    }
}

fn spawn_detached(mut cmd: Command) {
    reap_children();
    reset_child_signals(&mut cmd);
    match cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => {
            if let Ok(mut list) = spawned_children().lock() {
                list.push(child);
            }
        }
        Err(err) => {
            eprintln!("keel: failed to spawn {:?}: {err}", cmd.get_program());
        }
    }
}

pub fn spawn_shell(command: &str) {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", command]);
    spawn_detached(cmd);
}

/// Translate portable Hyprland dispatcher names into Omarchy's native Hyprland Lua
/// dispatch expressions (`o.workspaces.*` and `hl.dsp.*`). Raw `o.*` / `hl.*`
/// expressions pass through verbatim.
fn translate_omarchy_hyprland_dispatch(dispatch: &str) -> Option<String> {
    let trimmed = dispatch.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("hl.") || trimmed.starts_with("o.") {
        return Some(trimmed.to_string());
    }

    let mut parts = trimmed.split_whitespace();
    let cmd = parts.next()?;
    let arg = parts.collect::<Vec<_>>().join(" ");

    let lua = match cmd.to_ascii_lowercase().as_str() {
        "workspace" => match arg.as_str() {
            "e+1" | "m+1" | "+1" => r#"hl.dsp.focus({ workspace = "m+1" })"#.to_string(),
            "e-1" | "m-1" | "-1" => r#"hl.dsp.focus({ workspace = "m-1" })"#.to_string(),
            other => {
                if let Ok(slot) = other.parse::<u8>()
                    && (1..=10).contains(&slot)
                {
                    format!("o.workspaces.focus({slot})")
                } else {
                    let escaped = other.replace('\\', "\\\\").replace('"', "\\\"");
                    format!(r#"hl.dsp.focus({{ workspace = "{escaped}" }})"#)
                }
            }
        },
        "togglefloating" => r#"hl.dsp.window.float({ action = "toggle" })"#.to_string(),
        "fullscreen" => {
            let mode = if arg == "1" {
                "maximized"
            } else {
                "fullscreen"
            };
            format!(r#"hl.dsp.window.fullscreen({{ mode = "{mode}", action = "toggle" }})"#)
        }
        "togglespecialworkspace" => {
            let name = if arg.is_empty() { "scratchpad" } else { &arg };
            let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
            format!(r#"hl.dsp.workspace.toggle_special("{escaped}")"#)
        }
        "killactive" => "hl.dsp.window.close()".to_string(),
        _ => return Some(trimmed.to_string()),
    };
    Some(lua)
}

pub fn spawn_hyprctl(dispatch: &str) {
    let Some(expr) = translate_omarchy_hyprland_dispatch(dispatch) else {
        return;
    };
    let mut c = Command::new("hyprctl");
    c.arg("dispatch").arg(expr);
    spawn_detached(c);
}

/// Adjust volume through Omarchy's native helper (resolves DSP sinks to physical
/// output, clamps/unmutes cleanly, and displays the Omarchy volume OSD).
pub fn adjust_volume(delta_percent: i32) {
    if delta_percent == 0 {
        return;
    }
    let arg = format!(
        "{}{}",
        if delta_percent > 0 { '+' } else { '-' },
        delta_percent.unsigned_abs()
    );
    let mut cmd = Command::new("omarchy-audio-output-volume");
    cmd.arg(&arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    reset_child_signals(&mut cmd);
    let _ = cmd.status();
}

/// Toggle mute through Omarchy's native helper (debounced + OSD).
pub fn toggle_mute() {
    let mut cmd = Command::new("omarchy-audio-output-volume");
    cmd.arg("mute-toggle")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    reset_child_signals(&mut cmd);
    let _ = cmd.status();
}

/// Read current Omarchy physical output sink volume `(percent, muted)`.
#[must_use]
pub fn read_system_volume() -> (Option<u8>, bool) {
    if let Some(sink) = resolve_omarchy_audio_sink()
        && let Some(res) = read_pactl_sink_volume(&sink)
    {
        return res;
    }
    // Fallback to PipeWire default sink if pactl / sink resolver isn't available yet.
    let mut cmd = Command::new("wpctl");
    cmd.args(["get-volume", "@DEFAULT_AUDIO_SINK@"]);
    reset_child_signals(&mut cmd);
    let Ok(out) = cmd.output() else {
        return (None, false);
    };
    if !out.status.success() {
        return (None, false);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let muted = text.contains("[MUTED]");
    let vol = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<f32>().ok())
        .map(|v| (v * 100.0).round().clamp(0.0, 150.0) as u8);
    (vol, muted)
}

fn resolve_omarchy_audio_sink() -> Option<String> {
    let mut cmd = Command::new("omarchy-audio-output-sink");
    reset_child_signals(&mut cmd);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let sink = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!sink.is_empty()).then_some(sink)
}

fn read_pactl_sink_volume(sink: &str) -> Option<(Option<u8>, bool)> {
    let mut vol_cmd = Command::new("pactl");
    vol_cmd.env("LC_ALL", "C").args(["get-sink-volume", sink]);
    reset_child_signals(&mut vol_cmd);
    let vol_out = vol_cmd.output().ok()?;
    if !vol_out.status.success() {
        return None;
    }
    let vol_text = String::from_utf8_lossy(&vol_out.stdout);
    let pct = parse_pactl_peak_percent(&vol_text);

    let mut mute_cmd = Command::new("pactl");
    mute_cmd.env("LC_ALL", "C").args(["get-sink-mute", sink]);
    reset_child_signals(&mut mute_cmd);
    let mute_out = mute_cmd.output().ok();
    let muted = mute_out
        .filter(|o| o.status.success())
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains("yes"));

    Some((pct, muted))
}

fn parse_pactl_peak_percent(line: &str) -> Option<u8> {
    line.split_whitespace()
        .filter_map(|tok| tok.trim_end_matches(',').strip_suffix('%'))
        .filter_map(|num| num.parse::<u16>().ok())
        .max()
        .map(|p| p.min(150) as u8)
}

/// Control active media through Omarchy's native shell media service (displays OSD
/// and tracks active MPRIS players without requiring `playerctl`).
pub fn spawn_media(command: &str) {
    let method = match command.trim().to_ascii_lowercase().as_str() {
        "play-pause" | "toggle" => "playPause",
        "play" => "play",
        "pause" | "stop" => "pause",
        "next" => "next",
        "previous" | "prev" => "previous",
        "source" | "source-switch" | "source-next" => "sourceSwitch",
        "source-prev" | "source-previous" => "sourceSwitchPrevious",
        _ => return,
    };
    let mut cmd = Command::new("omarchy-shell");
    cmd.args(["-q", "media", method]);
    spawn_detached(cmd);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_omarchy_hyprland_dispatches() {
        assert_eq!(
            translate_omarchy_hyprland_dispatch("workspace 2").as_deref(),
            Some("o.workspaces.focus(2)")
        );
        assert_eq!(
            translate_omarchy_hyprland_dispatch("workspace e+1").as_deref(),
            Some(r#"hl.dsp.focus({ workspace = "m+1" })"#)
        );
        assert_eq!(
            translate_omarchy_hyprland_dispatch("togglefloating").as_deref(),
            Some(r#"hl.dsp.window.float({ action = "toggle" })"#)
        );
        assert_eq!(
            translate_omarchy_hyprland_dispatch("fullscreen 0").as_deref(),
            Some(r#"hl.dsp.window.fullscreen({ mode = "fullscreen", action = "toggle" })"#)
        );
        assert_eq!(
            translate_omarchy_hyprland_dispatch("togglespecialworkspace").as_deref(),
            Some(r#"hl.dsp.workspace.toggle_special("scratchpad")"#)
        );
        assert_eq!(
            translate_omarchy_hyprland_dispatch("o.workspaces.focus(4)").as_deref(),
            Some("o.workspaces.focus(4)")
        );
    }

    #[test]
    fn parses_pactl_volume_line() {
        let line =
            "Volume: front-left: 44564 /  68% / -10.05 dB,   front-right: 45875 /  70% / -9.30 dB";
        assert_eq!(parse_pactl_peak_percent(line), Some(70));

        // Multi-line surround output (5.1/7.1)
        let surround = "Volume: front-left: 32768 /  50% / -18.06 dB,\n        rear-right: 52428 /  80% / -5.81 dB\n        balance 0.00";
        assert_eq!(parse_pactl_peak_percent(surround), Some(80));
    }

    #[test]
    fn parses_general_virtual_key_names() {
        assert_eq!(parse_key_code("caps_lock"), Some(KeyCode::KEY_CAPSLOCK));
        assert_eq!(parse_key_code("left-control"), Some(KeyCode::KEY_LEFTCTRL));
        assert_eq!(parse_key_code("Page Up"), Some(KeyCode::KEY_PAGEUP));
        assert_eq!(parse_key_code("Delete"), Some(KeyCode::KEY_DELETE));
        assert_eq!(parse_key_code("a"), Some(KeyCode::KEY_A));
        assert_eq!(parse_key_code("="), Some(KeyCode::KEY_EQUAL));
        assert_eq!(parse_key_code("f24"), Some(KeyCode::KEY_F24));
    }

    #[test]
    fn key_ownership_isolates_sources_and_prevents_cross_source_clobber() {
        let mut own = KeyOwnership::new();
        // Deck holds KP7 while Bragi holds LEFTMETA and Evdev also presses KP7
        assert_eq!(
            own.set(KeySource::Deck(1), KeyCode::KEY_KP7, true),
            Some(true)
        );
        assert_eq!(
            own.set(KeySource::BragiRemap, KeyCode::KEY_LEFTMETA, true),
            Some(true)
        );
        assert_eq!(own.set(KeySource::Evdev, KeyCode::KEY_KP7, true), None);

        // Releasing Evdev must NOT release KP7 (still held by Deck(1)) or LEFTMETA (BragiRemap)
        assert!(own.release_source(KeySource::Evdev).is_empty());
        assert!(own.is_held_anywhere(KeyCode::KEY_KP7));
        assert!(own.is_held_anywhere(KeyCode::KEY_LEFTMETA));

        // Releasing Deck(1) releases ONLY KP7, leaving Bragi LEFTMETA untouched
        assert_eq!(
            own.release_source(KeySource::Deck(1)),
            vec![KeyCode::KEY_KP7]
        );
        assert!(!own.is_held_anywhere(KeyCode::KEY_KP7));
        assert!(own.is_held_anywhere(KeyCode::KEY_LEFTMETA));
    }
}

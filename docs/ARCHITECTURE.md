# Architecture

`keel` is a single-binary, single-threaded, event-driven Linux daemon and CLI written in pure Rust. At rest (static theme RGB + static Stream Deck tiles), the daemon sleeps inside a single `poll(2)` call with ~0% CPU usage.

## Workspace layout

```text
keel/
├── crates/
│   ├── keel-core        # Rgb + LED gamma math, OmarchyTheme, TOML Config, RgbDevice/DeckDevice traits
│   ├── keel-bragi       # Corsair Bragi v1.5 volatile RGB, 2D ANSI keymap, MI_02->uinput key bridge
│   ├── keel-lamparray   # HID Usage Page 0x59 descriptor parser + Linux usbdevfs transport
│   ├── keel-streamdeck  # Hardware-agnostic DeckSpec catalog, Gen1/Gen2 framing, hidraw I/O
│   ├── keel-render      # Pure-Rust tiny-skia/fontdue/resvg tile & screen UI, JPEG/BMP/PNG encoders
│   └── keel             # Daemon event loop, layered RGB compositor, Omarchy actions, Unix IPC CLI
├── docs/                # Architecture, wire protocols, configuration reference, Omarchy integration
└── packaging/           # udev rules (uaccess), uinput modules-load config, systemd user unit
```

## Event-driven daemon loop

`Daemon::event_loop` multiplexes every event source in a single `nix::poll()` call:

1. **`signalfd`** (`SIGINT`, `SIGTERM`, `SIGHUP`, `SIGCHLD`):
   - `SIGINT`/`SIGTERM`: releases forwarded `uinput` keys, restores onboard lighting (`mode 1` on Bragi, `autonomous=1` on LampArray), resets standalone Elgato decks, removes the IPC socket, and exits cleanly.
   - `SIGHUP`: reloads `config.toml` and Omarchy's `colors.toml`.
   - `SIGCHLD`: non-blockingly reaps finished fire-and-forget subprocesses via `try_wait()` so zero `<defunct>` zombies ever accumulate.
2. **Unix domain socket (`$XDG_RUNTIME_DIR/keel.sock`)**:
   - Line-delimited JSON IPC (`Request` → `Response`), capped at 16 KiB with a 250 ms timeout so a stalled local client cannot disrupt 500 ms hardware keep-alives.
3. **`inotify` (`FileWatcher`)**:
   - Watches `config.toml` (parent directory) and `~/.local/state/omarchy/current/theme/colors.toml` (plus `~/.local/state/omarchy/current` for Omarchy's atomic `rm -rf theme && mv next-theme theme` swap).
   - Filters inotify events by filename so unrelated writes never trigger reloads, and removes stale watch descriptors before re-arming.
4. **Stream Deck `hidraw` fds**:
   - Reads key, dial, and touchstrip reports non-blockingly, coalescing consecutive same-dial rotation steps within each batch.
   - Tracks held virtual `uinput` keys per physical key slot so switching pages while holding a key never leaves it stuck.
   - Cleanly detaches decks on `POLLHUP`/`POLLERR` or fatal `ENODEV` without busy-spinning.
5. **Bragi monitor fd, `MI_02` key bridge & unified `evdev` passthrough**:
   - Monitors unsolicited IN traffic on the Bragi vendor `hidraw` fd to politely yield for 60 s when Corsair Web Hub opens the keyboard (without sending disruptive teardown writes over Web Hub's session) and schedules a timer to re-acquire automatically after backoff.
   - Reads raw `MI_02` key bitmaps while in `mode 2` and synthesizes configured remapped keys to `/dev/uinput` only if standard HID `MI_00` did not already emit them.
   - Simultaneously grabs (`EVIOCGRAB`) only the Bragi keyboard's standard `evdev` node and forwards its keystrokes into the **same** `Keel Virtual Keyboard` `uinput` device so Hyprland maintains one unified `xkb_state` (ensuring repeated chords like `Cmd+Tab+Tab` and `Cmd+=+=` work identically to native hardware). Ungrabs immediately on `onboard` mode, Web Hub yield, or exit.

### Timeout scheduling

`compute_next_timeout` computes the exact sleep duration until the soonest deadline:
- Next 30 fps animation frame (`33 ms` while an overlay is animating)
- Overlay / toast notification expiry
- `key_bridge.next_deadline()` (4 ms `MI_02` release correlation grace window, plus non-blocking `evdev` grab retry / backoff timers)
- Bragi Web Hub 60 s yield expiry
- Galleon 100 SD `500 ms` keep-alive
- Next wall-clock minute boundary (only when a deck with a tall clock display is connected; touchstrips without a clock are skipped)

## Explicit state machines

Hardware sessions, input bridging, deck rendering, and RGB compositing are modeled as explicit Rust enums rather than parallel booleans and `Option`s:

- **Bragi control & yield (`BragiState`, `HostControlState`):** `Idle` → `HostControlled { sid, open_file }` ↔ `Yielded { until }` (with `AcquireStep` for clean rollback on partial acquire).
- **LampArray control (`LampArrayState` + `ClaimedInterfaceGuard`):** `Autonomous` ↔ `HostControlled` with RAII USB interface release on drop.
- **`MI_02` release correlation (`ReleaseCorrelation`):** `Balanced` / `StdAhead` / `BragiAhead` for exact USB packet ordering across `MI_00` and `MI_02`.
- **Host key bridge & virtual key ownership (`KeyBridgeState`, `GrabPhase`, `KeyOwnership`):** Non-blocking `evdev` grab lifecycle (`AwaitingKeysUp` → `Grabbed` / `Backoff`) and per-source (`Evdev`, `BragiRemap`, `Deck(u64)`) reference-counted virtual keys so releasing a key on one source never cuts off another.
- **RGB compositor (`RgbRenderState`):** `Onboard` / `Static` / `Animating` owned atomically inside `RgbCompositor`.
- **Stream Deck manager (`DeckDirty`, `DeckScreen`, `KeepAliveState`):** Explicit dirty flags, `Normal` vs `Toast { expires_at }` screen state, and optional keep-alive scheduling.

## Layered RGB compositor & LED calibration

`RgbCompositor` renders a base layer (`Theme` / `Solid` / `Onboard`) plus timed overlays (`FullPulse` and `KeyHighlight`):

- **Perceptual LED calibration (`Rgb::to_led`):** Monitor sRGB hex colors (e.g. Tokyo Night `#7aa2f7`) look washed out on linear keyboard RGB LEDs. Applying a `powf(2.4)` curve normalized to `max_c^1.2` preserves brightness while restoring deep saturation across dark and light Omarchy themes.
- **2D spatial overlays:** Every key LED has a normalized `(x, y)` coordinate in `[0.0..=1.0]`, and LampArray dial rings sit at `x = 1.06, 1.14` so radial `ripple` and `sweep` shockwaves physically roll off the right edge of the keyboard across Dial 0 → Dial 1.

## Critical safety invariants

1. **Strictly volatile RGB:** No flash-write or persistent profile opcodes exist anywhere in `keel-bragi` or `keel-lamparray`. `OperatingMode` is a 2-variant enum (`Onboard = 1`, `HostControlled = 2`).
2. **Unblocked child signal mask:** Because the daemon blocks `SIGINT`/`SIGTERM`/`SIGHUP`/`SIGCHLD` for `signalfd`, every child process spawned by `actions.rs` calls `SigSet::empty().thread_set_mask()` in `CommandExt::pre_exec`. Without this, Linux inherits the blocked mask across `exec()`, causing `/usr/bin/uwsm-app` (which relies on `SIGTERM` to stop its internal timeout watcher) to hang for 10 seconds and fail to launch apps.

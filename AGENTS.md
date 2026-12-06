# AGENTS.md — keel

Project invariants for coding agents working in this repository.

## Hard invariants

1. **Clean-room MIT only:** Never copy code from GPL/LGPL projects (e.g. OpenRGB, GalleonCore). Derive protocol details from public USB HID specs or wire observations.
2. **Strictly volatile RGB:** Never add flash-write, EEPROM, or persistent onboard-profile-save opcodes to `keel-bragi` or `keel-lamparray`. Keep `OperatingMode` limited to `Onboard` (`1`) and `HostControlled` (`2`), and always restore hardware lighting on `release()`, `Drop`, `SIGINT`/`SIGTERM`, and Corsair Web Hub yield.
3. **Omarchy-native integrations:** Target Omarchy directly rather than legacy Hyprland/Arch fallbacks:
   - Workspaces & window actions: `hyprctl dispatch 'o.workspaces.focus(N)'` and `hl.dsp.*` (never legacy `workspace 1`).
   - Media: `omarchy-shell -q media <method>` (never `playerctl`).
   - Volume/mute: `omarchy-audio-output-volume` / `omarchy-audio-output-sink` + `pactl` (triggers `omarchy-osd`).
   - App launchers: `omarchy-launch-browser`, `omarchy-launch-terminal`, `omarchy-launch-files`, `omarchy-launch-tui`, `omarchy-capture-screenshot`, `omarchy-menu toggle theme`, `uwsm-app`.
4. **POSIX signal mask rule for spawned children:** The daemon blocks `SIGINT`/`SIGTERM`/`SIGHUP`/`SIGCHLD` for `signalfd`. Every `Command` spawned by `keel` MUST call `reset_child_signals()` (`SigSet::empty().thread_set_mask()` in `pre_exec`) so `uwsm-app` and GUI apps never inherit blocked `SIGTERM`/`SIGCHLD`. Always reap fire-and-forget children via `SIGCHLD` + `reap_children()`.
5. **No `PKGBUILD` in this repository:** Per Omarchy conventions, Arch packaging lives in `omacom/omarchy-pkgs`. Keep `packaging/` limited to udev rules, `modules-load.d`, and systemd user unit.
6. **Zero busy-polling:** All daemon I/O must multiplex through `nix::poll()` with exact deadlines and detach disconnected `hidraw` fds on `POLLHUP`/`POLLERR` or `ENODEV`.

## Verification before committing

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
```

Reference docs: `docs/ARCHITECTURE.md`, `docs/PROTOCOLS.md`, `docs/CONFIGURATION.md`, `docs/OMARCHY.md`.

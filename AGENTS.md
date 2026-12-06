# AGENTS.md — keel

Instructions for AI coding agents working with or installing `keel`.

## Installing, configuring, or operating `keel` on Omarchy

If the user pointed you at this repository to install, configure, customize, or troubleshoot `keel` on their Omarchy desktop:

1. Read [llms.txt](llms.txt) for the complete step-by-step Omarchy installation, verification, customization checklist, and troubleshooting playbook.
2. Read [.agents/skills/keel/SKILL.md](.agents/skills/keel/SKILL.md) for day-to-day CLI control, config hot-reload, Stream Deck previews, and service diagnostics.
3. Follow these user-setup guardrails:
   - Never run `keel daemon` as `root`; always install and run `keel.service` as a user systemd unit with `packaging/70-keel.rules`.
   - Never overwrite an existing `~/.config/keel/config.toml` without asking.
   - Ask the user before editing `~/.config/hypr/input.lua` or `~/.config/hypr/bindings.lua`. If a Corsair keyboard has onboard Web Hub key remaps that disappear in Bragi host mode (`mode 2`), advise resetting Corsair Web Hub to factory defaults and using OS-level remaps (per-device XKB `hl.device(...)` in `~/.config/hypr/input.lua` on Omarchy, Modifier Keys on macOS).
   - Validate config changes with `keel check` and Hyprland Lua changes with `hyprctl reload && hyprctl configerrors`.

## Developing or modifying `keel`

Project invariants for coding agents editing this codebase (see [.agents/skills/keel-hardware-dev/SKILL.md](.agents/skills/keel-hardware-dev/SKILL.md) when adding new hardware support):

### Hard invariants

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

### Verification before committing

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
```

Reference docs: `llms.txt`, `docs/ARCHITECTURE.md`, `docs/PROTOCOLS.md`, `docs/CONFIGURATION.md`, `docs/OMARCHY.md`.

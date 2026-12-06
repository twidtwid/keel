# Omarchy Integration

`keel` is built natively for [Omarchy](https://omarchy.org/) rather than generic legacy Arch/Hyprland setups.

## Live theme synchronization

Omarchy writes the active palette to `~/.local/state/omarchy/current/theme/colors.toml` and swaps themes atomically (`rm -rf current/theme && mv next-theme current/theme`, followed by `theme.generation` and `theme.name`).

- `keel` watches both `~/.local/state/omarchy/current/theme` and `~/.local/state/omarchy/current` via `inotify` (filtering event filenames so unrelated files never cause reloads).
- Both dark (`mode = "dark"`) and light (`mode = "light"`) themes are supported, including quoted values, bare `#rrggbb` hex, and trailing `#` comments.
- Keyboard RGB uses perceptual LED gamma calibration (`Rgb::to_led`) so Omarchy themes render with true saturation on physical LEDs instead of pale pastels.

## Native Omarchy commands & IPC

| Action | Omarchy mechanism used by `keel` | Why not the generic Linux tool |
| --- | --- | --- |
| Workspaces | `hyprctl dispatch 'o.workspaces.focus(N)'` / `hl.dsp.focus({ workspace = "m+1" })` | Omarchy runs Hyprland's Lua provider with per-monitor workspace blocks (e.g. `DP-1` = 11–20); legacy `workspace 1` is a no-op |
| Window actions | `hl.dsp.window.float`, `hl.dsp.window.fullscreen`, `hl.dsp.workspace.toggle_special` | Native Hyprland Lua dispatchers |
| Media control | `omarchy-shell -q media <playPause\|next\|previous\|sourceSwitch>` | `playerctl` is not installed on Omarchy; `omarchy-shell` drives active MPRIS players and shows the native media OSD |
| Volume & Mute | `omarchy-audio-output-volume` + `omarchy-audio-output-sink` + `pactl` | Resolves DSP filter-chain sinks to the physical output, debounces mute, and triggers `omarchy-osd` |
| App launchers | `omarchy-launch-browser`, `omarchy-launch-terminal`, `omarchy-launch-files`, `omarchy-launch-tui`, `omarchy-capture-screenshot`, `omarchy-menu toggle theme`, `uwsm-app` | Respects `omarchy default ...` choices and launches into `app-graphical.slice` |

## Runtime dependencies

`keel` itself has zero C/Qt/libusb shared-library dependencies beyond glibc, and relies on standard Omarchy desktop utilities on `PATH`:
- `hyprctl`, `omarchy-shell`, `omarchy-audio-output-volume`, `omarchy-audio-output-sink`, `omarchy-audio-output-switch`, `pactl` (with `wpctl` fallback), `omacalc`, and `uwsm-app`
- One system TTF font under `/usr/share/fonts/` (`NotoSans`, `DejaVuSans`, `JetBrainsMonoNerdFont`, or `AdwaitaSans`)

## Daemon & `uwsm-app` signal-mask rule

Omarchy user services run under `graphical-session.target` (after `uwsm` imports `OMARCHY_PATH`, `HYPRLAND_INSTANCE_SIGNATURE`, `WAYLAND_DISPLAY`, and `/usr/share/omarchy/bin` into `PATH`).

Because `keel` uses `signalfd` with `SIGINT`/`SIGTERM`/`SIGHUP`/`SIGCHLD` blocked, it resets the child signal mask (`SigSet::empty().thread_set_mask()`) in `CommandExt::pre_exec` before every `exec()`. Without this reset, `/usr/bin/uwsm-app` inherits `SIGTERM` blocked, hangs 10 seconds waiting on its internal `pipekiller` helper, and exits without launching apps.

## Packaging conventions (`omacom/omarchy-pkgs`)

Per Omarchy conventions, no `PKGBUILD` is committed to this repository:
- Manual source installs use `packaging/keel.service` (`ExecStart=%h/.local/bin/keel daemon`) in `~/.config/systemd/user/keel.service`.
- Distro/AUR/`omarchy-pkgs` packages install the binary to `/usr/bin/keel`, rewrite `ExecStart=/usr/bin/keel daemon` into `/usr/lib/systemd/user/keel.service`, install `packaging/70-keel.rules` into `/usr/lib/udev/rules.d/`, and install `packaging/keel-uinput.conf` into `/usr/lib/modules-load.d/`.

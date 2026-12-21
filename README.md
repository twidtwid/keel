# keel

[![CI](https://github.com/twidtwid/keel/actions/workflows/ci.yml/badge.svg)](https://github.com/twidtwid/keel/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](Cargo.toml)

![keel — Unified Rust daemon for Corsair RGB, LampArray, and Stream Decks](assets/social-preview.png)

A lightweight, event-driven Rust daemon and CLI for **Corsair Bragi RGB keyboards**, **USB HID LampArray peripherals**, and **Stream Deck–class devices** built specifically for [Omarchy](https://omarchy.org/) (`x86_64` and `aarch64`).

Keel ships as a single binary without Qt or libusb. The Linux daemon sleeps between events and keeps RGB changes in volatile memory.

> **Disclaimer:** Unofficial open-source hobby project. Not affiliated with or endorsed by Corsair, Elgato, or Omarchy. All protocol implementations are clean-room MIT Rust, strictly volatile (never writing to keyboard flash or onboard profiles), and provided as-is.

## Features

- **Omarchy live theme & language sync:** Watches `~/.local/state/omarchy/current/theme/colors.toml` (with a 1.15 s radial celebration wave on theme change, plus sibling `keyboard.rgb` support) and `~/.config/omarchy/language` (`en`, `fr`, `de`, `ja` with lazy Noto Sans CJK JP fallback) via `inotify`.
- **Perceptual LED calibration & 6 theme-native styles:** Applies sRGB-to-LED gamma calibration across `palette`, `gradient`, `duotone`, `accent`, `focus` (quiet coding layout), and `aurora` (meditative spatial theme drift), plus `solid` and `onboard` modes and live dial-ring status accents (mute / focus timer).
- **Reactive Omarchy notifications & semantic signals:** Watches `~/.local/state/omarchy/notifications/{live.json,quiet.json}` via `inotify` (red heartbeat pulse on crashes/critical errors, yellow sweep on sticky agent/reminder alerts while respecting DND) and exposes `keel signal <error|attention|warn|success|info>` for hooks and agents.
- **Omarchy-native Stream Deck actions & per-page dials:** Built-in pages and per-page Stream Deck+ dial bindings wired straight into Omarchy's native stack:
  - Per-monitor Hyprland Lua workspaces (`o.workspaces.focus(N)`, `hl.dsp.*`) and live **System & Focus HUD** (`screen = "system"` — workspaces, CPU, RAM, built-in Focus Timer, Night Light, DND, RGB style)
  - Native media controls + OSD via `omarchy-shell -q media ...` (no `playerctl` required), plus a live **Now Playing** Galleon OLED layout (`screen = "media"`) showing album art, track/artist/album, and a subtle 18-bar PipeWire audio visualizer (falls back cleanly to the clock when idle)
  - Physical-sink volume/mute + OSD via `omarchy-audio-output-volume`
  - Default launchers (`omarchy-launch-browser`, `omarchy-launch-terminal`, `omarchy-launch-files`, `omarchy-launch-tui`, `omarchy-capture-screenshot`, `omarchy-menu toggle theme`, `omarchy-reminder`, `omarchy-system-lock`)
  - Live **AI Agents** page (`Claude`, `Codex`, `Gemini / Agy`) reading Omarchy's `~/.local/state/omarchy/agents/usage/*.json` via `inotify` (zero redundant API polling): remaining session/weekly gauges (tap or turn dial to cycle), context remaining, atomic Claude/Codex Fast Mode toggles, refresh/panel/launch keys, per-page OLED dashboard (`screen = "agents"`), and low-quota RGB pulse alerts
- **Functional pure-Rust rendering (icons always paired with text):** Crisp architectural vector tiles (`tiny-skia`, `fontdue` + lazy CJK, `resvg`), built-in monochrome action glyphs always paired with localized labels, JPEG (Gen2) & rotated BMP (Mini Gen1) encoders, and offline PNG preview (`keel preview --locale ... --theme ...`).
- **Safe by construction:** Strictly volatile RGB live frames—no flash-write or onboard-profile-save opcodes exist in the codebase, and `keel` never grabs or intercepts keyboard input. Restores hardware lighting automatically on exit, `SIGINT`/`SIGTERM`, or if Corsair Web Hub opens the device (60s polite yield).
- **Script & agent friendly:** Single binary CLI over `$XDG_RUNTIME_DIR/keel.sock` with `--json` output on every command.

## Supported hardware

| Device | VID:PID | Capabilities |
| --- | --- | --- |
| **Corsair Galleon 100 SD** (Keyboard) | `1b1c:2b0c` | Bragi v1.5 146-LED volatile RGB, 2D spatial keymap |
| **Corsair Galleon 100 SD** (Stream Deck & Dials) | `1b1c:2b18` | 3×4×160 px keys, 720×384 display, 2 dials, 2 HID LampArray dial rings |
| **Elgato Stream Deck+** | `0fd9:0084` | 4×2×120 px keys, 800×100 touch strip, 4 dials |
| **Elgato Stream Deck Mini** (v1 / v2 / v3) | `0fd9:0063`, `0090`, `00b3` | 3×2×80 px keys |

Keel's core traits (`RgbDevice`, `DeckDevice`, `BragiProfile`, `DeckSpec`) are hardware-agnostic; adding a new Corsair Bragi keyboard or Stream Deck model is a small table entry. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Stream Deck previews

Generated directly by `keel preview` using Keel's built-in pure-Rust vector renderer (`tiny-skia`, `fontdue`, `resvg`):

<table>
  <tr>
    <td align="center" valign="bottom">
      <img src="assets/decks/galleon-100-sd.png" alt="Corsair Galleon 100 SD preview" width="220"><br>
      <sub><strong>Corsair Galleon 100 SD</strong><br>720×384 OLED + 3×4×160 px keys + 2 LampArray dials</sub>
    </td>
    <td align="center" valign="bottom">
      <img src="assets/decks/stream-deck-plus.png" alt="Elgato Stream Deck+ preview" width="320"><br>
      <sub><strong>Elgato Stream Deck+</strong><br>800×100 touch strip + 4×2×120 px keys + 4 dials</sub>
    </td>
    <td align="center" valign="bottom">
      <img src="assets/decks/stream-deck-mini.png" alt="Elgato Stream Deck Mini preview" width="180"><br>
      <sub><strong>Elgato Stream Deck Mini</strong><br>3×2×80 px keys (Gen1 BMP & Gen2)</sub>
    </td>
  </tr>
</table>

## Prebuilt binaries

Download the archive for your system and `SHA256SUMS` from [Releases](https://github.com/twidtwid/keel/releases).

| System | Archive suffix | Commands |
| --- | --- | --- |
| Linux on Omarchy | `x86_64-unknown-linux-gnu` or `aarch64-unknown-linux-gnu` | Full CLI and hardware daemon |
| macOS | `aarch64-apple-darwin` (Apple silicon) or `x86_64-apple-darwin` (Intel) | `check` and offline `preview` |

Run `sha256sum keel-*.tar.gz` on Linux or `shasum -a 256 keel-*.tar.gz` on macOS. Compare the result with the matching entry in `SHA256SUMS`. Extract the archive and try these commands inside its directory. No device is required.

```bash
./keel check --config config.example.toml
./keel preview --config config.example.toml --device stream-deck-mini --out mini.png
```

On Omarchy, run `install -Dm755 keel ~/.local/bin/keel` and continue with the [device and service setup](#install-udev-rules-uinput-and-systemd-user-service). The Linux archive includes the `packaging/` files.

## Installation (Omarchy)

### Install with an AI agent (fastest)

`keel` ships dedicated agent instructions ([llms.txt](llms.txt), [AGENTS.md](AGENTS.md), [CLAUDE.md](CLAUDE.md)) and an [Omarchy desktop skill](.agents/skills/keel/SKILL.md). Point Claude Code, Codex, Antigravity, OpenCode, or Pi at this repo:

```text
Install and configure https://github.com/twidtwid/keel on my Omarchy desktop. Follow llms.txt, verify my connected hardware, and ask me about RGB style, key remaps, and Stream Deck pages before customizing.
```

### Build from source

```bash
git clone https://github.com/twidtwid/keel.git
cd keel
cargo build --release --locked
install -Dm755 target/release/keel ~/.local/bin/keel
```

### Install udev rules, `uinput`, and systemd user service

```bash
sudo install -Dm644 packaging/70-keel.rules /etc/udev/rules.d/70-keel.rules
sudo install -Dm644 packaging/keel-uinput.conf /etc/modules-load.d/keel-uinput.conf
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=hidraw --subsystem-match=usb --subsystem-match=misc
sudo modprobe uinput

install -Dm644 packaging/keel.service ~/.config/systemd/user/keel.service
install -Dm644 config.example.toml ~/.config/keel/config.toml
systemctl --user daemon-reload
systemctl --user enable --now keel.service
```

> **Note on Arch/Omarchy packaging:** Following Omarchy packaging conventions, this repository ships source, udev rules, module config, and the user systemd unit (`ExecStart=%h/.local/bin/keel daemon`); the Arch `PKGBUILD` lives in `omacom/omarchy-pkgs` and rewrites `ExecStart=/usr/bin/keel daemon` for `/usr/lib/systemd/user/keel.service`. See [docs/OMARCHY.md](docs/OMARCHY.md).

## Configuration

Keel reads `~/.config/keel/config.toml` and hot-reloads changes automatically on save (or via `keel reload` / `SIGHUP`). See [config.example.toml](config.example.toml) for all options:

```toml
[rgb]
mode = "theme"          # "theme" | "solid" | "onboard"
style = "palette"       # "palette" | "gradient" | "duotone" | "accent"
brightness = 85         # 0..100
dial_rings = true
```

> **Tip (Corsair Web Hub & Mac keycaps):** Keep key assignments at **factory defaults** in Corsair Web Hub. While Bragi host RGB (`mode 2`) is active, Corsair firmware suppresses onboard Web Hub key remaps from standard USB HID. Configure key remaps at the OS level instead—on Omarchy via a per-device XKB rule in `~/.config/hypr/input.lua` (`hl.device({ name = "corsair-...", kb_options = "omarchy:shift_caps_compose,altwin:swap_lalt_lwin" })`), and on macOS via *System Settings → Keyboard → Keyboard Shortcuts → Modifier Keys*.

Validate your config offline anytime:

```bash
keel check
```

See [docs/CONFIGURATION.md](docs/CONFIGURATION.md) for custom Stream Deck pages, per-page `screen` & `dials`, `[i18n]`, `[notifications]`, `[agents]`, icons, and all 22 action types.

## CLI reference

All client commands accept `[--socket PATH]` (defaults to `$XDG_RUNTIME_DIR/keel.sock`) and `[--json]`:

```bash
keel daemon [--config PATH] [--socket PATH] [--exclude SLUG]...
keel status [--json]
keel check [--config PATH] [--json]
keel signal <error|attention|warn|success|info> [TITLE] [BODY] [--duration 4] [--no-rgb] [--no-toast] [--json]
keel agents [--json]
keel media [--json]
keel timer <start|pause|toggle|reset|status> [--minutes 25] [--json]
keel locale [auto|en|fr|de|ja] [--json]
keel rgb set theme [--style palette|gradient|duotone|accent|focus|aurora] [--brightness 0..100]
keel rgb style <next|prev|palette|gradient|duotone|accent|focus|aurora> [--json]
keel rgb set onboard
keel rgb set '#7aa2f7'
keel rgb brightness <up|down|+N|-N|0..100> [STEP] [--json]
keel rgb pulse green [--style ripple|sweep|heartbeat|breathe] [--origin KEY] [--cycles 2] [--duration 2.2]
keel rgb key F13,Esc orange [--effect steady|pulse] [--duration 10]
keel rgb clear
keel page <NAME|next|prev> [--device SLUG]
keel screen notify "Build" "Tests passed" [--duration 4] [--device SLUG]
keel preview --device galleon-100-sd [--page System] [--locale en|fr|de|ja] [--theme PATH] --out preview.png
keel reload
```

### Hyprland keybinding example (`~/.config/hypr/bindings.lua`)

```lua
-- Use `~/.local/bin/keel` (or full path) for manual source installs, or `keel` if installed in /usr/bin.
o.rebind("PRINT", "Pulse keyboard green", "~/.local/bin/keel rgb pulse green")
```

## Documentation

- [llms.txt](llms.txt) & [AGENTS.md](AGENTS.md) — AI agent install, setup, customization, and contributor guide (plus [.agents/skills/keel](.agents/skills/keel/SKILL.md) and [.agents/skills/keel-hardware-dev](.agents/skills/keel-hardware-dev/SKILL.md))
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — Event loop, explicit state machines, compositor, LED calibration, and safety invariants
- [docs/PROTOCOLS.md](docs/PROTOCOLS.md) — Corsair Bragi v1.5, HID LampArray `0x59`, and Stream Deck Gen1/Gen2 wire formats
- [docs/CONFIGURATION.md](docs/CONFIGURATION.md) — Full `config.toml` schema, custom deck pages/dials, and action types
- [docs/OMARCHY.md](docs/OMARCHY.md) — Omarchy Lua workspaces, shell media/volume OSD, `uwsm-app`, and packaging conventions

## Workspace layout

| Crate | Responsibility |
| --- | --- |
| `keel-core` | Shared `Rgb` math + LED gamma calibration, `OmarchyTheme` parser, TOML `Config`, device traits |
| `keel-bragi` | Clean-room Corsair Bragi v1.5 volatile HID protocol, 2D ANSI keymap & zones |
| `keel-lamparray` | Pure-Rust HID Usage Page `0x59` descriptor parser + Linux `usbdevfs` transport |
| `keel-streamdeck` | Hardware-agnostic `DeckSpec` catalog, Gen1/Gen2 framing, non-blocking `hidraw` driver |
| `keel-render` | Pure-Rust `tiny-skia`/`fontdue`/`resvg` tile & screen renderer, JPEG/BMP/PNG encoders |
| `keel` | Single-binary daemon (`poll`/`inotify`/`signalfd`), layered RGB compositor, Omarchy actions, CLI |

## Development

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
```

## License

MIT — see [LICENSE](LICENSE). Contributions are governed by our [Code of Conduct](CODE_OF_CONDUCT.md) and [clean-room MIT guidelines](CONTRIBUTING.md).

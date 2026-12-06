---
name: keel
description: >-
  Install, operate, customize, script, and troubleshoot the keel Corsair RGB,
  HID LampArray, and Stream Deck daemon on an Omarchy desktop. Use when asked
  to install keel, change keyboard RGB mode/style/brightness, trigger RGB pulses
  or key highlights, customize Stream Deck pages/dials/notifications, bind
  Hyprland keys to keel, or diagnose keel.service.
---

# Keel Desktop Control & Setup (Omarchy)

`keel` is a single-binary Rust systemd user service (`keel.service`) managing Corsair Bragi RGB keyboards, USB HID LampArray dial rings, and Stream Deck–class devices on Omarchy Linux.

For first-time installation from source, see [llms.txt](../../../llms.txt).

## Guardrails

- Never run `keel daemon` as `root`; always use the user unit (`systemctl --user ... keel.service`) with `packaging/70-keel.rules`.
- Never overwrite an existing `~/.config/keel/config.toml` without confirming with the user.
- Validate config edits with `keel check` (`deny_unknown_fields` catches typos immediately).
- When adding Hyprland bindings in `~/.config/hypr/bindings.lua`, use `~/.local/bin/keel` (for manual source installs) or `keel` (for `/usr/bin` installs), and always validate with `hyprctl reload && hyprctl configerrors`.
- Never modify keyboard onboard flash—all `keel` RGB frames are strictly volatile.

## Common CLI commands

```bash
# Inspect live daemon state, active Omarchy theme, RGB devices, and connected decks
keel status [--json]

# Semantic signals, live telemetry, timer, and locale (all support --json)
keel signal <error|attention|warn|success|info> [TITLE] [BODY] [--duration 4] [--no-rgb] [--no-toast]
keel agents [--json]
keel media [--json]
keel timer <start|pause|toggle|reset|status> [--minutes 25] [--json]
keel locale [auto|en|fr|de|ja] [--json]

# Keyboard & dial ring RGB
keel rgb set theme --style palette       # palette | gradient | duotone | accent | focus | aurora
keel rgb style next|prev|<style>         # cycle or switch RGB theme style
keel rgb set '#7aa2f7' --brightness 85   # solid color
keel rgb brightness up|down|+10|-10|80   # step (±10% default) or set brightness
keel rgb set onboard                     # release back to keyboard hardware profile

# Timed spatial pulses & key highlights (auto-restore base layer on expiry)
keel rgb pulse green [--style ripple|sweep|heartbeat|breathe] [--origin KEY] [--cycles 2] [--duration 2.2]
keel rgb key F13,Esc orange [--effect steady|pulse] [--duration 10]
keel rgb clear

# Stream Deck pages, screen notifications, and offline layout previews
keel page <NAME|next|prev> [--device galleon-100-sd|stream-deck-plus|stream-deck-mini]
keel screen notify "Title" "Body" [--duration 4] [--device SLUG]
keel preview --device galleon-100-sd [--page Media] --out /tmp/preview.png

# Validate & reload config
keel check [--json]
keel reload
```

## Configuration & hot-reload (`~/.config/keel/config.toml`)

- Most changes hot-reload automatically via `inotify` on save (`rgb.mode`, `rgb.style`, `rgb.color`, `rgb.brightness`, `omarchy.theme_file`, `agents.*`, and per-deck `brightness`, `pages` including per-page `screen`, `dials`).
- Changes to `rgb.dial_rings` or `decks.<slug>.enabled` require `systemctl --user restart keel.service`.
- Full schema (custom pages, per-page `screen = "default" | "agents" | "media"` with page-1 inheritance, `[agents]`, dials, SVG icons, and all 17 action types): [docs/CONFIGURATION.md](../../../docs/CONFIGURATION.md).
- **Mac keycaps / key remaps:** Keep Corsair Web Hub key assignments at factory defaults (Bragi `mode 2` firmware suppresses onboard Web Hub remaps from standard USB HID). Configure swaps at the OS level instead—on Omarchy via a per-device `hl.device({ name = "corsair-...", kb_options = "omarchy:shift_caps_compose,altwin:swap_lalt_lwin" })` rule in `~/.config/hypr/input.lua` (leaves Apple/built-in keyboards untouched), and on macOS via *System Settings → Keyboard → Modifier Keys*.
- **Visual verification:** After customizing Stream Deck pages or dials, render an offline preview (`keel preview --device <slug> --out /tmp/preview.png`) to confirm labels and icons fit cleanly.

## Diagnostics & troubleshooting

```bash
systemctl --user status keel.service --no-pager
journalctl --user -u keel.service -n 30 --no-pager
lsusb | grep -iE '1b1c|0fd9'
```

- **Permission denied on `hidraw`, `usb`, or `uinput`:** Re-apply `packaging/70-keel.rules`, run `sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=hidraw --subsystem-match=usb --subsystem-match=misc && sudo modprobe uinput`, and restart `keel.service`.
- **Specific keys stop working while RGB is active:** Check if those keys were remapped in Corsair Web Hub; Bragi `mode 2` suppresses onboard Web Hub remaps from standard USB HID. Reset Corsair Web Hub to defaults and remap at the OS level instead.
- **Keyboard reverts to onboard lighting briefly:** If Corsair Web Hub is open in a browser, `keel` politely yields for 60 s and re-acquires automatically afterward.
- **Rebuilding from a local checkout:**
  ```bash
  cargo test --workspace --locked && cargo build --release --locked
  install -Dm755 target/release/keel ~/.local/bin/keel
  systemctl --user restart keel.service
  ```

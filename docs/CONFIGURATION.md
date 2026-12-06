# Configuration Reference

`keel` reads `~/.config/keel/config.toml` (overridable via `keel daemon --config PATH`) and hot-reloads changes automatically on save or `keel reload` / `SIGHUP`. Unknown fields are rejected (`deny_unknown_fields`); validate offline with `keel check`.

## `[rgb]`

```toml
[rgb]
mode = "theme"        # "theme" | "solid" | "onboard"
style = "palette"     # "palette" | "gradient" | "duotone" | "accent"
color = "#7aa2f7"     # used when mode = "solid" (#rrggbb or color name)
brightness = 85       # 0..=100
dial_rings = true     # drive HID LampArray dial rings (takes effect on daemon start)
```

### `[rgb.host_key_remaps]`

Bridges physical keys suppressed by Corsair firmware during Bragi host mode (`mode 2`) from `MI_02` to `/dev/uinput`, preserving onboard Web Hub remaps (such as macOS Command/Option swap) without modifying keyboard flash:

```toml
[rgb.host_key_remaps]
left-alt = "left-meta"
left-meta = "left-alt"
```

- **Source keys (left side):** Any key resolved by `keel-bragi`'s keymap (`left-ctrl`, `left-shift`, `left-alt`, `left-meta`, right variants, `a`–`z`, `0`–`9`, `f1`–`f15`, `caps`, nav/punctuation keys, `led:N`, or raw `0x..` / numeric Bragi bitmap indices).
- **Target keys (right side):** Any virtual key supported by `parse_key_code()` (`left-meta`, `left-alt`, `left-ctrl`, `left-shift`, right variants, `a`–`z`, `0`–`9`, punctuation, `caps-lock`, `esc`, `enter`, `space`, `backspace`, `tab`, `insert`/`delete`/`home`/`end`/`page-up`/`page-down`, `up`/`down`/`left`/`right`, `print`/`scroll-lock`/`pause`/`menu`, `kp0`–`kp9`/`kpdot`/`kpenter`/`kpplus`/`kpminus`/`kpasterisk`/`kpslash`, and `f1`–`f24`).
- Both modifier keys (`0x69..=0x70`) and standard USB HID key usages (`0x04..=0x65`) that still arrive on standard USB HID `MI_00` (NKRO `Report ID 0x01` or 6KRO `Report ID 0x08`) are never double-emitted.

## `[omarchy]`

```toml
[omarchy]
# Optional override; defaults to $XDG_STATE_HOME/omarchy/current/theme/colors.toml
# or ~/.local/state/omarchy/current/theme/colors.toml
theme_file = "~/.local/state/omarchy/current/theme/colors.toml"
```

## `[decks.<slug>]`

Supported slugs: `galleon-100-sd`, `stream-deck-plus`, `stream-deck-mini`.

Custom `pages` and `dials` merge **independently** over built-in Omarchy defaults—overriding only `dials` keeps built-in `pages`, and vice versa.

```toml
[decks.galleon-100-sd]
enabled = true        # takes effect on daemon start
brightness = 80       # 0..=100 (hot-reloaded)

[[decks.galleon-100-sd.pages]]
name = "Work"
color = "#7aa2f7"     # optional page accent override (#rrggbb or theme color name)

  [[decks.galleon-100-sd.pages.keys]]
  key = 0             # 0-based index (left-to-right, top-to-bottom)
  label = "Term"
  sublabel = "Foot"   # optional second line
  icon = "~/icons/terminal.svg"  # optional SVG icon (~ is expanded)
  color = "cyan"      # optional per-key accent override
  action = { type = "exec", command = "omarchy-launch-terminal" }

[[decks.galleon-100-sd.dials]]
dial = 0
title = "Page"
turn = { type = "page", target = "step" }
press = { type = "rgb", command = "pulse", color = "green" }
```

## Action types (`action = { type = "..." }`)

| `type` | Fields | Behavior |
| --- | --- | --- |
| `none` | — | No-op |
| `exec` | `command` | Run shell command via `sh -c` (detached, clean signal mask, reaped via `SIGCHLD`) |
| `hyprland` | `dispatch` | Run Omarchy Hyprland Lua dispatch (`workspace 1..10`, `workspace e+1`/`e-1`, `togglefloating`, `fullscreen 0`/`1`, `togglespecialworkspace`, `killactive`, or raw `o.*`/`hl.*`) |
| `workspace-step` | — | Step workspaces on active monitor (`m+1`/`m-1`) from dial turn |
| `volume` | `step` (`i8`) | Adjust output volume via `omarchy-audio-output-volume` (with Omarchy OSD) |
| `mute` | — | Toggle mute via `omarchy-audio-output-volume mute-toggle` (with Omarchy OSD) |
| `media` | `command` | Control active player via `omarchy-shell -q media`: `play-pause`, `play`, `pause`, `next`, `previous`, `source-switch`, `source-prev` |
| `key` | `key` | Emit virtual `uinput` key press/release (held for keys, momentary tap for dials/touch) |
| `page` | `target` | Switch deck page (`"next"`, `"prev"`, `"step"`, or page name) |
| `rgb` | `command`, optional `color` | Trigger RGB action (`"pulse"`, `"theme"`, `"onboard"`, `"solid"`, `"clear"`) |
| `rgb-brightness` | `step` (`i8`) | Adjust master RGB brightness (`0..=100`) |

## Hot-reload vs restart

- **Hot-reloaded immediately:** `rgb.mode`, `rgb.style`, `rgb.color`, `rgb.brightness`, `rgb.host_key_remaps`, `omarchy.theme_file`, `decks.<slug>.brightness`, `decks.<slug>.pages`, `decks.<slug>.dials`, and live Omarchy theme changes.
- **Requires `systemctl --user restart keel.service`:** `rgb.dial_rings` and `decks.<slug>.enabled` (hardware discovery runs at startup).

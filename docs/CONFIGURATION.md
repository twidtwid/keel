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

### Key remaps & Corsair Web Hub

Keep key assignments at **factory defaults** in Corsair Web Hub. While Corsair Bragi host lighting (`mode 2`) is active, Corsair firmware suppresses keys that have onboard Web Hub remaps from standard USB HID. Rather than grabbing or intercepting keyboard input in `keel`, configure swaps cleanly at the OS level:

- **Omarchy (Hyprland):** Add a per-device XKB rule in `~/.config/hypr/input.lua` (find the exact device name with `hyprctl devices`), leaving built-in and Apple keyboards untouched:
  ```lua
  hl.device({
    name = "corsair-corsair-galleon-100-sd-mechanical-gaming-keyboard",
    kb_options = "omarchy:shift_caps_compose,altwin:swap_lalt_lwin",
  })
  ```
- **macOS:** Configure *System Settings → Keyboard → Keyboard Shortcuts → Modifier Keys* (remembered per keyboard by USB ID).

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

- **Hot-reloaded immediately:** `rgb.mode`, `rgb.style`, `rgb.color`, `rgb.brightness`, `omarchy.theme_file`, `decks.<slug>.brightness`, `decks.<slug>.pages`, `decks.<slug>.dials`, and live Omarchy theme changes.
- **Requires `systemctl --user restart keel.service`:** `rgb.dial_rings` and `decks.<slug>.enabled` (hardware discovery runs at startup).

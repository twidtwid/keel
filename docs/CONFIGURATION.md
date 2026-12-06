# Configuration Reference

`keel` reads `~/.config/keel/config.toml` (overridable via `keel daemon --config PATH`) and hot-reloads changes automatically on save or `keel reload` / `SIGHUP`. Unknown fields are rejected (`deny_unknown_fields`); validate offline with `keel check`.

## `[rgb]`

```toml
[rgb]
mode = "theme"        # "theme" | "solid" | "onboard"
style = "palette"     # "palette" | "gradient" | "duotone" | "accent" | "focus" | "aurora"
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

## `[i18n]`

Follows Omarchy's live `~/.config/omarchy/language` (or `$OMARCHY_LANGUAGE_FILE`) via `inotify`, re-rendering every key, dial hint, and OLED screen immediately on change (with lazy Noto Sans CJK JP fallback for Japanese).

```toml
[i18n]
locale = "auto"       # "auto" | "en" | "fr" | "de" | "ja"
```

## `[notifications]`

Watches Omarchy's `~/.local/state/omarchy/notifications/live.json` and `quiet.json` via `inotify` (zero polling): critical/crash alerts fire a theme-red heartbeat RGB pulse + OLED toast; sticky/attention alerts (like AI agent completion or reminders) fire a theme-yellow sweep pulse + OLED toast while respecting Do Not Disturb.

```toml
[notifications]
enabled = true
rgb_pulses = true
oled_toasts = true
respect_dnd = true
# state_dir = "~/.local/state/omarchy/notifications"
```

## `[agents]`

Reads live AI agent usage directly from Omarchy's agent usage cache (`~/.local/state/omarchy/agents/usage/{claude,codex,agy}.json`) via `inotify`—no redundant API polling or stored credentials—plus live context remaining from Claude statusline JSON (`~/.cache/claude-touchbar/`) and Codex session transcripts (`~/.codex/sessions/`).

```toml
[agents]
# Optional directory overrides (auto-detected by default)
# usage_dir = "~/.local/state/omarchy/agents/usage"
# claude_status_dir = "~/.cache/claude-touchbar"
low_threshold = 20    # fire one-shot RGB pulse when remaining quota/context crosses <= N% (0 disables)
rgb_alerts = true     # pulse keyboard & dial rings on low-threshold crossing (hysteresis +5%, skipped on boot)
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
screen = "default"    # optional per-page screen layout: "default" | "agents" | "media" | "system" (omitting inherits page 1)
# Optional per-page `dials` array (omitting inherits `[decks.<slug>].dials`)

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
| `agent-usage` | `agent` (`"claude"`, `"codex"`, `"agy"`) | Live remaining-quota gauge from Omarchy's usage cache; tapping cycles buckets (Session → Weekly → Fable → Today's tokens) and shows a toast |
| `agent-context` | `agent` (`"claude"`, `"codex"`, `"agy"`) | Live remaining context-window gauge (`~/.cache/claude-touchbar/` for Claude, `~/.codex/sessions/` for Codex); tapping shows a detailed token/model toast |
| `agent-fast` | `agent` (`"claude"`, `"codex"`) | Live `ON`/`OFF` Fast Mode toggle atomically editing `~/.claude/settings.json` (`fastMode`) or `~/.codex/config.toml` (`service_tier = "fast"`) while preserving all other settings |
| `agent-refresh` | optional `agent` | Run `omarchy-agent-usage-update --limits-only` (optionally scoped to one agent) |
| `agent-panel` | — | Toggle Omarchy's native Agents bar panel (`omarchy-shell shell toggle omarchy.agents`) |
| `agent-launch` | `agent` (`"claude"`, `"codex"`, `"agy"`) | Launch the coding agent via `omarchy-agent --agent <agent>` |
| `rgb-style` | `target` (`"next"`, `"prev"`, or style name) | Cycle or set the active keyboard RGB theme style |
| `agent-bucket-step` | — | Step all `agent-usage` keys on the active page to the next/previous quota bucket (great on Stream Deck+ dials) |
| `focus-timer` | `command` (`"toggle"`, `"start"`, `"pause"`, `"reset"`, `"step"`), optional `minutes` | Control the built-in Pomodoro/Focus timer (pulses green + OLED toast on completion) |
| `omarchy-toggle` | `target` (`"nightlight"`, `"dnd"`, `"idle"`) | Toggle Omarchy Night Light, Do Not Disturb, or idle/screensaver |
| `signal` | `kind` (`"error"`, `"attention"`, `"warn"`, `"success"`, `"info"`), optional `title`, `body` | Emit a semantic theme-colored RGB pulse + OLED toast |

## Hot-reload vs restart

- **Hot-reloaded immediately:** `rgb.*` (except `dial_rings`), `omarchy.theme_file`, `i18n.locale`, `notifications.*`, `agents.*`, `decks.<slug>.brightness`, `decks.<slug>.pages` (including `screen` and per-page `dials`), `decks.<slug>.dials`, live Omarchy theme (with radial celebration wave), language, notification, and agent usage changes.
- **Requires `systemctl --user restart keel.service`:** `rgb.dial_rings` and `decks.<slug>.enabled` (hardware discovery runs at startup).

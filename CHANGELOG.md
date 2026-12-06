# Changelog

All notable changes to `keel` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Built-in **AI Agents** Stream Deck page (`Claude`, `Codex`, `Gemini / Agy`) across Galleon 100 SD, Stream Deck+, and Stream Deck Mini reading Omarchy's `~/.local/state/omarchy/agents/usage/*.json` via `inotify` (zero redundant API polling), with live remaining-quota gauges (tap to cycle buckets), context-window gauges, atomic Claude/Codex Fast Mode toggles, `omarchy-agent-usage-update` refresh, Agents panel toggle, agent launchers, and hysteresis low-quota/context RGB pulse alerts (`[agents]`).
- Per-page display layout configuration (`PageConfig.screen = "default" | "agents" | "media"`, inheriting page 1's `screen` when omitted) with compact top dial pills on Galleon 100 SD, a live 3-row AI Agents OLED dashboard, and a live **Now Playing** media screen with rounded album art (Apple Music, Spotify, Chromium, MPRIS via `omarchy-shell media status`) and a subtle 18-bar PipeWire audio visualizer.
- `keel rgb brightness <up|down|+N|-N|0..100> [STEP]` CLI and IPC command for stepping or setting keyboard and LampArray brightness from keybindings and scripts.
- LLM/agent install and Omarchy desktop setup guides (`llms.txt`, `CLAUDE.md`, expanded `AGENTS.md`, and `.agents/skills/keel/SKILL.md`).
- GitHub social preview card (`assets/social-preview.html` / `assets/social-preview.png`), offline Stream Deck preview gallery (`assets/decks/`), and `CODE_OF_CONDUCT.md`.

### Changed
- Replaced implicit hardware/daemon state machines with explicit typed enums (`BragiState`, `HostControlState`, `LampArrayState`, `KeyOwnership`, `RgbRenderState`, `DeckDirty`, `DeckScreen`, `KeepAliveState`) and RAII `ClaimedInterfaceGuard`.
- Hardened HID/usbdevfs drivers, `uinput` key cleanup, and IPC error handling.

### Removed
- Removed the Corsair Bragi `MI_02` key bridge, `[rgb.host_key_remaps]`, and `evdev` keyboard grabbing in favor of keeping Corsair Web Hub key assignments at factory defaults and using native OS-level remaps (per-device XKB `kb_options` in Hyprland `input.lua` on Omarchy, Modifier Keys on macOS).

## [0.1.0] - 2026-12-05

### Added
- Clean-room MIT Rust workspace (`keel-core`, `keel-bragi`, `keel-lamparray`, `keel-streamdeck`, `keel-render`, `keel`) producing a single stripped binary with zero C/Qt/libusb runtime dependencies.
- Corsair Bragi v1.5 volatile RGB driver (`1b1c:2b0c`, Corsair Galleon 100 SD) with automatic idle session (`0x06`) recovery, Corsair Web Hub polite yield, and clean onboard lighting restoration on exit.
- Pure-Rust USB HID LampArray (`0x59`) parser and Linux `usbdevfs` driver for the Galleon 100 SD dial rings (`1b1c:2b18` MI_03).
- Hardware-agnostic Stream Deck driver and pure-Rust renderer (`tiny-skia`, `fontdue`, `resvg`, JPEG/BMP/PNG) supporting Corsair Galleon 100 SD, Elgato Stream Deck+, and Elgato Stream Deck Mini simultaneously, plus offline `keel preview`.
- Live Omarchy theme watcher (`~/.local/state/omarchy/current/theme/colors.toml` via `inotify`) with perceptual LED gamma calibration and `palette`, `gradient`, `duotone`, and `accent` theme styles.
- Layered RGB compositor with 30 fps 2D spatial pulses (`ripple`, `sweep`, `heartbeat`, `breathe`) rolling across the keyboard and dial rings, plus per-key highlights.
- Bragi `MI_02` to `uinput` host-mode key bridge preserving onboard Web Hub key remaps (such as macOS Command/Option swaps) while host RGB is active without touching keyboard flash.
- Omarchy-native Stream Deck actions: per-monitor Hyprland Lua workspaces (`o.workspaces.focus`, `hl.dsp.*`), `omarchy-shell` media IPC + OSD, `omarchy-audio-output-volume` + OSD, `omarchy-launch-*` defaults, and `SIGCHLD` child reaping.
- Event-driven `poll`/`inotify`/`signalfd` daemon, JSON-capable CLI over `$XDG_RUNTIME_DIR/keel.sock`, udev rules, `uinput` module config, and systemd user unit.

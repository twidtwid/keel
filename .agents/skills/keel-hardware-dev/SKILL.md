---
name: keel-hardware-dev
description: >-
  Add, test, or debug USB HID hardware support in keel (Corsair Bragi keyboards,
  USB HID LampArray peripherals, and Stream Deck–class devices). Use when adding
  a new VID:PID profile, diagnosing HID/usbdevfs issues, fixing tile encoding or
  key bridging, or verifying volatile RGB behavior.
---

# Keel Hardware Development Runbook

Use this runbook when adding or debugging hardware drivers in `keel`. Read
[docs/PROTOCOLS.md](../../../docs/PROTOCOLS.md) for full wire-level byte tables.

## Non-negotiable safety rules

1. **Volatile RGB only:** Never introduce flash-write or onboard-profile-save opcodes.
2. **Clean-room MIT:** Document report layouts from HID descriptors or wire captures; never copy GPL/LGPL code.
3. **Always restore hardware on exit:** `release()` and `Drop` must return devices to autonomous/onboard lighting, and `check_yield()` must yield politely without writing teardown packets over Corsair Web Hub.

## Adding a Corsair Bragi keyboard (`keel-bragi`)

1. Inspect HID interfaces:
   ```bash
   for d in /sys/class/hidraw/hidraw*; do
     echo "=== $(basename "$d") ==="
     grep -E 'HID_ID|HID_NAME|HID_PHYS' "$d/device/uevent"
     xxd -l 16 "$d/device/report_descriptor"
   done
   ```
   - Control endpoint prefix: `06 42 ff 09 01` (`0xFF42/0x01`)
   - Vendor key event endpoint prefix: `06 42 ff 09 02` (`0xFF42/0x02`)
2. Add a `BragiProfile` entry in `crates/keel-bragi/src/profile.rs` (VID, PID, LED count, packet size, live volatile file ID).
3. Add or verify LED indices, 2D `(x, y)` coordinates, and `KeyZone` classification in `crates/keel-bragi/src/keymap.rs`.
4. Add `hidraw`, `usb`, and `SUBSYSTEM=="input", KERNEL=="event*"` `TAG+="uaccess"` rules in `packaging/70-keel.rules` (the `input/event*` rule is required for unified `evdev` passthrough).
5. Keep Bragi v1.5 quirks intact:
   - Transparently re-open a session on `STATUS_SESSION_EXPIRED` (`0x06`) in both `write_frame()` and `release()`.
   - Never drop `MI_02` → `uinput` suppression checks (`std_hid_already_has()` across both NKRO `Report ID 0x01` and 6KRO `Report ID 0x08`), always pair `MI_02` with the same USB parent's `MI_00`, and keep `EvdevPassthrough` unified on the same `uinput` virtual keyboard so held modifiers share one `xkb_state`.
6. Add frame-encoding and key-resolution unit tests in `crates/keel-bragi/src/protocol.rs` and `keymap.rs`.

## Adding a HID LampArray peripheral (`keel-lamparray`)

1. Verify the interface exposes HID Usage Page `0x59` (`GET_DESCRIPTOR` report descriptor) and note its USB interface index (`bInterfaceNumber`).
2. Add a `LampArrayTarget` entry to `KNOWN_TARGETS` in `crates/keel-lamparray/src/usbdevfs.rs`.
3. Add a `SUBSYSTEM=="usb"` `TAG+="uaccess"` rule in `packaging/70-keel.rules` (Linux `usbhid` ignores feature-only LampArray interfaces, so `keel-lamparray` talks to `/dev/bus/usb/BBB/DDD` via `usbdevfs`).
4. Add a real descriptor hex test to `crates/keel-lamparray/src/descriptor.rs`.

## Adding a Stream Deck model (`keel-streamdeck` + `keel-render`)

1. Add a `DeckSpec` entry to `ALL_DECKS` in `crates/keel-streamdeck/src/spec.rs` (`key_cols`, `key_rows`, `key_px`, `screen_size`, `dial_count`, `keep_alive_ms`, `double_flush`, `encoding`).
2. Check encoding quirks:
   - **Gen2 (`ImageEncoding::Jpeg`):** Use quality `< 90` (`88`) so `jpeg-encoder` emits 4:2:0 baseline JPEG required by hardware decoders. Check if the model requires `double_flush` or periodic `0x03 0x27` keep-alives (like Galleon 100 SD).
   - **Gen1 Mini (`ImageEncoding::BmpRotated90`):** Uses 17-byte feature reports, 1-based key indices in `02 01`, and bottom-up 24-bit BMP mapped with `src_x = w - 1 - out_row`, `src_y = out_col`.
3. Add default pages/dials in `crates/keel-core/src/config.rs` (`builtin_deck_config`).
4. Render and visually inspect an offline preview before pushing to hardware:
   ```bash
   cargo run -- preview --device <slug> --out /tmp/preview.png
   ```
5. Add input-decoding and packet-framing tests in `crates/keel-streamdeck/src/protocol.rs`.

## Validation checklist

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
```

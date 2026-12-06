# Hardware Protocols

All protocol code in `keel` is clean-room MIT Rust derived from public USB HID specifications and wire observations. No flash-write or onboard-profile-save opcodes are implemented.

## 1. Corsair Bragi v1.5 (Volatile RGB)

- **Tested hardware:** Corsair Galleon 100 SD (`1b1c:2b0c`, firmware `2.3.88`, 146 LEDs, 128-byte packet size)
- **Discovery:** `/sys/class/hidraw/*` matching `HID_ID=0003:00001B1C:00002B0C` whose `report_descriptor` starts with `06 42 ff 09 01` (Usage Page `0xFF42`, Usage `0x01`).

### Packet framing
- **Host → Device (129 bytes via `write`):**
  - `[0]` = `0x00` (Linux hidraw unnumbered report ID)
  - `[1]` = `0x00`
  - `[2]` = `0x01` (host → device direction)
  - `[3]` = `sid` (session ID, `0x00` before session start)
  - `[4]` = `cmd`
  - `[5..129]` = payload (124 bytes, zero-padded)
- **Device → Host (128 bytes via `read`):**
  - `[3]` = echoed `cmd`
  - `[4]` = status (`0x00` = OK, `0x06` = idle session expired)
  - `[5..]` = reply payload

### Opcodes used
| Opcode | Name | Payload | Notes |
| --- | --- | --- | --- |
| `0x1b` | `CMD_SESSION` | Start: `[0x01, rand4[0..4], 0x00]` → `reply[9] = sid`<br>Stop: `[0x02, 0, 0, 0, 0, sid]` | Required before host writes |
| `0x02` | `CMD_READ_PROPERTY` | `[0x13]` | Firmware version at `reply[5..8]` (`major.minor.patch`) |
| `0x01` | `CMD_WRITE_PROPERTY` | `[0x03, 0x00, mode, 0, 0, 0]` | `mode = 1` onboard hardware, `mode = 2` volatile host |
| `0x0d` | `CMD_OPEN_FILE` | `[0x00, 0x22, 0x00]` | Opens volatile live LED file `0x0022` on buffer `0` |
| `0x05` | `CMD_CLOSE_BUFFER` | `[0x01, 0x00]` | Unbinds buffer `0` before restoring `mode 1` |
| `0x06` | `CMD_WRITE_BEGIN` | `[0x00, len_u32le, frame[0..119]]` | First chunk of live LED frame |
| `0x07` | `CMD_WRITE_CONTINUE` | `[0x00, frame[offset..+123]]` | Continuation chunks |

### Frame layout & quirks
- **Galleon 100 SD frame (440 bytes → 4 reports: 119 + 123 + 123 + 75):** `[0x12, 0x00]` header followed by 146 interleaved `(R, G, B)` triplets. Keys `0x04..=0x52` match USB HID Usage IDs; modifiers occupy `0x68..=0x75`; top lightbar occupies `0x76..145`.
- **Idle session expiry (`status 0x06`):** Firmware expires an idle Bragi session after ~60 s while keeping the last static frame lit. Both `write_frame()` and `release()` transparently open a fresh session when `0x06` is returned.
- **Web Hub coexistence:** Any unsolicited IN reply on the vendor `hidraw` fd indicates another host (e.g., Corsair Web Hub over Chrome WebHID). `keel` drops local host state and backs off for 60 s without writing teardown packets over the other host's session.

## 2. Corsair Bragi `MI_02` Key Bridge

- **Discovery:** Vendor event endpoint `06 42 ff 09 02` (`0xFF42/0x02`) paired with the same USB parent's standard keyboard endpoint `05 01 09 06` (`0x01/0x06`, `MI_00`).
- **Why it exists:** While Bragi is in `mode 2` (`HOST_CONTROLLED`), Corsair firmware suppresses keys that have onboard Web Hub remaps (e.g., macOS Command/Option swap) from standard USB HID `MI_00` and reports them exclusively as raw physical key bitmaps on `MI_02`.
- **`MI_02` report (64 bytes):** `[0..3] = 00 00 00`, `[3] = 0x02`, `[4..64]` = 60-byte key field where key `idx` is bit `idx & 7` of `report[4 + (idx >> 3)]`.
  - Modifier indices (`report[17]`): `0x69` LCtrl, `0x6a` LShift, `0x6b` LAlt (`0x08`), `0x6c` LMeta (`0x10`), `0x6d` RCtrl, `0x6e` RShift, `0x6f` RAlt, `0x70` RMeta.
  - **Pulse-vs-bitmap quirk (Galleon 100 SD fw `2.3.88`):** `MI_02` is **not** a cumulative held-key bitmap on Galleon `2.3.88` — each key press emits a single-bit pulse for only the newly pressed key, and each key release emits an all-zeroes payload (`00 00 00 02 00 ...`). `keel-bragi` correlates `MI_02` all-zeroes releases against standard HID releases on `MI_00` (both NKRO `Report ID 0x01` and 6KRO/BIOS array `Report ID 0x08`, plus Consumer Control `0x02`) with a 4 ms USB-ordering grace window so held suppressed modifiers stay active across repeated chords (`Cmd+Tab+Tab`, `Cmd+=+=`, `Cmd+Shift+Tab`, `Alt+Left`) while still releasing immediately on lift (and also supporting cumulative-bitmap Bragi firmware).
- **Double-emission guard & unified `xkb_state`:** `keel` observes both modifier bits and standard key usages (`0x04..=0x65`) on `MI_00` (`Report ID 0x01` and `0x08`) and only emits a configured remap to `/dev/uinput` when `MI_00` did not already report that key active. Because Wayland/Hyprland tracks `xkb_state` per keyboard device, `keel` also grabs the Bragi keyboard's `evdev` node (`EVIOCGRAB`, waiting briefly for any held key to release first) while `mode 2` + `host_key_remaps` are active and forwards normal keystrokes to the same `Keel Virtual Keyboard` `uinput` device so held bridged modifiers share one unified `xkb_state`.

## 3. USB HID LampArray (Usage Page `0x59`)

- **Tested hardware:** Corsair Galleon 100 SD Dial Rings (`1b1c:2b18`, USB interface `3`, 2 lamps, `min_update_interval_us = 20_000`)
- **Transport:** Direct Linux `usbdevfs` ioctls (`USBDEVFS_CLAIMINTERFACE`, `USBDEVFS_CONTROL`, `USBDEVFS_RELEASEINTERFACE`) on `/dev/bus/usb/BBB/DDD`, because Linux `usbhid` ignores feature-report-only LampArray interfaces.
- **Dynamic Report ID discovery:** `GET_DESCRIPTOR` (`bmRequestType=0x81`, `bRequest=0x06`, `wValue=0x2200`, `wIndex=iface`) parses Usage Page `0x59` usages `0x02` (Attributes), `0x50` (MultiUpdate), `0x60` (RangeUpdate), and `0x70` (Control).
- **Feature reports (`GET_REPORT` `0xa1/0x01`, `SET_REPORT` `0x21/0x09`, `wValue = 0x0300 | rid`):**
  - **Attributes (23 B):** `[rid, lamp_count u16le, width/height/depth/kind u32le × 4, min_update_interval_us u32le]`
  - **Control (2 B):** `[rid, autonomous]` (`0` = volatile host control, `1` = autonomous hardware)
  - **MultiUpdate (51 B, ≤ 8 lamps/report):** `[rid, count (1..=8), flags (0x01 on final report), 8×u16le LampId, 8×[R, G, B, 0xff]]`

## 4. Stream Deck Gen1 Mini & Gen2

- **Discovery:** `/sys/class/hidraw/*` matching known VID:PID (`1b1c:2b18`, `0fd9:0084`, `0fd9:0063`, `0fd9:0090`, `0fd9:00b3`) with `HID_PHYS` ending in `/input0`.

### Feature reports (`HIDIOCSFEATURE`)
| Generation | Size | Keep-alive | Brightness | Reset |
| --- | --- | --- | --- | --- |
| **Gen2** (Galleon, SD+) | 32 B | `03 27` (Galleon every 500 ms) | `03 08 <0..=100>` | `03 02` |
| **Gen1 Mini** (`0fd9:0063`) | 17 B | n/a | `05 55 aa d1 01 <0..=100>` | `0b 63` |

### Output reports (1024 B via `write`, zero-padded)
- **Gen2 Key JPEG (`02 07`):** `02 07 <key u8> <is_last u8> <len u16le> <part u16le> <data ≤ 1016 B>`
- **Gen2 Screen/Touchstrip JPEG (`02 0c`):** `02 0c <x u16le> <y u16le> <w u16le> <h u16le> <is_last u8> <part u16le> <len u16le> 00 <data ≤ 1008 B>`
- **Gen1 Mini Key BMP (`02 01`):** `02 01 <part u8> 00 <is_last u8> <key+1 u8> <10 zero bytes> <data ≤ 1008 B>`

### Hardware quirks
- **JPEG chroma subsampling:** Hardware decoders expect baseline 4:2:0 JPEG (`jpeg-encoder` uses 4:2:0 at quality `< 90`; `keel` uses quality `88`).
- **Galleon 100 SD:** Requires `double_flush = true` (writing each key/screen packet sequence twice consecutively to latch) and `500 ms` keep-alives (reverts to onboard screen automatically when keep-alives stop, so no reset report is sent on exit).
- **Stream Deck Mini v1:** Uses 1-based key indices in `02 01` and expects a 24-bit bottom-up BMP mapped with `src_x = w - 1 - out_row`, `src_y = out_col` so text renders upright and left-to-right.

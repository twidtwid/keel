# Contributing to keel

Thanks for your interest in contributing to `keel`!

## Clean-room MIT policy

`keel` is clean-room **MIT-licensed** Rust. Please do not copy code from GPL/LGPL projects (such as OpenRGB or GalleonCore). Protocol constants and USB HID report layouts must be documented from public HID specifications or clean wire observations.

## Safety invariant (strictly volatile RGB)

`keel` must **never** write to keyboard flash, onboard hardware profiles, or firmware storage. All lighting updates must remain strictly volatile RAM frames, and devices must always restore onboard lighting (`mode 1`) on exit, `SIGINT`/`SIGTERM`, or when Corsair Web Hub opens the device.

## Adding hardware support

### Corsair Bragi keyboards
1. Add a `BragiProfile` entry in `crates/keel-bragi/src/profile.rs` (VID/PID, LED count, packet size, layout).
2. Add or extend key indices and 2D coordinates in `crates/keel-bragi/src/keymap.rs`.
3. Add the VID/PID rule to `packaging/70-keel.rules`.
4. Add unit tests covering frame encoding and key resolution.

### Stream Deck devices
1. Add a `DeckSpec` entry in `crates/keel-streamdeck/src/spec.rs`.
2. Add protocol framing/input tests in `crates/keel-streamdeck/src/protocol.rs`.
3. Verify tile and screen layouts offline with:
   ```bash
   cargo run -- preview --device <slug> --out /tmp/preview.png
   ```

## Before opening a pull request

Run the full check suite (matching CI):

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

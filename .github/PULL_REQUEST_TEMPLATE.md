## Summary
Brief description of the change and why it's needed.

## Safety & policy checklist
- [ ] Clean-room MIT code only (no GPL/LGPL code copied)
- [ ] Strictly volatile RGB only (no flash-write or onboard-profile-save opcodes)
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test --workspace` passes

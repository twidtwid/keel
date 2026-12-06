# Security Policy

## Hardware & permission model

- `keel` runs strictly as an unprivileged user systemd service (`keel.service`), never as `root`.
- Hardware access is scoped to specific USB VID/PIDs and `/dev/uinput` via `TAG+="uaccess"` in `packaging/70-keel.rules`, granting access only to the active local desktop session.
- The local IPC socket lives in `$XDG_RUNTIME_DIR/keel.sock` (`0700` user runtime directory).
- Keyboard RGB frames are strictly volatile—no flash-write or firmware-update commands exist in `keel`.

## Reporting a vulnerability

Please do **not** open a public issue for security vulnerabilities. Instead, use GitHub's private Security Advisory flow ("Report a vulnerability" in the repository's Security tab) with:

- A clear description of the issue and affected component
- Steps to reproduce or proof of concept
- Any suggested mitigation

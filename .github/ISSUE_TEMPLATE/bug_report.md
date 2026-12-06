---
name: Bug report
about: Report a bug in keel
title: "[bug] "
labels: bug
---

## Summary
A concise description of what happened and what you expected.

## Environment
- Architecture (`uname -m`):
- Omarchy version (`omarchy version`):
- `keel --version`:
- Connected hardware (`lsusb | grep -iE 'corsair|elgato|1b1c|0fd9'`):

## Diagnostics
Please attach the output of (feel free to redact `"serial"`):
```bash
keel status --json
journalctl --user -u keel.service -n 50 --no-pager
```

## Steps to reproduce
1.
2.
3.

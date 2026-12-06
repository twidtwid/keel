---
name: Device support request
about: Request support for a Corsair Bragi keyboard, LampArray peripheral, or Stream Deck model
title: "[device] "
labels: enhancement, hardware
---

## Device details
- Manufacturer & model:
- USB VID:PID (`lsusb`):
- Firmware version (if known):
- Layout / key count / dials / display resolution:

## HID interfaces
Output of:
```bash
for d in /sys/class/hidraw/hidraw*; do
  echo "=== $(basename "$d") ==="
  cat "$d/device/uevent" | grep -E 'HID_ID|HID_NAME|HID_PHYS'
done
```

## Notes
Any quirks (onboard remaps, keep-alive requirements, rotated tiles, etc.):

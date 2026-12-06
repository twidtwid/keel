use crate::profile::PROFILES;
use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Usage Page 0xFF42, Usage 0x02: Corsair Bragi vendor key-event bitmap endpoint.
const EVENT_DESC_PREFIX: &[u8] = &[0x06, 0x42, 0xff, 0x09, 0x02];
/// Usage Page 0x01, Usage 0x06: Standard USB HID keyboard endpoint (read-only observer).
const KBD_DESC_PREFIX: &[u8] = &[0x05, 0x01, 0x09, 0x06];

// Verified Corsair Bragi physical modifier indices (byte 17 = indices 104..111, byte 18 = 112..119).
pub const BRAGI_KEY_LEFT_CTRL: u8 = 0x69;
pub const BRAGI_KEY_LEFT_SHIFT: u8 = 0x6a;
pub const BRAGI_KEY_LEFT_ALT: u8 = 0x6b;
pub const BRAGI_KEY_LEFT_META: u8 = 0x6c;
pub const BRAGI_KEY_RIGHT_CTRL: u8 = 0x6d;
pub const BRAGI_KEY_RIGHT_SHIFT: u8 = 0x6e;
pub const BRAGI_KEY_RIGHT_ALT: u8 = 0x6f;
pub const BRAGI_KEY_RIGHT_META: u8 = 0x70;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BragiKeyEvent {
    pub index: u8,
    pub pressed: bool,
}

/// Map a human-readable physical key name to its Corsair Bragi bitmap index.
#[must_use]
pub fn parse_bragi_physical_key(name: &str) -> Option<u8> {
    let key = name.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    match key.as_str() {
        "left-ctrl" | "lctrl" => Some(BRAGI_KEY_LEFT_CTRL),
        "left-shift" | "lshift" => Some(BRAGI_KEY_LEFT_SHIFT),
        "left-alt" | "lalt" | "left-option" => Some(BRAGI_KEY_LEFT_ALT),
        "left-meta" | "left-win" | "left-super" | "left-cmd" | "lwin" | "lmeta" => {
            Some(BRAGI_KEY_LEFT_META)
        }
        "right-ctrl" | "rctrl" => Some(BRAGI_KEY_RIGHT_CTRL),
        "right-shift" | "rshift" => Some(BRAGI_KEY_RIGHT_SHIFT),
        "right-alt" | "ralt" | "right-option" => Some(BRAGI_KEY_RIGHT_ALT),
        "right-meta" | "right-win" | "right-super" | "right-cmd" | "rwin" | "rmeta" => {
            Some(BRAGI_KEY_RIGHT_META)
        }
        _ => crate::keymap::resolve_key_led(&key, 255)
            .ok()
            .and_then(|i| u8::try_from(i).ok()),
    }
}

/// Returns the standard USB HID modifier bit (`report[1]` on `hidraw10`) corresponding
/// to a Bragi physical modifier key, if any.
#[must_use]
pub const fn standard_hid_modifier_bit(bragi_index: u8) -> Option<u8> {
    match bragi_index {
        BRAGI_KEY_LEFT_CTRL => Some(0x01),
        BRAGI_KEY_LEFT_SHIFT => Some(0x02),
        BRAGI_KEY_LEFT_ALT => Some(0x04),
        BRAGI_KEY_LEFT_META => Some(0x08),
        BRAGI_KEY_RIGHT_CTRL => Some(0x10),
        BRAGI_KEY_RIGHT_SHIFT => Some(0x20),
        BRAGI_KEY_RIGHT_ALT => Some(0x40),
        BRAGI_KEY_RIGHT_META => Some(0x80),
        _ => None,
    }
}

/// Pure stateful decoder for 64-byte Corsair Bragi MI_02 key-event bitmaps (`report[3] == 0x02`).
#[derive(Debug)]
pub struct BragiBitmapTracker {
    prev: [u8; 60],
}

impl Default for BragiBitmapTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl BragiBitmapTracker {
    #[must_use]
    pub fn new() -> Self {
        Self { prev: [0u8; 60] }
    }

    pub fn reset(&mut self) {
        self.prev.fill(0);
    }

    /// Decode a single 64-byte Bragi MI_02 report (`00 00 00 02 <60-byte bitmap>`).
    pub fn decode(&mut self, report: &[u8]) -> Vec<BragiKeyEvent> {
        let mut events = Vec::new();
        if report.len() < 64 || report[3] != 0x02 {
            return events;
        }
        let bitmap = &report[4..64];
        for (byte_idx, (&cur, prev)) in bitmap.iter().zip(self.prev.iter_mut()).enumerate() {
            let diff = cur ^ *prev;
            if diff == 0 {
                continue;
            }
            for bit in 0..8u8 {
                let mask = 1u8 << bit;
                if (diff & mask) != 0 {
                    let index = (byte_idx as u16) * 8 + u16::from(bit);
                    if let Ok(index) = u8::try_from(index) {
                        events.push(BragiKeyEvent {
                            index,
                            pressed: (cur & mask) != 0,
                        });
                    }
                }
            }
            *prev = cur;
        }
        events
    }
}

/// Non-blocking Linux hidraw reader for Corsair Bragi MI_02 vendor key events (`0xFF42/0x02`),
/// paired with a read-only observer on standard HID keyboard `MI_00` (`0x01/0x06`) so we
/// only synthesize keys that firmware actually suppressed from standard USB HID in `mode 2`.
pub struct BragiKeySource {
    event_file: File,
    kbd_observer: Option<File>,
    last_std_modifiers: u8,
    tracker: BragiBitmapTracker,
}

impl BragiKeySource {
    pub fn discover_first() -> Option<Self> {
        let entries = fs::read_dir("/sys/class/hidraw").ok()?;
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();

        let mut event_match: Option<(PathBuf, Option<PathBuf>)> = None;
        let mut kbd_candidates: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();

        for name in names {
            let sys = Path::new("/sys/class/hidraw").join(&name).join("device");
            let Ok(uevent) = fs::read_to_string(sys.join("uevent")) else {
                continue;
            };
            let matches_profile = PROFILES.iter().any(|p| {
                let needle = format!("HID_ID=0003:{:08X}:{:08X}", p.vid, p.pid);
                uevent.lines().any(|l| l.eq_ignore_ascii_case(&needle))
            });
            if !matches_profile {
                continue;
            }
            let Ok(desc) = fs::read(sys.join("report_descriptor")) else {
                continue;
            };
            // USB parent device path (`../..` from hid device) ensures MI_02 and MI_00
            // belong to the same physical keyboard even when multiple keyboards exist.
            let usb_parent = fs::canonicalize(sys.join("../..")).ok();
            let dev_path = PathBuf::from("/dev").join(&name);
            if desc.starts_with(EVENT_DESC_PREFIX) && event_match.is_none() {
                event_match = Some((dev_path, usb_parent));
            } else if desc.starts_with(KBD_DESC_PREFIX) {
                kbd_candidates.push((dev_path, usb_parent));
            }
        }

        let (event_path, event_parent) = event_match?;
        let kbd_path = kbd_candidates
            .iter()
            .find(|(_, parent)| event_parent.is_some() && *parent == event_parent)
            .or_else(|| kbd_candidates.first())
            .map(|(p, _)| p.clone());
        match Self::open(&event_path, kbd_path.as_deref()) {
            Ok(src) => Some(src),
            Err(err) => {
                eprintln!(
                    "keel-bragi: skipping key event source {}: {err}",
                    event_path.display()
                );
                None
            }
        }
    }

    pub fn open(event_path: &Path, kbd_path: Option<&Path>) -> Result<Self> {
        let event_file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(event_path)
            .with_context(|| format!("failed to open {}", event_path.display()))?;
        let kbd_observer = kbd_path.and_then(|p| {
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(p)
                .ok()
        });
        Ok(Self {
            event_file,
            kbd_observer,
            last_std_modifiers: 0,
            tracker: BragiBitmapTracker::new(),
        })
    }

    #[must_use]
    pub fn fd(&self) -> RawFd {
        self.event_file.as_raw_fd()
    }

    pub fn reset(&mut self) {
        self.tracker.reset();
        self.drain();
    }

    pub fn drain(&mut self) {
        let mut buf = [0u8; 128];
        for _ in 0..128 {
            if self.event_file.read(&mut buf).unwrap_or(0) == 0 {
                break;
            }
        }
        self.poll_std_modifiers();
    }

    /// Refresh the latest standard HID modifier mask observed on `MI_00` (`hidraw10`).
    pub fn poll_std_modifiers(&mut self) -> u8 {
        if let Some(kbd) = &mut self.kbd_observer {
            let mut buf = [0u8; 64];
            for _ in 0..128 {
                match kbd.read(&mut buf) {
                    Ok(n) if n >= 2 && buf[0] == 0x01 => {
                        self.last_std_modifiers = buf[1];
                    }
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        }
        self.last_std_modifiers
    }

    /// Returns `true` if the standard USB keyboard endpoint (`hidraw10`) already has
    /// this modifier active (meaning Corsair firmware did NOT suppress it).
    #[must_use]
    pub fn std_hid_already_has(&self, bragi_index: u8) -> bool {
        standard_hid_modifier_bit(bragi_index)
            .is_some_and(|bit| (self.last_std_modifiers & bit) != 0)
    }

    pub fn read_events(&mut self) -> Result<Vec<BragiKeyEvent>> {
        self.poll_std_modifiers();
        let mut out = Vec::new();
        let mut buf = [0u8; 128];
        for _ in 0..64 {
            match self.event_file.read(&mut buf) {
                Ok(n) if n >= 64 => out.extend(self.tracker.decode(&buf[..n])),
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e).context("Bragi key event hidraw read failed"),
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_galleon_alt_and_win_bitmap_events() {
        let mut tracker = BragiBitmapTracker::new();

        // Observed Left Alt press on hidraw12: [(3, 0x02), (17, 0x08)]
        let mut rep = [0u8; 64];
        rep[3] = 0x02;
        rep[17] = 0x08;
        assert_eq!(
            tracker.decode(&rep),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: true
            }]
        );

        // Release Left Alt
        rep[17] = 0x00;
        assert_eq!(
            tracker.decode(&rep),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: false
            }]
        );

        // Observed Left Win press on hidraw12: [(3, 0x02), (17, 0x10)]
        rep[17] = 0x10;
        assert_eq!(
            tracker.decode(&rep),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_META,
                pressed: true
            }]
        );
    }
}

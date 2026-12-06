use crate::profile::PROFILES;
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Max time a `hidraw10` standard-HID release stays eligible to match a `hidraw12` all-zeroes release.
const STD_RELEASE_MATCH_WINDOW: Duration = Duration::from_millis(20);
/// Grace period when `hidraw12` all-zeroes arrives while standard keys are still held on `hidraw10`,
/// absorbing the rare case where `MI_02` beats `MI_00` by ~0.5–2 ms on the USB bus.
const PENDING_RELEASE_GRACE: Duration = Duration::from_millis(4);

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

/// Explicit signed correlation state between standard HID (`MI_00`) releases and
/// Bragi vendor (`MI_02`) all-zeroes release reports.
///
/// Guarantees by construction:
/// - `MI_00` and `MI_02` can never simultaneously be "ahead" of each other.
/// - Each deferred `MI_02` release carries its own individual 4 ms USB-ordering deadline.
/// - `StdAhead` timestamps are pruned on every push and match (bounded memory).
#[derive(Debug)]
enum ReleaseCorrelation {
    Balanced,
    StdAhead { releases: VecDeque<Instant> },
    BragiAhead { deadlines: VecDeque<Instant> },
}

/// Pure stateful decoder for 64-byte Corsair Bragi MI_02 key-event reports (`report[3] == 0x02`),
/// correlated with standard HID NKRO/6KRO reports from MI_00 (`hidraw10`).
///
/// Corsair Bragi v1.5 firmware (e.g. Galleon 100 SD fw 2.3.88) emits single-key pulse reports on
/// `MI_02`: each physical key press sets only the newly pressed key's bit, and each physical key
/// release sends an all-zeroes report (`00 00 00 02 00 ...`). Older/other Bragi firmware variants
/// may emit a cumulative held-key bitmap instead. Correlating `MI_02` with `MI_00` standard-key
/// releases handles both firmware styles accurately so held remapped modifiers (`Cmd`, `Alt`)
/// remain active across repeated chorded keypresses (`Cmd+Tab+Tab`, `Cmd+=+=`, `Cmd+Shift+Tab`).
#[derive(Debug)]
pub struct BragiBitmapTracker {
    prev_bragi: [u8; 60],
    prev_std: [u8; 17],
    prev_consumer: [u8; 2],
    suppressed_held: Vec<u8>,
    correlation: ReleaseCorrelation,
}

impl Default for BragiBitmapTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl BragiBitmapTracker {
    #[must_use]
    pub fn new() -> Self {
        Self {
            prev_bragi: [0u8; 60],
            prev_std: [0u8; 17],
            prev_consumer: [0u8; 2],
            suppressed_held: Vec::new(),
            correlation: ReleaseCorrelation::Balanced,
        }
    }

    pub fn reset(&mut self) {
        self.prev_bragi.fill(0);
        self.prev_std.fill(0);
        self.prev_consumer.fill(0);
        self.suppressed_held.clear();
        self.correlation = ReleaseCorrelation::Balanced;
    }

    /// Feed a raw report read from the standard USB HID keyboard endpoint (`MI_00`, `hidraw10`).
    /// Tracks active modifiers, total held standard keys, and standard key releases across
    /// NKRO (`Report ID 0x01`), 6KRO/BIOS array (`Report ID 0x08`), and Consumer Control (`0x02`).
    pub fn feed_std_hid_report(&mut self, report: &[u8], now: Instant) {
        if report.len() >= 2 && report[0] == 0x01 {
            // Report ID 0x01: 1-byte modifier mask + up to 16-byte NKRO key bitmap.
            let mut next = [0u8; 17];
            let slice = &report[1..report.len().min(18)];
            next[..slice.len()].copy_from_slice(slice);
            self.apply_std_bitmap(&next, now);
        } else if report.len() >= 3 && report[0] == 0x08 {
            // Report ID 0x08: 1-byte modifier mask + keycode array (6KRO / BIOS compatibility mode).
            let mut next = [0u8; 17];
            next[0] = report[1];
            for &usage in &report[2..] {
                if (0x04..=0x73).contains(&usage) {
                    next[1 + usize::from(usage / 8)] |= 1u8 << (usage % 8);
                } else if (0x87..=0x8e).contains(&usage) {
                    next[16] |= 1u8 << (usage - 0x87);
                }
            }
            self.apply_std_bitmap(&next, now);
        } else if report.len() >= 3 && report[0] == 0x02 {
            // Report ID 0x02: 16-bit Consumer Control usage.
            let cur = [report[1], report[2]];
            if self.prev_consumer != [0, 0] && cur == [0, 0] {
                self.record_std_release(now);
            }
            self.prev_consumer = cur;
        }
    }

    fn apply_std_bitmap(&mut self, next: &[u8; 17], now: Instant) {
        let mut released = 0u32;
        for (prev, &cur) in self.prev_std.iter_mut().zip(next.iter()) {
            released += (*prev & !cur).count_ones();
            *prev = cur;
        }
        for _ in 0..released {
            self.record_std_release(now);
        }
    }

    fn record_std_release(&mut self, now: Instant) {
        match &mut self.correlation {
            ReleaseCorrelation::BragiAhead { deadlines } => {
                // A slightly-early MI_02 all-zeroes report was actually this standard key lifting.
                deadlines.pop_front();
                if deadlines.is_empty() {
                    self.correlation = ReleaseCorrelation::Balanced;
                }
            }
            ReleaseCorrelation::Balanced => {
                let mut releases = VecDeque::with_capacity(4);
                releases.push_back(now);
                self.correlation = ReleaseCorrelation::StdAhead { releases };
            }
            ReleaseCorrelation::StdAhead { releases } => {
                prune_std_queue(releases, now);
                releases.push_back(now);
            }
        }
    }

    fn clamp_bragi_ahead(&mut self) {
        if let ReleaseCorrelation::BragiAhead { deadlines } = &mut self.correlation {
            deadlines.truncate(self.suppressed_held.len());
            if deadlines.is_empty() {
                self.correlation = ReleaseCorrelation::Balanced;
            }
        }
    }

    /// Number of standard keys (including modifiers) currently held on `MI_00`.
    #[must_use]
    pub fn std_held_count(&self) -> u32 {
        let kbd: u32 = self.prev_std.iter().map(|b| b.count_ones()).sum();
        kbd + u32::from(self.prev_consumer != [0, 0])
    }

    /// Returns `true` if `MI_00` (`hidraw10`) already has this key or modifier active
    /// (meaning Corsair firmware did NOT suppress it from standard USB HID).
    #[must_use]
    pub fn std_hid_already_has(&self, bragi_index: u8) -> bool {
        if let Some(bit) = standard_hid_modifier_bit(bragi_index) {
            return (self.prev_std[0] & bit) != 0;
        }
        if (0x04..=0x65).contains(&bragi_index) {
            let byte_idx = 1 + usize::from(bragi_index / 8);
            let mask = 1u8 << (bragi_index % 8);
            return (self.prev_std[byte_idx] & mask) != 0;
        }
        false
    }

    /// Next deadline at which a deferred suppressed-key release should flush, if any.
    #[must_use]
    pub fn next_deadline(&self) -> Option<Instant> {
        match &self.correlation {
            ReleaseCorrelation::BragiAhead { deadlines } => deadlines.front().copied(),
            ReleaseCorrelation::Balanced | ReleaseCorrelation::StdAhead { .. } => None,
        }
    }

    /// Flush any deferred suppressed-key releases whose individual 4 ms grace window has
    /// elapsed without a matching standard-HID release on `MI_00`.
    pub fn flush_pending_releases(&mut self, now: Instant) -> Vec<BragiKeyEvent> {
        let mut out = Vec::new();
        let become_balanced = match &mut self.correlation {
            ReleaseCorrelation::BragiAhead { deadlines } => {
                while deadlines.front().is_some_and(|&d| now >= d) {
                    deadlines.pop_front();
                    if let Some(index) = self.suppressed_held.pop() {
                        out.push(BragiKeyEvent {
                            index,
                            pressed: false,
                        });
                    }
                }
                deadlines.is_empty()
            }
            ReleaseCorrelation::Balanced | ReleaseCorrelation::StdAhead { .. } => false,
        };
        if become_balanced {
            self.correlation = ReleaseCorrelation::Balanced;
        }
        out
    }

    /// Decode a single 64-byte Bragi MI_02 report (`00 00 00 02 <60-byte payload>`) into
    /// press/release transitions for suppressed remapped keys.
    pub fn decode_remapped<F>(
        &mut self,
        report: &[u8],
        is_remapped: F,
        now: Instant,
    ) -> Vec<BragiKeyEvent>
    where
        F: Fn(u8) -> bool,
    {
        let mut out = Vec::new();
        if report.len() < 64 || report[3] != 0x02 {
            return out;
        }
        let bitmap = &report[4..64];
        let mut newly_set = Vec::new();
        let mut cleared = Vec::new();
        let mut any_set = false;

        for (byte_idx, (&cur, prev)) in bitmap.iter().zip(self.prev_bragi.iter_mut()).enumerate() {
            if cur != 0 {
                any_set = true;
            }
            let added = cur & !*prev;
            let removed = !cur & *prev;
            if added != 0 || removed != 0 {
                for bit in 0..8u8 {
                    let mask = 1u8 << bit;
                    let index = (byte_idx as u16) * 8 + u16::from(bit);
                    let Ok(index) = u8::try_from(index) else {
                        continue;
                    };
                    if (added & mask) != 0 {
                        newly_set.push(index);
                    } else if (removed & mask) != 0 {
                        cleared.push(index);
                    }
                }
            }
            *prev = cur;
        }

        if !newly_set.is_empty() {
            // Press report (single-key pulse on Galleon 2.3.88, or new key added to cumulative
            // bitmap). Never release unrelated held suppressed modifiers on a press report.
            for index in newly_set {
                if !is_remapped(index) || self.std_hid_already_has(index) {
                    continue;
                }
                if self.suppressed_held.contains(&index) {
                    // Rapid lift + re-press within the 4 ms grace window: consume the pending
                    // release for this key and emit clean release -> press instead of dropping it.
                    let consumed = match &mut self.correlation {
                        ReleaseCorrelation::BragiAhead { deadlines } => {
                            let popped = deadlines.pop_front().is_some();
                            if deadlines.is_empty() {
                                self.correlation = ReleaseCorrelation::Balanced;
                            }
                            popped
                        }
                        ReleaseCorrelation::Balanced | ReleaseCorrelation::StdAhead { .. } => false,
                    };
                    if consumed {
                        out.push(BragiKeyEvent {
                            index,
                            pressed: false,
                        });
                        out.push(BragiKeyEvent {
                            index,
                            pressed: true,
                        });
                    }
                } else {
                    self.suppressed_held.push(index);
                    out.push(BragiKeyEvent {
                        index,
                        pressed: true,
                    });
                }
            }
            return out;
        }

        // Release report (zero newly-set bits).
        if any_set {
            // Cumulative-bitmap firmware where other keys remained set while specific bit(s) cleared.
            for index in cleared {
                if let Some(pos) = self.suppressed_held.iter().position(|&k| k == index) {
                    self.suppressed_held.remove(pos);
                    out.push(BragiKeyEvent {
                        index,
                        pressed: false,
                    });
                }
            }
            self.clamp_bragi_ahead();
            return out;
        }

        // All-zeroes release report (Galleon 2.3.88 sends this for EVERY physical key release,
        // and cumulative-bitmap firmware sends it when the final held key lifts).
        let matched_std = match &mut self.correlation {
            ReleaseCorrelation::StdAhead { releases } => {
                prune_std_queue(releases, now);
                let matched = releases.pop_front().is_some();
                if releases.is_empty() {
                    self.correlation = ReleaseCorrelation::Balanced;
                }
                matched
            }
            ReleaseCorrelation::Balanced | ReleaseCorrelation::BragiAhead { .. } => false,
        };
        if matched_std {
            // Matched a standard-HID key release on MI_00 -> suppressed modifier(s) stay down.
            return out;
        }

        if !self.suppressed_held.is_empty() {
            if self.std_held_count() == 0 {
                // No standard keys are held on MI_00, so this release is unambiguously our
                // suppressed remapped key lifting — emit immediately with zero latency.
                if let Some(index) = self.suppressed_held.pop() {
                    out.push(BragiKeyEvent {
                        index,
                        pressed: false,
                    });
                    self.clamp_bragi_ahead();
                }
            } else {
                // A standard key is still marked held on MI_00; enqueue an individual 4 ms grace
                // deadline in case MI_02 arrived ~0.5–2 ms ahead of MI_00 on the USB bus.
                let deadline = now + PENDING_RELEASE_GRACE;
                match &mut self.correlation {
                    ReleaseCorrelation::BragiAhead { deadlines } => {
                        if deadlines.len() < self.suppressed_held.len() {
                            deadlines.push_back(deadline);
                        }
                    }
                    ReleaseCorrelation::Balanced | ReleaseCorrelation::StdAhead { .. } => {
                        let mut deadlines = VecDeque::with_capacity(2);
                        deadlines.push_back(deadline);
                        self.correlation = ReleaseCorrelation::BragiAhead { deadlines };
                    }
                }
            }
        }

        out
    }

    /// Raw single-packet bit-diff decoder (kept for diagnostics and backwards compatibility).
    pub fn decode(&mut self, report: &[u8]) -> Vec<BragiKeyEvent> {
        let mut events = Vec::new();
        if report.len() < 64 || report[3] != 0x02 {
            return events;
        }
        let bitmap = &report[4..64];
        for (byte_idx, (&cur, prev)) in bitmap.iter().zip(self.prev_bragi.iter_mut()).enumerate() {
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
/// accurately track suppressed remapped keys across multi-key chords in `mode 2`.
pub struct BragiKeySource {
    event_file: File,
    kbd_observer: Option<File>,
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
            tracker: BragiBitmapTracker::new(),
        })
    }

    #[must_use]
    pub fn fd(&self) -> RawFd {
        self.event_file.as_raw_fd()
    }

    #[must_use]
    pub fn kbd_fd(&self) -> Option<RawFd> {
        self.kbd_observer.as_ref().map(AsRawFd::as_raw_fd)
    }

    #[must_use]
    pub fn next_deadline(&self) -> Option<Instant> {
        self.tracker.next_deadline()
    }

    pub fn reset(&mut self) {
        self.drain();
        self.tracker.reset();
    }

    pub fn drain(&mut self) {
        let mut buf = [0u8; 128];
        for _ in 0..128 {
            if self.event_file.read(&mut buf).unwrap_or(0) == 0 {
                break;
            }
        }
        if let Some(kbd) = &mut self.kbd_observer {
            for _ in 0..128 {
                if kbd.read(&mut buf).unwrap_or(0) == 0 {
                    break;
                }
            }
        }
    }

    /// Non-blockingly drain standard HID keyboard reports from `MI_00` (`hidraw10`).
    pub fn poll_std_hid(&mut self, now: Instant) {
        if let Some(kbd) = &mut self.kbd_observer {
            let mut buf = [0u8; 64];
            for _ in 0..128 {
                match kbd.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => self.tracker.feed_std_hid_report(&buf[..n], now),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
    }

    /// Flush any deferred suppressed-key releases once their short USB race window expires.
    pub fn flush_pending_releases(&mut self, now: Instant) -> Vec<BragiKeyEvent> {
        self.poll_std_hid(now);
        self.tracker.flush_pending_releases(now)
    }

    /// Read pending `MI_02` packets and return press/release events for suppressed remapped keys.
    pub fn read_remapped_events<F>(
        &mut self,
        is_remapped: F,
        now: Instant,
    ) -> Result<Vec<BragiKeyEvent>>
    where
        F: Fn(u8) -> bool,
    {
        self.poll_std_hid(now);
        let mut out = Vec::new();
        let mut buf = [0u8; 128];
        for _ in 0..64 {
            match self.event_file.read(&mut buf) {
                Ok(n) if n >= 64 => {
                    out.extend(self.tracker.decode_remapped(&buf[..n], &is_remapped, now));
                }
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

    fn bragi_report(index: Option<u8>) -> [u8; 64] {
        let mut rep = [0u8; 64];
        rep[3] = 0x02;
        if let Some(idx) = index {
            rep[4 + usize::from(idx / 8)] |= 1u8 << (idx % 8);
        }
        rep
    }

    fn std_report(mods: u8, extra_byte: Option<(usize, u8)>) -> [u8; 18] {
        let mut rep = [0u8; 18];
        rep[0] = 0x01;
        rep[1] = mods;
        if let Some((byte_idx, mask)) = extra_byte {
            rep[byte_idx] |= mask;
        }
        rep
    }

    fn is_mac_remap(idx: u8) -> bool {
        idx == BRAGI_KEY_LEFT_ALT || idx == BRAGI_KEY_LEFT_META
    }

    #[test]
    fn decodes_galleon_alt_and_win_bitmap_events() {
        let mut tracker = BragiBitmapTracker::new();

        // Observed Left Alt press on hidraw12: [(3, 0x02), (17, 0x08)]
        let rep = bragi_report(Some(BRAGI_KEY_LEFT_ALT));
        assert_eq!(
            tracker.decode(&rep),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: true
            }]
        );

        // Release Left Alt
        let zero = bragi_report(None);
        assert_eq!(
            tracker.decode(&zero),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: false
            }]
        );

        // Observed Left Win press on hidraw12: [(3, 0x02), (17, 0x10)]
        let win = bragi_report(Some(BRAGI_KEY_LEFT_META));
        assert_eq!(
            tracker.decode(&win),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_META,
                pressed: true
            }]
        );
    }

    #[test]
    fn holds_command_across_repeated_tab_taps_on_galleon_pulse_firmware() {
        let mut tracker = BragiBitmapTracker::new();
        let t0 = Instant::now();

        // 1. Press & hold Command (physical left-alt = 0x6b, suppressed from hidraw10)
        assert_eq!(
            tracker.decode_remapped(&bragi_report(Some(BRAGI_KEY_LEFT_ALT)), is_mac_remap, t0),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: true
            }]
        );

        // 2. Tap Tab #1 while still holding Command: hidraw10 sets Tab, hidraw12 pulses ONLY Tab (0x2b)
        let t1 = t0 + Duration::from_millis(500);
        tracker.feed_std_hid_report(&std_report(0, Some((7, 0x08))), t1);
        assert!(
            tracker
                .decode_remapped(&bragi_report(Some(0x2b)), is_mac_remap, t1)
                .is_empty()
        );

        // 3. Release Tab #1: hidraw10 clears Tab, hidraw12 sends all-zeroes -> Command MUST stay held!
        let t2 = t1 + Duration::from_millis(100);
        tracker.feed_std_hid_report(&std_report(0, None), t2);
        assert!(
            tracker
                .decode_remapped(&bragi_report(None), is_mac_remap, t2)
                .is_empty()
        );

        // 4. Tap Tab #2 while still holding Command
        let t3 = t2 + Duration::from_millis(400);
        tracker.feed_std_hid_report(&std_report(0, Some((7, 0x08))), t3);
        assert!(
            tracker
                .decode_remapped(&bragi_report(Some(0x2b)), is_mac_remap, t3)
                .is_empty()
        );
        let t4 = t3 + Duration::from_millis(100);
        tracker.feed_std_hid_report(&std_report(0, None), t4);
        assert!(
            tracker
                .decode_remapped(&bragi_report(None), is_mac_remap, t4)
                .is_empty()
        );

        // 5. Release Command: hidraw10 unchanged, hidraw12 sends all-zeroes -> immediate release!
        let t5 = t4 + Duration::from_millis(300);
        assert_eq!(
            tracker.decode_remapped(&bragi_report(None), is_mac_remap, t5),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: false
            }]
        );
        assert!(tracker.next_deadline().is_none());
    }

    #[test]
    fn cancels_deferred_release_when_hidraw12_beats_hidraw10_by_1ms() {
        let mut tracker = BragiBitmapTracker::new();
        let t0 = Instant::now();

        // Hold Command + Tab
        assert_eq!(
            tracker.decode_remapped(&bragi_report(Some(BRAGI_KEY_LEFT_ALT)), is_mac_remap, t0),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: true
            }]
        );
        let t1 = t0 + Duration::from_millis(100);
        tracker.feed_std_hid_report(&std_report(0, Some((7, 0x08))), t1);
        assert!(
            tracker
                .decode_remapped(&bragi_report(Some(0x2b)), is_mac_remap, t1)
                .is_empty()
        );

        // Tab released, but hidraw12 all-zeroes arrives 1ms BEFORE hidraw10 clears Tab!
        let t2 = t1 + Duration::from_millis(80);
        assert!(
            tracker
                .decode_remapped(&bragi_report(None), is_mac_remap, t2)
                .is_empty()
        );
        assert!(tracker.next_deadline().is_some());

        // 1ms later hidraw10 clears Tab -> cancels pending Command release!
        let t3 = t2 + Duration::from_millis(1);
        tracker.feed_std_hid_report(&std_report(0, None), t3);
        assert!(tracker.next_deadline().is_none());
        assert!(
            tracker
                .flush_pending_releases(t3 + Duration::from_millis(10))
                .is_empty()
        );

        // Now user actually lifts Command -> releases immediately
        let t4 = t3 + Duration::from_millis(50);
        assert_eq!(
            tracker.decode_remapped(&bragi_report(None), is_mac_remap, t4),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: false
            }]
        );
    }

    #[test]
    fn releases_command_after_grace_window_if_lifted_before_tab() {
        let mut tracker = BragiBitmapTracker::new();
        let t0 = Instant::now();

        tracker.decode_remapped(&bragi_report(Some(BRAGI_KEY_LEFT_ALT)), is_mac_remap, t0);
        let t1 = t0 + Duration::from_millis(50);
        tracker.feed_std_hid_report(&std_report(0, Some((7, 0x08))), t1);
        tracker.decode_remapped(&bragi_report(Some(0x2b)), is_mac_remap, t1);

        // User releases Command while Tab is still held on hidraw10
        let t2 = t1 + Duration::from_millis(50);
        assert!(
            tracker
                .decode_remapped(&bragi_report(None), is_mac_remap, t2)
                .is_empty()
        );
        let deadline = tracker.next_deadline().expect("grace deadline armed");

        // Grace expires without Tab lifting -> Command releases cleanly!
        assert_eq!(
            tracker.flush_pending_releases(deadline),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: false
            }]
        );
    }

    #[test]
    fn supports_command_shift_tab_and_cumulative_firmware() {
        let mut tracker = BragiBitmapTracker::new();
        let t0 = Instant::now();

        // Press Command (0x6b), Shift (mod bit 0x02), Tab (byte 7 bit 0x08) on cumulative firmware
        assert_eq!(
            tracker.decode_remapped(&bragi_report(Some(BRAGI_KEY_LEFT_ALT)), is_mac_remap, t0),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: true
            }]
        );
        let t1 = t0 + Duration::from_millis(20);
        tracker.feed_std_hid_report(&std_report(0x02, None), t1);
        let mut cum = bragi_report(Some(BRAGI_KEY_LEFT_ALT));
        cum[4 + usize::from(BRAGI_KEY_LEFT_SHIFT / 8)] |= 1u8 << (BRAGI_KEY_LEFT_SHIFT % 8);
        assert!(tracker.decode_remapped(&cum, is_mac_remap, t1).is_empty());

        // Release Command while Shift stays set in cumulative bitmap -> exact bit release!
        let t2 = t1 + Duration::from_millis(20);
        let shift_only = bragi_report(Some(BRAGI_KEY_LEFT_SHIFT));
        assert_eq!(
            tracker.decode_remapped(&shift_only, is_mac_remap, t2),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: false
            }]
        );
    }

    #[test]
    fn skips_unsuppressed_non_modifier_and_tracks_6kro_report_id_8() {
        let mut tracker = BragiBitmapTracker::new();
        let t0 = Instant::now();
        const CAPS_LOCK: u8 = 0x39;

        // Unsuppressed Caps Lock reported on MI_00 Report ID 0x08 (6KRO array)
        let mut rep_6kro = [0u8; 15];
        rep_6kro[0] = 0x08;
        rep_6kro[2] = CAPS_LOCK;
        tracker.feed_std_hid_report(&rep_6kro, t0);
        assert!(tracker.std_hid_already_has(CAPS_LOCK));
        // Even if caps-lock is in host_key_remaps, MI_00 already sent it -> must NOT double-emit!
        assert!(
            tracker
                .decode_remapped(&bragi_report(Some(CAPS_LOCK)), |i| i == CAPS_LOCK, t0)
                .is_empty()
        );

        // Now test suppressed Command + repeated 6KRO Tab taps (Report ID 0x08)
        tracker.feed_std_hid_report(&[0x08, 0, 0], t0 + Duration::from_millis(10));
        assert!(!tracker.std_hid_already_has(CAPS_LOCK));

        let t1 = t0 + Duration::from_millis(50);
        assert_eq!(
            tracker.decode_remapped(&bragi_report(Some(BRAGI_KEY_LEFT_ALT)), is_mac_remap, t1),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: true
            }]
        );

        // Tab (0x2b) down & up over 6KRO Report ID 0x08
        let t2 = t1 + Duration::from_millis(30);
        tracker.feed_std_hid_report(&[0x08, 0, 0x2b], t2);
        assert!(
            tracker
                .decode_remapped(&bragi_report(Some(0x2b)), is_mac_remap, t2)
                .is_empty()
        );
        let t3 = t2 + Duration::from_millis(30);
        tracker.feed_std_hid_report(&[0x08, 0, 0], t3);
        assert!(
            tracker
                .decode_remapped(&bragi_report(None), is_mac_remap, t3)
                .is_empty()
        );

        // Command release -> immediately emitted
        let t4 = t3 + Duration::from_millis(30);
        assert_eq!(
            tracker.decode_remapped(&bragi_report(None), is_mac_remap, t4),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_ALT,
                pressed: false
            }]
        );
    }

    #[test]
    fn rapid_repress_within_grace_window_is_not_swallowed() {
        let mut tracker = BragiBitmapTracker::new();
        let t0 = Instant::now();

        // Hold Command + Tab
        tracker.decode_remapped(&bragi_report(Some(BRAGI_KEY_LEFT_ALT)), is_mac_remap, t0);
        let t1 = t0 + Duration::from_millis(20);
        tracker.feed_std_hid_report(&std_report(0, Some((7, 0x08))), t1);
        tracker.decode_remapped(&bragi_report(Some(0x2b)), is_mac_remap, t1);

        // Lift Command while Tab is still held -> armed 4ms grace
        let t2 = t1 + Duration::from_millis(20);
        assert!(
            tracker
                .decode_remapped(&bragi_report(None), is_mac_remap, t2)
                .is_empty()
        );
        assert!(tracker.next_deadline().is_some());

        // Re-press Command 2ms later (inside grace window) -> emits release+press and clears deadline!
        let t3 = t2 + Duration::from_millis(2);
        assert_eq!(
            tracker.decode_remapped(&bragi_report(Some(BRAGI_KEY_LEFT_ALT)), is_mac_remap, t3),
            vec![
                BragiKeyEvent {
                    index: BRAGI_KEY_LEFT_ALT,
                    pressed: false
                },
                BragiKeyEvent {
                    index: BRAGI_KEY_LEFT_ALT,
                    pressed: true
                },
            ]
        );
        assert!(tracker.next_deadline().is_none());
        assert!(
            tracker
                .flush_pending_releases(t3 + Duration::from_millis(10))
                .is_empty()
        );
    }

    #[test]
    fn staggered_pending_releases_keep_individual_grace_deadlines() {
        let mut tracker = BragiBitmapTracker::new();
        let t0 = Instant::now();

        // Hold Command + Option + Tab
        tracker.decode_remapped(&bragi_report(Some(BRAGI_KEY_LEFT_ALT)), is_mac_remap, t0);
        tracker.decode_remapped(&bragi_report(Some(BRAGI_KEY_LEFT_META)), is_mac_remap, t0);
        tracker.feed_std_hid_report(&std_report(0, Some((7, 0x08))), t0);
        tracker.decode_remapped(&bragi_report(Some(0x2b)), is_mac_remap, t0);

        // Release #1 at t+10ms (deadline t+14ms), Release #2 at t+13ms (deadline t+17ms)
        let t1 = t0 + Duration::from_millis(10);
        tracker.decode_remapped(&bragi_report(None), is_mac_remap, t1);
        let t2 = t0 + Duration::from_millis(13);
        tracker.decode_remapped(&bragi_report(None), is_mac_remap, t2);

        // At t+14ms, ONLY release #1 flushes; release #2 keeps its full 4ms grace until t+17ms!
        let t3 = t0 + Duration::from_millis(14);
        assert_eq!(
            tracker.flush_pending_releases(t3),
            vec![BragiKeyEvent {
                index: BRAGI_KEY_LEFT_META,
                pressed: false
            }]
        );
        assert_eq!(tracker.next_deadline(), Some(t2 + PENDING_RELEASE_GRACE));

        // Tab lifts at t+15ms -> cancels release #2!
        let t4 = t0 + Duration::from_millis(15);
        tracker.feed_std_hid_report(&std_report(0, None), t4);
        assert!(tracker.next_deadline().is_none());
        assert!(
            tracker
                .flush_pending_releases(t0 + Duration::from_millis(30))
                .is_empty()
        );
    }
}

fn prune_std_queue(releases: &mut VecDeque<Instant>, now: Instant) {
    while let Some(&ts) = releases.front() {
        if now.saturating_duration_since(ts) > STD_RELEASE_MATCH_WINDOW {
            releases.pop_front();
        } else {
            break;
        }
    }
}

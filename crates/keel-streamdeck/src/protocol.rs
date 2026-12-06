use keel_core::{DeckEvent, DeckSpec};

pub const OUTPUT_REPORT_SIZE: usize = 1024;
pub const GEN2_FEATURE_REPORT_SIZE: usize = 32;
pub const GEN1_MINI_FEATURE_REPORT_SIZE: usize = 17;

/// Tracks previous button/dial states so raw HID state reports diff cleanly into `DeckEvent`s.
#[derive(Debug, Clone)]
pub struct InputTracker {
    keys: Vec<bool>,
    dials: Vec<bool>,
}

impl InputTracker {
    #[must_use]
    pub fn new(spec: &DeckSpec) -> Self {
        Self {
            keys: vec![false; spec.key_count()],
            dials: vec![false; usize::from(spec.dial_count)],
        }
    }

    /// Decode a Gen2 HID input report (Corsair Galleon 100 SD, Elgato Stream Deck+, MK.2, XL).
    pub fn decode_gen2(&mut self, report: &[u8]) -> Vec<DeckEvent> {
        let mut events = Vec::new();
        if report.len() < 4 || report[0] != 0x01 {
            return events;
        }
        let kind = report[1];
        let count = usize::from(u16::from_le_bytes([report[2], report[3]]));

        match kind {
            // Key states: 01 00 <count u16le> <state bytes...>
            0x00 if count == self.keys.len() && report.len() >= 4 + count => {
                diff_binary_states(
                    &mut self.keys,
                    &report[4..4 + count],
                    &mut events,
                    |key, pressed| {
                        if pressed {
                            DeckEvent::KeyPressed { key }
                        } else {
                            DeckEvent::KeyReleased { key }
                        }
                    },
                );
            }
            // Touchstrip (Stream Deck+): 01 02 <count> <subtype> <x u16le> <y u16le> [<to_x> <to_y>]
            0x02 if report.len() >= 10 => {
                let subtype = report[4];
                let x = u16::from_le_bytes([report[6], report[7]]);
                let y = u16::from_le_bytes([report[8], report[9]]);
                match subtype {
                    0x01 => events.push(DeckEvent::TouchTap { x, y, long: false }),
                    0x02 => events.push(DeckEvent::TouchTap { x, y, long: true }),
                    0x03 if report.len() >= 14 => {
                        let to_x = u16::from_le_bytes([report[10], report[11]]);
                        let to_y = u16::from_le_bytes([report[12], report[13]]);
                        events.push(DeckEvent::TouchSwipe {
                            from_x: x,
                            from_y: y,
                            to_x,
                            to_y,
                        });
                    }
                    _ => {}
                }
            }
            // Dials (Galleon 100 SD & Stream Deck+): 01 03 <count> <subkind> <dial bytes...>
            0x03 if !self.dials.is_empty() && report.len() >= 5 + self.dials.len() => {
                let subkind = report[4];
                let payload = &report[5..5 + self.dials.len()];
                match subkind {
                    0x00 => {
                        diff_binary_states(
                            &mut self.dials,
                            payload,
                            &mut events,
                            |dial, pressed| {
                                if pressed {
                                    DeckEvent::DialPressed { dial }
                                } else {
                                    DeckEvent::DialReleased { dial }
                                }
                            },
                        );
                    }
                    0x01 => {
                        for (i, &byte) in payload.iter().enumerate() {
                            let steps = byte as i8;
                            if steps != 0 && steps.unsigned_abs() <= 32 {
                                events.push(DeckEvent::DialRotated {
                                    dial: i as u8,
                                    steps,
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }

        events
    }

    /// Decode a Gen1 Mini input report: `01 <6 key state bytes>`.
    pub fn decode_gen1_mini(&mut self, report: &[u8]) -> Vec<DeckEvent> {
        let mut events = Vec::new();
        let key_len = self.keys.len();
        if report.len() < 1 + key_len || report[0] != 0x01 {
            return events;
        }
        diff_binary_states(
            &mut self.keys,
            &report[1..1 + key_len],
            &mut events,
            |key, pressed| {
                if pressed {
                    DeckEvent::KeyPressed { key }
                } else {
                    DeckEvent::KeyReleased { key }
                }
            },
        );
        events
    }
}

/// Atomically validate and diff a binary `0/1` button or dial state array.
/// If any byte is invalid (`> 1`), state is left untouched and no events are emitted.
fn diff_binary_states(
    state: &mut [bool],
    payload: &[u8],
    out: &mut Vec<DeckEvent>,
    make_event: impl Fn(u8, bool) -> DeckEvent,
) {
    if !payload.iter().all(|&b| b <= 1) {
        return;
    }
    for (i, &byte) in payload.iter().enumerate() {
        let pressed = byte == 1;
        if pressed != state[i] {
            state[i] = pressed;
            out.push(make_event(i as u8, pressed));
        }
    }
}

#[must_use]
pub fn gen2_keep_alive_report() -> [u8; GEN2_FEATURE_REPORT_SIZE] {
    let mut r = [0u8; GEN2_FEATURE_REPORT_SIZE];
    r[0] = 0x03;
    r[1] = 0x27;
    r
}

#[must_use]
pub fn gen2_brightness_report(percent: u8) -> [u8; GEN2_FEATURE_REPORT_SIZE] {
    let mut r = [0u8; GEN2_FEATURE_REPORT_SIZE];
    r[0] = 0x03;
    r[1] = 0x08;
    r[2] = percent.min(100);
    r
}

#[must_use]
pub fn gen2_reset_report() -> [u8; GEN2_FEATURE_REPORT_SIZE] {
    let mut r = [0u8; GEN2_FEATURE_REPORT_SIZE];
    r[0] = 0x03;
    r[1] = 0x02;
    r
}

#[must_use]
pub fn gen1_mini_brightness_report(percent: u8) -> [u8; GEN1_MINI_FEATURE_REPORT_SIZE] {
    let mut r = [0u8; GEN1_MINI_FEATURE_REPORT_SIZE];
    r[0] = 0x05;
    r[1] = 0x55;
    r[2] = 0xaa;
    r[3] = 0xd1;
    r[4] = 0x01;
    r[5] = percent.min(100);
    r
}

#[must_use]
pub fn gen1_mini_reset_report() -> [u8; GEN1_MINI_FEATURE_REPORT_SIZE] {
    let mut r = [0u8; GEN1_MINI_FEATURE_REPORT_SIZE];
    r[0] = 0x0b;
    r[1] = 0x63;
    r
}

/// Chunk a JPEG key image into 1024-byte Gen2 output reports (`02 07 ...`).
#[must_use]
pub fn encode_gen2_key_image(key: u8, jpeg: &[u8]) -> Vec<[u8; OUTPUT_REPORT_SIZE]> {
    const HEADER_LEN: usize = 8;
    const CHUNK_CAP: usize = OUTPUT_REPORT_SIZE - HEADER_LEN;

    if jpeg.is_empty() {
        return Vec::new();
    }
    let total = jpeg.len().div_ceil(CHUNK_CAP);
    let mut out = Vec::with_capacity(total);
    for (part, chunk) in jpeg.chunks(CHUNK_CAP).enumerate() {
        let mut pkt = [0u8; OUTPUT_REPORT_SIZE];
        pkt[0] = 0x02;
        pkt[1] = 0x07;
        pkt[2] = key;
        pkt[3] = u8::from(part + 1 == total);
        pkt[4..6].copy_from_slice(&(chunk.len() as u16).to_le_bytes());
        pkt[6..8].copy_from_slice(&(part as u16).to_le_bytes());
        pkt[HEADER_LEN..HEADER_LEN + chunk.len()].copy_from_slice(chunk);
        out.push(pkt);
    }
    out
}

/// Chunk a JPEG screen/touchstrip image into 1024-byte Gen2 output reports (`02 0c ...`).
/// Works identically for Corsair Galleon 100 SD (720×384) and Elgato Stream Deck+ (800×100).
#[must_use]
pub fn encode_gen2_screen_image(
    x: u16,
    y: u16,
    width: u16,
    height: u16,
    jpeg: &[u8],
) -> Vec<[u8; OUTPUT_REPORT_SIZE]> {
    const HEADER_LEN: usize = 16;
    const CHUNK_CAP: usize = OUTPUT_REPORT_SIZE - HEADER_LEN;

    if jpeg.is_empty() || width == 0 || height == 0 {
        return Vec::new();
    }
    let total = jpeg.len().div_ceil(CHUNK_CAP);
    let mut out = Vec::with_capacity(total);
    for (part, chunk) in jpeg.chunks(CHUNK_CAP).enumerate() {
        let mut pkt = [0u8; OUTPUT_REPORT_SIZE];
        pkt[0] = 0x02;
        pkt[1] = 0x0c;
        pkt[2..4].copy_from_slice(&x.to_le_bytes());
        pkt[4..6].copy_from_slice(&y.to_le_bytes());
        pkt[6..8].copy_from_slice(&width.to_le_bytes());
        pkt[8..10].copy_from_slice(&height.to_le_bytes());
        pkt[10] = u8::from(part + 1 == total);
        pkt[11..13].copy_from_slice(&(part as u16).to_le_bytes());
        pkt[13..15].copy_from_slice(&(chunk.len() as u16).to_le_bytes());
        pkt[15] = 0x00;
        pkt[HEADER_LEN..HEADER_LEN + chunk.len()].copy_from_slice(chunk);
        out.push(pkt);
    }
    out
}

/// Chunk a 24-bit rotated BMP key image into 1024-byte Gen1 Mini output reports (`02 01 ...`).
#[must_use]
pub fn encode_gen1_mini_key_image(key: u8, bmp: &[u8]) -> Vec<[u8; OUTPUT_REPORT_SIZE]> {
    const HEADER_LEN: usize = 16;
    const CHUNK_CAP: usize = OUTPUT_REPORT_SIZE - HEADER_LEN;

    if bmp.is_empty() {
        return Vec::new();
    }
    let total = bmp.len().div_ceil(CHUNK_CAP);
    let mut out = Vec::with_capacity(total);
    for (part, chunk) in bmp.chunks(CHUNK_CAP).enumerate() {
        let mut pkt = [0u8; OUTPUT_REPORT_SIZE];
        pkt[0] = 0x02;
        pkt[1] = 0x01;
        pkt[2] = part as u8;
        pkt[3] = 0x00;
        pkt[4] = u8::from(part + 1 == total);
        pkt[5] = key + 1; // Gen1 Mini uses 1-based key index
        pkt[HEADER_LEN..HEADER_LEN + chunk.len()].copy_from_slice(chunk);
        out.push(pkt);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GALLEON_100_SD, STREAM_DECK_MINI_V1, STREAM_DECK_PLUS};

    #[test]
    fn decodes_galleon_keys_and_dials() {
        let mut tracker = InputTracker::new(&GALLEON_100_SD);
        let mut key_rep = [0u8; 20];
        key_rep[0] = 0x01;
        key_rep[1] = 0x00;
        key_rep[2] = 12;
        key_rep[4 + 3] = 1;
        assert_eq!(
            tracker.decode_gen2(&key_rep),
            vec![DeckEvent::KeyPressed { key: 3 }]
        );

        let dial_rep = [0x01, 0x03, 0x03, 0x00, 0x01, 0xfe, 0x02];
        assert_eq!(
            tracker.decode_gen2(&dial_rep),
            vec![
                DeckEvent::DialRotated { dial: 0, steps: -2 },
                DeckEvent::DialRotated { dial: 1, steps: 2 },
            ]
        );
    }

    #[test]
    fn decodes_stream_deck_plus_touch_and_mini_keys() {
        let mut plus = InputTracker::new(&STREAM_DECK_PLUS);
        let mut tap = [0u8; 16];
        tap[0] = 0x01;
        tap[1] = 0x02;
        tap[4] = 0x01;
        tap[6..8].copy_from_slice(&420u16.to_le_bytes());
        tap[8..10].copy_from_slice(&50u16.to_le_bytes());
        assert_eq!(
            plus.decode_gen2(&tap),
            vec![DeckEvent::TouchTap {
                x: 420,
                y: 50,
                long: false
            }]
        );

        let mut mini = InputTracker::new(&STREAM_DECK_MINI_V1);
        let rep = [0x01, 0, 1, 0, 0, 0, 0];
        assert_eq!(
            mini.decode_gen1_mini(&rep),
            vec![DeckEvent::KeyPressed { key: 1 }]
        );
    }

    #[test]
    fn frames_gen2_screen_and_gen1_mini_key_reports() {
        let fake_jpeg = vec![0xab; 2500];
        let pkts = encode_gen2_screen_image(0, 0, 720, 384, &fake_jpeg);
        assert_eq!(pkts.len(), 3);
        assert_eq!(pkts[0][0], 0x02);
        assert_eq!(pkts[0][1], 0x0c);
        assert_eq!(u16::from_le_bytes([pkts[0][6], pkts[0][7]]), 720);
        assert_eq!(u16::from_le_bytes([pkts[0][8], pkts[0][9]]), 384);
        assert_eq!(pkts[0][10], 0);
        assert_eq!(pkts[2][10], 1);

        let fake_bmp = vec![0xcd; 19_254];
        let mini_pkts = encode_gen1_mini_key_image(2, &fake_bmp);
        assert_eq!(mini_pkts.len(), 20);
        assert_eq!(mini_pkts[0][5], 3); // 1-based key index
        assert_eq!(mini_pkts[0][4], 0);
        assert_eq!(mini_pkts[19][4], 1);
    }

    #[test]
    fn handles_i8_min_dial_and_atomic_invalid_key_report() {
        let mut tracker = InputTracker::new(&GALLEON_100_SD);
        // 0x80 (-128i8) must not panic or emit an out-of-range step
        let bad_dial = [0x01, 0x03, 0x03, 0x00, 0x01, 0x80, 0x01];
        assert_eq!(
            tracker.decode_gen2(&bad_dial),
            vec![DeckEvent::DialRotated { dial: 1, steps: 1 }]
        );

        // Corrupted key report with byte 0x02 later in payload must not mutate earlier keys
        let mut corrupt = [0u8; 16];
        corrupt[0] = 0x01;
        corrupt[1] = 0x00;
        corrupt[2] = 12;
        corrupt[4] = 1;
        corrupt[10] = 2; // invalid
        assert!(tracker.decode_gen2(&corrupt).is_empty());

        // Subsequent valid press on key 0 must still fire
        corrupt[10] = 0;
        assert_eq!(
            tracker.decode_gen2(&corrupt),
            vec![DeckEvent::KeyPressed { key: 0 }]
        );
    }
}

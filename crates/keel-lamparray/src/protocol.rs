use anyhow::{Result, bail};
use keel_core::Rgb;

pub const MULTI_UPDATE_REPORT_SIZE: usize = 51;
pub const MAX_LAMPS_PER_MULTI_UPDATE: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LampArrayAttributes {
    pub lamp_count: u16,
    pub width_um: u32,
    pub height_um: u32,
    pub depth_um: u32,
    pub kind: u32,
    pub min_update_interval_us: u32,
}

impl LampArrayAttributes {
    pub fn parse(report: &[u8]) -> Result<Self> {
        if report.len() < 23 {
            bail!(
                "LampArrayAttributesReport too short ({} bytes, need at least 23)",
                report.len()
            );
        }
        Ok(Self {
            lamp_count: u16::from_le_bytes([report[1], report[2]]),
            width_um: u32::from_le_bytes([report[3], report[4], report[5], report[6]]),
            height_um: u32::from_le_bytes([report[7], report[8], report[9], report[10]]),
            depth_um: u32::from_le_bytes([report[11], report[12], report[13], report[14]]),
            kind: u32::from_le_bytes([report[15], report[16], report[17], report[18]]),
            min_update_interval_us: u32::from_le_bytes([
                report[19], report[20], report[21], report[22],
            ]),
        })
    }
}

/// Build `LampArrayControlReport` (2 bytes: `[report_id, autonomous_mode]`).
/// `autonomous = false` enters volatile host control; `autonomous = true` restores hardware lighting.
#[must_use]
pub const fn build_control_report(report_id: u8, autonomous: bool) -> [u8; 2] {
    [report_id, if autonomous { 1 } else { 0 }]
}

/// Fill a single 51-byte `LampMultiUpdateReport` stack buffer (up to 8 lamps, zero allocations).
pub fn fill_multi_update_report(
    buf: &mut [u8; MULTI_UPDATE_REPORT_SIZE],
    report_id: u8,
    base_lamp_id: usize,
    chunk: &[Rgb],
    is_final: bool,
) {
    buf.fill(0);
    buf[0] = report_id;
    buf[1] = chunk.len().min(MAX_LAMPS_PER_MULTI_UPDATE) as u8;
    buf[2] = u8::from(is_final);

    for (slot, rgb) in chunk.iter().take(MAX_LAMPS_PER_MULTI_UPDATE).enumerate() {
        let lamp_id = (base_lamp_id + slot) as u16;
        let id_off = 3 + slot * 2;
        buf[id_off..id_off + 2].copy_from_slice(&lamp_id.to_le_bytes());

        let col_off = 19 + slot * 4;
        buf[col_off] = rgb.r;
        buf[col_off + 1] = rgb.g;
        buf[col_off + 2] = rgb.b;
        buf[col_off + 3] = 0xff; // full intensity channel
    }
}

/// Build one or more 51-byte `LampMultiUpdateReport` packets (8 lamps per report).
/// Sets the `UpdateComplete` flag (`0x01`) on the final packet.
#[must_use]
pub fn build_multi_update_reports(
    report_id: u8,
    leds: &[Rgb],
) -> Vec<[u8; MULTI_UPDATE_REPORT_SIZE]> {
    if leds.is_empty() {
        return Vec::new();
    }
    let total_chunks = leds.len().div_ceil(MAX_LAMPS_PER_MULTI_UPDATE);
    let mut out = Vec::with_capacity(total_chunks);

    for (chunk_idx, chunk) in leds.chunks(MAX_LAMPS_PER_MULTI_UPDATE).enumerate() {
        let mut buf = [0u8; MULTI_UPDATE_REPORT_SIZE];
        fill_multi_update_report(
            &mut buf,
            report_id,
            chunk_idx * MAX_LAMPS_PER_MULTI_UPDATE,
            chunk,
            chunk_idx + 1 == total_chunks,
        );
        out.push(buf);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_galleon_dial_attributes() {
        let raw: [u8; 23] = [
            0xe0, 0x02, 0x00, 0xd0, 0xdd, 0x06, 0x00, 0xd8, 0xd6, 0x00, 0x00, 0xa8, 0x61, 0x00,
            0x00, 0x01, 0x00, 0x00, 0x00, 0x20, 0x4e, 0x00, 0x00,
        ];
        let attrs = LampArrayAttributes::parse(&raw).unwrap();
        assert_eq!(attrs.lamp_count, 2);
        assert_eq!(attrs.kind, 1);
        assert_eq!(attrs.min_update_interval_us, 20_000);
    }

    #[test]
    fn builds_multi_update_report_for_two_dials() {
        let reports = build_multi_update_reports(0xe3, &[Rgb::RED, Rgb::BLUE]);
        assert_eq!(reports.len(), 1);
        let r = &reports[0];
        assert_eq!(r[0], 0xe3);
        assert_eq!(r[1], 2); // lamp count
        assert_eq!(r[2], 1); // update complete
        assert_eq!(&r[3..7], &[0, 0, 1, 0]); // lamp IDs 0 and 1
        assert_eq!(&r[19..27], &[255, 0, 0, 255, 0, 0, 255, 255]);
    }
}

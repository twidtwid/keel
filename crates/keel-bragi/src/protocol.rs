use crate::BragiProfile;
use anyhow::{Result, bail};
use keel_core::Rgb;

// Bragi v1.5 volatile-only command opcodes.
// Flash-write / persistent profile opcodes are intentionally absent.
pub const CMD_WRITE_PROPERTY: u8 = 0x01;
pub const CMD_READ_PROPERTY: u8 = 0x02;
pub const CMD_CLOSE_BUFFER: u8 = 0x05;
pub const CMD_WRITE_BEGIN: u8 = 0x06;
pub const CMD_WRITE_CONTINUE: u8 = 0x07;
pub const CMD_OPEN_FILE: u8 = 0x0d;
pub const CMD_SESSION: u8 = 0x1b;

pub const PROP_OPERATING_MODE: u8 = 0x03;
pub const PROP_FIRMWARE_VERSION: u8 = 0x13;

/// Strictly volatile operating modes permitted by `keel-bragi`.
/// Persistent/flash-write modes are excluded at compile time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OperatingMode {
    Onboard = 0x01,
    HostControlled = 0x02,
}

pub const MODE_ONBOARD: u8 = OperatingMode::Onboard as u8;
pub const MODE_HOST_CONTROLLED: u8 = OperatingMode::HostControlled as u8;

/// Status code returned by Bragi v1.5 firmware when an idle session has expired.
pub const STATUS_SESSION_EXPIRED: u8 = 0x06;

/// Build a single Linux hidraw output report (1-byte report ID `0x00` + `packet_size` bytes).
#[must_use]
pub fn build_hidraw_report(packet_size: usize, sid: u8, cmd: u8, payload: &[u8]) -> Vec<u8> {
    let pkt = packet_size.max(5);
    let mut report = vec![0u8; 1 + pkt];
    // report[0] = 0x00 (unnumbered HID report ID required by Linux hidraw)
    // report[1] = 0x00 (Bragi packet byte 0)
    report[2] = 0x01; // host -> device direction
    report[3] = sid;
    report[4] = cmd;
    let max_payload = pkt - 4;
    let n = payload.len().min(max_payload);
    report[5..5 + n].copy_from_slice(&payload[..n]);
    report
}

#[must_use]
pub fn start_session_report(packet_size: usize, rand4: [u8; 4]) -> Vec<u8> {
    let payload = [0x01, rand4[0], rand4[1], rand4[2], rand4[3], 0x00];
    build_hidraw_report(packet_size, 0x00, CMD_SESSION, &payload)
}

#[must_use]
pub fn stop_session_report(packet_size: usize, sid: u8) -> Vec<u8> {
    let payload = [0x02, 0x00, 0x00, 0x00, 0x00, sid];
    build_hidraw_report(packet_size, sid, CMD_SESSION, &payload)
}

#[must_use]
pub fn read_property_report(packet_size: usize, sid: u8, prop: u8) -> Vec<u8> {
    build_hidraw_report(packet_size, sid, CMD_READ_PROPERTY, &[prop])
}

#[must_use]
pub fn set_operating_mode_report(packet_size: usize, sid: u8, mode: OperatingMode) -> Vec<u8> {
    let payload = [PROP_OPERATING_MODE, 0x00, mode as u8, 0x00, 0x00, 0x00];
    build_hidraw_report(packet_size, sid, CMD_WRITE_PROPERTY, &payload)
}

#[must_use]
pub fn open_live_file_report(packet_size: usize, sid: u8, file_id: [u8; 2]) -> Vec<u8> {
    // Buffer 0 + LE16 file ID
    let payload = [0x00, file_id[0], file_id[1]];
    build_hidraw_report(packet_size, sid, CMD_OPEN_FILE, &payload)
}

#[must_use]
pub fn close_buffer_report(packet_size: usize, sid: u8) -> Vec<u8> {
    build_hidraw_report(packet_size, sid, CMD_CLOSE_BUFFER, &[0x01, 0x00])
}

/// Encode a full LED frame into `CMD_WRITE_BEGIN` + `CMD_WRITE_CONTINUE` hidraw reports
/// without intermediate per-packet payload allocations.
pub fn encode_frame_reports(profile: &BragiProfile, sid: u8, leds: &[Rgb]) -> Result<Vec<Vec<u8>>> {
    if leds.len() != profile.led_count {
        bail!(
            "expected {} LEDs for {}, got {}",
            profile.led_count,
            profile.name,
            leds.len()
        );
    }
    if profile.packet_size < 10 {
        bail!(
            "invalid Bragi packet_size {} for {}",
            profile.packet_size,
            profile.name
        );
    }

    let frame_len = profile.frame_len();
    let mut frame = Vec::with_capacity(frame_len);
    frame.extend_from_slice(&profile.frame_header);
    for led in leds {
        frame.push(led.r);
        frame.push(led.g);
        frame.push(led.b);
    }

    let max_payload = profile.packet_size - 4;
    let first_cap = max_payload - 5; // 1 byte buffer + 4 bytes LE32 length
    let cont_cap = max_payload - 1; // 1 byte buffer
    let report_len = 1 + profile.packet_size;

    let remaining_after_first = frame.len().saturating_sub(first_cap);
    let total_reports = 1 + remaining_after_first.div_ceil(cont_cap);
    let mut reports = Vec::with_capacity(total_reports);

    let first_len = frame.len().min(first_cap);
    let mut first = vec![0u8; report_len];
    first[2] = 0x01;
    first[3] = sid;
    first[4] = CMD_WRITE_BEGIN;
    first[5] = 0x00; // buffer 0
    first[6..10].copy_from_slice(&(frame.len() as u32).to_le_bytes());
    first[10..10 + first_len].copy_from_slice(&frame[..first_len]);
    reports.push(first);

    let mut offset = first_len;
    while offset < frame.len() {
        let end = (offset + cont_cap).min(frame.len());
        let chunk_len = end - offset;
        let mut cont = vec![0u8; report_len];
        cont[2] = 0x01;
        cont[3] = sid;
        cont[4] = CMD_WRITE_CONTINUE;
        cont[5] = 0x00; // buffer 0
        cont[6..6 + chunk_len].copy_from_slice(&frame[offset..end]);
        reports.push(cont);
        offset = end;
    }

    Ok(reports)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyMatch {
    /// Reply matched the expected command with status == 0.
    Ok,
    /// Reply matched the expected command with a non-zero status code.
    Error(u8),
    /// Unsolicited / mismatched command (e.g. another host like Corsair Web Hub is talking).
    Unsolicited(u8),
}

#[must_use]
pub fn classify_reply(reply: &[u8], expected_cmd: u8) -> ReplyMatch {
    if reply.len() < 5 {
        return ReplyMatch::Unsolicited(0);
    }
    if reply[3] != expected_cmd {
        return ReplyMatch::Unsolicited(reply[3]);
    }
    if reply[4] == 0x00 {
        ReplyMatch::Ok
    } else {
        ReplyMatch::Error(reply[4])
    }
}

#[must_use]
pub fn parse_session_id(reply: &[u8]) -> Option<u8> {
    if reply.len() >= 10 && reply[3] == CMD_SESSION && reply[4] == 0x00 && reply[9] != 0x00 {
        Some(reply[9])
    } else {
        None
    }
}

#[must_use]
pub fn parse_firmware_version(reply: &[u8]) -> Option<String> {
    if reply.len() >= 8 && reply[3] == CMD_READ_PROPERTY && reply[4] == 0x00 {
        Some(format!("{}.{}.{}", reply[5], reply[6], reply[7]))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GALLEON_100_SD;

    #[test]
    fn encodes_galleon_frame_into_four_exact_reports() {
        let mut leds = vec![Rgb::BLACK; GALLEON_100_SD.led_count];
        leds[0x3a] = Rgb::GREEN; // F1 green

        let reports = encode_frame_reports(&GALLEON_100_SD, 1, &leds).unwrap();
        assert_eq!(reports.len(), 4);
        for r in &reports {
            assert_eq!(r.len(), 129);
            assert_eq!(r[0], 0x00); // hidraw unnumbered report ID
            assert_eq!(r[2], 0x01); // direction
            assert_eq!(r[3], 0x01); // sid
        }
        // Report 1: cmd 0x06, buf 0, len 440 = 0x01b8 LE, frame header 0x12 0x00
        assert_eq!(reports[0][4], CMD_WRITE_BEGIN);
        assert_eq!(reports[0][5], 0x00);
        assert_eq!(&reports[0][6..10], &440u32.to_le_bytes());
        assert_eq!(&reports[0][10..12], &[0x12, 0x00]);

        // F1 green byte is frame offset 2 + 3*0x3a + 1 = 177 -> report 2 byte (1 + 4 + 1 + (177 - 119)) = 64
        assert_eq!(reports[1][4], CMD_WRITE_CONTINUE);
        assert_eq!(reports[1][64], 255);
        assert_eq!(reports[1][63], 0);
        assert_eq!(reports[1][65], 0);
    }

    #[test]
    fn parses_firmware_reply_2_3_88() {
        let reply = [0x00, 0x00, 0x00, 0x02, 0x00, 0x02, 0x03, 0x58, 0x00];
        assert_eq!(parse_firmware_version(&reply).as_deref(), Some("2.3.88"));
    }

    #[test]
    fn detects_unsolicited_replies_from_other_hosts() {
        let webhub_poll = [0x00, 0x00, 0x00, 0x02, 0x00, 0x01, 0x00, 0x00];
        assert_eq!(
            classify_reply(&webhub_poll, CMD_WRITE_BEGIN),
            ReplyMatch::Unsolicited(0x02)
        );
    }
}

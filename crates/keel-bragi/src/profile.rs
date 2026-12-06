/// Hardware parameters for a Corsair Bragi v1.5 volatile-RGB keyboard.
///
/// Adding support for another Corsair Bragi keyboard (e.g. K70 Core, K100, K65 Plus)
/// only requires adding a `BragiProfile` entry here.
#[derive(Debug, Clone, Copy)]
pub struct BragiProfile {
    pub slug: &'static str,
    pub name: &'static str,
    pub vid: u16,
    pub pid: u16,
    /// Leading bytes of the HID report descriptor identifying the Bragi vendor interface.
    pub vendor_desc_prefix: &'static [u8],
    /// Report payload size (excluding Linux hidraw's leading report-ID 0x00 byte).
    pub packet_size: usize,
    /// Number of interleaved RGB triplets in the live lighting frame.
    pub led_count: usize,
    /// Little-endian Bragi file ID for the volatile live lighting buffer (never flash!).
    pub live_file_id: [u8; 2],
    /// Header bytes prefixed to every live lighting frame before RGB triplets.
    pub frame_header: [u8; 2],
}

impl BragiProfile {
    #[must_use]
    pub const fn frame_len(&self) -> usize {
        self.frame_header.len() + self.led_count * 3
    }
}

pub const GALLEON_100_SD: BragiProfile = BragiProfile {
    slug: "galleon-100-sd",
    name: "Corsair Galleon 100 SD",
    vid: 0x1b1c,
    pid: 0x2b0c,
    // Usage Page 0xFF42, Usage 0x01
    vendor_desc_prefix: &[0x06, 0x42, 0xff, 0x09, 0x01],
    packet_size: 128,
    led_count: 146,
    live_file_id: [0x22, 0x00],
    frame_header: [0x12, 0x00],
};

pub const PROFILES: &[BragiProfile] = &[GALLEON_100_SD];

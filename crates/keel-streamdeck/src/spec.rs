use keel_core::{DeckSpec, ImageEncoding};

pub const CORSAIR_VID: u16 = 0x1b1c;
pub const ELGATO_VID: u16 = 0x0fd9;

pub const GALLEON_100_SD: DeckSpec = DeckSpec {
    slug: "galleon-100-sd",
    name: "Corsair Galleon 100 SD",
    vid: CORSAIR_VID,
    pid: 0x2b18,
    control_interface: 0,
    key_cols: 3,
    key_rows: 4,
    key_px: 160,
    screen_size: Some((720, 384)),
    has_touchstrip: false,
    dial_count: 2,
    keep_alive_ms: Some(500),
    double_flush: true,
    encoding: ImageEncoding::Jpeg,
};

pub const STREAM_DECK_PLUS: DeckSpec = DeckSpec {
    slug: "stream-deck-plus",
    name: "Elgato Stream Deck+",
    vid: ELGATO_VID,
    pid: 0x0084,
    control_interface: 0,
    key_cols: 4,
    key_rows: 2,
    key_px: 120,
    screen_size: Some((800, 100)),
    has_touchstrip: true,
    dial_count: 4,
    keep_alive_ms: None,
    double_flush: false,
    encoding: ImageEncoding::Jpeg,
};

pub const STREAM_DECK_MINI_V1: DeckSpec = DeckSpec {
    slug: "stream-deck-mini",
    name: "Elgato Stream Deck Mini",
    vid: ELGATO_VID,
    pid: 0x0063,
    control_interface: 0,
    key_cols: 3,
    key_rows: 2,
    key_px: 80,
    screen_size: None,
    has_touchstrip: false,
    dial_count: 0,
    keep_alive_ms: None,
    double_flush: false,
    encoding: ImageEncoding::BmpRotated90,
};

pub const STREAM_DECK_MINI_V2: DeckSpec = DeckSpec {
    pid: 0x0090,
    ..STREAM_DECK_MINI_V1
};

pub const STREAM_DECK_MINI_V3: DeckSpec = DeckSpec {
    pid: 0x00b3,
    ..STREAM_DECK_MINI_V1
};

pub const ALL_DECKS: &[DeckSpec] = &[
    GALLEON_100_SD,
    STREAM_DECK_PLUS,
    STREAM_DECK_MINI_V1,
    STREAM_DECK_MINI_V2,
    STREAM_DECK_MINI_V3,
];

#[must_use]
pub fn find_spec(vid: u16, pid: u16) -> Option<&'static DeckSpec> {
    ALL_DECKS.iter().find(|d| d.vid == vid && d.pid == pid)
}

#[cfg(target_os = "linux")]
pub mod hidraw;
pub mod protocol;
pub mod spec;

#[cfg(target_os = "linux")]
pub use hidraw::{HidrawDeckDevice, discover, discover_excluding};
pub use spec::{
    ALL_DECKS, GALLEON_100_SD, STREAM_DECK_MINI_V1, STREAM_DECK_MINI_V2, STREAM_DECK_MINI_V3,
    STREAM_DECK_PLUS, find_spec,
};

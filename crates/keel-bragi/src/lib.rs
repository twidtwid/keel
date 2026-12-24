#[cfg(target_os = "linux")]
pub mod hidraw;
pub mod keymap;
pub mod profile;
pub mod protocol;

#[cfg(target_os = "linux")]
pub use hidraw::{HidrawBragiDevice, discover, discover_excluding};
pub use keymap::{KeyZone, is_alpha_led, led_position, led_zone, resolve_key_led};
pub use profile::{BragiProfile, GALLEON_100_SD, PROFILES};

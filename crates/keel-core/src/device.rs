use crate::Rgb;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::os::fd::RawFd;
use std::path::Path;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RgbKind {
    Keyboard,
    DialRings,
    Accessory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RgbSpec {
    pub id: DeviceId,
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub kind: RgbKind,
    pub led_count: usize,
    pub firmware: Option<String>,
    pub volatile_only: bool,
}

/// Explicit host-control lifecycle state shared by all `RgbDevice` drivers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostControlState {
    /// Device is running its onboard / autonomous hardware lighting.
    Onboard,
    /// Host holds volatile live lighting control.
    Live,
    /// Politely yielded to another host (e.g. Corsair Web Hub) until `until`.
    Yielded { until: Instant },
    /// Device disconnected (e.g. `ENODEV` / `POLLHUP`) and should be detached.
    Disconnected,
}

/// Hardware-agnostic interface for addressable RGB devices (Corsair Bragi keyboards,
/// HID LampArray dial rings, future peripherals).
///
/// Safety invariant: implementations must NEVER write to device flash or onboard
/// persistent profiles, and must restore autonomous/onboard lighting on `release` and `Drop`.
pub trait RgbDevice {
    fn spec(&self) -> &RgbSpec;
    fn host_state(&self) -> HostControlState;

    fn is_acquired(&self) -> bool {
        matches!(self.host_state(), HostControlState::Live)
    }

    fn is_disconnected(&self) -> bool {
        matches!(self.host_state(), HostControlState::Disconnected)
    }

    /// Returns `true` if the device is ready to accept frames at `now` (not yielded or detached).
    fn can_accept_frames(&self, now: Instant) -> bool {
        match self.host_state() {
            HostControlState::Onboard | HostControlState::Live => true,
            HostControlState::Yielded { until } => now >= until,
            HostControlState::Disconnected => false,
        }
    }

    /// Enter volatile host-controlled lighting mode.
    fn acquire(&mut self) -> Result<()>;

    /// Write a full LED frame (length must match `spec().led_count`).
    fn write_frame(&mut self, leds: &[Rgb]) -> Result<()>;

    /// Release back to onboard/autonomous hardware lighting.
    fn release(&mut self) -> Result<()>;

    /// Optional raw fd to monitor in `poll()` for unsolicited traffic (e.g. Corsair Web Hub
    /// connecting to the keyboard, which triggers an immediate polite yield).
    fn monitor_fd(&self) -> Option<RawFd> {
        None
    }

    /// Inspect any pending unsolicited input on `monitor_fd()`. Returns `true` if another
    /// host took over the device and we yielded control.
    fn check_yield(&mut self) -> Result<bool> {
        Ok(false)
    }

    /// Optional deadline when a yielded device is ready to re-acquire host control.
    fn yield_until(&self) -> Option<Instant> {
        match self.host_state() {
            HostControlState::Yielded { until } => Some(until),
            _ => None,
        }
    }

    /// Transition `Yielded { until } -> Onboard` once `now >= until`. Returns `true` when
    /// a yield backoff expired so the daemon can re-sync this device independently.
    fn poll_yield_expired(&mut self, _now: Instant) -> bool {
        false
    }

    /// Optional OS device node path (e.g. `/dev/hidraw11` or `/dev/bus/usb/001/013`)
    /// used by hotplug discovery to skip already-open devices.
    fn device_path(&self) -> Option<&Path> {
        None
    }

    /// Returns `true` if the backing device node was removed or replaced by a new inode
    /// (e.g. unplugged and replugged while idle in onboard/unclaimed mode).
    fn is_node_stale(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImageEncoding {
    Jpeg,
    BmpRotated90,
}

/// Static hardware description for any Stream Deck–class device
/// (Corsair Galleon 100 SD, Elgato Stream Deck+, Stream Deck Mini, MK.2, XL, Neo, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeckSpec {
    pub slug: &'static str,
    pub name: &'static str,
    pub vid: u16,
    pub pid: u16,
    pub control_interface: u8,
    pub key_cols: u8,
    pub key_rows: u8,
    pub key_px: u16,
    pub screen_size: Option<(u16, u16)>,
    pub has_touchstrip: bool,
    pub dial_count: u8,
    pub keep_alive_ms: Option<u32>,
    pub double_flush: bool,
    pub encoding: ImageEncoding,
}

impl DeckSpec {
    #[must_use]
    pub const fn key_count(&self) -> usize {
        (self.key_cols as usize) * (self.key_rows as usize)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum DeckEvent {
    KeyPressed {
        key: u8,
    },
    KeyReleased {
        key: u8,
    },
    DialRotated {
        dial: u8,
        steps: i8,
    },
    DialPressed {
        dial: u8,
    },
    DialReleased {
        dial: u8,
    },
    TouchTap {
        x: u16,
        y: u16,
        long: bool,
    },
    TouchSwipe {
        from_x: u16,
        from_y: u16,
        to_x: u16,
        to_y: u16,
    },
}

/// Hardware-agnostic Stream Deck controller interface.
pub trait DeckDevice {
    fn spec(&self) -> &'static DeckSpec;
    fn serial(&self) -> Option<&str>;
    fn fd(&self) -> RawFd;
    fn read_events(&mut self) -> Result<Vec<DeckEvent>>;
    fn set_key_image(&mut self, key: u8, encoded_image: &[u8]) -> Result<()>;
    fn set_screen_image(&mut self, encoded_image: &[u8]) -> Result<()>;
    fn set_brightness(&mut self, percent: u8) -> Result<()>;
    fn keep_alive(&mut self) -> Result<()>;
}

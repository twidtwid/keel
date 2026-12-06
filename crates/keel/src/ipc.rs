use crate::notifications::SignalKind;
use crate::timer::FocusTimerStatus;
use keel_core::{RgbKind, RgbMode, ThemeMode, ThemeStyle};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Request {
    Status,
    Reload,
    RgbSet {
        mode: RgbMode,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        style: Option<ThemeStyle>,
        #[serde(default)]
        brightness: Option<u8>,
    },
    RgbBrightness {
        #[serde(default)]
        delta: Option<i8>,
        #[serde(default)]
        value: Option<u8>,
    },
    RgbPulse {
        color: String,
        #[serde(default)]
        style: PulseStyle,
        #[serde(default)]
        origin: Option<String>,
        #[serde(default = "default_cycles")]
        cycles: f32,
        #[serde(default = "default_pulse_secs")]
        duration_secs: f32,
    },
    RgbKey {
        keys: Vec<String>,
        color: String,
        #[serde(default)]
        effect: KeyEffect,
        #[serde(default = "default_key_secs")]
        duration_secs: f32,
    },
    RgbClear,
    PageSet {
        #[serde(default)]
        device: Option<String>,
        target: String,
    },
    ScreenNotify {
        #[serde(default)]
        device: Option<String>,
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default = "default_notify_secs")]
        duration_secs: f32,
    },
    RgbStyle {
        target: String,
    },
    Signal {
        kind: SignalKind,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        device: Option<String>,
        #[serde(default = "default_notify_secs")]
        duration_secs: f32,
        #[serde(default)]
        no_rgb: bool,
        #[serde(default)]
        no_toast: bool,
    },
    Timer {
        action: String,
        #[serde(default)]
        minutes: Option<u16>,
    },
    Locale {
        #[serde(default)]
        target: Option<String>,
    },
    AgentsStatus,
    MediaStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PulseStyle {
    #[default]
    Ripple,
    Sweep,
    Heartbeat,
    Breathe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyEffect {
    #[default]
    Steady,
    Pulse,
}

const fn default_cycles() -> f32 {
    2.0
}
const fn default_pulse_secs() -> f32 {
    2.2
}
const fn default_key_secs() -> f32 {
    10.0
}
const fn default_notify_secs() -> f32 {
    4.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceStatus {
    pub id: String,
    pub name: String,
    pub vid: String,
    pub pid: String,
    pub kind: RgbKind,
    pub led_count: usize,
    pub firmware: Option<String>,
    pub host_control: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeckStatus {
    pub slug: String,
    pub name: String,
    pub vid: String,
    pub pid: String,
    pub serial: Option<String>,
    pub keys: usize,
    pub dials: u8,
    pub active_page: String,
    pub pages: Vec<String>,
    pub brightness: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeSummary {
    pub mode: ThemeMode,
    pub accent: String,
    pub base: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub version: String,
    pub locale: String,
    pub dnd: bool,
    pub timer: FocusTimerStatus,
    pub rgb_mode: RgbMode,
    pub theme_style: ThemeStyle,
    pub brightness: u8,
    pub solid_color: String,
    pub active_overlays: usize,
    pub theme: ThemeSummary,
    pub devices: Vec<DeviceStatus>,
    pub decks: Vec<DeckStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<DaemonStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl Response {
    #[must_use]
    pub fn ok_msg(msg: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: Some(msg.into()),
            status: None,
            data: None,
        }
    }

    #[must_use]
    pub fn ok_data(msg: impl Into<String>, data: serde_json::Value) -> Self {
        Self {
            ok: true,
            message: Some(msg.into()),
            status: None,
            data: Some(data),
        }
    }

    #[must_use]
    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: Some(msg.into()),
            status: None,
            data: None,
        }
    }

    #[must_use]
    pub fn status(status: DaemonStatus) -> Self {
        Self {
            ok: true,
            message: None,
            status: Some(status),
            data: None,
        }
    }
}

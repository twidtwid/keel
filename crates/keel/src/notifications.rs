use keel_core::NotificationsConfig;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Semantic desktop signal level mapped cleanly onto Omarchy theme colors & RGB pulse styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignalKind {
    Error,
    Attention,
    Warn,
    Success,
    Info,
}

impl SignalKind {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "error" | "err" | "fail" | "failed" | "critical" | "crash" => Some(Self::Error),
            "attention" | "attn" | "alert" | "remind" | "reminder" | "waiting" => {
                Some(Self::Attention)
            }
            "warn" | "warning" => Some(Self::Warn),
            "success" | "ok" | "pass" | "passed" | "done" => Some(Self::Success),
            "info" | "note" | "notice" => Some(Self::Info),
            _ => None,
        }
    }

    #[must_use]
    pub const fn theme_color_name(self) -> &'static str {
        match self {
            Self::Error => "red",
            Self::Attention | Self::Warn => "yellow",
            Self::Success => "green",
            Self::Info => "cyan",
        }
    }

    #[must_use]
    pub const fn default_title(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Attention => "Attention",
            Self::Warn => "Warning",
            Self::Success => "Done",
            Self::Info => "Info",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationSignal {
    pub kind: SignalKind,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct OmarchyLiveNotif {
    key: String,
    summary: String,
    body: String,
    app: String,
    urgency: u8,
    sticky: bool,
    transient: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct OmarchyQuietState {
    dnd: bool,
}

/// Watches Omarchy's `~/.local/state/omarchy/notifications/{live.json,quiet.json}`
/// to trigger zero-polling RGB pulses and OLED alerts for critical & sticky notifications.
pub struct NotificationBridge {
    state_dir: PathBuf,
    seeded: bool,
    seen_keys: HashSet<String>,
    dnd: bool,
}

impl NotificationBridge {
    #[must_use]
    pub fn new(state_dir: PathBuf) -> Self {
        Self {
            state_dir,
            seeded: false,
            seen_keys: HashSet::new(),
            dnd: false,
        }
    }

    pub fn set_state_dir(&mut self, dir: PathBuf) {
        if self.state_dir != dir {
            self.state_dir = dir;
            self.seeded = false;
            self.seen_keys.clear();
        }
    }

    #[must_use]
    pub fn watch_targets(&self) -> Vec<PathBuf> {
        vec![
            self.state_dir.join("live.json"),
            self.state_dir.join("quiet.json"),
        ]
    }

    #[must_use]
    pub const fn is_dnd(&self) -> bool {
        self.dnd
    }

    /// Seed initial `live.json` & `quiet.json` state on startup without firing boot pulses.
    pub fn seed(&mut self) {
        self.dnd = read_dnd(&self.state_dir);
        self.seen_keys.clear();
        for item in read_live_notifications(&self.state_dir) {
            if !item.key.is_empty() {
                self.seen_keys.insert(item.key);
            }
        }
        self.seeded = true;
    }

    /// Re-read `live.json` & `quiet.json` after `inotify` wakeup.
    /// Returns `(dnd_changed, newly_triggered_signals)`.
    pub fn poll_changes(&mut self, cfg: &NotificationsConfig) -> (bool, Vec<NotificationSignal>) {
        if !self.seeded {
            self.seed();
            return (false, Vec::new());
        }

        let next_dnd = read_dnd(&self.state_dir);
        let dnd_changed = next_dnd != self.dnd;
        self.dnd = next_dnd;

        if !cfg.enabled {
            return (dnd_changed, Vec::new());
        }

        let live = read_live_notifications(&self.state_dir);
        let mut active_keys = HashSet::with_capacity(live.len());
        let mut fired = Vec::new();

        for item in live {
            if item.key.is_empty() {
                continue;
            }
            active_keys.insert(item.key.clone());
            if self.seen_keys.contains(&item.key) || item.transient {
                continue;
            }

            let kind = classify_notification(&item);
            let Some(kind) = kind else {
                continue;
            };
            // Respect Do Not Disturb for non-critical attention alerts; critical breaks through.
            if self.dnd && cfg.respect_dnd && kind != SignalKind::Error {
                continue;
            }

            let title = if !item.summary.trim().is_empty() {
                item.summary.trim().to_string()
            } else if !item.app.trim().is_empty() {
                item.app.trim().to_string()
            } else {
                kind.default_title().to_string()
            };
            let body = item.body.trim().to_string();
            fired.push(NotificationSignal { kind, title, body });
        }

        // Keep `seen_keys` bounded to currently live keys so dismissed/re-used keys stay clean.
        self.seen_keys = active_keys;
        (dnd_changed, fired)
    }
}

fn classify_notification(item: &OmarchyLiveNotif) -> Option<SignalKind> {
    if item.urgency >= 2 {
        return Some(SignalKind::Error);
    }
    let summary_low = item.summary.to_ascii_lowercase();
    if summary_low.contains("crash") || summary_low.contains("failed") {
        return Some(SignalKind::Error);
    }
    if item.sticky
        || item.app.eq_ignore_ascii_case("omarchy-reminder")
        || summary_low.contains("reminder")
    {
        return Some(SignalKind::Attention);
    }
    None
}

fn read_dnd(dir: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(dir.join("quiet.json")) else {
        return false;
    };
    serde_json::from_str::<OmarchyQuietState>(&raw)
        .map(|q| q.dnd)
        .unwrap_or(false)
}

fn read_live_notifications(dir: &Path) -> Vec<OmarchyLiveNotif> {
    let Ok(raw) = fs::read_to_string(dir.join("live.json")) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<OmarchyLiveNotif>>(&raw).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn fires_error_and_attention_signals_respecting_dnd_and_boot_seed() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("live.json"),
            r#"[{"key":"boot1","summary":"Old crash","body":"","app":"omarchy","urgency":2,"sticky":false}]"#,
        )
        .unwrap();
        fs::write(tmp.path().join("quiet.json"), r#"{"dnd":false}"#).unwrap();

        let cfg = NotificationsConfig::default();
        let mut bridge = NotificationBridge::new(tmp.path().to_path_buf());
        bridge.seed();

        // Boot item does not fire
        let (_, fired) = bridge.poll_changes(&cfg);
        assert!(fired.is_empty());

        // New sticky agent alert fires Attention when DND is off
        fs::write(
            tmp.path().join("live.json"),
            r#"[{"key":"k2","summary":"Codex is ready","body":"Make something cool","app":"omarchy-action","urgency":0,"sticky":true}]"#,
        )
        .unwrap();
        let (_, fired) = bridge.poll_changes(&cfg);
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].kind, SignalKind::Attention);
        assert_eq!(fired[0].title, "Codex is ready");

        // Enable DND: sticky is suppressed, critical still breaks through
        fs::write(tmp.path().join("quiet.json"), r#"{"dnd":true}"#).unwrap();
        fs::write(
            tmp.path().join("live.json"),
            r#"[
              {"key":"k3","summary":"Sticky muted","body":"","app":"omarchy-action","urgency":0,"sticky":true},
              {"key":"k4","summary":"Process crashed: app","body":"SIGSEGV","app":"omarchy-action","urgency":2,"sticky":false}
            ]"#,
        )
        .unwrap();
        let (dnd_changed, fired) = bridge.poll_changes(&cfg);
        assert!(dnd_changed);
        assert!(bridge.is_dnd());
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].kind, SignalKind::Error);
    }
}

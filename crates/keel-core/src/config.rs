use crate::{OmarchyTheme, Rgb};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RgbMode {
    #[default]
    Theme,
    Solid,
    Onboard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeStyle {
    #[default]
    Palette,
    Gradient,
    Duotone,
    Accent,
    Focus,
    Aurora,
}

impl ThemeStyle {
    pub const ALL: [Self; 6] = [
        Self::Palette,
        Self::Gradient,
        Self::Duotone,
        Self::Accent,
        Self::Focus,
        Self::Aurora,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Palette => "palette",
            Self::Gradient => "gradient",
            Self::Duotone => "duotone",
            Self::Accent => "accent",
            Self::Focus => "focus",
            Self::Aurora => "aurora",
        }
    }

    #[must_use]
    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&s| s == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    #[must_use]
    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&s| s == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "palette" => Some(Self::Palette),
            "gradient" => Some(Self::Gradient),
            "duotone" => Some(Self::Duotone),
            "accent" => Some(Self::Accent),
            "focus" => Some(Self::Focus),
            "aurora" => Some(Self::Aurora),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RgbConfig {
    pub mode: RgbMode,
    pub style: ThemeStyle,
    pub color: String,
    pub brightness: u8,
    pub dial_rings: bool,
}

impl Default for RgbConfig {
    fn default() -> Self {
        Self {
            mode: RgbMode::Theme,
            style: ThemeStyle::Palette,
            color: "#7aa2f7".to_string(),
            brightness: 85,
            dial_rings: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OmarchyConfig {
    pub theme_file: Option<PathBuf>,
}

/// Optional settings for Omarchy AI agent usage, context, and low-quota RGB alerts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentsConfig {
    /// Override Omarchy agent usage JSON directory
    /// (default: `$XDG_STATE_HOME/omarchy/agents/usage` or `~/.local/state/omarchy/agents/usage`).
    pub usage_dir: Option<PathBuf>,
    /// Override Claude live statusline JSON cache directory (default: `~/.cache/claude-touchbar`).
    pub claude_status_dir: Option<PathBuf>,
    /// Fire a one-shot RGB pulse when remaining quota or context crosses at/below this % (`0` disables).
    pub low_threshold: u8,
    /// Enable keyboard/dial RGB pulses on low-threshold crossings.
    pub rgb_alerts: bool,
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self {
            usage_dir: None,
            claude_status_dir: None,
            low_threshold: 20,
            rgb_alerts: true,
        }
    }
}

/// Internationalization settings (`[i18n]`).
/// When `locale = "auto"` (default), follows Omarchy's `~/.config/omarchy/language` live via `inotify`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct I18nConfig {
    /// `"auto"` (follow Omarchy), or explicit `"en"`, `"fr"`, `"de"`, `"ja"`.
    pub locale: String,
}

impl Default for I18nConfig {
    fn default() -> Self {
        Self {
            locale: "auto".to_string(),
        }
    }
}

/// Reactive Omarchy desktop notification bridge (`[notifications]`).
/// Watches `~/.local/state/omarchy/notifications/live.json` & `quiet.json` via `inotify`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationsConfig {
    pub enabled: bool,
    pub rgb_pulses: bool,
    pub oled_toasts: bool,
    pub respect_dnd: bool,
    pub state_dir: Option<PathBuf>,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            rgb_pulses: true,
            oled_toasts: true,
            respect_dnd: true,
            state_dir: None,
        }
    }
}

/// Display layout for a Stream Deck page on devices with an LCD screen (e.g. Galleon 100 SD OLED
/// or Stream Deck+ touch strip). When a page omits `screen`, it inherits page 1's screen layout
/// (defaulting to `Default`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScreenLayout {
    #[default]
    Default,
    Agents,
    Media,
    System,
}

/// Action executed when a Stream Deck key is pressed or a dial is turned/pressed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ActionConfig {
    None,
    Exec {
        command: String,
    },
    Hyprland {
        dispatch: String,
    },
    Volume {
        step: i8,
    },
    Mute,
    Media {
        command: String,
    },
    Key {
        key: String,
    },
    Page {
        target: String,
    },
    Rgb {
        command: String,
        #[serde(default)]
        color: Option<String>,
    },
    RgbBrightness {
        step: i8,
    },
    WorkspaceStep,
    /// Live AI agent usage gauge reading Omarchy's `~/.local/state/omarchy/agents/usage/<agent>.json`.
    /// Tapping cycles between available limit buckets (Session / Weekly / Fable / Today's tokens).
    AgentUsage {
        agent: String,
    },
    /// Live AI agent context-window remaining gauge (`claude`, `codex`, `agy`).
    /// Tapping shows a detailed model/token toast on decks with screens.
    AgentContext {
        agent: String,
    },
    /// Live Fast Mode toggle (`claude` `~/.claude/settings.json`, `codex` `~/.codex/config.toml`).
    AgentFast {
        agent: String,
    },
    /// Trigger `omarchy-agent-usage-update --limits-only` (optionally scoped to one agent).
    AgentRefresh {
        #[serde(default)]
        agent: Option<String>,
    },
    /// Toggle Omarchy's native Agents bar panel (`omarchy-shell shell toggle omarchy.agents`).
    AgentPanel,
    /// Launch a coding agent in Omarchy's default terminal (`omarchy-agent --agent <agent>`).
    AgentLaunch {
        agent: String,
    },
    /// Cycle or set the active keyboard RGB theme style (`"next"`, `"prev"`, or style name).
    RgbStyle {
        #[serde(default = "default_next")]
        target: String,
    },
    /// Step all `AgentUsage` tiles on the active page to the next/previous quota bucket (for dials).
    AgentBucketStep,
    /// Control the built-in Focus Timer (`"toggle"`, `"reset"`, or `"step"` from a dial).
    FocusTimer {
        #[serde(default = "default_toggle")]
        command: String,
        #[serde(default)]
        minutes: Option<u16>,
    },
    /// Toggle a native Omarchy desktop feature (`"nightlight"`, `"dnd"`, `"idle"`).
    OmarchyToggle {
        target: String,
    },
    /// Emit a semantic RGB + OLED signal (`"error"`, `"attention"`, `"warn"`, `"success"`, `"info"`).
    Signal {
        kind: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        body: Option<String>,
    },
}

fn default_next() -> String {
    "next".to_string()
}

fn default_toggle() -> String {
    "toggle".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyConfig {
    pub key: u8,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub sublabel: Option<String>,
    #[serde(default)]
    pub icon: Option<PathBuf>,
    #[serde(default)]
    pub color: Option<String>,
    pub action: ActionConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageConfig {
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    /// Optional display layout for this page. When omitted, inherits page 1's `screen`
    /// (falling back to `ScreenLayout::Default`).
    #[serde(default)]
    pub screen: Option<ScreenLayout>,
    /// Optional per-page dial bindings (e.g. Track/Source on Media, Focus on System).
    /// When omitted, inherits the deck's top-level `dials`.
    #[serde(default)]
    pub dials: Option<Vec<DialConfig>>,
    #[serde(default)]
    pub keys: Vec<KeyConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialConfig {
    pub dial: u8,
    pub title: String,
    #[serde(default)]
    pub turn: Option<ActionConfig>,
    #[serde(default)]
    pub press: Option<ActionConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeckConfig {
    pub enabled: bool,
    pub brightness: u8,
    pub pages: Vec<PageConfig>,
    pub dials: Vec<DialConfig>,
}

impl Default for DeckConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            brightness: 80,
            pages: Vec::new(),
            dials: Vec::new(),
        }
    }
}

impl DeckConfig {
    /// Resolve the active screen layout for `page_idx`:
    /// uses that page's explicit `screen` if supplied, otherwise inherits page 1's `screen`,
    /// falling back to `ScreenLayout::Default`.
    #[must_use]
    pub fn effective_screen(&self, page_idx: usize) -> ScreenLayout {
        self.pages
            .get(page_idx)
            .and_then(|p| p.screen)
            .or_else(|| self.pages.first().and_then(|p| p.screen))
            .unwrap_or_default()
    }

    /// Resolve active dial bindings for `page_idx`: uses per-page `dials` when present,
    /// otherwise falls back to the deck-wide `dials`.
    #[must_use]
    pub fn effective_dials(&self, page_idx: usize) -> &[DialConfig] {
        self.pages
            .get(page_idx)
            .and_then(|p| p.dials.as_deref())
            .filter(|d| !d.is_empty())
            .unwrap_or(&self.dials)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub rgb: RgbConfig,
    pub omarchy: OmarchyConfig,
    pub i18n: I18nConfig,
    pub notifications: NotificationsConfig,
    pub agents: AgentsConfig,
    pub decks: BTreeMap<String, DeckConfig>,
}

impl Config {
    #[must_use]
    pub fn default_config_path() -> PathBuf {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            return PathBuf::from(xdg).join("keel/config.toml");
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home).join(".config/keel/config.toml")
    }

    #[must_use]
    pub fn default_socket_path() -> PathBuf {
        if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR")
            && !runtime.is_empty()
        {
            return PathBuf::from(runtime).join("keel.sock");
        }
        let user = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
        PathBuf::from(format!("/tmp/keel-{user}.sock"))
    }

    pub fn load_or_default(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        Self::load(path)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)
            .with_context(|| format!("failed to read config at {}", path.display()))?;
        let cfg: Self = toml::from_str(&content)
            .with_context(|| format!("invalid TOML in {}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<()> {
        if self.rgb.brightness > 100 {
            bail!(
                "rgb.brightness must be between 0 and 100 (got {})",
                self.rgb.brightness
            );
        }
        Rgb::parse_spec(&self.rgb.color)
            .with_context(|| format!("invalid rgb.color '{}'", self.rgb.color))?;
        for (slug, deck) in &self.decks {
            if deck.brightness > 100 {
                bail!("decks.{slug}.brightness must be between 0 and 100");
            }
        }
        if self.agents.low_threshold > 100 {
            bail!(
                "agents.low_threshold must be between 0 and 100 (got {})",
                self.agents.low_threshold
            );
        }
        let loc = self.i18n.locale.trim();
        if !loc.is_empty()
            && !loc.eq_ignore_ascii_case("auto")
            && crate::Locale::parse(loc).is_none()
        {
            bail!(
                "invalid i18n.locale '{}' (expected auto, en, fr, de, or ja)",
                self.i18n.locale
            );
        }
        Ok(())
    }

    #[must_use]
    pub fn resolved_locale(&self) -> crate::Locale {
        let lang_file = crate::Locale::omarchy_language_file();
        crate::Locale::resolve(Some(&self.i18n.locale), &lang_file)
    }

    #[must_use]
    pub fn notifications_state_dir(&self) -> PathBuf {
        if let Some(dir) = &self.notifications.state_dir {
            return expand_tilde(dir);
        }
        if let Ok(state) = std::env::var("XDG_STATE_HOME")
            && !state.is_empty()
        {
            return PathBuf::from(state).join("omarchy/notifications");
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home).join(".local/state/omarchy/notifications")
    }

    #[must_use]
    pub fn agent_paths(&self) -> crate::agents::AgentPaths {
        let usage = self.agents.usage_dir.as_deref().map(expand_tilde);
        let claude_status = self.agents.claude_status_dir.as_deref().map(expand_tilde);
        crate::agents::AgentPaths::resolve(usage.as_deref(), claude_status.as_deref())
    }

    #[must_use]
    pub fn theme_file(&self) -> PathBuf {
        match &self.omarchy.theme_file {
            Some(path) => expand_tilde(path),
            None => OmarchyTheme::default_path(),
        }
    }

    /// Return the configured `DeckConfig` for `slug`, merging custom `pages` and `dials`
    /// independently over sensible built-in Omarchy defaults for each device's layout.
    #[must_use]
    pub fn deck_config_for(&self, slug: &str) -> DeckConfig {
        let mut merged = builtin_deck_config(slug);
        if let Some(cfg) = self.decks.get(slug) {
            merged.enabled = cfg.enabled;
            merged.brightness = cfg.brightness;
            if !cfg.pages.is_empty() {
                merged.pages = cfg.pages.clone();
            }
            if !cfg.dials.is_empty() {
                merged.dials = cfg.dials.clone();
            }
        }
        for page in &mut merged.pages {
            for key in &mut page.keys {
                if let Some(icon) = key.icon.as_mut() {
                    *icon = expand_tilde(icon);
                }
            }
        }
        merged
    }
}

fn k(key: u8, label: &str, sub: Option<&str>, action: ActionConfig) -> KeyConfig {
    KeyConfig {
        key,
        label: label.to_string(),
        sublabel: sub.map(ToString::to_string),
        icon: None,
        color: None,
        action,
    }
}

fn builtin_deck_config(slug: &str) -> DeckConfig {
    match slug {
        "galleon-100-sd" => DeckConfig {
            enabled: true,
            brightness: 80,
            pages: vec![
                PageConfig {
                    name: "Media".to_string(),
                    color: None,
                    screen: Some(ScreenLayout::Media),
                    dials: None,
                    keys: vec![
                        k(
                            0,
                            "Prev",
                            None,
                            ActionConfig::Media {
                                command: "previous".into(),
                            },
                        ),
                        k(
                            1,
                            "Play",
                            Some("Pause"),
                            ActionConfig::Media {
                                command: "play-pause".into(),
                            },
                        ),
                        k(
                            2,
                            "Next",
                            None,
                            ActionConfig::Media {
                                command: "next".into(),
                            },
                        ),
                        k(3, "Vol -", Some("-5%"), ActionConfig::Volume { step: -5 }),
                        k(4, "Mute", None, ActionConfig::Mute),
                        k(5, "Vol +", Some("+5%"), ActionConfig::Volume { step: 5 }),
                        k(
                            6,
                            "Source",
                            Some("Media"),
                            ActionConfig::Media {
                                command: "source-switch".into(),
                            },
                        ),
                        k(
                            7,
                            "Pulse",
                            Some("RGB"),
                            ActionConfig::Rgb {
                                command: "pulse".into(),
                                color: Some("green".into()),
                            },
                        ),
                        k(
                            8,
                            "Audio",
                            Some("Out"),
                            ActionConfig::Exec {
                                command: "omarchy-audio-output-switch".into(),
                            },
                        ),
                        k(
                            9,
                            "WS 1",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "workspace 1".into(),
                            },
                        ),
                        k(
                            10,
                            "WS 2",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "workspace 2".into(),
                            },
                        ),
                        k(
                            11,
                            "WS 3",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "workspace 3".into(),
                            },
                        ),
                    ],
                },
                PageConfig {
                    name: "Agents".to_string(),
                    color: Some("#7dcfff".into()),
                    screen: Some(ScreenLayout::Agents),
                    dials: None,
                    // Column-per-agent layout on the 3x4 grid:
                    //   Col 0 (Claude): Usage, Context, Fast, Open
                    //   Col 1 (Codex):  Usage, Context, Fast, Open
                    //   Col 2 (Gemini): Usage, Refresh, Agents Panel, Open
                    keys: vec![
                        // Row 0: Usage gauges
                        k(
                            0,
                            "Claude",
                            Some("Left"),
                            ActionConfig::AgentUsage {
                                agent: "claude".into(),
                            },
                        ),
                        k(
                            1,
                            "Codex",
                            Some("Left"),
                            ActionConfig::AgentUsage {
                                agent: "codex".into(),
                            },
                        ),
                        k(
                            2,
                            "Gemini",
                            Some("Left"),
                            ActionConfig::AgentUsage {
                                agent: "agy".into(),
                            },
                        ),
                        // Row 1: Context remaining + Refresh
                        k(
                            3,
                            "Claude",
                            Some("Ctx"),
                            ActionConfig::AgentContext {
                                agent: "claude".into(),
                            },
                        ),
                        k(
                            4,
                            "Codex",
                            Some("Ctx"),
                            ActionConfig::AgentContext {
                                agent: "codex".into(),
                            },
                        ),
                        k(
                            5,
                            "Refresh",
                            Some("Usage"),
                            ActionConfig::AgentRefresh { agent: None },
                        ),
                        // Row 2: Fast Mode toggles + Agents panel
                        k(
                            6,
                            "Claude",
                            Some("Fast"),
                            ActionConfig::AgentFast {
                                agent: "claude".into(),
                            },
                        ),
                        k(
                            7,
                            "Codex",
                            Some("Fast"),
                            ActionConfig::AgentFast {
                                agent: "codex".into(),
                            },
                        ),
                        k(8, "Agents", Some("Panel"), ActionConfig::AgentPanel),
                        // Row 3: Launchers
                        k(
                            9,
                            "Claude",
                            Some("Open"),
                            ActionConfig::AgentLaunch {
                                agent: "claude".into(),
                            },
                        ),
                        k(
                            10,
                            "Codex",
                            Some("Open"),
                            ActionConfig::AgentLaunch {
                                agent: "codex".into(),
                            },
                        ),
                        k(
                            11,
                            "Agy",
                            Some("Open"),
                            ActionConfig::AgentLaunch {
                                agent: "agy".into(),
                            },
                        ),
                    ],
                },
                PageConfig {
                    name: "System".to_string(),
                    color: Some("#449dab".into()),
                    screen: Some(ScreenLayout::System),
                    dials: None,
                    keys: vec![
                        // Row 0: Focus & Omarchy desktop toggles
                        k(
                            0,
                            "Focus",
                            Some("Timer"),
                            ActionConfig::FocusTimer {
                                command: "toggle".into(),
                                minutes: None,
                            },
                        ),
                        k(
                            1,
                            "Night",
                            Some("Sync"),
                            ActionConfig::OmarchyToggle {
                                target: "nightlight".into(),
                            },
                        ),
                        k(
                            2,
                            "DND",
                            None,
                            ActionConfig::OmarchyToggle {
                                target: "dnd".into(),
                            },
                        ),
                        // Row 1: Quick Omarchy workflows
                        k(
                            3,
                            "Remind",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-reminder -i".into(),
                            },
                        ),
                        k(
                            4,
                            "Theme",
                            Some("Menu"),
                            ActionConfig::Exec {
                                command: "omarchy-menu toggle theme".into(),
                            },
                        ),
                        k(
                            5,
                            "Style",
                            Some("RGB"),
                            ActionConfig::RgbStyle {
                                target: "next".into(),
                            },
                        ),
                        // Row 2: Daily launchers
                        k(
                            6,
                            "Browser",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-launch-browser".into(),
                            },
                        ),
                        k(
                            7,
                            "Term",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-launch-terminal".into(),
                            },
                        ),
                        k(
                            8,
                            "Files",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-launch-files".into(),
                            },
                        ),
                        // Row 3: Capture, window, lock
                        k(
                            9,
                            "Snap",
                            Some("Shot"),
                            ActionConfig::Exec {
                                command: "omarchy-capture-screenshot".into(),
                            },
                        ),
                        k(
                            10,
                            "Float",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "togglefloating".into(),
                            },
                        ),
                        k(
                            11,
                            "Lock",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-system-lock".into(),
                            },
                        ),
                    ],
                },
                PageConfig {
                    name: "Numpad".to_string(),
                    color: Some("#9ece6a".into()),
                    screen: Some(ScreenLayout::Default),
                    dials: None,
                    keys: vec![
                        k(0, "7", None, ActionConfig::Key { key: "kp7".into() }),
                        k(1, "8", None, ActionConfig::Key { key: "kp8".into() }),
                        k(2, "9", None, ActionConfig::Key { key: "kp9".into() }),
                        k(3, "4", None, ActionConfig::Key { key: "kp4".into() }),
                        k(4, "5", None, ActionConfig::Key { key: "kp5".into() }),
                        k(5, "6", None, ActionConfig::Key { key: "kp6".into() }),
                        k(6, "1", None, ActionConfig::Key { key: "kp1".into() }),
                        k(7, "2", None, ActionConfig::Key { key: "kp2".into() }),
                        k(8, "3", None, ActionConfig::Key { key: "kp3".into() }),
                        k(9, "0", None, ActionConfig::Key { key: "kp0".into() }),
                        k(
                            10,
                            ".",
                            None,
                            ActionConfig::Key {
                                key: "kpdot".into(),
                            },
                        ),
                        k(
                            11,
                            "Enter",
                            None,
                            ActionConfig::Key {
                                key: "kpenter".into(),
                            },
                        ),
                    ],
                },
            ],
            dials: vec![
                DialConfig {
                    dial: 0,
                    title: "Page".to_string(),
                    turn: Some(ActionConfig::Page {
                        target: "step".into(),
                    }),
                    press: Some(ActionConfig::Rgb {
                        command: "pulse".into(),
                        color: Some("green".into()),
                    }),
                },
                DialConfig {
                    dial: 1,
                    title: "Volume".to_string(),
                    turn: Some(ActionConfig::Volume { step: 2 }),
                    press: Some(ActionConfig::Mute),
                },
            ],
        },
        "stream-deck-plus" => DeckConfig {
            enabled: true,
            brightness: 80,
            pages: vec![
                PageConfig {
                    name: "Omarchy".to_string(),
                    color: None,
                    screen: None,
                    dials: None,
                    keys: vec![
                        k(
                            0,
                            "WS 1",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "workspace 1".into(),
                            },
                        ),
                        k(
                            1,
                            "WS 2",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "workspace 2".into(),
                            },
                        ),
                        k(
                            2,
                            "WS 3",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "workspace 3".into(),
                            },
                        ),
                        k(
                            3,
                            "WS 4",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "workspace 4".into(),
                            },
                        ),
                        k(
                            4,
                            "Prev",
                            None,
                            ActionConfig::Media {
                                command: "previous".into(),
                            },
                        ),
                        k(
                            5,
                            "Play",
                            Some("Pause"),
                            ActionConfig::Media {
                                command: "play-pause".into(),
                            },
                        ),
                        k(
                            6,
                            "Next",
                            None,
                            ActionConfig::Media {
                                command: "next".into(),
                            },
                        ),
                        k(
                            7,
                            "Pulse",
                            Some("RGB"),
                            ActionConfig::Rgb {
                                command: "pulse".into(),
                                color: Some("green".into()),
                            },
                        ),
                    ],
                },
                PageConfig {
                    name: "Agents".to_string(),
                    color: Some("#7dcfff".into()),
                    // Keep the default 4-dial touch strip on Stream Deck+ so the 4 physical dials
                    // stay cleanly labeled instead of duplicating the 8 agent keys below.
                    screen: None,
                    dials: Some(vec![
                        DialConfig {
                            dial: 0,
                            title: "Page".to_string(),
                            turn: Some(ActionConfig::Page {
                                target: "step".into(),
                            }),
                            press: Some(ActionConfig::Page {
                                target: "next".into(),
                            }),
                        },
                        DialConfig {
                            dial: 1,
                            title: "Volume".to_string(),
                            turn: Some(ActionConfig::Volume { step: 2 }),
                            press: Some(ActionConfig::Mute),
                        },
                        DialConfig {
                            dial: 2,
                            title: "View".to_string(),
                            turn: Some(ActionConfig::AgentBucketStep),
                            press: Some(ActionConfig::AgentRefresh { agent: None }),
                        },
                        DialConfig {
                            dial: 3,
                            title: "RGB".to_string(),
                            turn: Some(ActionConfig::RgbBrightness { step: 5 }),
                            press: Some(ActionConfig::RgbStyle {
                                target: "next".into(),
                            }),
                        },
                    ]),
                    keys: vec![
                        k(
                            0,
                            "Claude",
                            Some("Left"),
                            ActionConfig::AgentUsage {
                                agent: "claude".into(),
                            },
                        ),
                        k(
                            1,
                            "Codex",
                            Some("Left"),
                            ActionConfig::AgentUsage {
                                agent: "codex".into(),
                            },
                        ),
                        k(
                            2,
                            "Gemini",
                            Some("Left"),
                            ActionConfig::AgentUsage {
                                agent: "agy".into(),
                            },
                        ),
                        k(
                            3,
                            "Claude",
                            Some("Ctx"),
                            ActionConfig::AgentContext {
                                agent: "claude".into(),
                            },
                        ),
                        k(
                            4,
                            "Claude",
                            Some("Fast"),
                            ActionConfig::AgentFast {
                                agent: "claude".into(),
                            },
                        ),
                        k(
                            5,
                            "Codex",
                            Some("Fast"),
                            ActionConfig::AgentFast {
                                agent: "codex".into(),
                            },
                        ),
                        k(
                            6,
                            "Refresh",
                            Some("Usage"),
                            ActionConfig::AgentRefresh { agent: None },
                        ),
                        k(7, "Agents", Some("Panel"), ActionConfig::AgentPanel),
                    ],
                },
                PageConfig {
                    name: "Media".to_string(),
                    color: Some("#ad8ee6".into()),
                    screen: Some(ScreenLayout::Default),
                    dials: Some(vec![
                        DialConfig {
                            dial: 0,
                            title: "Page".to_string(),
                            turn: Some(ActionConfig::Page {
                                target: "step".into(),
                            }),
                            press: Some(ActionConfig::Page {
                                target: "next".into(),
                            }),
                        },
                        DialConfig {
                            dial: 1,
                            title: "Volume".to_string(),
                            turn: Some(ActionConfig::Volume { step: 2 }),
                            press: Some(ActionConfig::Mute),
                        },
                        DialConfig {
                            dial: 2,
                            title: "Track".to_string(),
                            turn: Some(ActionConfig::Media {
                                command: "step".into(),
                            }),
                            press: Some(ActionConfig::Media {
                                command: "play-pause".into(),
                            }),
                        },
                        DialConfig {
                            dial: 3,
                            title: "Source".to_string(),
                            turn: Some(ActionConfig::Media {
                                command: "source-step".into(),
                            }),
                            press: Some(ActionConfig::Exec {
                                command: "omarchy-audio-output-switch".into(),
                            }),
                        },
                    ]),
                    keys: vec![
                        k(
                            0,
                            "Prev",
                            None,
                            ActionConfig::Media {
                                command: "previous".into(),
                            },
                        ),
                        k(
                            1,
                            "Play",
                            Some("Pause"),
                            ActionConfig::Media {
                                command: "play-pause".into(),
                            },
                        ),
                        k(
                            2,
                            "Next",
                            None,
                            ActionConfig::Media {
                                command: "next".into(),
                            },
                        ),
                        k(3, "Mute", None, ActionConfig::Mute),
                        k(
                            4,
                            "Source",
                            Some("Media"),
                            ActionConfig::Media {
                                command: "source-switch".into(),
                            },
                        ),
                        k(
                            5,
                            "Audio",
                            Some("Out"),
                            ActionConfig::Exec {
                                command: "omarchy-audio-output-switch".into(),
                            },
                        ),
                        k(
                            6,
                            "Night",
                            None,
                            ActionConfig::OmarchyToggle {
                                target: "nightlight".into(),
                            },
                        ),
                        k(
                            7,
                            "DND",
                            None,
                            ActionConfig::OmarchyToggle {
                                target: "dnd".into(),
                            },
                        ),
                    ],
                },
                PageConfig {
                    name: "System".to_string(),
                    color: Some("#449dab".into()),
                    screen: Some(ScreenLayout::Default),
                    dials: Some(vec![
                        DialConfig {
                            dial: 0,
                            title: "Page".to_string(),
                            turn: Some(ActionConfig::Page {
                                target: "step".into(),
                            }),
                            press: Some(ActionConfig::Page {
                                target: "next".into(),
                            }),
                        },
                        DialConfig {
                            dial: 1,
                            title: "Volume".to_string(),
                            turn: Some(ActionConfig::Volume { step: 2 }),
                            press: Some(ActionConfig::Mute),
                        },
                        DialConfig {
                            dial: 2,
                            title: "Focus".to_string(),
                            turn: Some(ActionConfig::FocusTimer {
                                command: "step".into(),
                                minutes: Some(5),
                            }),
                            press: Some(ActionConfig::FocusTimer {
                                command: "toggle".into(),
                                minutes: None,
                            }),
                        },
                        DialConfig {
                            dial: 3,
                            title: "RGB".to_string(),
                            turn: Some(ActionConfig::RgbBrightness { step: 5 }),
                            press: Some(ActionConfig::RgbStyle {
                                target: "next".into(),
                            }),
                        },
                    ]),
                    keys: vec![
                        k(
                            0,
                            "Term",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-launch-terminal".into(),
                            },
                        ),
                        k(
                            1,
                            "Browser",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-launch-browser".into(),
                            },
                        ),
                        k(
                            2,
                            "Files",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-launch-files".into(),
                            },
                        ),
                        k(
                            3,
                            "Snap",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-capture-screenshot".into(),
                            },
                        ),
                        k(
                            4,
                            "Night",
                            None,
                            ActionConfig::OmarchyToggle {
                                target: "nightlight".into(),
                            },
                        ),
                        k(
                            5,
                            "DND",
                            None,
                            ActionConfig::OmarchyToggle {
                                target: "dnd".into(),
                            },
                        ),
                        k(
                            6,
                            "Remind",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-reminder -i".into(),
                            },
                        ),
                        k(
                            7,
                            "Lock",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-system-lock".into(),
                            },
                        ),
                    ],
                },
            ],
            dials: vec![
                DialConfig {
                    dial: 0,
                    title: "Page".to_string(),
                    turn: Some(ActionConfig::Page {
                        target: "step".into(),
                    }),
                    press: Some(ActionConfig::Page {
                        target: "next".into(),
                    }),
                },
                DialConfig {
                    dial: 1,
                    title: "Volume".to_string(),
                    turn: Some(ActionConfig::Volume { step: 2 }),
                    press: Some(ActionConfig::Mute),
                },
                DialConfig {
                    dial: 2,
                    title: "Space".to_string(),
                    turn: Some(ActionConfig::WorkspaceStep),
                    press: Some(ActionConfig::Hyprland {
                        dispatch: "workspace previous_per_monitor".into(),
                    }),
                },
                DialConfig {
                    dial: 3,
                    title: "RGB".to_string(),
                    turn: Some(ActionConfig::RgbBrightness { step: 5 }),
                    press: Some(ActionConfig::RgbStyle {
                        target: "next".into(),
                    }),
                },
            ],
        },
        _ => DeckConfig {
            // Compact 6-key layout (Stream Deck Mini or unknown device)
            enabled: true,
            brightness: 80,
            pages: vec![
                PageConfig {
                    name: "Quick".to_string(),
                    color: None,
                    screen: None,
                    dials: None,
                    keys: vec![
                        k(
                            0,
                            "Prev",
                            None,
                            ActionConfig::Media {
                                command: "previous".into(),
                            },
                        ),
                        k(
                            1,
                            "Play",
                            None,
                            ActionConfig::Media {
                                command: "play-pause".into(),
                            },
                        ),
                        k(
                            2,
                            "Next",
                            None,
                            ActionConfig::Media {
                                command: "next".into(),
                            },
                        ),
                        k(3, "Mute", None, ActionConfig::Mute),
                        k(
                            4,
                            "Pulse",
                            Some("RGB"),
                            ActionConfig::Rgb {
                                command: "pulse".into(),
                                color: Some("green".into()),
                            },
                        ),
                        k(
                            5,
                            "Next",
                            Some("Page"),
                            ActionConfig::Page {
                                target: "next".into(),
                            },
                        ),
                    ],
                },
                PageConfig {
                    name: "Agents".to_string(),
                    color: Some("#7dcfff".into()),
                    screen: None,
                    dials: None,
                    keys: vec![
                        k(
                            0,
                            "Claude",
                            Some("Left"),
                            ActionConfig::AgentUsage {
                                agent: "claude".into(),
                            },
                        ),
                        k(
                            1,
                            "Codex",
                            Some("Left"),
                            ActionConfig::AgentUsage {
                                agent: "codex".into(),
                            },
                        ),
                        k(
                            2,
                            "Gemini",
                            Some("Left"),
                            ActionConfig::AgentUsage {
                                agent: "agy".into(),
                            },
                        ),
                        k(
                            3,
                            "Claude",
                            Some("Ctx"),
                            ActionConfig::AgentContext {
                                agent: "claude".into(),
                            },
                        ),
                        k(
                            4,
                            "Claude",
                            Some("Fast"),
                            ActionConfig::AgentFast {
                                agent: "claude".into(),
                            },
                        ),
                        k(
                            5,
                            "Next",
                            Some("Page"),
                            ActionConfig::Page {
                                target: "next".into(),
                            },
                        ),
                    ],
                },
                PageConfig {
                    name: "Spaces".to_string(),
                    color: Some("#449dab".into()),
                    screen: None,
                    dials: None,
                    keys: vec![
                        k(
                            0,
                            "WS 1",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "workspace 1".into(),
                            },
                        ),
                        k(
                            1,
                            "WS 2",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "workspace 2".into(),
                            },
                        ),
                        k(
                            2,
                            "WS 3",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "workspace 3".into(),
                            },
                        ),
                        k(
                            3,
                            "WS 4",
                            None,
                            ActionConfig::Hyprland {
                                dispatch: "workspace 4".into(),
                            },
                        ),
                        k(
                            4,
                            "Term",
                            None,
                            ActionConfig::Exec {
                                command: "omarchy-launch-terminal".into(),
                            },
                        ),
                        k(
                            5,
                            "Back",
                            Some("Page"),
                            ActionConfig::Page {
                                target: "next".into(),
                            },
                        ),
                    ],
                },
            ],
            dials: Vec::new(),
        },
    }
}

fn expand_tilde(path: &Path) -> PathBuf {
    if let Some(s) = path.to_str()
        && let Some(rest) = s.strip_prefix("~/")
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        return PathBuf::from(home).join(rest);
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_loads_and_validates() {
        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config.example.toml");
        let cfg = Config::load(&example).unwrap();
        assert_eq!(cfg.rgb.brightness, 85);
        assert_eq!(cfg.agents.low_threshold, 20);
    }

    #[test]
    fn default_config_is_theme_sync_and_valid() {
        let cfg = Config::default();
        assert_eq!(cfg.rgb.mode, RgbMode::Theme);
        assert_eq!(cfg.rgb.style, ThemeStyle::Palette);
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.deck_config_for("galleon-100-sd").pages.len(), 4);
        assert_eq!(cfg.deck_config_for("stream-deck-plus").dials.len(), 4);
        assert_eq!(
            cfg.deck_config_for("stream-deck-mini").pages[0].keys.len(),
            6
        );
    }

    #[test]
    fn effective_screen_uses_page_override_or_inherits_page_one() {
        let deck = DeckConfig {
            pages: vec![
                PageConfig {
                    name: "Home".into(),
                    color: None,
                    screen: Some(ScreenLayout::Agents),
                    dials: None,
                    keys: Vec::new(),
                },
                PageConfig {
                    name: "Tools".into(),
                    color: None,
                    screen: None,
                    dials: None,
                    keys: Vec::new(),
                },
                PageConfig {
                    name: "Clock".into(),
                    color: None,
                    screen: Some(ScreenLayout::Default),
                    dials: None,
                    keys: Vec::new(),
                },
            ],
            ..DeckConfig::default()
        };
        assert_eq!(deck.effective_screen(0), ScreenLayout::Agents);
        assert_eq!(deck.effective_screen(1), ScreenLayout::Agents);
        assert_eq!(deck.effective_screen(2), ScreenLayout::Default);
    }

    #[test]
    fn rejects_invalid_brightness_and_unknown_fields() {
        let bad_bright: Config = toml::from_str("[rgb]\nbrightness = 120\n").unwrap();
        assert!(bad_bright.validate().is_err());

        let unknown: Result<Config, _> = toml::from_str("[rgb]\nnot_a_key = true\n");
        assert!(unknown.is_err());
    }

    #[test]
    fn partial_deck_override_preserves_builtin_pages_and_expands_tilde_icon() {
        let raw = r#"
[decks.stream-deck-plus]
brightness = 60

[[decks.stream-deck-plus.dials]]
dial = 0
title = "Custom"
"#;
        let cfg: Config = toml::from_str(raw).unwrap();
        let merged = cfg.deck_config_for("stream-deck-plus");
        assert_eq!(merged.brightness, 60);
        assert_eq!(merged.dials.len(), 1);
        assert_eq!(merged.dials[0].title, "Custom");
        assert_eq!(merged.pages.len(), 4);
        assert_eq!(merged.effective_dials(0)[0].title, "Custom");
        // Page 1 (Agents) ships its own per-page dial set including View & RGB
        assert_eq!(merged.effective_dials(1)[2].title, "View");

        let expanded = expand_tilde(Path::new("~/icons/test.svg"));
        assert!(!expanded.to_string_lossy().starts_with("~/"));
    }
}

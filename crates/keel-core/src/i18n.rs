use chrono::{Datelike, Local, Weekday};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Supported UI display locales (following Omarchy's `~/.config/omarchy/language` codes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Locale {
    #[default]
    En,
    Fr,
    De,
    Ja,
}

impl Locale {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Fr => "fr",
            Self::De => "de",
            Self::Ja => "ja",
        }
    }

    #[must_use]
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Fr => "Français",
            Self::De => "Deutsch",
            Self::Ja => "日本語",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_ascii_lowercase().replace('_', "-");
        let base = norm.split(['-', '.', '@']).next().unwrap_or("").trim();
        match base {
            "en" | "english" | "c" | "posix" => Some(Self::En),
            "fr" | "french" | "francais" | "français" => Some(Self::Fr),
            "de" | "german" | "deutsch" => Some(Self::De),
            "ja" | "jp" | "japanese" | "日本語" => Some(Self::Ja),
            _ => None,
        }
    }

    /// Canonical path to Omarchy's live language file (`$OMARCHY_LANGUAGE_FILE` or `~/.config/omarchy/language`).
    #[must_use]
    pub fn omarchy_language_file() -> PathBuf {
        if let Ok(path) = std::env::var("OMARCHY_LANGUAGE_FILE")
            && !path.is_empty()
        {
            return PathBuf::from(path);
        }
        if let Ok(cfg) = std::env::var("XDG_CONFIG_HOME")
            && !cfg.is_empty()
        {
            return PathBuf::from(cfg).join("omarchy/language");
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home).join(".config/omarchy/language")
    }

    /// Resolve active locale from config override (`"auto"` or explicit code), Omarchy's
    /// live `~/.config/omarchy/language`, and finally `LC_ALL`/`LANG`.
    #[must_use]
    pub fn resolve(config_override: Option<&str>, language_file: &Path) -> Self {
        if let Some(raw) = config_override {
            let trimmed = raw.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case("auto")
                && let Some(loc) = Self::parse(trimmed)
            {
                return loc;
            }
        }
        if let Ok(raw) = fs::read_to_string(language_file)
            && let Some(loc) = Self::parse(&raw)
        {
            return loc;
        }
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(key)
                && let Some(loc) = Self::parse(&val)
            {
                return loc;
            }
        }
        Self::En
    }

    /// Return the static localized string catalog for this locale.
    #[must_use]
    pub const fn strings(self) -> &'static Strings {
        match self {
            Self::En => &EN_STRINGS,
            Self::Fr => &FR_STRINGS,
            Self::De => &DE_STRINGS,
            Self::Ja => &JA_STRINGS,
        }
    }

    /// Format compact header date/clock string (`11:15 · Sun 6` / `11:15 · dim. 6` / `11:15 · So 6` / `11:15 · 6日(日)`).
    #[must_use]
    pub fn format_compact_clock(self, now: chrono::DateTime<Local>) -> String {
        let hm = now.format("%H:%M");
        let day = now.day();
        let wd = self.short_weekday(now.weekday());
        match self {
            Self::Ja => format!("{hm} · {day}日({wd})"),
            Self::En | Self::Fr | Self::De => format!("{hm} · {wd} {day}"),
        }
    }

    /// Format full date line for the spacious Galleon clock screen.
    #[must_use]
    pub fn format_long_date(self, now: chrono::DateTime<Local>) -> String {
        let day = now.day();
        let month = self.short_month(now.month());
        let wd = self.long_weekday(now.weekday());
        match self {
            Self::En => format!("{wd}, {month} {day}"),
            Self::Fr => format!("{wd} {day} {month}"),
            Self::De => format!("{wd}, {day}. {month}"),
            Self::Ja => format!(
                "{}月{day}日 ({})",
                now.month(),
                self.short_weekday(now.weekday())
            ),
        }
    }

    #[must_use]
    const fn short_weekday(self, wd: Weekday) -> &'static str {
        match (self, wd) {
            (Self::En, Weekday::Mon) => "Mon",
            (Self::En, Weekday::Tue) => "Tue",
            (Self::En, Weekday::Wed) => "Wed",
            (Self::En, Weekday::Thu) => "Thu",
            (Self::En, Weekday::Fri) => "Fri",
            (Self::En, Weekday::Sat) => "Sat",
            (Self::En, Weekday::Sun) => "Sun",
            (Self::Fr, Weekday::Mon) => "lun.",
            (Self::Fr, Weekday::Tue) => "mar.",
            (Self::Fr, Weekday::Wed) => "mer.",
            (Self::Fr, Weekday::Thu) => "jeu.",
            (Self::Fr, Weekday::Fri) => "ven.",
            (Self::Fr, Weekday::Sat) => "sam.",
            (Self::Fr, Weekday::Sun) => "dim.",
            (Self::De, Weekday::Mon) => "Mo",
            (Self::De, Weekday::Tue) => "Di",
            (Self::De, Weekday::Wed) => "Mi",
            (Self::De, Weekday::Thu) => "Do",
            (Self::De, Weekday::Fri) => "Fr",
            (Self::De, Weekday::Sat) => "Sa",
            (Self::De, Weekday::Sun) => "So",
            (Self::Ja, Weekday::Mon) => "月",
            (Self::Ja, Weekday::Tue) => "火",
            (Self::Ja, Weekday::Wed) => "水",
            (Self::Ja, Weekday::Thu) => "木",
            (Self::Ja, Weekday::Fri) => "金",
            (Self::Ja, Weekday::Sat) => "土",
            (Self::Ja, Weekday::Sun) => "日",
        }
    }

    #[must_use]
    const fn long_weekday(self, wd: Weekday) -> &'static str {
        match (self, wd) {
            (Self::En, Weekday::Mon) => "Monday",
            (Self::En, Weekday::Tue) => "Tuesday",
            (Self::En, Weekday::Wed) => "Wednesday",
            (Self::En, Weekday::Thu) => "Thursday",
            (Self::En, Weekday::Fri) => "Friday",
            (Self::En, Weekday::Sat) => "Saturday",
            (Self::En, Weekday::Sun) => "Sunday",
            (Self::Fr, Weekday::Mon) => "Lundi",
            (Self::Fr, Weekday::Tue) => "Mardi",
            (Self::Fr, Weekday::Wed) => "Mercredi",
            (Self::Fr, Weekday::Thu) => "Jeudi",
            (Self::Fr, Weekday::Fri) => "Vendredi",
            (Self::Fr, Weekday::Sat) => "Samedi",
            (Self::Fr, Weekday::Sun) => "Dimanche",
            (Self::De, Weekday::Mon) => "Montag",
            (Self::De, Weekday::Tue) => "Dienstag",
            (Self::De, Weekday::Wed) => "Mittwoch",
            (Self::De, Weekday::Thu) => "Donnerstag",
            (Self::De, Weekday::Fri) => "Freitag",
            (Self::De, Weekday::Sat) => "Samstag",
            (Self::De, Weekday::Sun) => "Sonntag",
            (Self::Ja, Weekday::Mon) => "月曜日",
            (Self::Ja, Weekday::Tue) => "火曜日",
            (Self::Ja, Weekday::Wed) => "水曜日",
            (Self::Ja, Weekday::Thu) => "木曜日",
            (Self::Ja, Weekday::Fri) => "金曜日",
            (Self::Ja, Weekday::Sat) => "土曜日",
            (Self::Ja, Weekday::Sun) => "日曜日",
        }
    }

    #[must_use]
    const fn short_month(self, month: u32) -> &'static str {
        match (self, month) {
            (Self::En, 1) => "Jan",
            (Self::En, 2) => "Feb",
            (Self::En, 3) => "Mar",
            (Self::En, 4) => "Apr",
            (Self::En, 5) => "May",
            (Self::En, 6) => "Jun",
            (Self::En, 7) => "Jul",
            (Self::En, 8) => "Aug",
            (Self::En, 9) => "Sep",
            (Self::En, 10) => "Oct",
            (Self::En, 11) => "Nov",
            (Self::En, _) => "Dec",
            (Self::Fr, 1) => "janv.",
            (Self::Fr, 2) => "févr.",
            (Self::Fr, 3) => "mars",
            (Self::Fr, 4) => "avr.",
            (Self::Fr, 5) => "mai",
            (Self::Fr, 6) => "juin",
            (Self::Fr, 7) => "juil.",
            (Self::Fr, 8) => "août",
            (Self::Fr, 9) => "sept.",
            (Self::Fr, 10) => "oct.",
            (Self::Fr, 11) => "nov.",
            (Self::Fr, _) => "déc.",
            (Self::De, 1) => "Jan.",
            (Self::De, 2) => "Feb.",
            (Self::De, 3) => "März",
            (Self::De, 4) => "Apr.",
            (Self::De, 5) => "Mai",
            (Self::De, 6) => "Juni",
            (Self::De, 7) => "Juli",
            (Self::De, 8) => "Aug.",
            (Self::De, 9) => "Sep.",
            (Self::De, 10) => "Okt.",
            (Self::De, 11) => "Nov.",
            (Self::De, _) => "Dez.",
            (Self::Ja, _) => "",
        }
    }
}

/// Complete localized UI copy for Stream Deck tiles, OLED screens, and dial headers.
#[derive(Debug, Clone, Copy)]
pub struct Strings {
    // Dial & header tags
    pub page_tag: &'static str,
    pub vol_tag: &'static str,
    pub space_tag: &'static str,
    pub rgb_tag: &'static str,
    pub track_tag: &'static str,
    pub source_tag: &'static str,
    pub focus_tag: &'static str,
    pub bucket_tag: &'static str,
    pub muted: &'static str,
    pub unmute: &'static str,
    pub back: &'static str,
    pub overlay: &'static str,
    pub start: &'static str,
    pub prev_next: &'static str,
    pub ready: &'static str,

    // Media screen
    pub playing: &'static str,
    pub paused: &'static str,
    pub no_media: &'static str,
    pub unknown_track: &'static str,

    // Agents screen & widgets
    pub context: &'static str,
    pub today: &'static str,
    pub idle: &'static str,
    pub no_data: &'static str,
    pub auth: &'static str,
    pub wait: &'static str,
    pub stale: &'static str,
    pub on: &'static str,
    pub off: &'static str,
    pub fast: &'static str,
    pub limit: &'static str,

    // System / Focus HUD
    pub workspaces: &'static str,
    pub cpu: &'static str,
    pub memory: &'static str,
    pub focus_timer: &'static str,
    pub nightlight: &'static str,
    pub dnd: &'static str,
    pub style: &'static str,
    pub running: &'static str,

    // Built-in page names
    pub page_media: &'static str,
    pub page_agents: &'static str,
    pub page_system: &'static str,
    pub page_apps: &'static str,
    pub page_numpad: &'static str,
    pub page_omarchy: &'static str,
    pub page_quick: &'static str,
    pub page_spaces: &'static str,

    // Built-in key labels (concise, always paired with icons/glyphs)
    pub key_prev: &'static str,
    pub key_play: &'static str,
    pub key_pause: &'static str,
    pub key_next: &'static str,
    pub key_mute: &'static str,
    pub key_source: &'static str,
    pub key_pulse: &'static str,
    pub key_audio: &'static str,
    pub key_out: &'static str,
    pub key_refresh: &'static str,
    pub key_usage: &'static str,
    pub key_panel: &'static str,
    pub key_open: &'static str,
    pub key_browser: &'static str,
    pub key_term: &'static str,
    pub key_files: &'static str,
    pub key_snap: &'static str,
    pub key_shot: &'static str,
    pub key_theme: &'static str,
    pub key_sync: &'static str,
    pub key_style: &'static str,
    pub key_float: &'static str,
    pub key_full: &'static str,
    pub key_focus: &'static str,
    pub key_night: &'static str,
    pub key_dnd: &'static str,
    pub key_lock: &'static str,
    pub key_remind: &'static str,
    pub key_page: &'static str,
    pub key_enter: &'static str,
}

impl Strings {
    /// Localize a built-in page name (custom user page names pass through verbatim).
    #[must_use]
    pub fn localize_page<'a>(&self, name: &'a str) -> &'a str
    where
        Self: 'a,
    {
        match name.trim().to_ascii_lowercase().as_str() {
            "media" => self.page_media,
            "agents" => self.page_agents,
            "system" => self.page_system,
            "apps" => self.page_apps,
            "numpad" => self.page_numpad,
            "omarchy" => self.page_omarchy,
            "quick" => self.page_quick,
            "spaces" => self.page_spaces,
            _ => name,
        }
    }

    /// Localize a built-in dial title (custom user titles pass through verbatim).
    #[must_use]
    pub fn localize_dial_title<'a>(&self, title: &'a str) -> &'a str
    where
        Self: 'a,
    {
        match title.trim().to_ascii_lowercase().as_str() {
            "page" => self.page_tag,
            "volume" | "vol" => self.vol_tag,
            "space" | "workspace" => self.space_tag,
            "rgb" => self.rgb_tag,
            "track" => self.track_tag,
            "source" => self.source_tag,
            "focus" | "timer" => self.focus_tag,
            "bucket" | "view" => self.bucket_tag,
            _ => title,
        }
    }

    /// Localize a built-in English key label or sublabel (custom user strings pass through verbatim).
    #[must_use]
    pub fn localize_key_text<'a>(&self, raw: &'a str) -> &'a str
    where
        Self: 'a,
    {
        match raw.trim() {
            "Prev" => self.key_prev,
            "Play" => self.key_play,
            "Pause" => self.key_pause,
            "Next" => self.key_next,
            "Mute" => self.key_mute,
            "Source" => self.key_source,
            "Media" => self.page_media,
            "Pulse" => self.key_pulse,
            "Audio" => self.key_audio,
            "Out" => self.key_out,
            "Refresh" => self.key_refresh,
            "Usage" => self.key_usage,
            "Agents" => self.page_agents,
            "Panel" => self.key_panel,
            "Open" => self.key_open,
            "Browser" => self.key_browser,
            "Term" => self.key_term,
            "Files" => self.key_files,
            "Snap" => self.key_snap,
            "Shot" => self.key_shot,
            "Theme" => self.key_theme,
            "Sync" => self.key_sync,
            "Style" => self.key_style,
            "Float" => self.key_float,
            "Full" => self.key_full,
            "Focus" => self.key_focus,
            "Timer" => self.focus_tag,
            "Night" => self.key_night,
            "DND" => self.key_dnd,
            "Lock" => self.key_lock,
            "Remind" => self.key_remind,
            "Page" => self.key_page,
            "Enter" => self.key_enter,
            _ => raw,
        }
    }
}

const EN_STRINGS: Strings = Strings {
    page_tag: "PAGE",
    vol_tag: "VOL",
    space_tag: "SPACE",
    rgb_tag: "RGB",
    track_tag: "TRACK",
    source_tag: "SOURCE",
    focus_tag: "FOCUS",
    bucket_tag: "VIEW",
    muted: "Muted",
    unmute: "Unmute",
    back: "Back",
    overlay: "Overlay",
    start: "Start",
    prev_next: "Prev / Next",
    ready: "Ready",
    playing: "PLAYING",
    paused: "PAUSED",
    no_media: "No media playing",
    unknown_track: "Unknown Track",
    context: "CONTEXT",
    today: "TODAY",
    idle: "IDLE",
    no_data: "NO DATA",
    auth: "AUTH",
    wait: "WAIT",
    stale: "STALE",
    on: "ON",
    off: "OFF",
    fast: "FAST",
    limit: "LIMIT",
    workspaces: "WORKSPACES",
    cpu: "CPU",
    memory: "MEMORY",
    focus_timer: "FOCUS",
    nightlight: "NIGHT",
    dnd: "DND",
    style: "STYLE",
    running: "ACTIVE",
    page_media: "Media",
    page_agents: "Agents",
    page_system: "System",
    page_apps: "Apps",
    page_numpad: "Numpad",
    page_omarchy: "Omarchy",
    page_quick: "Quick",
    page_spaces: "Spaces",
    key_prev: "Prev",
    key_play: "Play",
    key_pause: "Pause",
    key_next: "Next",
    key_mute: "Mute",
    key_source: "Source",
    key_pulse: "Pulse",
    key_audio: "Audio",
    key_out: "Out",
    key_refresh: "Refresh",
    key_usage: "Usage",
    key_panel: "Panel",
    key_open: "Open",
    key_browser: "Browser",
    key_term: "Term",
    key_files: "Files",
    key_snap: "Snap",
    key_shot: "Shot",
    key_theme: "Theme",
    key_sync: "Sync",
    key_style: "Style",
    key_float: "Float",
    key_full: "Full",
    key_focus: "Focus",
    key_night: "Night",
    key_dnd: "DND",
    key_lock: "Lock",
    key_remind: "Remind",
    key_page: "Page",
    key_enter: "Enter",
};

const FR_STRINGS: Strings = Strings {
    page_tag: "PAGE",
    vol_tag: "VOL",
    space_tag: "ESPACE",
    rgb_tag: "RVB",
    track_tag: "PISTE",
    source_tag: "SOURCE",
    focus_tag: "FOCUS",
    bucket_tag: "VUE",
    muted: "Muet",
    unmute: "Son",
    back: "Préc.",
    overlay: "Flottant",
    start: "Lancer",
    prev_next: "Préc / Suiv",
    ready: "Prêt",
    playing: "LECTURE",
    paused: "PAUSE",
    no_media: "Aucun média en lecture",
    unknown_track: "Piste inconnue",
    context: "CONTEXTE",
    today: "AUJOURD'HUI",
    idle: "INACTIF",
    no_data: "AUCUNE",
    auth: "CONNEX.",
    wait: "ATTENTE",
    stale: "ANCIEN",
    on: "ACTIF",
    off: "ARRÊT",
    fast: "RAPIDE",
    limit: "LIMITE",
    workspaces: "ESPACES",
    cpu: "CPU",
    memory: "MÉMOIRE",
    focus_timer: "FOCUS",
    nightlight: "NUIT",
    dnd: "NPD",
    style: "STYLE",
    running: "EN COURS",
    page_media: "Média",
    page_agents: "Agents",
    page_system: "Système",
    page_apps: "Applis",
    page_numpad: "Pavé",
    page_omarchy: "Omarchy",
    page_quick: "Rapide",
    page_spaces: "Espaces",
    key_prev: "Préc.",
    key_play: "Lire",
    key_pause: "Pause",
    key_next: "Suiv.",
    key_mute: "Muet",
    key_source: "Source",
    key_pulse: "Puls.",
    key_audio: "Audio",
    key_out: "Sortie",
    key_refresh: "Actual.",
    key_usage: "Usage",
    key_panel: "Panneau",
    key_open: "Ouvrir",
    key_browser: "Web",
    key_term: "Term.",
    key_files: "Fichiers",
    key_snap: "Capture",
    key_shot: "Écran",
    key_theme: "Thème",
    key_sync: "Synchro",
    key_style: "Style",
    key_float: "Flotter",
    key_full: "Plein",
    key_focus: "Focus",
    key_night: "Nuit",
    key_dnd: "NPD",
    key_lock: "Verr.",
    key_remind: "Rappel",
    key_page: "Page",
    key_enter: "Entrée",
};

const DE_STRINGS: Strings = Strings {
    page_tag: "SEITE",
    vol_tag: "LAUT.",
    space_tag: "RAUM",
    rgb_tag: "RGB",
    track_tag: "TITEL",
    source_tag: "QUELLE",
    focus_tag: "FOKUS",
    bucket_tag: "ANSICHT",
    muted: "Stumm",
    unmute: "Ton",
    back: "Zurück",
    overlay: "Overlay",
    start: "Start",
    prev_next: "Vor / Zurück",
    ready: "Bereit",
    playing: "WIEDERGABE",
    paused: "PAUSIERT",
    no_media: "Keine Wiedergabe",
    unknown_track: "Unbekannter Titel",
    context: "KONTEXT",
    today: "HEUTE",
    idle: "RUHEND",
    no_data: "KEINE",
    auth: "ANMELD.",
    wait: "WARTEN",
    stale: "VERALTET",
    on: "EIN",
    off: "AUS",
    fast: "SCHNELL",
    limit: "LIMIT",
    workspaces: "ARBEITSBEREICHE",
    cpu: "CPU",
    memory: "SPEICHER",
    focus_timer: "FOKUS",
    nightlight: "NACHT",
    dnd: "RUHE",
    style: "STIL",
    running: "AKTIV",
    page_media: "Medien",
    page_agents: "Agenten",
    page_system: "System",
    page_apps: "Apps",
    page_numpad: "Ziffern",
    page_omarchy: "Omarchy",
    page_quick: "Schnell",
    page_spaces: "Räume",
    key_prev: "Zurück",
    key_play: "Start",
    key_pause: "Pause",
    key_next: "Weiter",
    key_mute: "Stumm",
    key_source: "Quelle",
    key_pulse: "Puls",
    key_audio: "Audio",
    key_out: "Ausgabe",
    key_refresh: "Aktual.",
    key_usage: "Nutzung",
    key_panel: "Panel",
    key_open: "Öffnen",
    key_browser: "Browser",
    key_term: "Term.",
    key_files: "Dateien",
    key_snap: "Bild",
    key_shot: "Foto",
    key_theme: "Design",
    key_sync: "Sync",
    key_style: "Stil",
    key_float: "Schweb.",
    key_full: "Voll",
    key_focus: "Fokus",
    key_night: "Nacht",
    key_dnd: "Ruhe",
    key_lock: "Sperre",
    key_remind: "Erinn.",
    key_page: "Seite",
    key_enter: "Enter",
};

const JA_STRINGS: Strings = Strings {
    page_tag: "ページ",
    vol_tag: "音量",
    space_tag: "領域",
    rgb_tag: "RGB",
    track_tag: "曲",
    source_tag: "音源",
    focus_tag: "集中",
    bucket_tag: "表示",
    muted: "消音",
    unmute: "解除",
    back: "戻る",
    overlay: "特殊",
    start: "開始",
    prev_next: "前 / 次",
    ready: "待機",
    playing: "再生中",
    paused: "一時停止",
    no_media: "再生中のメディアなし",
    unknown_track: "不明なトラック",
    context: "コンテキスト",
    today: "今日",
    idle: "待機",
    no_data: "データなし",
    auth: "要認証",
    wait: "待機中",
    stale: "古い",
    on: "オン",
    off: "オフ",
    fast: "高速",
    limit: "上限",
    workspaces: "ワークスペース",
    cpu: "CPU",
    memory: "メモリ",
    focus_timer: "集中タイマー",
    nightlight: "夜間光",
    dnd: "通知オフ",
    style: "スタイル",
    running: "実行中",
    page_media: "メディア",
    page_agents: "エージェント",
    page_system: "システム",
    page_apps: "アプリ",
    page_numpad: "テンキー",
    page_omarchy: "Omarchy",
    page_quick: "クイック",
    page_spaces: "領域",
    key_prev: "前へ",
    key_play: "再生",
    key_pause: "停止",
    key_next: "次へ",
    key_mute: "消音",
    key_source: "音源",
    key_pulse: "パルス",
    key_audio: "音声",
    key_out: "出力",
    key_refresh: "更新",
    key_usage: "使用量",
    key_panel: "パネル",
    key_open: "開く",
    key_browser: "ブラウザ",
    key_term: "端末",
    key_files: "ファイル",
    key_snap: "撮影",
    key_shot: "画面",
    key_theme: "テーマ",
    key_sync: "同期",
    key_style: "スタイル",
    key_float: "浮動",
    key_full: "全画面",
    key_focus: "集中",
    key_night: "夜間光",
    key_dnd: "通知オフ",
    key_lock: "ロック",
    key_remind: "リマインド",
    key_page: "ページ",
    key_enter: "確定",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bcp47_and_posix_locale_codes() {
        assert_eq!(Locale::parse("en_US.UTF-8"), Some(Locale::En));
        assert_eq!(Locale::parse("fr-FR"), Some(Locale::Fr));
        assert_eq!(Locale::parse("de_DE.UTF-8"), Some(Locale::De));
        assert_eq!(Locale::parse("ja_JP.UTF-8"), Some(Locale::Ja));
        assert_eq!(Locale::parse("ja"), Some(Locale::Ja));
        assert_eq!(Locale::parse("unknown"), None);
    }

    #[test]
    fn resolves_config_override_then_omarchy_language_file() {
        let dir = std::env::temp_dir().join(format!("keel-i18n-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let lang_file = dir.join("language");
        fs::write(&lang_file, "de\n").unwrap();

        assert_eq!(Locale::resolve(Some("auto"), &lang_file), Locale::De);
        assert_eq!(Locale::resolve(Some("ja"), &lang_file), Locale::Ja);
        assert_eq!(Locale::resolve(None, &lang_file), Locale::De);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn localizes_builtin_pages_and_preserves_custom_names() {
        assert_eq!(Locale::Fr.strings().localize_page("Media"), "Média");
        assert_eq!(Locale::De.strings().localize_page("Agents"), "Agenten");
        assert_eq!(Locale::Ja.strings().localize_page("Media"), "メディア");
        assert_eq!(
            Locale::Ja.strings().localize_page("MyCustomPage"),
            "MyCustomPage"
        );
    }
}

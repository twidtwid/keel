use crate::color::Rgb;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Sessions idle longer than this mark context as stale (suppressed from low-context RGB alerts).
const CONTEXT_FRESH_SECS: u64 = 30 * 60;
/// Sessions idle longer than this are no longer shown as recent context.
const CONTEXT_MAX_AGE_SECS: u64 = 12 * 60 * 60;
/// Tail bytes read from a Codex JSONL transcript when looking for the newest `token_count`.
const CODEX_TAIL_BYTES: u64 = 64 * 1024;
/// Default directory where Omarchy ships SVG marks for coding agents.
const OMARCHY_AGENT_ASSETS_DIR: &str = "/usr/share/omarchy/shell/plugins/agents/assets";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentLimitBucket {
    pub title: String,
    pub short_label: String,
    pub remaining_pct: u8,
    pub resets_in: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentContext {
    pub remaining_pct: u8,
    pub used_tokens: Option<u64>,
    pub window_size: Option<u64>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSnapshot {
    pub id: String,
    pub display_name: String,
    pub ready: bool,
    pub limits_stale: bool,
    pub status_text: String,
    pub tier_label: String,
    pub buckets: Vec<AgentLimitBucket>,
    pub today_tokens: u64,
    pub today_prompts: u64,
    pub context: Option<AgentContext>,
    pub fast_mode: Option<bool>,
}

impl AgentSnapshot {
    #[must_use]
    pub fn empty(id: &str) -> Self {
        let norm = normalize_agent_id(id);
        Self {
            display_name: default_display_name(&norm).to_string(),
            id: norm,
            ready: false,
            limits_stale: false,
            status_text: String::new(),
            tier_label: String::new(),
            buckets: Vec::new(),
            today_tokens: 0,
            today_prompts: 0,
            context: None,
            fast_mode: None,
        }
    }

    /// Signature provider accent color for crisp visual differentiation on Stream Deck tiles.
    #[must_use]
    pub fn provider_color(&self) -> Rgb {
        provider_accent(&self.id)
    }

    /// Official Omarchy SVG logo path for this agent, if installed.
    #[must_use]
    pub fn logo_svg(&self, light_bg: bool) -> Option<PathBuf> {
        agent_logo_path(&self.id, light_bg)
    }

    /// Primary headline bucket (prefers Session when present, otherwise Weekly/first bucket).
    #[must_use]
    pub fn primary_bucket(&self) -> Option<&AgentLimitBucket> {
        self.buckets.first()
    }

    /// Number of cyclable views when tapping a Usage key (all limit buckets + Today view when local stats exist).
    #[must_use]
    pub fn cycle_len(&self) -> usize {
        let extra = usize::from(self.today_tokens > 0 || self.today_prompts > 0);
        (self.buckets.len() + extra).max(1)
    }
}

#[must_use]
pub fn normalize_agent_id(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "antigravity" | "gemini" => "agy".to_string(),
        "claude-code" => "claude".to_string(),
        "openai" | "chatgpt" => "codex".to_string(),
        other => other.to_string(),
    }
}

#[must_use]
pub fn default_display_name(id: &str) -> &'static str {
    match id {
        "claude" => "Claude",
        "codex" => "Codex",
        "agy" => "Gemini",
        "grok" => "Grok",
        "cursor" => "Cursor",
        "copilot" => "Copilot",
        _ => "Agent",
    }
}

#[must_use]
pub fn short_agent_header(id: &str) -> String {
    match id {
        "claude" => "CLAUDE".to_string(),
        "codex" => "CODEX".to_string(),
        "agy" => "GEMINI".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

#[must_use]
pub fn provider_accent(id: &str) -> Rgb {
    match id {
        "claude" => Rgb::new(0xe8, 0x8b, 0x55),
        "codex" => Rgb::new(0x4c, 0xd4, 0x95),
        "agy" => Rgb::new(0x69, 0xb4, 0xff),
        _ => Rgb::new(0x7a, 0xa2, 0xf7),
    }
}

#[must_use]
pub fn agent_logo_path(id: &str, light_bg: bool) -> Option<PathBuf> {
    let dir = Path::new(OMARCHY_AGENT_ASSETS_DIR);
    let norm = normalize_agent_id(id);
    if light_bg {
        let light = dir.join(format!("{norm}-light.svg"));
        if light.is_file() {
            return Some(light);
        }
    }
    let regular = dir.join(format!("{norm}.svg"));
    if regular.is_file() {
        return Some(regular);
    }
    None
}

#[must_use]
pub fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000_000 {
        format!("{:.1}B", tokens as f64 / 1_000_000_000.0)
    } else if tokens >= 10_000_000 {
        format!("{}M", tokens / 1_000_000)
    } else if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 10_000 {
        format!("{}k", tokens / 1_000)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

#[must_use]
pub fn threshold_color(remaining_pct: u8, healthy: Rgb, amber: Rgb, red: Rgb) -> Rgb {
    if remaining_pct < 20 {
        red
    } else if remaining_pct < 40 {
        amber
    } else {
        healthy
    }
}

/// Directories and config files observed for Omarchy-native agent usage, live context, and fast mode.
#[derive(Debug, Clone)]
pub struct AgentPaths {
    pub usage_dir: PathBuf,
    pub claude_status_dir: PathBuf,
    pub claude_settings: PathBuf,
    pub codex_config: PathBuf,
    pub codex_sessions_dir: PathBuf,
}

impl AgentPaths {
    #[must_use]
    pub fn resolve(
        usage_dir_override: Option<&Path>,
        claude_status_override: Option<&Path>,
    ) -> Self {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        let state_home = std::env::var("XDG_STATE_HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&home).join(".local/state"));
        let cache_home = std::env::var("XDG_CACHE_HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&home).join(".cache"));

        let usage_dir = usage_dir_override
            .map(Path::to_path_buf)
            .unwrap_or_else(|| state_home.join("omarchy/agents/usage"));
        let claude_status_dir = claude_status_override
            .map(Path::to_path_buf)
            .unwrap_or_else(|| cache_home.join("claude-touchbar"));
        let claude_settings = PathBuf::from(&home).join(".claude/settings.json");
        let codex_home = std::env::var("CODEX_HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&home).join(".codex"));

        Self {
            usage_dir,
            claude_status_dir,
            claude_settings,
            codex_config: codex_home.join("config.toml"),
            codex_sessions_dir: codex_home.join("sessions"),
        }
    }

    /// Directories and config files that `inotify` should monitor for instant updates.
    #[must_use]
    pub fn watch_targets(&self) -> Vec<PathBuf> {
        vec![
            self.usage_dir.clone(),
            self.claude_status_dir.clone(),
            self.claude_settings.clone(),
            self.codex_config.clone(),
        ]
    }
}

/// In-memory cache of live Omarchy agent usage, local context readings, and fast-mode flags.
#[derive(Debug, Clone)]
pub struct AgentStore {
    paths: AgentPaths,
    snapshots: BTreeMap<String, AgentSnapshot>,
}

impl AgentStore {
    #[must_use]
    pub fn load(paths: AgentPaths) -> Self {
        let mut store = Self {
            paths,
            snapshots: BTreeMap::new(),
        };
        store.refresh();
        store
    }

    #[must_use]
    pub fn paths(&self) -> &AgentPaths {
        &self.paths
    }

    /// Reload all snapshots from disk. Returns `true` if any visible field changed.
    pub fn refresh(&mut self) -> bool {
        let now = Utc::now();
        let mut next: BTreeMap<String, AgentSnapshot> = BTreeMap::new();

        // Always seed the three core agents so Stream Deck keys render predictable empty states.
        for core in ["claude", "codex", "agy"] {
            next.insert(core.to_string(), AgentSnapshot::empty(core));
        }

        // 1. Read Omarchy's atomic usage JSON records (`~/.local/state/omarchy/agents/usage/*.json`).
        if let Ok(entries) = fs::read_dir(&self.paths.usage_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                if let Some(snap) = parse_omarchy_usage_file(&path, now) {
                    next.insert(snap.id.clone(), snap);
                }
            }
        }

        // 2. Overlay Claude live statusline context + fast_mode + rate_limits fallback.
        let claude_fast_cfg = read_claude_fast_mode(&self.paths.claude_settings);
        let claude_live = read_newest_claude_status(&self.paths.claude_status_dir);
        if let Some(claude) = next.get_mut("claude") {
            let mut fast = claude_fast_cfg.unwrap_or(false);
            if let Some(live) = claude_live {
                if let Some(ctx) = live.context {
                    claude.context = Some(ctx);
                }
                if claude_fast_cfg.is_none()
                    && let Some(fm) = live.fast_mode
                {
                    fast = fm;
                }
                if claude.buckets.is_empty() && !live.fallback_buckets.is_empty() {
                    claude.buckets = live.fallback_buckets;
                    claude.ready = true;
                }
            }
            claude.fast_mode = Some(fast);
        }

        // 3. Overlay Codex fast mode (`service_tier = "fast"`) + newest active session context.
        let codex_fast = read_codex_fast_mode(&self.paths.codex_config).unwrap_or(false);
        let codex_ctx = read_newest_codex_context(&self.paths.codex_sessions_dir);
        if let Some(codex) = next.get_mut("codex") {
            codex.fast_mode = Some(codex_fast);
            codex.context = codex_ctx;
        }

        let changed = next != self.snapshots;
        self.snapshots = next;
        changed
    }

    #[must_use]
    pub fn get(&self, agent: &str) -> AgentSnapshot {
        let norm = normalize_agent_id(agent);
        self.snapshots
            .get(&norm)
            .cloned()
            .unwrap_or_else(|| AgentSnapshot::empty(&norm))
    }

    /// Snapshots for the dashboard order (Claude, Codex, Gemini/Agy).
    #[must_use]
    pub fn dashboard_snapshots(&self) -> Vec<AgentSnapshot> {
        ["claude", "codex", "agy"]
            .iter()
            .map(|id| self.get(id))
            .collect()
    }

    /// Atomically toggle Fast Mode in the agent's local config file and refresh the snapshot.
    pub fn toggle_fast_mode(&mut self, agent: &str) -> Result<bool> {
        let norm = normalize_agent_id(agent);
        let new_state = match norm.as_str() {
            "claude" => toggle_claude_fast_mode(&self.paths.claude_settings)?,
            "codex" => toggle_codex_fast_mode(&self.paths.codex_config)?,
            other => {
                bail!("fast mode toggle is only supported for claude and codex (got '{other}')")
            }
        };
        self.refresh();
        Ok(new_state)
    }
}

/// Low-quota / low-context alert event fired once on threshold crossing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LowAlert {
    pub agent_id: String,
    pub agent_name: String,
    pub metric: String,
    pub remaining_pct: u8,
    pub critical: bool,
}

/// Hysteresis tracker so RGB alerts pulse once when crossing below `threshold`
/// and never spam on startup or repeated file writes.
#[derive(Debug, Default)]
pub struct LowAlertTracker {
    seeded: bool,
    alerted: HashMap<String, bool>,
}

impl LowAlertTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Seed current states without firing alerts (called on daemon startup).
    pub fn seed(&mut self, store: &AgentStore, threshold: u8) {
        self.alerted.clear();
        if threshold == 0 {
            self.seeded = true;
            return;
        }
        for (key, _name, _id, _metric, pct) in collect_alert_metrics(store) {
            self.alerted.insert(key, pct <= threshold);
        }
        self.seeded = true;
    }

    /// Evaluate updated snapshots and return newly crossed low-remaining alerts.
    pub fn evaluate(&mut self, store: &AgentStore, threshold: u8) -> Vec<LowAlert> {
        if threshold == 0 {
            return Vec::new();
        }
        if !self.seeded {
            self.seed(store, threshold);
            return Vec::new();
        }

        let rearm = threshold.saturating_add(5).min(100);
        let mut fired = Vec::new();
        for (key, agent_name, agent_id, metric, pct) in collect_alert_metrics(store) {
            let was_alerted = self.alerted.get(&key).copied().unwrap_or(false);
            if !was_alerted && pct <= threshold {
                self.alerted.insert(key, true);
                fired.push(LowAlert {
                    agent_id,
                    agent_name,
                    metric,
                    remaining_pct: pct,
                    critical: pct <= 10,
                });
            } else if was_alerted && pct >= rearm {
                self.alerted.insert(key, false);
            }
        }
        fired
    }
}

fn collect_alert_metrics(store: &AgentStore) -> Vec<(String, String, String, String, u8)> {
    let mut out = Vec::new();
    for snap in store.dashboard_snapshots() {
        if snap.ready && !snap.limits_stale {
            for bucket in &snap.buckets {
                let key = format!("usage:{}:{}", snap.id, bucket.short_label);
                out.push((
                    key,
                    snap.display_name.clone(),
                    snap.id.clone(),
                    bucket.short_label.clone(),
                    bucket.remaining_pct,
                ));
            }
        }
        if let Some(ctx) = &snap.context
            && !ctx.stale
        {
            let key = format!("ctx:{}", snap.id);
            out.push((
                key,
                snap.display_name.clone(),
                snap.id.clone(),
                "CTX".to_string(),
                ctx.remaining_pct,
            ));
        }
    }
    out
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawOmarchyUsage {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    ready: bool,
    #[serde(default)]
    limits_stale: bool,
    #[serde(default)]
    usage_status_text: String,
    #[serde(default)]
    tier_label: String,
    #[serde(default)]
    limits: Vec<RawOmarchyLimit>,
    #[serde(default)]
    today_tokens: Option<u64>,
    #[serde(default)]
    today_total_tokens: u64,
    #[serde(default)]
    today_prompts: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawOmarchyLimit {
    #[serde(default)]
    label: String,
    #[serde(default)]
    title: String,
    percent: f64,
    #[serde(default)]
    resets_at: Option<String>,
}

fn parse_omarchy_usage_file(path: &Path, now: DateTime<Utc>) -> Option<AgentSnapshot> {
    let text = fs::read_to_string(path).ok()?;
    parse_omarchy_usage_str(&text, now)
}

pub fn parse_omarchy_usage_str(text: &str, now: DateTime<Utc>) -> Option<AgentSnapshot> {
    let raw: RawOmarchyUsage = serde_json::from_str(text).ok()?;
    if raw.id.trim().is_empty() {
        return None;
    }
    let id = normalize_agent_id(&raw.id);
    let display_name = if raw.name.trim().is_empty() {
        default_display_name(&id).to_string()
    } else {
        raw.name.trim().to_string()
    };

    let mut buckets = Vec::with_capacity(raw.limits.len());
    for lim in raw.limits {
        if !lim.percent.is_finite() {
            continue;
        }
        // Omarchy stores `percent` as fraction used in `0.0..=1.0` (guard 0..100 just in case).
        let used_frac = if lim.percent > 1.0 {
            (lim.percent / 100.0).clamp(0.0, 1.0)
        } else {
            lim.percent.clamp(0.0, 1.0)
        };
        let remaining_pct = ((1.0 - used_frac) * 100.0).round().clamp(0.0, 100.0) as u8;
        let title = if !lim.title.trim().is_empty() {
            lim.title.trim().to_string()
        } else {
            lim.label.trim().to_string()
        };
        let short_label = shorten_bucket_label(&title, &lim.label);
        let resets_in = lim
            .resets_at
            .as_deref()
            .and_then(|s| format_reset_countdown(s, now));
        buckets.push(AgentLimitBucket {
            title,
            short_label,
            remaining_pct,
            resets_in,
        });
    }

    Some(AgentSnapshot {
        id,
        display_name,
        ready: raw.ready,
        limits_stale: raw.limits_stale,
        status_text: raw.usage_status_text.trim().to_string(),
        tier_label: raw.tier_label.trim().to_string(),
        buckets,
        today_tokens: raw.today_tokens.unwrap_or(raw.today_total_tokens),
        today_prompts: raw.today_prompts,
        context: None,
        fast_mode: None,
    })
}

fn shorten_bucket_label(title: &str, label: &str) -> String {
    let combined = format!("{title} {label}").to_ascii_lowercase();
    if combined.contains("fable") {
        "FABLE".to_string()
    } else if combined.contains("sonnet") {
        "SONNET".to_string()
    } else if combined.contains("opus") {
        "OPUS".to_string()
    } else if combined.contains("5-hour") || combined.contains("session") {
        "5H".to_string()
    } else if combined.contains("7-day") || combined.contains("weekly") {
        "WK".to_string()
    } else if !title.is_empty() {
        title
            .chars()
            .take(6)
            .collect::<String>()
            .to_ascii_uppercase()
    } else {
        "LIMIT".to_string()
    }
}

pub fn format_reset_countdown(rfc3339: &str, now: DateTime<Utc>) -> Option<String> {
    let target = DateTime::parse_from_rfc3339(rfc3339)
        .ok()?
        .with_timezone(&Utc);
    let secs = target.signed_duration_since(now).num_seconds();
    if secs <= 0 {
        return Some("now".to_string());
    }
    let mins = secs / 60;
    if mins < 60 {
        Some(format!("{}m", mins.max(1)))
    } else if mins < 48 * 60 {
        let hrs = mins / 60;
        let rem_m = mins % 60;
        if hrs < 10 && rem_m > 0 {
            Some(format!("{hrs}h{rem_m}m"))
        } else {
            Some(format!("{hrs}h"))
        }
    } else {
        let days = (mins + 12 * 60) / (24 * 60);
        Some(format!("{days}d"))
    }
}

struct ClaudeLiveStatus {
    context: Option<AgentContext>,
    fast_mode: Option<bool>,
    fallback_buckets: Vec<AgentLimitBucket>,
}

fn read_newest_claude_status(dir: &Path) -> Option<ClaudeLiveStatus> {
    let entries = fs::read_dir(dir).ok()?;
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(mtime) = meta.modified() else {
            continue;
        };
        if newest.as_ref().is_none_or(|(best, _)| mtime > *best) {
            newest = Some((mtime, path));
        }
    }
    let (mtime, path) = newest?;
    let age = SystemTime::now().duration_since(mtime).unwrap_or_default();
    let text = fs::read_to_string(&path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&text).ok()?;

    let context = if age <= Duration::from_secs(CONTEXT_MAX_AGE_SECS) {
        parse_claude_context_value(&val).map(|mut ctx| {
            ctx.stale = age > Duration::from_secs(CONTEXT_FRESH_SECS);
            ctx
        })
    } else {
        None
    };
    let fast_mode = val.get("fast_mode").and_then(serde_json::Value::as_bool);

    let mut fallback_buckets = Vec::new();
    if let Some(rl) = val
        .get("rate_limits")
        .and_then(serde_json::Value::as_object)
    {
        let now = Utc::now();
        for (k, v) in rl {
            if let Some(used) = v.get("used_percentage").and_then(serde_json::Value::as_f64) {
                let remaining_pct = (100.0 - used).round().clamp(0.0, 100.0) as u8;
                let resets_in = v
                    .get("resets_at")
                    .and_then(serde_json::Value::as_i64)
                    .and_then(|ts| DateTime::from_timestamp(ts, 0))
                    .and_then(|dt| format_reset_countdown(&dt.to_rfc3339(), now));
                let short_label = if k.contains("five") || k.contains("session") {
                    "5H".to_string()
                } else {
                    "WK".to_string()
                };
                fallback_buckets.push(AgentLimitBucket {
                    title: k.clone(),
                    short_label,
                    remaining_pct,
                    resets_in,
                });
            }
        }
    }

    Some(ClaudeLiveStatus {
        context,
        fast_mode,
        fallback_buckets,
    })
}

fn parse_claude_context_value(val: &serde_json::Value) -> Option<AgentContext> {
    let cw = val.get("context_window")?;
    let window_size = cw
        .get("context_window_size")
        .and_then(serde_json::Value::as_u64);
    let remaining_pct = cw
        .get("remaining_percentage")
        .and_then(serde_json::Value::as_f64)
        .or_else(|| {
            cw.get("used_percentage")
                .and_then(serde_json::Value::as_f64)
                .map(|u| 100.0 - u)
        })
        .or_else(|| {
            // Freshly opened Claude session before first turn: context_window_size > 0 and 0 tokens used -> 100% left.
            let win = window_size?;
            let total_in = cw
                .get("total_input_tokens")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            (win > 0 && total_in == 0).then_some(100.0)
        })?
        .round()
        .clamp(0.0, 100.0) as u8;
    let used_tokens = cw.get("current_usage").and_then(|u| {
        let input = u
            .get("input_tokens")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let cache_r = u
            .get("cache_read_input_tokens")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let cache_c = u
            .get("cache_creation_input_tokens")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let sum = input + cache_r + cache_c;
        (sum > 0).then_some(sum)
    });
    let model = val
        .get("model")
        .and_then(|m| m.get("display_name"))
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string);
    let effort = val
        .get("effort")
        .and_then(|e| e.get("level"))
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string);

    Some(AgentContext {
        remaining_pct,
        used_tokens,
        window_size,
        model,
        effort,
        stale: false,
    })
}

fn read_newest_codex_context(sessions_dir: &Path) -> Option<AgentContext> {
    let path = find_newest_jsonl(sessions_dir, 4)?;
    let meta = fs::metadata(&path).ok()?;
    let mtime = meta.modified().ok()?;
    let age = SystemTime::now().duration_since(mtime).unwrap_or_default();
    if age > Duration::from_secs(CONTEXT_MAX_AGE_SECS) {
        return None;
    }

    let mut file = fs::File::open(&path).ok()?;
    let len = meta.len();
    if len > CODEX_TAIL_BYTES {
        let _ = file.seek(SeekFrom::End(-(CODEX_TAIL_BYTES as i64)));
    }
    let mut buf = String::new();
    let _ = file.read_to_string(&mut buf);
    parse_codex_context_tail(&buf).map(|mut ctx| {
        ctx.stale = age > Duration::from_secs(CONTEXT_FRESH_SECS);
        ctx
    })
}

pub fn parse_codex_context_tail(tail: &str) -> Option<AgentContext> {
    let mut model: Option<String> = None;
    let mut latest: Option<(u64, u64)> = None;

    for line in tail.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let payload = v.get("payload").unwrap_or(&v);
        if let Some(m) = payload
            .get("model")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
        {
            model = Some(m.to_string());
        }
        if payload.get("type").and_then(serde_json::Value::as_str) == Some("token_count")
            && let Some(info) = payload.get("info")
            && let Some(window) = info
                .get("model_context_window")
                .and_then(serde_json::Value::as_u64)
            && window > 0
            && let Some(last) = info.get("last_token_usage")
        {
            let used = last
                .get("total_tokens")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_else(|| {
                    last.get("input_tokens")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0)
                        + last
                            .get("output_tokens")
                            .and_then(serde_json::Value::as_u64)
                            .unwrap_or(0)
                });
            latest = Some((used, window));
        }
    }

    let (used, window) = latest?;
    let used_frac = (used as f64 / window as f64).clamp(0.0, 1.0);
    let remaining_pct = ((1.0 - used_frac) * 100.0).round().clamp(0.0, 100.0) as u8;
    Some(AgentContext {
        remaining_pct,
        used_tokens: Some(used),
        window_size: Some(window),
        model,
        effort: None,
        stale: false,
    })
}

fn find_newest_jsonl(dir: &Path, max_depth: usize) -> Option<PathBuf> {
    let mut best: Option<(SystemTime, PathBuf)> = None;
    walk_jsonl(dir, max_depth, &mut best);
    best.map(|(_, p)| p)
}

fn walk_jsonl(dir: &Path, depth: usize, best: &mut Option<(SystemTime, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            if depth > 0 {
                walk_jsonl(&path, depth - 1, best);
            }
        } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl")
            && let Ok(mtime) = meta.modified()
            && best.as_ref().is_none_or(|(b, _)| mtime > *b)
        {
            *best = Some((mtime, path));
        }
    }
}

pub fn read_claude_fast_mode(settings_path: &Path) -> Option<bool> {
    let text = fs::read_to_string(settings_path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&text).ok()?;
    val.get("fastMode").and_then(serde_json::Value::as_bool)
}

pub fn toggle_claude_fast_mode(settings_path: &Path) -> Result<bool> {
    let mut root: serde_json::Value = if settings_path.exists() {
        let text = fs::read_to_string(settings_path)
            .with_context(|| format!("failed to read {}", settings_path.display()))?;
        serde_json::from_str(&text)
            .with_context(|| format!("invalid JSON in {}", settings_path.display()))?
    } else {
        serde_json::Value::Object(serde_json::Map::new())
    };
    let obj = root
        .as_object_mut()
        .context("Claude settings.json root must be a JSON object")?;
    let current = obj
        .get("fastMode")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let next = !current;
    obj.insert("fastMode".to_string(), serde_json::Value::Bool(next));
    let out = serde_json::to_string_pretty(&root)? + "\n";
    atomic_write(settings_path, out.as_bytes())?;
    Ok(next)
}

pub fn read_codex_fast_mode(config_path: &Path) -> Option<bool> {
    let text = fs::read_to_string(config_path).ok()?;
    let table: toml::Table = toml::from_str(&text).ok()?;
    Some(
        table
            .get("service_tier")
            .and_then(toml::Value::as_str)
            .is_some_and(|s| s.eq_ignore_ascii_case("fast")),
    )
}

pub fn toggle_codex_fast_mode(config_path: &Path) -> Result<bool> {
    let mut table: toml::Table = if config_path.exists() {
        let text = fs::read_to_string(config_path)
            .with_context(|| format!("failed to read {}", config_path.display()))?;
        toml::from_str(&text)
            .with_context(|| format!("invalid TOML in {}", config_path.display()))?
    } else {
        toml::Table::new()
    };
    let current = table
        .get("service_tier")
        .and_then(toml::Value::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("fast"));
    let next = !current;
    if next {
        table.insert(
            "service_tier".to_string(),
            toml::Value::String("fast".to_string()),
        );
    } else {
        table.remove("service_tier");
    }
    let out = toml::to_string_pretty(&table)?;
    atomic_write(config_path, out.as_bytes())?;
    Ok(next)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let tmp = path.with_file_name(format!(".{file_name}.keel.{}.tmp", std::process::id()));
    fs::write(&tmp, bytes).with_context(|| format!("failed to write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| {
        let _ = fs::remove_file(&tmp);
        format!("failed to replace {}", path.display())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_omarchy_agy_and_claude_records() {
        let now = DateTime::parse_from_rfc3339("2026-12-06T18:00:00+00:00")
            .unwrap()
            .with_timezone(&Utc);
        let agy_json = r#"{"schemaVersion":1,"id":"agy","name":"Gemini","ready":true,"limitsStale":false,"limits":[{"label":"Session (5-hour)","title":"Session","percent":0.1946,"resetsAt":"2026-12-06T20:28:05+00:00"},{"label":"Weekly (7-day)","title":"Weekly","percent":0.0535,"resetsAt":"2026-12-13T15:28:05+00:00"}],"todayTotalTokens":106225382,"todayPrompts":30}"#;
        let agy = parse_omarchy_usage_str(agy_json, now).unwrap();
        assert_eq!(agy.id, "agy");
        assert_eq!(agy.display_name, "Gemini");
        assert_eq!(agy.buckets.len(), 2);
        assert_eq!(agy.buckets[0].short_label, "5H");
        assert_eq!(agy.buckets[0].remaining_pct, 81);
        assert_eq!(agy.buckets[0].resets_in.as_deref(), Some("2h28m"));
        assert_eq!(agy.buckets[1].short_label, "WK");
        assert_eq!(agy.buckets[1].remaining_pct, 95);
        assert_eq!(agy.buckets[1].resets_in.as_deref(), Some("7d"));
        assert_eq!(format_compact_tokens(agy.today_tokens), "106M");
    }

    #[test]
    fn toggles_claude_and_codex_fast_mode_preserving_existing_settings() {
        let dir = std::env::temp_dir().join(format!("keel-agent-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let claude_path = dir.join("settings.json");
        fs::write(&claude_path, "{\n  \"model\": \"opus\"\n}\n").unwrap();
        assert_eq!(read_claude_fast_mode(&claude_path), None);
        assert!(toggle_claude_fast_mode(&claude_path).unwrap());
        assert_eq!(read_claude_fast_mode(&claude_path), Some(true));
        let txt = fs::read_to_string(&claude_path).unwrap();
        assert!(txt.contains("\"model\": \"opus\""));
        assert!(!toggle_claude_fast_mode(&claude_path).unwrap());
        assert_eq!(read_claude_fast_mode(&claude_path), Some(false));

        let codex_path = dir.join("config.toml");
        fs::write(&codex_path, "[features]\nhooks = true\n").unwrap();
        assert_eq!(read_codex_fast_mode(&codex_path), Some(false));
        assert!(toggle_codex_fast_mode(&codex_path).unwrap());
        assert_eq!(read_codex_fast_mode(&codex_path), Some(true));
        let toml_txt = fs::read_to_string(&codex_path).unwrap();
        assert!(toml_txt.contains("hooks = true"));
        assert!(!toggle_codex_fast_mode(&codex_path).unwrap());
        assert_eq!(read_codex_fast_mode(&codex_path), Some(false));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_codex_token_count_jsonl() {
        let tail = r#"{"type":"event_msg","payload":{"type":"turn_context","model":"gpt-5.4"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"model_context_window":258000,"last_token_usage":{"input_tokens":50000,"output_tokens":1600,"total_tokens":51600}}}}"#;
        let ctx = parse_codex_context_tail(tail).unwrap();
        assert_eq!(ctx.remaining_pct, 80);
        assert_eq!(ctx.used_tokens, Some(51600));
        assert_eq!(ctx.window_size, Some(258000));
        assert_eq!(ctx.model.as_deref(), Some("gpt-5.4"));
    }

    #[test]
    fn low_alert_tracker_uses_hysteresis_and_skips_startup_seed() {
        let dir = std::env::temp_dir().join(format!("keel-alert-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let usage = dir.join("usage");
        fs::create_dir_all(&usage).unwrap();
        fs::write(
            usage.join("claude.json"),
            r#"{"id":"claude","name":"Claude","ready":true,"limits":[{"title":"Weekly","percent":0.85}]}"#,
        )
        .unwrap();

        let paths = AgentPaths {
            usage_dir: usage.clone(),
            claude_status_dir: dir.join("none"),
            claude_settings: dir.join("settings.json"),
            codex_config: dir.join("config.toml"),
            codex_sessions_dir: dir.join("sessions"),
        };
        let mut store = AgentStore::load(paths);
        let mut tracker = LowAlertTracker::new();
        tracker.seed(&store, 20);

        // Already at 15% on startup -> must NOT fire
        assert!(tracker.evaluate(&store, 20).is_empty());

        // Climb above 20 + 5 = 25% (re-arm at 30% remaining = 0.70 used)
        fs::write(
            usage.join("claude.json"),
            r#"{"id":"claude","name":"Claude","ready":true,"limits":[{"title":"Weekly","percent":0.70}]}"#,
        )
        .unwrap();
        store.refresh();
        assert!(tracker.evaluate(&store, 20).is_empty());

        // Cross back below 20% (10% remaining = 0.90 used) -> fires ONCE as critical
        fs::write(
            usage.join("claude.json"),
            r#"{"id":"claude","name":"Claude","ready":true,"limits":[{"title":"Weekly","percent":0.90}]}"#,
        )
        .unwrap();
        store.refresh();
        let alerts = tracker.evaluate(&store, 20);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].remaining_pct, 10);
        assert!(alerts[0].critical);

        // Stays low -> must NOT spam
        assert!(tracker.evaluate(&store, 20).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}

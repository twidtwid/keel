use keel_core::{
    ActionConfig, AgentSnapshot, AgentStore, KeyConfig, OmarchyTheme, Rgb, ThemeMode,
    agent_logo_path, format_compact_tokens, normalize_agent_id, provider_accent,
    short_agent_header,
};
use keel_render::{AgentDashboardRow, KeyTileModel, TileWidget};
use std::path::PathBuf;

/// Owned tile presentation built from a `KeyConfig` + live `AgentStore`.
pub struct ResolvedTile {
    pub label: String,
    pub sublabel: Option<String>,
    pub icon_svg: Option<PathBuf>,
    pub accent_override: Option<Rgb>,
    pub active: bool,
    pub widget: Option<TileWidget>,
}

impl ResolvedTile {
    #[must_use]
    pub fn as_model(&self, pressed: bool) -> KeyTileModel<'_> {
        KeyTileModel {
            label: &self.label,
            sublabel: self.sublabel.as_deref(),
            icon_svg: self.icon_svg.as_deref(),
            accent_override: self.accent_override,
            pressed,
            active: self.active,
            widget: self.widget.clone(),
        }
    }
}

/// Resolve a `KeyConfig` into static or live AI-agent widget presentation.
#[must_use]
pub fn resolve_key_tile(
    key_cfg: Option<&KeyConfig>,
    page_accent: Option<Rgb>,
    bucket_index: usize,
    agents: &AgentStore,
    theme: &OmarchyTheme,
) -> ResolvedTile {
    let Some(kc) = key_cfg else {
        return ResolvedTile {
            label: String::new(),
            sublabel: None,
            icon_svg: None,
            accent_override: page_accent,
            active: false,
            widget: None,
        };
    };

    let light_bg = theme.mode == ThemeMode::Light;
    let explicit_accent = kc
        .color
        .as_deref()
        .and_then(|c| theme.resolve_color(c).ok());

    match &kc.action {
        ActionConfig::AgentUsage { agent } => {
            let snap = agents.get(agent);
            let accent = explicit_accent.unwrap_or_else(|| snap.provider_color());
            let logo = kc.icon.clone().or_else(|| snap.logo_svg(light_bg));
            let header = short_agent_header(&snap.id);
            let (value, percent, detail, badge) = format_usage_widget(&snap, bucket_index);
            ResolvedTile {
                label: kc.label.clone(),
                sublabel: kc.sublabel.clone(),
                icon_svg: logo,
                accent_override: Some(accent),
                active: false,
                widget: Some(TileWidget::Gauge {
                    header,
                    value,
                    percent,
                    detail,
                    badge,
                }),
            }
        }
        ActionConfig::AgentContext { agent } => {
            let snap = agents.get(agent);
            let accent = explicit_accent.unwrap_or_else(|| snap.provider_color());
            let logo = kc.icon.clone().or_else(|| snap.logo_svg(light_bg));
            let header = short_agent_header(&snap.id);
            let (value, percent, detail) = match &snap.context {
                Some(ctx) => {
                    let short_model = ctx
                        .model
                        .as_deref()
                        .map(shorten_model_name)
                        .unwrap_or_else(|| "CTX".to_string());
                    let detail = if ctx.stale {
                        format!("{short_model} · IDLE")
                    } else {
                        format!("CTX · {short_model}")
                    };
                    (
                        format!("{}%", ctx.remaining_pct),
                        Some(ctx.remaining_pct),
                        detail,
                    )
                }
                None => ("NO DATA".to_string(), None, "CTX".to_string()),
            };
            ResolvedTile {
                label: kc.label.clone(),
                sublabel: kc.sublabel.clone(),
                icon_svg: logo,
                accent_override: Some(accent),
                active: false,
                widget: Some(TileWidget::Gauge {
                    header,
                    value,
                    percent,
                    detail,
                    badge: None,
                }),
            }
        }
        ActionConfig::AgentFast { agent } => {
            let snap = agents.get(agent);
            let accent = explicit_accent.unwrap_or_else(|| snap.provider_color());
            let logo = kc.icon.clone().or_else(|| snap.logo_svg(light_bg));
            let header = short_agent_header(&snap.id);
            let on = snap.fast_mode.unwrap_or(false);
            let detail = match snap.fast_mode {
                Some(true) => Some("ON".to_string()),
                Some(false) => Some("OFF".to_string()),
                None => Some("N/A".to_string()),
            };
            ResolvedTile {
                label: kc.label.clone(),
                sublabel: kc.sublabel.clone(),
                icon_svg: logo,
                accent_override: Some(accent),
                active: on,
                widget: Some(TileWidget::Toggle {
                    header,
                    title: "FAST".to_string(),
                    on,
                    detail,
                }),
            }
        }
        ActionConfig::AgentLaunch { agent } => {
            let norm = normalize_agent_id(agent);
            let accent = explicit_accent.unwrap_or_else(|| provider_accent(&norm));
            let logo = kc.icon.clone().or_else(|| agent_logo_path(&norm, light_bg));
            ResolvedTile {
                label: kc.label.clone(),
                sublabel: kc.sublabel.clone(),
                icon_svg: logo,
                accent_override: Some(accent),
                active: false,
                widget: None,
            }
        }
        _ => ResolvedTile {
            label: kc.label.clone(),
            sublabel: kc.sublabel.clone(),
            icon_svg: kc.icon.clone(),
            accent_override: explicit_accent.or(page_accent),
            active: false,
            widget: None,
        },
    }
}

/// Build the 3 provider rows for the `ScreenLayout::Agents` OLED & touchstrip dashboard.
#[must_use]
pub fn build_dashboard_rows(agents: &AgentStore, theme: &OmarchyTheme) -> Vec<AgentDashboardRow> {
    let light_bg = theme.mode == ThemeMode::Light;
    agents
        .dashboard_snapshots()
        .into_iter()
        .map(|snap| {
            let primary = snap.buckets.first();
            let secondary = snap.buckets.get(1);
            let status_text = if primary.is_none() {
                empty_bucket_status(&snap).to_string()
            } else if snap.today_tokens > 0 {
                format_compact_tokens(snap.today_tokens)
            } else if snap.today_prompts > 0 {
                format!("{}p", snap.today_prompts)
            } else {
                String::new()
            };
            AgentDashboardRow {
                name: snap.display_name.clone(),
                logo_svg: snap.logo_svg(light_bg),
                accent: snap.provider_color(),
                primary_label: primary
                    .map_or_else(|| "LEFT".to_string(), |b| b.short_label.clone()),
                primary_pct: primary.map(|b| b.remaining_pct),
                primary_reset: primary.and_then(|b| b.resets_in.clone()),
                secondary_label: secondary.map(|b| b.short_label.clone()),
                secondary_pct: secondary.map(|b| b.remaining_pct),
                context_pct: snap.context.as_ref().map(|c| c.remaining_pct),
                fast_mode: snap.fast_mode,
                status_text,
                stale: snap.limits_stale,
            }
        })
        .collect()
}

/// Format a crisp toast summary when tapping an `AgentUsage` key.
#[must_use]
pub fn format_usage_toast(snap: &AgentSnapshot, bucket_index: usize) -> (String, String) {
    if snap.buckets.is_empty() {
        let body = if !snap.status_text.is_empty() {
            snap.status_text.clone()
        } else {
            "No usage data yet".to_string()
        };
        return (snap.display_name.clone(), body);
    }
    let idx = bucket_index % snap.cycle_len();
    if let Some(bucket) = snap.buckets.get(idx) {
        let mut body = format!("{} {}% left", bucket.title, bucket.remaining_pct);
        if let Some(reset) = &bucket.resets_in {
            body.push_str(&format!(" · resets {reset}"));
        }
        (snap.display_name.clone(), body)
    } else {
        (
            format!("{} Today", snap.display_name),
            format!(
                "{} tokens · {} prompts",
                format_compact_tokens(snap.today_tokens),
                snap.today_prompts
            ),
        )
    }
}

/// Format a crisp toast summary when tapping an `AgentContext` key.
#[must_use]
pub fn format_context_toast(snap: &AgentSnapshot) -> (String, String) {
    match &snap.context {
        Some(ctx) => {
            let model = ctx.model.as_deref().unwrap_or(&snap.display_name);
            let mut body = format!("{}% left", ctx.remaining_pct);
            if let (Some(used), Some(win)) = (ctx.used_tokens, ctx.window_size) {
                body.push_str(&format!(
                    " · {}/{}",
                    format_compact_tokens(used),
                    format_compact_tokens(win)
                ));
            }
            if let Some(eff) = &ctx.effort {
                body.push_str(&format!(" · {eff}"));
            }
            (model.to_string(), body)
        }
        None => (
            format!("{} Context", snap.display_name),
            "No active session".to_string(),
        ),
    }
}

fn empty_bucket_status(snap: &AgentSnapshot) -> &'static str {
    if !snap.ready && snap.status_text.to_ascii_lowercase().contains("auth") {
        "AUTH"
    } else if !snap.ready && !snap.status_text.is_empty() {
        "WAIT"
    } else {
        "NO DATA"
    }
}

fn format_usage_widget(
    snap: &AgentSnapshot,
    bucket_index: usize,
) -> (String, Option<u8>, String, Option<String>) {
    if snap.buckets.is_empty() {
        let status = empty_bucket_status(snap);
        let detail = if snap.today_tokens > 0 {
            format!("TODAY {}", format_compact_tokens(snap.today_tokens))
        } else {
            "LIMIT".to_string()
        };
        return (status.to_string(), None, detail, None);
    }

    let idx = bucket_index % snap.cycle_len();
    if let Some(bucket) = snap.buckets.get(idx) {
        let detail = match &bucket.resets_in {
            Some(r) => format!("{} · {r}", bucket.short_label),
            None => bucket.short_label.clone(),
        };
        let badge = snap.limits_stale.then(|| "STALE".to_string());
        (
            format!("{}%", bucket.remaining_pct),
            Some(bucket.remaining_pct),
            detail,
            badge,
        )
    } else {
        // Extra cycle slot: Today's token & prompt volume
        let val = format_compact_tokens(snap.today_tokens);
        let detail = format!("TODAY · {}p", snap.today_prompts);
        (val, None, detail, None)
    }
}

fn shorten_model_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.len() <= 10 {
        return trimmed.to_string();
    }
    trimmed
        .split_whitespace()
        .next()
        .unwrap_or(trimmed)
        .chars()
        .take(10)
        .collect()
}

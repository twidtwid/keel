use keel_core::{
    ActionConfig, AgentSnapshot, AgentStore, DialConfig, KeyConfig, Locale, OmarchyTheme, Rgb,
    Strings, ThemeMode, agent_logo_path, format_compact_tokens, normalize_agent_id,
    provider_accent, short_agent_header,
};
use keel_render::{
    AgentDashboardRow, DialFooter, DialHint, KeyTileModel, MediaNowPlaying, TileGlyph, TileWidget,
};
use std::path::PathBuf;

/// Live desktop & daemon toggles reflected dynamically on Stream Deck key tiles.
#[derive(Debug, Clone, Default)]
pub struct TileLiveState {
    pub muted: bool,
    pub nightlight_on: bool,
    pub dnd_on: bool,
    pub focus_running: bool,
    pub focus_label: String,
    pub rgb_style: String,
}

/// Owned tile presentation built from a `KeyConfig` + live `AgentStore` + `Locale`.
pub struct ResolvedTile {
    pub label: String,
    pub sublabel: Option<String>,
    pub icon_svg: Option<PathBuf>,
    pub glyph: Option<TileGlyph>,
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
            glyph: self.glyph,
            accent_override: self.accent_override,
            pressed,
            active: self.active,
            widget: self.widget.clone(),
        }
    }
}

/// Resolve a `KeyConfig` into localized, glyph-paired, or live widget presentation.
/// Icons/glyphs are ALWAYS paired with clear localized text below (never bare ambiguous icons).
#[must_use]
pub fn resolve_key_tile(
    key_cfg: Option<&KeyConfig>,
    page_accent: Option<Rgb>,
    bucket_index: usize,
    agents: &AgentStore,
    live: &TileLiveState,
    locale: Locale,
    theme: &OmarchyTheme,
) -> ResolvedTile {
    let Some(kc) = key_cfg else {
        return ResolvedTile {
            label: String::new(),
            sublabel: None,
            icon_svg: None,
            glyph: None,
            accent_override: page_accent,
            active: false,
            widget: None,
        };
    };

    let tr = locale.strings();
    let light_bg = theme.mode == ThemeMode::Light;
    let explicit_accent = kc
        .color
        .as_deref()
        .and_then(|c| theme.resolve_color(c).ok());

    let loc_label = tr.localize_key_text(&kc.label).to_string();
    let loc_sub = kc
        .sublabel
        .as_deref()
        .map(|s| tr.localize_key_text(s).to_string());

    match &kc.action {
        ActionConfig::AgentUsage { agent } => {
            let snap = agents.get(agent);
            let accent = explicit_accent.unwrap_or_else(|| snap.provider_color());
            let logo = kc.icon.clone().or_else(|| snap.logo_svg(light_bg));
            let header = short_agent_header(&snap.id);
            let (value, percent, detail, badge) = format_usage_widget(&snap, bucket_index, locale);
            ResolvedTile {
                label: loc_label,
                sublabel: loc_sub,
                icon_svg: logo,
                glyph: None,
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
                        format!("{short_model} · {}", tr.idle)
                    } else {
                        format!("CTX · {short_model}")
                    };
                    (
                        format!("{}%", ctx.remaining_pct),
                        Some(ctx.remaining_pct),
                        detail,
                    )
                }
                None => (tr.no_data.to_string(), None, "CTX".to_string()),
            };
            ResolvedTile {
                label: loc_label,
                sublabel: loc_sub,
                icon_svg: logo,
                glyph: None,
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
                Some(true) => Some(tr.on.to_string()),
                Some(false) => Some(tr.off.to_string()),
                None => Some("—".to_string()),
            };
            ResolvedTile {
                label: loc_label,
                sublabel: loc_sub,
                icon_svg: logo,
                glyph: None,
                accent_override: Some(accent),
                active: on,
                widget: Some(TileWidget::Toggle {
                    header,
                    title: tr.fast.to_string(),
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
                label: loc_label,
                sublabel: loc_sub,
                icon_svg: logo,
                glyph: None,
                accent_override: Some(accent),
                active: false,
                widget: None,
            }
        }
        ActionConfig::Mute => ResolvedTile {
            label: loc_label,
            sublabel: if live.muted {
                Some(tr.on.to_string())
            } else {
                loc_sub
            },
            icon_svg: kc.icon.clone(),
            glyph: Some(TileGlyph::Mute),
            accent_override: if live.muted {
                Some(theme.red)
            } else {
                explicit_accent.or(page_accent)
            },
            active: live.muted,
            widget: None,
        },
        ActionConfig::FocusTimer { .. } => ResolvedTile {
            label: loc_label,
            sublabel: if !live.focus_label.is_empty() {
                Some(live.focus_label.clone())
            } else {
                loc_sub
            },
            icon_svg: kc.icon.clone(),
            glyph: Some(TileGlyph::Focus),
            accent_override: if live.focus_running {
                Some(theme.green)
            } else {
                explicit_accent.or(page_accent)
            },
            active: live.focus_running,
            widget: None,
        },
        ActionConfig::OmarchyToggle { target } => {
            let low = target.to_ascii_lowercase();
            let (glyph, on, lit_col) = if low.contains("night") {
                (TileGlyph::Nightlight, live.nightlight_on, theme.yellow)
            } else if low.contains("dnd") || low.contains("notif") {
                (TileGlyph::Dnd, live.dnd_on, theme.red)
            } else {
                (TileGlyph::Lock, false, theme.accent)
            };
            ResolvedTile {
                label: loc_label,
                sublabel: Some(if on { tr.on } else { tr.off }.to_string()),
                icon_svg: kc.icon.clone(),
                glyph: Some(glyph),
                accent_override: if on {
                    Some(lit_col)
                } else {
                    explicit_accent.or(page_accent)
                },
                active: on,
                widget: None,
            }
        }
        ActionConfig::RgbStyle { .. } => ResolvedTile {
            label: loc_label,
            sublabel: if !live.rgb_style.is_empty() {
                Some(live.rgb_style.to_ascii_uppercase())
            } else {
                loc_sub
            },
            icon_svg: kc.icon.clone(),
            glyph: Some(TileGlyph::Style),
            accent_override: explicit_accent.or(page_accent),
            active: false,
            widget: None,
        },
        _ => {
            let glyph = if kc.icon.is_none() {
                infer_glyph(kc)
            } else {
                None
            };
            ResolvedTile {
                label: loc_label,
                sublabel: loc_sub,
                icon_svg: kc.icon.clone(),
                glyph,
                accent_override: explicit_accent.or(page_accent),
                active: false,
                widget: None,
            }
        }
    }
}

fn infer_glyph(kc: &KeyConfig) -> Option<TileGlyph> {
    match &kc.action {
        ActionConfig::Media { command } => match command.trim().to_ascii_lowercase().as_str() {
            "previous" | "prev" => Some(TileGlyph::Prev),
            "play-pause" | "play" | "pause" => Some(TileGlyph::PlayPause),
            "next" => Some(TileGlyph::Next),
            "source-switch" | "source-prev" | "source-step" => Some(TileGlyph::Source),
            _ => None,
        },
        ActionConfig::Volume { step } => {
            if *step < 0 {
                Some(TileGlyph::VolDown)
            } else {
                Some(TileGlyph::VolUp)
            }
        }
        ActionConfig::Mute => Some(TileGlyph::Mute),
        ActionConfig::AgentRefresh { .. } => Some(TileGlyph::Refresh),
        ActionConfig::AgentPanel => Some(TileGlyph::Panel),
        ActionConfig::Rgb { command, .. } => match command.trim().to_ascii_lowercase().as_str() {
            "pulse" => Some(TileGlyph::Pulse),
            "theme" => Some(TileGlyph::Theme),
            _ => Some(TileGlyph::Style),
        },
        ActionConfig::RgbStyle { .. } => Some(TileGlyph::Style),
        ActionConfig::Page { .. } => Some(TileGlyph::PageNext),
        ActionConfig::Hyprland { dispatch } => {
            let d = dispatch.to_ascii_lowercase();
            if d.contains("float") {
                Some(TileGlyph::Float)
            } else if d.contains("fullscreen") {
                Some(TileGlyph::Full)
            } else if d.contains("workspace") {
                Some(TileGlyph::Workspace)
            } else {
                None
            }
        }
        ActionConfig::Exec { command } => {
            let c = command.to_ascii_lowercase();
            if c.contains("audio-output-switch") {
                Some(TileGlyph::AudioOut)
            } else if c.contains("browser") {
                Some(TileGlyph::Browser)
            } else if c.contains("terminal") {
                Some(TileGlyph::Terminal)
            } else if c.contains("files") {
                Some(TileGlyph::Files)
            } else if c.contains("screenshot") {
                Some(TileGlyph::Snap)
            } else if c.contains("theme") {
                Some(TileGlyph::Theme)
            } else if c.contains("reminder") {
                Some(TileGlyph::Remind)
            } else if c.contains("lock") {
                Some(TileGlyph::Lock)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Build the 3 provider rows for the `ScreenLayout::Agents` OLED & touchstrip dashboard.
#[must_use]
pub fn build_dashboard_rows(
    agents: &AgentStore,
    locale: Locale,
    theme: &OmarchyTheme,
) -> Vec<AgentDashboardRow> {
    let light_bg = theme.mode == ThemeMode::Light;
    agents
        .dashboard_snapshots()
        .into_iter()
        .map(|snap| {
            let primary = snap.buckets.first();
            let secondary = snap.buckets.get(1);
            let status_text = if primary.is_none() {
                empty_bucket_status(&snap, locale).to_string()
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
#[cfg(target_os = "linux")]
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
#[cfg(target_os = "linux")]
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

fn empty_bucket_status(snap: &AgentSnapshot, locale: Locale) -> &'static str {
    let tr = locale.strings();
    if !snap.ready && snap.status_text.to_ascii_lowercase().contains("auth") {
        tr.auth
    } else if !snap.ready && !snap.status_text.is_empty() {
        tr.wait
    } else {
        tr.no_data
    }
}

fn format_usage_widget(
    snap: &AgentSnapshot,
    bucket_index: usize,
    locale: Locale,
) -> (String, Option<u8>, String, Option<String>) {
    let tr = locale.strings();
    if snap.buckets.is_empty() {
        let status = empty_bucket_status(snap, locale);
        let detail = if snap.today_tokens > 0 {
            format!("{} {}", tr.today, format_compact_tokens(snap.today_tokens))
        } else {
            tr.limit.to_string()
        };
        return (status.to_string(), None, detail, None);
    }

    let idx = bucket_index % snap.cycle_len();
    if let Some(bucket) = snap.buckets.get(idx) {
        let detail = match &bucket.resets_in {
            Some(r) => format!("{} · {r}", bucket.short_label),
            None => bucket.short_label.clone(),
        };
        let badge = snap.limits_stale.then(|| tr.stale.to_string());
        (
            format!("{}%", bucket.remaining_pct),
            Some(bucket.remaining_pct),
            detail,
            badge,
        )
    } else {
        let detail = if snap.today_prompts > 0 {
            format!("{} · {}p", tr.today, snap.today_prompts)
        } else {
            tr.today.to_string()
        };
        (format_compact_tokens(snap.today_tokens), None, detail, None)
    }
}

fn shorten_model_name(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .strip_prefix("Claude ")
        .or_else(|| raw.trim().strip_prefix("claude-"))
        .unwrap_or(raw.trim());
    if trimmed.chars().count() <= 10 {
        trimmed.to_string()
    } else {
        trimmed.chars().take(10).collect()
    }
}

/// Live desktop & daemon state projected onto Stream Deck+ touchstrip dial columns.
pub struct DialLiveContext<'a> {
    pub page_name: &'a str,
    pub page_index: usize,
    pub page_count: usize,
    pub volume_percent: Option<u8>,
    pub muted: bool,
    pub rgb_brightness: u8,
    pub rgb_style: &'a str,
    pub active_workspace: Option<i32>,
    pub occupied_workspaces: &'a [i32],
    pub media: Option<&'a MediaNowPlaying>,
    pub focus_remaining: &'a str,
    pub focus_progress: f32,
    pub focus_running: bool,
}

/// Build rich, localized `DialHint` models shared identically by the live daemon and `keel preview`.
#[must_use]
pub fn build_dial_hints(
    dials: &[DialConfig],
    ctx: &DialLiveContext<'_>,
    locale: Locale,
    theme: &OmarchyTheme,
) -> Vec<DialHint> {
    let tr = locale.strings();
    dials
        .iter()
        .map(|d| {
            let loc_title = tr.localize_dial_title(&d.title).to_string();
            let press_badge = dial_press_badge(d.press.as_ref(), tr);
            match d.turn.as_ref() {
                Some(ActionConfig::Page { .. }) => DialHint {
                    title: loc_title,
                    value: ctx.page_name.to_string(),
                    glyph: Some(TileGlyph::PageNext),
                    badge: Some(format!("{}/{}", ctx.page_index + 1, ctx.page_count.max(1))),
                    accent: None,
                    footer: Some(DialFooter::PageDots {
                        active: ctx.page_index,
                        total: ctx.page_count.max(1),
                    }),
                },
                Some(ActionConfig::Volume { .. }) => {
                    if ctx.muted {
                        DialHint {
                            title: loc_title,
                            value: tr.muted.to_string(),
                            glyph: Some(TileGlyph::Mute),
                            badge: Some(tr.unmute.to_string()),
                            accent: Some(theme.red),
                            footer: Some(DialFooter::Progress(0.0)),
                        }
                    } else {
                        DialHint {
                            title: loc_title,
                            value: ctx
                                .volume_percent
                                .map_or_else(|| "—".to_string(), |v| format!("{v}%")),
                            glyph: Some(TileGlyph::VolUp),
                            badge: press_badge,
                            accent: None,
                            footer: ctx
                                .volume_percent
                                .map(|v| DialFooter::Progress(f32::from(v) / 100.0)),
                        }
                    }
                }
                Some(ActionConfig::RgbBrightness { .. }) => DialHint {
                    title: loc_title,
                    value: format!("{}%", ctx.rgb_brightness),
                    glyph: Some(TileGlyph::Style),
                    badge: Some(title_case_ascii(ctx.rgb_style)),
                    accent: None,
                    footer: Some(DialFooter::Progress(f32::from(ctx.rgb_brightness) / 100.0)),
                },
                Some(ActionConfig::WorkspaceStep) => {
                    let has_ws =
                        ctx.active_workspace.is_some() || !ctx.occupied_workspaces.is_empty();
                    DialHint {
                        title: loc_title,
                        value: ctx
                            .active_workspace
                            .map_or_else(|| tr.prev_next.to_string(), |id| format!("WS {id}")),
                        glyph: Some(TileGlyph::Workspace),
                        badge: press_badge,
                        accent: None,
                        footer: has_ws.then(|| DialFooter::Workspaces {
                            active: ctx.active_workspace,
                            occupied: ctx.occupied_workspaces.to_vec(),
                        }),
                    }
                }
                Some(ActionConfig::AgentBucketStep) => DialHint {
                    title: loc_title,
                    value: tr.prev_next.to_string(),
                    glyph: Some(TileGlyph::Refresh),
                    badge: press_badge,
                    accent: None,
                    footer: Some(DialFooter::Hint(format!("5h · 7d · {}", tr.today))),
                },
                Some(ActionConfig::Media { command }) if command.eq_ignore_ascii_case("step") => {
                    if let Some(m) = ctx.media
                        && m.has_media
                    {
                        let title = if m.title.is_empty() {
                            tr.unknown_track.to_string()
                        } else {
                            m.title.clone()
                        };
                        let footer = if !m.artist.is_empty() {
                            m.artist.clone()
                        } else {
                            tr.prev_next.to_string()
                        };
                        DialHint {
                            title: loc_title,
                            value: title,
                            glyph: Some(TileGlyph::PlayPause),
                            badge: Some(if m.playing { tr.playing } else { tr.paused }.to_string()),
                            accent: m.playing.then_some(theme.green),
                            footer: Some(DialFooter::Hint(footer)),
                        }
                    } else {
                        DialHint {
                            title: loc_title,
                            value: tr.prev_next.to_string(),
                            glyph: Some(TileGlyph::PlayPause),
                            badge: press_badge,
                            accent: None,
                            footer: Some(DialFooter::Hint(tr.no_media.to_string())),
                        }
                    }
                }
                Some(ActionConfig::Media { command })
                    if command.eq_ignore_ascii_case("source-step") =>
                {
                    let (value, footer) = if let Some(m) = ctx.media
                        && m.has_media
                        && !m.source.is_empty()
                    {
                        (m.source.clone(), tr.prev_next.to_string())
                    } else {
                        (tr.prev_next.to_string(), tr.no_media.to_string())
                    };
                    DialHint {
                        title: loc_title,
                        value,
                        glyph: Some(TileGlyph::Source),
                        badge: press_badge,
                        accent: None,
                        footer: Some(DialFooter::Hint(footer)),
                    }
                }
                Some(ActionConfig::FocusTimer { .. }) => DialHint {
                    title: loc_title,
                    value: ctx.focus_remaining.to_string(),
                    glyph: Some(TileGlyph::Focus),
                    badge: Some(
                        if ctx.focus_running {
                            tr.key_pause
                        } else {
                            tr.start
                        }
                        .to_string(),
                    ),
                    accent: ctx.focus_running.then_some(theme.green),
                    footer: Some(DialFooter::Progress(ctx.focus_progress)),
                },
                _ => DialHint {
                    title: loc_title,
                    value: tr.ready.to_string(),
                    glyph: None,
                    badge: press_badge,
                    accent: None,
                    footer: None,
                },
            }
        })
        .collect()
}

fn dial_press_badge(press: Option<&ActionConfig>, tr: &Strings) -> Option<String> {
    match press? {
        ActionConfig::Mute => Some(tr.key_mute.to_string()),
        ActionConfig::AgentRefresh { .. } => Some(tr.key_refresh.to_string()),
        ActionConfig::Media { command } if command.eq_ignore_ascii_case("play-pause") => {
            Some(tr.key_play.to_string())
        }
        ActionConfig::Hyprland { dispatch }
            if dispatch.to_ascii_lowercase().contains("previous") =>
        {
            Some(tr.back.to_string())
        }
        ActionConfig::Hyprland { dispatch }
            if dispatch.to_ascii_lowercase().contains("special") =>
        {
            Some(tr.overlay.to_string())
        }
        ActionConfig::Exec { command } if command.contains("audio-output") => {
            Some(format!("{} {}", tr.key_audio, tr.key_out))
        }
        ActionConfig::RgbStyle { .. } => Some(tr.key_style.to_string()),
        ActionConfig::Page { .. } => Some(tr.key_next.to_string()),
        _ => None,
    }
}

fn title_case_ascii(raw: &str) -> String {
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

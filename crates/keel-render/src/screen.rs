use crate::draw::{
    ThemeSurface, contrast_on, draw_svg_box, fill_rounded, rgb_to_color, stroke_rounded,
};
use crate::font::{FontSet, draw_centered_text, draw_text, measure_text};
use crate::tile::{KeyTileModel, render_key_tile};
use chrono::Local;
use keel_core::{DeckSpec, OmarchyTheme, Rgb, ScreenLayout, threshold_color};
use std::path::PathBuf;
use tiny_skia::{Pixmap, Transform};

#[derive(Debug, Clone)]
pub struct DialHint {
    pub title: String,
    pub value: String,
    pub accent: Option<Rgb>,
}

/// One provider row displayed in the `ScreenLayout::Agents` dashboard (Galleon OLED & SD+ strip).
#[derive(Debug, Clone)]
pub struct AgentDashboardRow {
    pub name: String,
    pub logo_svg: Option<PathBuf>,
    pub accent: Rgb,
    pub primary_label: String,
    pub primary_pct: Option<u8>,
    pub primary_reset: Option<String>,
    pub secondary_label: Option<String>,
    pub secondary_pct: Option<u8>,
    pub context_pct: Option<u8>,
    pub fast_mode: Option<bool>,
    pub status_text: String,
    pub stale: bool,
}

#[derive(Debug, Clone)]
pub struct ScreenModel {
    pub layout: ScreenLayout,
    pub page_name: String,
    pub page_accent: Option<Rgb>,
    pub volume_percent: Option<u8>,
    pub muted: bool,
    pub notification: Option<(String, String)>,
    pub dials: Vec<DialHint>,
    pub agents: Vec<AgentDashboardRow>,
}

/// Returns `true` if a screen of `(width, height)` uses the tall layout with a live clock
/// (e.g. Galleon 100 SD 720×384) rather than a wide touchstrip HUD (e.g. Stream Deck+ 800×100).
#[must_use]
pub const fn screen_shows_clock(width: u16, height: u16) -> bool {
    (width as u32) < (height as u32) * 4
}

/// Render the LCD display for any Stream Deck with a screen:
///   - Wide touchstrip (e.g. Stream Deck+ 800×100): 4-column dial HUD or Agents telemetry strip
///   - Tall display (e.g. Corsair Galleon 100 SD 720×384): Clock+volume OR AI Agents dashboard
#[must_use]
pub fn render_screen(
    width: u16,
    height: u16,
    model: &ScreenModel,
    theme: &OmarchyTheme,
    fonts: &FontSet,
) -> Pixmap {
    if screen_shows_clock(width, height) {
        match model.layout {
            ScreenLayout::Default => render_tall_screen(width, height, model, theme, fonts),
            ScreenLayout::Agents => render_tall_agents_screen(width, height, model, theme, fonts),
        }
    } else {
        match model.layout {
            ScreenLayout::Default => render_touchstrip(width, height, model, theme, fonts),
            ScreenLayout::Agents => render_agents_touchstrip(width, height, model, theme, fonts),
        }
    }
}

fn render_tall_screen(
    width: u16,
    height: u16,
    model: &ScreenModel,
    theme: &OmarchyTheme,
    fonts: &FontSet,
) -> Pixmap {
    let w = u32::from(width);
    let h = u32::from(height);
    let wf = w as f32;
    let hf = h as f32;
    let mut pm = Pixmap::new(w, h).expect("valid screen size");

    let ThemeSurface {
        bg,
        panel,
        fg,
        muted,
    } = ThemeSurface::from_theme(theme);
    let accent = model.page_accent.unwrap_or(theme.accent);

    pm.fill(rgb_to_color(bg));

    // Top accent rule
    fill_rounded(&mut pm, 0.0, 0.0, wf, 5.0, 0.0, accent);

    // Top header: Page pill (left) + Date (right)
    let pad = 26.0;
    let pill_text = model.page_name.to_uppercase();
    let pill_w = (measure_text(&fonts.bold, 22.0, &pill_text) + 34.0).max(110.0);
    fill_rounded(&mut pm, pad, 22.0, pill_w, 40.0, 10.0, accent);
    draw_centered_text(
        &mut pm,
        &fonts.bold,
        22.0,
        &pill_text,
        pad + pill_w * 0.5,
        49.0,
        contrast_on(accent),
    );

    let now = Local::now();
    let date_str = now.format("%a %b %-d").to_string();
    let date_w = measure_text(&fonts.regular, 22.0, &date_str);
    draw_text(
        &mut pm,
        &fonts.regular,
        22.0,
        &date_str,
        wf - pad - date_w,
        49.0,
        muted,
    );

    // Center hero: either transient toast notification OR crisp clock + volume bar
    if let Some((title, body)) = &model.notification {
        draw_tall_toast(
            &mut pm, pad, wf, accent, panel, fg, muted, title, body, fonts,
        );
    } else {
        let time_str = now.format("%H:%M").to_string();
        draw_centered_text(&mut pm, &fonts.bold, 112.0, &time_str, wf * 0.5, 206.0, fg);

        // Volume bar (if known)
        if let Some(vol) = model.volume_percent {
            let bar_w = wf * 0.56;
            let bar_x = (wf - bar_w) * 0.5;
            let bar_y = 240.0;
            let bar_h = 14.0;
            fill_rounded(&mut pm, bar_x, bar_y, bar_w, bar_h, 7.0, panel);
            let fill_w = (bar_w * (f32::from(vol.min(100)) / 100.0)).max(bar_h);
            let bar_color = if model.muted { theme.red } else { accent };
            if vol > 0 || model.muted {
                fill_rounded(&mut pm, bar_x, bar_y, fill_w, bar_h, 7.0, bar_color);
            }
            let vol_label = if model.muted {
                "MUTED".to_string()
            } else {
                format!("VOL {vol}%")
            };
            draw_centered_text(
                &mut pm,
                &fonts.regular,
                19.0,
                &vol_label,
                wf * 0.5,
                bar_y + 38.0,
                muted,
            );
        }
    }

    draw_tall_dials(
        &mut pm,
        pad,
        wf,
        hf,
        accent,
        panel,
        fg,
        muted,
        &model.dials,
        fonts,
    );

    pm
}

/// Tall 720×384 AI Agents dashboard (Galleon 100 SD OLED):
/// 3 provider rows (Claude, Codex, Gemini) with SVG marks, Session/Weekly remaining bars,
/// reset countdowns, live Context %, Fast Mode badges, and bottom dial hints.
fn render_tall_agents_screen(
    width: u16,
    height: u16,
    model: &ScreenModel,
    theme: &OmarchyTheme,
    fonts: &FontSet,
) -> Pixmap {
    let w = u32::from(width);
    let h = u32::from(height);
    let wf = w as f32;
    let hf = h as f32;
    let mut pm = Pixmap::new(w, h).expect("valid screen size");

    let ThemeSurface {
        bg,
        panel,
        fg,
        muted,
    } = ThemeSurface::from_theme(theme);
    let accent = model.page_accent.unwrap_or(theme.accent);

    pm.fill(rgb_to_color(bg));
    fill_rounded(&mut pm, 0.0, 0.0, wf, 5.0, 0.0, accent);

    // Compact top header: AGENTS pill (left) + live HH:MM clock (right)
    let pad = 24.0;
    let pill_text = model.page_name.to_uppercase();
    let pill_w = (measure_text(&fonts.bold, 20.0, &pill_text) + 30.0).max(116.0);
    fill_rounded(&mut pm, pad, 18.0, pill_w, 34.0, 9.0, accent);
    draw_centered_text(
        &mut pm,
        &fonts.bold,
        20.0,
        &pill_text,
        pad + pill_w * 0.5,
        41.0,
        contrast_on(accent),
    );

    let now = Local::now();
    let clock_str = now.format("%H:%M · %a %-d").to_string();
    let clock_w = measure_text(&fonts.regular, 20.0, &clock_str);
    draw_text(
        &mut pm,
        &fonts.regular,
        20.0,
        &clock_str,
        wf - pad - clock_w,
        41.0,
        muted,
    );

    if let Some((title, body)) = &model.notification {
        draw_tall_toast(
            &mut pm, pad, wf, accent, panel, fg, muted, title, body, fonts,
        );
    } else {
        let rows = &model.agents[..model.agents.len().min(3)];
        let top_y = 64.0;
        let row_h = 68.0;
        let gap = 10.0;
        let card_w = wf - pad * 2.0;

        for (idx, row) in rows.iter().enumerate() {
            let y = top_y + (idx as f32) * (row_h + gap);
            fill_rounded(&mut pm, pad, y, card_w, row_h, 12.0, panel);
            let bar_col = row.primary_pct.map_or(row.accent, |p| {
                threshold_color(p, row.accent, theme.yellow, theme.red)
            });
            fill_rounded(
                &mut pm,
                pad + 10.0,
                y + 12.0,
                5.0,
                row_h - 24.0,
                2.5,
                bar_col,
            );

            // Logo + Name + optional FAST badge
            let mut name_x = pad + 26.0;
            if let Some(logo) = &row.logo_svg
                && draw_svg_box(&mut pm, logo, name_x as i32, (y + 18.0) as i32, 30)
            {
                name_x += 40.0;
            }
            draw_text(&mut pm, &fonts.bold, 22.0, &row.name, name_x, y + 32.0, fg);

            // Secondary metadata under name (e.g. "WK 95%" or "FAST" or status)
            let mut sub_x = name_x;
            if row.fast_mode == Some(true) {
                let fast_w = 54.0;
                fill_rounded(&mut pm, sub_x, y + 40.0, fast_w, 18.0, 9.0, row.accent);
                draw_centered_text(
                    &mut pm,
                    &fonts.bold,
                    12.0,
                    "FAST",
                    sub_x + fast_w * 0.5,
                    y + 53.0,
                    contrast_on(row.accent),
                );
                sub_x += fast_w + 8.0;
            }
            if let (Some(sec_lbl), Some(sec_pct)) = (&row.secondary_label, row.secondary_pct) {
                let sec_txt = format!("{sec_lbl} {sec_pct}%");
                draw_text(
                    &mut pm,
                    &fonts.regular,
                    15.0,
                    &sec_txt,
                    sub_x,
                    y + 54.0,
                    muted,
                );
            } else if !row.status_text.is_empty() && row.primary_pct.is_some() {
                draw_text(
                    &mut pm,
                    &fonts.regular,
                    15.0,
                    &row.status_text,
                    sub_x,
                    y + 54.0,
                    muted,
                );
            }

            // Center progress bar + primary percentage
            let meter_x = pad + 240.0;
            let meter_w = 270.0;
            if let Some(pct) = row.primary_pct {
                let mut hdr = format!("{} {}%", row.primary_label, pct);
                if let Some(reset) = &row.primary_reset {
                    hdr.push_str(&format!(" · {reset}"));
                }
                if row.stale {
                    hdr.push_str(" · STALE");
                }
                draw_text(
                    &mut pm,
                    &fonts.bold,
                    17.0,
                    &hdr,
                    meter_x,
                    y + 29.0,
                    if row.stale { theme.yellow } else { fg },
                );

                let track_y = y + 40.0;
                let track_h = 12.0;
                fill_rounded(
                    &mut pm,
                    meter_x,
                    track_y,
                    meter_w,
                    track_h,
                    6.0,
                    bg.lerp(panel, 0.35),
                );
                if pct > 0 {
                    let fill_w = (meter_w * (f32::from(pct.min(100)) / 100.0)).max(track_h);
                    fill_rounded(
                        &mut pm,
                        meter_x,
                        track_y,
                        fill_w.min(meter_w),
                        track_h,
                        6.0,
                        bar_col,
                    );
                }
            } else {
                let msg = if row.status_text.is_empty() {
                    "No usage data".to_string()
                } else {
                    row.status_text.clone()
                };
                draw_text(
                    &mut pm,
                    &fonts.regular,
                    18.0,
                    &msg,
                    meter_x,
                    y + 41.0,
                    muted,
                );
            }

            // Right pill: live CTX % (if available), otherwise compact status
            let right_w = 124.0;
            let right_x = pad + card_w - right_w - 14.0;
            let right_y = y + 12.0;
            let right_h = row_h - 24.0;
            fill_rounded(
                &mut pm,
                right_x,
                right_y,
                right_w,
                right_h,
                10.0,
                bg.lerp(panel, 0.35),
            );
            if let Some(ctx) = row.context_pct {
                let ctx_col = threshold_color(ctx, theme.green, theme.yellow, theme.red);
                draw_centered_text(
                    &mut pm,
                    &fonts.regular,
                    12.0,
                    "CONTEXT",
                    right_x + right_w * 0.5,
                    right_y + 16.0,
                    muted,
                );
                draw_centered_text(
                    &mut pm,
                    &fonts.bold,
                    21.0,
                    &format!("{ctx}%"),
                    right_x + right_w * 0.5,
                    right_y + 38.0,
                    ctx_col,
                );
            } else {
                let fallback = if row.primary_pct.is_some() && !row.status_text.is_empty() {
                    row.status_text.as_str()
                } else {
                    "—"
                };
                draw_centered_text(
                    &mut pm,
                    &fonts.regular,
                    12.0,
                    if row.primary_pct.is_some() && !row.status_text.is_empty() {
                        "TODAY"
                    } else {
                        "CONTEXT"
                    },
                    right_x + right_w * 0.5,
                    right_y + 16.0,
                    muted,
                );
                draw_centered_text(
                    &mut pm,
                    &fonts.bold,
                    18.0,
                    fallback,
                    right_x + right_w * 0.5,
                    right_y + 38.0,
                    muted,
                );
            }
        }
    }

    draw_tall_dials(
        &mut pm,
        pad,
        wf,
        hf,
        accent,
        panel,
        fg,
        muted,
        &model.dials,
        fonts,
    );

    pm
}

#[allow(clippy::too_many_arguments)]
fn draw_tall_toast(
    pm: &mut Pixmap,
    pad: f32,
    wf: f32,
    accent: Rgb,
    panel: Rgb,
    fg: Rgb,
    muted: Rgb,
    title: &str,
    body: &str,
    fonts: &FontSet,
) {
    fill_rounded(pm, pad, 84.0, wf - pad * 2.0, 194.0, 18.0, panel);
    stroke_rounded(pm, (pad, 84.0, wf - pad * 2.0, 194.0), 18.0, accent, 2.5);
    draw_centered_text(pm, &fonts.bold, 38.0, title, wf * 0.5, 162.0, fg);
    if !body.is_empty() {
        draw_centered_text(pm, &fonts.regular, 25.0, body, wf * 0.5, 222.0, muted);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tall_dials(
    pm: &mut Pixmap,
    pad: f32,
    wf: f32,
    hf: f32,
    accent: Rgb,
    panel: Rgb,
    fg: Rgb,
    muted: Rgb,
    dials: &[DialHint],
    fonts: &FontSet,
) {
    if dials.is_empty() {
        return;
    }
    let count = dials.len();
    let gap = 16.0;
    let card_w = (wf - pad * 2.0 - gap * (count.saturating_sub(1) as f32)) / count as f32;
    let card_y = hf - 78.0;
    let card_h = 60.0;
    for (i, dial) in dials.iter().enumerate() {
        let x = pad + (i as f32) * (card_w + gap);
        let d_accent = dial.accent.unwrap_or(accent);
        fill_rounded(pm, x, card_y, card_w, card_h, 12.0, panel);
        fill_rounded(
            pm,
            x + 14.0,
            card_y + 12.0,
            5.0,
            card_h - 24.0,
            2.5,
            d_accent,
        );
        draw_text(
            pm,
            &fonts.bold,
            20.0,
            &dial.title,
            x + 30.0,
            card_y + 29.0,
            fg,
        );
        draw_text(
            pm,
            &fonts.regular,
            17.0,
            &dial.value,
            x + 30.0,
            card_y + 51.0,
            muted,
        );
    }
}

fn render_touchstrip(
    width: u16,
    height: u16,
    model: &ScreenModel,
    theme: &OmarchyTheme,
    fonts: &FontSet,
) -> Pixmap {
    let w = u32::from(width);
    let h = u32::from(height);
    let wf = w as f32;
    let hf = h as f32;
    let mut pm = Pixmap::new(w, h).expect("valid touchstrip size");

    let ThemeSurface {
        bg,
        panel,
        fg,
        muted,
    } = ThemeSurface::from_theme(theme);
    let accent = model.page_accent.unwrap_or(theme.accent);

    pm.fill(rgb_to_color(bg));

    if let Some((title, body)) = &model.notification {
        draw_strip_toast(
            &mut pm, wf, hf, accent, panel, fg, muted, title, body, fonts,
        );
        return pm;
    }

    let cols = model.dials.len().max(1);
    let gap = 8.0;
    let pad = 8.0;
    let col_w = (wf - pad * 2.0 - gap * ((cols - 1) as f32)) / cols as f32;

    for (i, dial) in model.dials.iter().enumerate() {
        let x = pad + (i as f32) * (col_w + gap);
        let col_accent = dial.accent.unwrap_or(accent);
        fill_rounded(&mut pm, x, 6.0, col_w, hf - 12.0, 10.0, panel);
        fill_rounded(&mut pm, x + 16.0, 12.0, col_w - 32.0, 4.0, 2.0, col_accent);
        draw_centered_text(
            &mut pm,
            &fonts.regular,
            16.0,
            &dial.title.to_uppercase(),
            x + col_w * 0.5,
            40.0,
            muted,
        );
        draw_centered_text(
            &mut pm,
            &fonts.bold,
            24.0,
            &dial.value,
            x + col_w * 0.5,
            74.0,
            fg,
        );
    }

    pm
}

/// Wide 800×100 AI Agents telemetry strip (Stream Deck+):
/// 3 provider columns (Claude, Codex, Gemini) with remaining % + progress bars + 4th Context/Fast column.
fn render_agents_touchstrip(
    width: u16,
    height: u16,
    model: &ScreenModel,
    theme: &OmarchyTheme,
    fonts: &FontSet,
) -> Pixmap {
    let w = u32::from(width);
    let h = u32::from(height);
    let wf = w as f32;
    let hf = h as f32;
    let mut pm = Pixmap::new(w, h).expect("valid touchstrip size");

    let ThemeSurface {
        bg,
        panel,
        fg,
        muted,
    } = ThemeSurface::from_theme(theme);
    let accent = model.page_accent.unwrap_or(theme.accent);

    pm.fill(rgb_to_color(bg));

    if let Some((title, body)) = &model.notification {
        draw_strip_toast(
            &mut pm, wf, hf, accent, panel, fg, muted, title, body, fonts,
        );
        return pm;
    }

    let cols = 4usize;
    let gap = 8.0;
    let pad = 8.0;
    let col_w = (wf - pad * 2.0 - gap * ((cols - 1) as f32)) / cols as f32;

    for (i, row) in model.agents.iter().take(3).enumerate() {
        let x = pad + (i as f32) * (col_w + gap);
        let col_accent = row.primary_pct.map_or(row.accent, |p| {
            threshold_color(p, row.accent, theme.yellow, theme.red)
        });
        fill_rounded(&mut pm, x, 6.0, col_w, hf - 12.0, 10.0, panel);
        fill_rounded(&mut pm, x + 14.0, 11.0, col_w - 28.0, 4.0, 2.0, col_accent);

        draw_centered_text(
            &mut pm,
            &fonts.bold,
            14.0,
            &row.name.to_uppercase(),
            x + col_w * 0.5,
            34.0,
            row.accent,
        );

        if let Some(pct) = row.primary_pct {
            let val = match &row.primary_reset {
                Some(r) => format!("{} {pct}% · {r}", row.primary_label),
                None => format!("{} {pct}%", row.primary_label),
            };
            draw_centered_text(&mut pm, &fonts.bold, 19.0, &val, x + col_w * 0.5, 61.0, fg);
            let bar_x = x + 16.0;
            let bar_w = col_w - 32.0;
            fill_rounded(&mut pm, bar_x, 72.0, bar_w, 8.0, 4.0, bg.lerp(panel, 0.35));
            if pct > 0 {
                let fw = (bar_w * (f32::from(pct.min(100)) / 100.0)).max(8.0);
                fill_rounded(&mut pm, bar_x, 72.0, fw.min(bar_w), 8.0, 4.0, col_accent);
            }
        } else {
            let txt = if row.status_text.is_empty() {
                "NO DATA"
            } else {
                row.status_text.as_str()
            };
            draw_centered_text(
                &mut pm,
                &fonts.bold,
                17.0,
                txt,
                x + col_w * 0.5,
                64.0,
                muted,
            );
        }
    }

    // Column 4: active context remaining + fast mode summary
    let x = pad + 3.0 * (col_w + gap);
    let active_ctx = model
        .agents
        .iter()
        .find_map(|r| r.context_pct.map(|c| (r.name.as_str(), c)));
    let any_fast = model.agents.iter().any(|r| r.fast_mode == Some(true));
    let ctx_col = active_ctx.map_or(accent, |(_, c)| {
        threshold_color(c, theme.green, theme.yellow, theme.red)
    });
    fill_rounded(&mut pm, x, 6.0, col_w, hf - 12.0, 10.0, panel);
    fill_rounded(&mut pm, x + 14.0, 11.0, col_w - 28.0, 4.0, 2.0, ctx_col);
    draw_centered_text(
        &mut pm,
        &fonts.bold,
        14.0,
        if any_fast { "CTX · FAST" } else { "CONTEXT" },
        x + col_w * 0.5,
        34.0,
        ctx_col,
    );
    if let Some((who, pct)) = active_ctx {
        draw_centered_text(
            &mut pm,
            &fonts.bold,
            19.0,
            &format!("{who} {pct}%"),
            x + col_w * 0.5,
            61.0,
            fg,
        );
        let bar_x = x + 16.0;
        let bar_w = col_w - 32.0;
        fill_rounded(&mut pm, bar_x, 72.0, bar_w, 8.0, 4.0, bg.lerp(panel, 0.35));
        if pct > 0 {
            let fw = (bar_w * (f32::from(pct.min(100)) / 100.0)).max(8.0);
            fill_rounded(&mut pm, bar_x, 72.0, fw.min(bar_w), 8.0, 4.0, ctx_col);
        }
    } else {
        draw_centered_text(
            &mut pm,
            &fonts.bold,
            17.0,
            "IDLE",
            x + col_w * 0.5,
            64.0,
            muted,
        );
    }

    pm
}

#[allow(clippy::too_many_arguments)]
fn draw_strip_toast(
    pm: &mut Pixmap,
    wf: f32,
    hf: f32,
    accent: Rgb,
    panel: Rgb,
    fg: Rgb,
    muted: Rgb,
    title: &str,
    body: &str,
    fonts: &FontSet,
) {
    fill_rounded(pm, 8.0, 8.0, wf - 16.0, hf - 16.0, 12.0, panel);
    stroke_rounded(pm, (8.0, 8.0, wf - 16.0, hf - 16.0), 12.0, accent, 2.0);
    draw_centered_text(pm, &fonts.bold, 28.0, title, wf * 0.5, hf * 0.48, fg);
    if !body.is_empty() {
        draw_centered_text(pm, &fonts.regular, 20.0, body, wf * 0.5, hf * 0.78, muted);
    }
}

/// Render an offline composite preview PNG of a whole deck (screen + full key grid).
#[must_use]
pub fn render_deck_preview(
    spec: &DeckSpec,
    screen_model: &ScreenModel,
    keys: &[KeyTileModel<'_>],
    theme: &OmarchyTheme,
    fonts: &FontSet,
) -> Pixmap {
    let pad: u32 = 24;
    let gap: u32 = 12;
    let key_px = u32::from(spec.key_px);
    let cols = u32::from(spec.key_cols);
    let rows = u32::from(spec.key_rows);
    let grid_w = cols * key_px + cols.saturating_sub(1) * gap;
    let grid_h = rows * key_px + rows.saturating_sub(1) * gap;

    let (scr_w, scr_h) = spec
        .screen_size
        .map_or((0, 0), |(w, h)| (u32::from(w), u32::from(h)));

    let total_w = grid_w.max(scr_w) + pad * 2;
    let total_h = pad * 2 + grid_h + if scr_h > 0 { scr_h + pad } else { 0 };
    let mut canvas = Pixmap::new(total_w, total_h).expect("valid preview size");
    canvas.fill(rgb_to_color(theme.background));

    let mut y_cursor = pad as i32;
    if let Some((sw, sh)) = spec.screen_size {
        let scr_pm = render_screen(sw, sh, screen_model, theme, fonts);
        let sx = ((total_w - u32::from(sw)) / 2) as i32;
        canvas.draw_pixmap(
            sx,
            y_cursor,
            scr_pm.as_ref(),
            &tiny_skia::PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        y_cursor += i32::from(sh) + pad as i32;
    }

    let grid_x0 = ((total_w - grid_w) / 2) as i32;
    for r in 0..rows {
        for c in 0..cols {
            let idx = (r * cols + c) as usize;
            let default_tile = KeyTileModel {
                label: "",
                sublabel: None,
                icon_svg: None,
                accent_override: None,
                pressed: false,
                active: false,
                widget: None,
            };
            let model = keys.get(idx).unwrap_or(&default_tile);
            let tile = render_key_tile(spec.key_px, model, theme, fonts);
            let tx = grid_x0 + (c * (key_px + gap)) as i32;
            let ty = y_cursor + (r * (key_px + gap)) as i32;
            canvas.draw_pixmap(
                tx,
                ty,
                tile.as_ref(),
                &tiny_skia::PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
    }

    canvas
}

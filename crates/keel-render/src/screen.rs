use crate::font::{FontSet, draw_centered_text, draw_text, measure_text};
use crate::tile::{KeyTileModel, contrast_on, render_key_tile, rgb_to_color, rounded_rect};
use chrono::Local;
use keel_core::{DeckSpec, OmarchyTheme, Rgb};
use tiny_skia::{FillRule, Paint, Pixmap, Stroke, Transform};

#[derive(Debug, Clone)]
pub struct DialHint {
    pub title: String,
    pub value: String,
    pub accent: Option<Rgb>,
}

#[derive(Debug, Clone)]
pub struct ScreenModel {
    pub page_name: String,
    pub page_accent: Option<Rgb>,
    pub volume_percent: Option<u8>,
    pub muted: bool,
    pub notification: Option<(String, String)>,
    pub dials: Vec<DialHint>,
}

/// Render the LCD display for any Stream Deck with a screen:
///   - Wide touchstrip (e.g. Stream Deck+ 800×100): 4-column dial HUD
///   - Tall display (e.g. Corsair Galleon 100 SD 720×384): Omarchy clock, page pill, volume bar & dial hints
#[must_use]
pub fn render_screen(
    width: u16,
    height: u16,
    model: &ScreenModel,
    theme: &OmarchyTheme,
    fonts: &FontSet,
) -> Pixmap {
    if u32::from(width) >= u32::from(height) * 4 {
        render_touchstrip(width, height, model, theme, fonts)
    } else {
        render_tall_screen(width, height, model, theme, fonts)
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

    let bg = theme
        .colors
        .get("darker_background")
        .copied()
        .unwrap_or(theme.background);
    let panel = theme
        .colors
        .get("lighter_background")
        .copied()
        .unwrap_or(theme.selection);
    let fg = theme
        .colors
        .get("bright_foreground")
        .copied()
        .unwrap_or(theme.foreground);
    let muted = theme
        .colors
        .get("dark_foreground")
        .copied()
        .unwrap_or(theme.muted);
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
        fill_rounded(&mut pm, pad, 84.0, wf - pad * 2.0, 194.0, 18.0, panel);
        stroke_rounded(
            &mut pm,
            (pad, 84.0, wf - pad * 2.0, 194.0),
            18.0,
            accent,
            2.5,
        );
        draw_centered_text(&mut pm, &fonts.bold, 38.0, title, wf * 0.5, 162.0, fg);
        if !body.is_empty() {
            draw_centered_text(&mut pm, &fonts.regular, 25.0, body, wf * 0.5, 222.0, muted);
        }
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

    // Bottom dial hint cards (Left & Right dials on Galleon 100 SD)
    if !model.dials.is_empty() {
        let count = model.dials.len();
        let gap = 16.0;
        let card_w = (wf - pad * 2.0 - gap * (count.saturating_sub(1) as f32)) / count as f32;
        let card_y = hf - 82.0;
        let card_h = 62.0;
        for (i, dial) in model.dials.iter().enumerate() {
            let x = pad + (i as f32) * (card_w + gap);
            let d_accent = dial.accent.unwrap_or(accent);
            fill_rounded(&mut pm, x, card_y, card_w, card_h, 12.0, panel);
            fill_rounded(
                &mut pm,
                x + 14.0,
                card_y + 12.0,
                5.0,
                card_h - 24.0,
                2.5,
                d_accent,
            );
            draw_text(
                &mut pm,
                &fonts.bold,
                20.0,
                &dial.title,
                x + 30.0,
                card_y + 30.0,
                fg,
            );
            draw_text(
                &mut pm,
                &fonts.regular,
                17.0,
                &dial.value,
                x + 30.0,
                card_y + 52.0,
                muted,
            );
        }
    }

    pm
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

    let bg = theme
        .colors
        .get("darker_background")
        .copied()
        .unwrap_or(theme.background);
    let panel = theme
        .colors
        .get("lighter_background")
        .copied()
        .unwrap_or(theme.selection);
    let fg = theme
        .colors
        .get("bright_foreground")
        .copied()
        .unwrap_or(theme.foreground);
    let muted = theme
        .colors
        .get("dark_foreground")
        .copied()
        .unwrap_or(theme.muted);
    let accent = model.page_accent.unwrap_or(theme.accent);

    pm.fill(rgb_to_color(bg));

    if let Some((title, body)) = &model.notification {
        fill_rounded(&mut pm, 8.0, 8.0, wf - 16.0, hf - 16.0, 12.0, panel);
        stroke_rounded(&mut pm, (8.0, 8.0, wf - 16.0, hf - 16.0), 12.0, accent, 2.0);
        draw_centered_text(&mut pm, &fonts.bold, 28.0, title, wf * 0.5, hf * 0.48, fg);
        if !body.is_empty() {
            draw_centered_text(
                &mut pm,
                &fonts.regular,
                20.0,
                body,
                wf * 0.5,
                hf * 0.78,
                muted,
            );
        }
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

fn fill_rounded(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgb) {
    if let Some(path) = rounded_rect(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(rgb_to_color(color));
        paint.anti_alias = true;
        pm.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn stroke_rounded(
    pm: &mut Pixmap,
    (x, y, w, h): (f32, f32, f32, f32),
    r: f32,
    color: Rgb,
    width: f32,
) {
    if let Some(path) = rounded_rect(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(rgb_to_color(color));
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

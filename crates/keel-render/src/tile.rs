use crate::draw::{
    ThemeSurface, contrast_on, draw_svg_box, fill_rounded, rgb_to_color, stroke_rounded,
};
use crate::font::{FontFace, FontSet, draw_centered_text, draw_text, measure_text};
use crate::glyphs::{TileGlyph, draw_tile_glyph};
use keel_core::{OmarchyTheme, Rgb, ThemeMode, threshold_color};
use std::path::Path;
use tiny_skia::Pixmap;

/// Optional rich dynamic widget rendered inside a Stream Deck key tile.
#[derive(Debug, Clone)]
pub enum TileWidget {
    /// Live percentage gauge (e.g. AI agent remaining quota or context window).
    Gauge {
        header: String,
        value: String,
        percent: Option<u8>,
        detail: String,
        badge: Option<String>,
    },
    /// Live ON/OFF toggle tile (e.g. Fast Mode).
    Toggle {
        header: String,
        title: String,
        on: bool,
        detail: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct KeyTileModel<'a> {
    pub label: &'a str,
    pub sublabel: Option<&'a str>,
    pub icon_svg: Option<&'a Path>,
    pub glyph: Option<TileGlyph>,
    pub accent_override: Option<Rgb>,
    pub pressed: bool,
    pub active: bool,
    pub widget: Option<TileWidget>,
}

/// Render one square Stream Deck key tile (`160×160`, `120×120`, or `80×80`),
/// styled live from the active Omarchy theme.
#[must_use]
pub fn render_key_tile(
    size: u16,
    model: &KeyTileModel<'_>,
    theme: &OmarchyTheme,
    fonts: &FontSet,
) -> Pixmap {
    if let Some(widget) = &model.widget {
        return match widget {
            TileWidget::Gauge {
                header,
                value,
                percent,
                detail,
                badge,
            } => render_gauge_tile(
                size,
                model,
                header,
                value,
                *percent,
                detail,
                badge.as_deref(),
                theme,
                fonts,
            ),
            TileWidget::Toggle {
                header,
                title,
                on,
                detail,
            } => render_toggle_tile(
                size,
                model,
                header,
                title,
                *on,
                detail.as_deref(),
                theme,
                fonts,
            ),
        };
    }

    let s = u32::from(size.max(32));
    let sf = s as f32;
    let mut pixmap = Pixmap::new(s, s).expect("valid tile dimensions");

    let surface = ThemeSurface::from_theme(theme);
    let accent = model.accent_override.unwrap_or(theme.accent);
    let card_bg = if model.pressed {
        accent
    } else if model.active {
        theme.selection.lerp(accent, 0.28)
    } else {
        surface.panel
    };
    let text_color = if model.pressed {
        contrast_on(accent)
    } else {
        surface.fg
    };
    let sub_color = if model.pressed {
        contrast_on(accent)
    } else {
        surface.muted
    };

    pixmap.fill(rgb_to_color(surface.bg));

    // Crisp architectural Omarchy card inset (functional flat borders, no glassy blur)
    let pad = (sf * 0.055).max(3.0);
    let radius = (sf * 0.085).max(4.0);
    let card_w = sf - pad * 2.0;
    fill_rounded(&mut pixmap, pad, pad, card_w, card_w, radius, card_bg);
    let border_color = if model.pressed || model.active {
        accent
    } else if theme.mode == ThemeMode::Light {
        theme.muted.lerp(surface.fg, 0.25)
    } else {
        theme.muted.lerp(accent, 0.30)
    };
    stroke_rounded(
        &mut pixmap,
        (pad, pad, card_w, card_w),
        radius,
        border_color,
        (sf * 0.016).max(1.25),
    );

    // Accent rule along the top edge of the card
    let bar_w = sf * 0.34;
    let bar_h = (sf * 0.026).max(2.0);
    let bar_x = (sf - bar_w) * 0.5;
    let bar_y = pad + (sf * 0.055);
    fill_rounded(
        &mut pixmap,
        bar_x,
        bar_y,
        bar_w,
        bar_h,
        bar_h * 0.5,
        if model.pressed {
            contrast_on(accent)
        } else {
            accent
        },
    );

    // Optional SVG icon OR crisp built-in vector glyph in the upper half (always paired with text below)
    let has_sub = model.sublabel.is_some_and(|s| !s.is_empty());
    let mut has_icon = false;
    if let Some(svg_path) = model.icon_svg {
        let icon_px = (sf * if has_sub { 0.30 } else { 0.35 }).round() as u32;
        let dst_x = ((sf - icon_px as f32) * 0.5).round() as i32;
        let dst_y = (sf * if has_sub { 0.17 } else { 0.19 }).round() as i32;
        has_icon = draw_svg_box(&mut pixmap, svg_path, dst_x, dst_y, icon_px);
    } else if let Some(glyph) = model.glyph {
        let glyph_sz = sf * if has_sub { 0.26 } else { 0.30 };
        let glyph_cy = sf * if has_sub { 0.33 } else { 0.37 };
        let glyph_col = if model.pressed {
            contrast_on(accent)
        } else if model.active {
            accent
        } else {
            surface.fg.lerp(accent, 0.45)
        };
        draw_tile_glyph(&mut pixmap, glyph, sf * 0.5, glyph_cy, glyph_sz, glyph_col);
        has_icon = true;
    }

    // Label text (auto-fitted, optionally wrapped across 2 lines)
    if !model.label.is_empty() {
        let max_w = sf - pad * 2.0 - sf * 0.12;
        let base_size = if has_icon {
            sf * 0.145
        } else if model.label.chars().count() <= 2 {
            sf * 0.36
        } else if model.label.chars().count() <= 5 {
            sf * 0.22
        } else {
            sf * 0.165
        };

        let lines = wrap_two_lines(&fonts.bold, base_size, model.label, max_w);
        let mut font_size = base_size;
        for line in &lines {
            let w = measure_text(&fonts.bold, font_size, line);
            if w > max_w && w > 1.0 {
                font_size *= max_w / w;
            }
        }
        font_size = font_size.max(10.0);

        let line_h = font_size * 1.18;
        let center_y = if has_icon {
            if model.sublabel.is_some_and(|s| !s.is_empty()) {
                sf * 0.65
            } else {
                sf * 0.77
            }
        } else if model.sublabel.is_some_and(|s| !s.is_empty()) {
            sf * 0.49
        } else {
            sf * 0.55
        };

        if lines.len() == 1 {
            draw_centered_text(
                &mut pixmap,
                &fonts.bold,
                font_size,
                &lines[0],
                sf * 0.5,
                center_y + font_size * 0.32,
                text_color,
            );
        } else {
            let top_y = center_y - line_h * 0.5 + font_size * 0.32;
            draw_centered_text(
                &mut pixmap,
                &fonts.bold,
                font_size,
                &lines[0],
                sf * 0.5,
                top_y,
                text_color,
            );
            draw_centered_text(
                &mut pixmap,
                &fonts.bold,
                font_size,
                &lines[1],
                sf * 0.5,
                top_y + line_h,
                text_color,
            );
        }
    }

    // Optional small sublabel near bottom (auto-fitted for long German/French/Japanese strings)
    if let Some(sub) = model.sublabel
        && !sub.is_empty()
    {
        let max_sub_w = card_w - sf * 0.12;
        let mut sub_size = (sf * 0.112).max(8.5);
        let sw = measure_text(&fonts.regular, sub_size, sub);
        if sw > max_sub_w && sw > 1.0 {
            sub_size = (sub_size * max_sub_w / sw).max(6.5);
        }
        draw_centered_text(
            &mut pixmap,
            &fonts.regular,
            sub_size,
            sub,
            sf * 0.5,
            sf * 0.855,
            if theme.mode == ThemeMode::Light && !model.pressed {
                theme.foreground.lerp(surface.muted, 0.35)
            } else {
                sub_color
            },
        );
    }

    pixmap
}

#[allow(clippy::too_many_arguments)]
fn render_gauge_tile(
    size: u16,
    model: &KeyTileModel<'_>,
    header: &str,
    value: &str,
    percent: Option<u8>,
    detail: &str,
    badge: Option<&str>,
    theme: &OmarchyTheme,
    fonts: &FontSet,
) -> Pixmap {
    let s = u32::from(size.max(32));
    let sf = s as f32;
    let mut pixmap = Pixmap::new(s, s).expect("valid tile dimensions");

    let surface = ThemeSurface::from_theme(theme);
    let base_accent = model.accent_override.unwrap_or(theme.accent);
    let gauge_color = percent.map_or(surface.muted, |p| {
        threshold_color(p, base_accent, theme.yellow, theme.red)
    });
    let card_bg = if model.pressed {
        base_accent
    } else {
        surface.panel
    };
    let fg = if model.pressed {
        contrast_on(base_accent)
    } else {
        surface.fg
    };
    let muted = if model.pressed {
        contrast_on(base_accent)
    } else {
        surface.muted
    };

    pixmap.fill(rgb_to_color(surface.bg));

    let pad = (sf * 0.055).max(3.0);
    let radius = (sf * 0.085).max(4.0);
    let card_w = sf - pad * 2.0;
    fill_rounded(&mut pixmap, pad, pad, card_w, card_w, radius, card_bg);
    stroke_rounded(
        &mut pixmap,
        (pad, pad, card_w, card_w),
        radius,
        if model.pressed {
            base_accent
        } else {
            gauge_color.lerp(surface.panel, 0.25)
        },
        (sf * 0.02).max(1.5),
    );

    // Top header row: provider logo (left) + header text
    let header_size = (sf * 0.115).max(8.5);
    let header_y = pad + sf * 0.17;
    let icon_px = (sf * 0.155).round() as u32;
    let header_w = measure_text(&fonts.bold, header_size, header);
    let gap = sf * 0.04;
    let mut drew_icon = false;
    if let Some(svg_path) = model.icon_svg
        && size >= 80
    {
        let total_w = icon_px as f32 + gap + header_w;
        let start_x = (sf - total_w) * 0.5;
        let icon_y = (header_y - icon_px as f32 * 0.82).round() as i32;
        drew_icon = draw_svg_box(
            &mut pixmap,
            svg_path,
            start_x.round() as i32,
            icon_y,
            icon_px,
        );
        if drew_icon {
            draw_text(
                &mut pixmap,
                &fonts.bold,
                header_size,
                header,
                start_x + icon_px as f32 + gap,
                header_y,
                if model.pressed { fg } else { base_accent },
            );
        }
    }
    if !drew_icon {
        draw_centered_text(
            &mut pixmap,
            &fonts.bold,
            header_size,
            header,
            sf * 0.5,
            header_y,
            if model.pressed { fg } else { base_accent },
        );
    }

    // Center hero value (e.g. "81%" or "AUTH" or "NO DATA")
    let max_w = card_w - sf * 0.14;
    let mut val_size = if value.chars().count() <= 4 {
        sf * 0.295
    } else if value.chars().count() <= 6 {
        sf * 0.21
    } else {
        sf * 0.165
    };
    let val_w = measure_text(&fonts.bold, val_size, value);
    if val_w > max_w && val_w > 1.0 {
        val_size *= max_w / val_w;
    }
    let val_y = if percent.is_some() {
        sf * 0.55
    } else {
        sf * 0.59
    };
    let val_color = if percent.is_some() { fg } else { muted };
    draw_centered_text(
        &mut pixmap,
        &fonts.bold,
        val_size.max(10.0),
        value,
        sf * 0.5,
        val_y,
        val_color,
    );

    // Horizontal progress bar
    if let Some(pct) = percent {
        let bar_x = pad + sf * 0.095;
        let bar_w = card_w - sf * 0.19;
        let bar_h = (sf * 0.068).max(5.0);
        let bar_y = sf * 0.65;
        let track_color = if model.pressed {
            contrast_on(base_accent).lerp(base_accent, 0.72)
        } else {
            surface.track
        };
        fill_rounded(
            &mut pixmap,
            bar_x,
            bar_y,
            bar_w,
            bar_h,
            bar_h * 0.5,
            track_color,
        );
        if pct > 0 {
            let fill_w = (bar_w * (f32::from(pct.min(100)) / 100.0)).max(bar_h);
            fill_rounded(
                &mut pixmap,
                bar_x,
                bar_y,
                fill_w.min(bar_w),
                bar_h,
                bar_h * 0.5,
                if model.pressed { fg } else { gauge_color },
            );
        }
    }

    // Bottom detail line (or stale/status badge)
    let footer = match badge {
        Some(b) if !b.is_empty() && detail.is_empty() => b.to_string(),
        Some(b) if !b.is_empty() => format!("{detail} · {b}"),
        _ => detail.to_string(),
    };
    if !footer.is_empty() {
        let mut foot_size = (sf * 0.105).max(8.0);
        let fw = measure_text(&fonts.regular, foot_size, &footer);
        if fw > max_w && fw > 1.0 {
            foot_size *= max_w / fw;
        }
        draw_centered_text(
            &mut pixmap,
            &fonts.regular,
            foot_size.max(6.0),
            &footer,
            sf * 0.5,
            sf * 0.86,
            if badge.is_some() && !model.pressed {
                theme.yellow
            } else if theme.mode == ThemeMode::Light && !model.pressed {
                theme.foreground
            } else {
                muted
            },
        );
    }

    pixmap
}

#[allow(clippy::too_many_arguments)]
fn render_toggle_tile(
    size: u16,
    model: &KeyTileModel<'_>,
    header: &str,
    title: &str,
    on: bool,
    detail: Option<&str>,
    theme: &OmarchyTheme,
    fonts: &FontSet,
) -> Pixmap {
    let s = u32::from(size.max(32));
    let sf = s as f32;
    let mut pixmap = Pixmap::new(s, s).expect("valid tile dimensions");

    let surface = ThemeSurface::from_theme(theme);
    let accent = model.accent_override.unwrap_or(theme.accent);
    let card_bg = if model.pressed {
        accent
    } else if on {
        surface.panel.lerp(accent, 0.24)
    } else {
        surface.panel
    };
    let fg = if model.pressed {
        contrast_on(accent)
    } else {
        surface.fg
    };
    let muted = if model.pressed {
        contrast_on(accent)
    } else {
        surface.muted
    };

    pixmap.fill(rgb_to_color(surface.bg));

    let pad = (sf * 0.055).max(3.0);
    let radius = (sf * 0.085).max(4.0);
    let card_w = sf - pad * 2.0;
    fill_rounded(&mut pixmap, pad, pad, card_w, card_w, radius, card_bg);
    stroke_rounded(
        &mut pixmap,
        (pad, pad, card_w, card_w),
        radius,
        if model.pressed || on {
            accent
        } else {
            theme.muted.lerp(surface.panel, 0.45)
        },
        (sf * if on { 0.026 } else { 0.018 }).max(1.5),
    );

    // Header row with provider logo
    let header_size = (sf * 0.11).max(8.5);
    let header_y = pad + sf * 0.17;
    let icon_px = (sf * 0.15).round() as u32;
    let header_w = measure_text(&fonts.bold, header_size, header);
    let gap = sf * 0.04;
    let mut drew_icon = false;
    if let Some(svg_path) = model.icon_svg
        && size >= 80
    {
        let total_w = icon_px as f32 + gap + header_w;
        let start_x = (sf - total_w) * 0.5;
        let icon_y = (header_y - icon_px as f32 * 0.82).round() as i32;
        drew_icon = draw_svg_box(
            &mut pixmap,
            svg_path,
            start_x.round() as i32,
            icon_y,
            icon_px,
        );
        if drew_icon {
            draw_text(
                &mut pixmap,
                &fonts.bold,
                header_size,
                header,
                start_x + icon_px as f32 + gap,
                header_y,
                if model.pressed { fg } else { accent },
            );
        }
    }
    if !drew_icon {
        draw_centered_text(
            &mut pixmap,
            &fonts.bold,
            header_size,
            header,
            sf * 0.5,
            header_y,
            if model.pressed { fg } else { accent },
        );
    }

    // Center title ("FAST" / "RAPIDE" / "SCHNELL" / "高速"), auto-fitted cleanly for i18n
    let max_title_w = card_w - sf * 0.14;
    let mut title_size = (sf * 0.205).max(10.5);
    let tw = measure_text(&fonts.bold, title_size, title);
    if tw > max_title_w && tw > 1.0 {
        title_size = (title_size * max_title_w / tw).max(8.0);
    }
    draw_centered_text(
        &mut pixmap,
        &fonts.bold,
        title_size,
        title,
        sf * 0.5,
        sf * 0.53,
        fg,
    );

    // Bottom ON/OFF pill (auto-fitted for localized ON/OFF text)
    let pill_text = detail.unwrap_or(if on { "ON" } else { "OFF" });
    let pill_w = sf * 0.54;
    let pill_h = (sf * 0.19).max(14.0);
    let pill_x = (sf - pill_w) * 0.5;
    let pill_y = sf * 0.67;
    let pill_bg = if model.pressed {
        contrast_on(accent)
    } else if on {
        accent
    } else {
        surface.track
    };
    let pill_fg = if model.pressed {
        accent
    } else if on {
        contrast_on(accent)
    } else {
        muted
    };
    fill_rounded(
        &mut pixmap,
        pill_x,
        pill_y,
        pill_w,
        pill_h,
        (pill_h * 0.25).max(3.0),
        pill_bg,
    );
    let mut pill_font = (sf * 0.115).max(8.5);
    let pw = measure_text(&fonts.bold, pill_font, pill_text);
    let max_pw = pill_w - 8.0;
    if pw > max_pw && pw > 1.0 {
        pill_font = (pill_font * max_pw / pw).max(6.5);
    }
    draw_centered_text(
        &mut pixmap,
        &fonts.bold,
        pill_font,
        pill_text,
        sf * 0.5,
        pill_y + pill_h * 0.72,
        pill_fg,
    );

    pixmap
}

fn wrap_two_lines(font: &FontFace, size: f32, text: &str, max_w: f32) -> Vec<String> {
    if measure_text(font, size, text) <= max_w || !text.contains(' ') {
        return vec![text.to_string()];
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() <= 1 {
        return vec![text.to_string()];
    }
    let mid = words.len().div_ceil(2);
    vec![words[..mid].join(" "), words[mid..].join(" ")]
}

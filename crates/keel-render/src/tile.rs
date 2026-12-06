use crate::draw::{ThemeSurface, contrast_on, fill_rounded, rgb_to_color, stroke_rounded};
use crate::font::{FontSet, draw_centered_text, measure_text};
use keel_core::{OmarchyTheme, Rgb, ThemeMode};
use std::path::Path;
use tiny_skia::{Pixmap, Transform};

#[derive(Debug, Clone)]
pub struct KeyTileModel<'a> {
    pub label: &'a str,
    pub sublabel: Option<&'a str>,
    pub icon_svg: Option<&'a Path>,
    pub accent_override: Option<Rgb>,
    pub pressed: bool,
    pub active: bool,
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

    // Rounded card inset
    let pad = (sf * 0.055).max(3.0);
    let radius = (sf * 0.14).max(6.0);
    let card_w = sf - pad * 2.0;
    fill_rounded(&mut pixmap, pad, pad, card_w, card_w, radius, card_bg);
    let border_color = if model.pressed || model.active {
        accent
    } else {
        theme.muted.lerp(accent, 0.30)
    };
    stroke_rounded(
        &mut pixmap,
        (pad, pad, card_w, card_w),
        radius,
        border_color,
        (sf * 0.018).max(1.5),
    );

    // Accent bar along the top edge of the card
    let bar_w = sf * 0.36;
    let bar_h = (sf * 0.032).max(2.5);
    let bar_x = (sf - bar_w) * 0.5;
    let bar_y = pad + (sf * 0.065);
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

    // Optional SVG icon in the upper half
    let mut has_icon = false;
    if let Some(svg_path) = model.icon_svg
        && let Ok(svg_data) = std::fs::read(svg_path)
        && let Ok(tree) = resvg::usvg::Tree::from_data(&svg_data, &resvg::usvg::Options::default())
    {
        let icon_px = (sf * 0.40).round() as u32;
        if let Some(mut icon_pm) = Pixmap::new(icon_px, icon_px) {
            let tree_size = tree.size();
            let scale = (icon_px as f32 / tree_size.width().max(1.0))
                .min(icon_px as f32 / tree_size.height().max(1.0));
            let tx = (icon_px as f32 - tree_size.width() * scale) * 0.5;
            let ty = (icon_px as f32 - tree_size.height() * scale) * 0.5;
            resvg::render(
                &tree,
                Transform::from_scale(scale, scale).post_translate(tx, ty),
                &mut icon_pm.as_mut(),
            );
            let dst_x = ((sf - icon_px as f32) * 0.5).round() as i32;
            let dst_y = (sf * 0.17).round() as i32;
            pixmap.draw_pixmap(
                dst_x,
                dst_y,
                icon_pm.as_ref(),
                &tiny_skia::PixmapPaint::default(),
                Transform::identity(),
                None,
            );
            has_icon = true;
        }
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
            sf * 0.77
        } else if model.sublabel.is_some() {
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

    // Optional small sublabel near bottom
    if let Some(sub) = model.sublabel
        && !sub.is_empty()
    {
        let sub_size = (sf * 0.115).max(9.0);
        draw_centered_text(
            &mut pixmap,
            &fonts.regular,
            sub_size,
            sub,
            sf * 0.5,
            sf * 0.84,
            if theme.mode == ThemeMode::Light && !model.pressed {
                theme.foreground
            } else {
                sub_color
            },
        );
    }

    pixmap
}

fn wrap_two_lines(font: &fontdue::Font, size: f32, text: &str, max_w: f32) -> Vec<String> {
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

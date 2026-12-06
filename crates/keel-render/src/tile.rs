use crate::font::{FontSet, draw_centered_text, measure_text};
use keel_core::{OmarchyTheme, Rgb, ThemeMode};
use std::path::Path;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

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

    let accent = model.accent_override.unwrap_or(theme.accent);
    let bg_outer = theme
        .colors
        .get("darker_background")
        .copied()
        .unwrap_or(theme.background);
    let card_bg = if model.pressed {
        accent
    } else if model.active {
        theme.selection.lerp(accent, 0.28)
    } else {
        theme
            .colors
            .get("lighter_background")
            .copied()
            .unwrap_or(theme.selection)
    };
    let text_color = if model.pressed {
        contrast_on(accent)
    } else {
        theme
            .colors
            .get("bright_foreground")
            .copied()
            .unwrap_or(theme.foreground)
    };
    let sub_color = if model.pressed {
        contrast_on(accent)
    } else {
        theme
            .colors
            .get("dark_foreground")
            .copied()
            .unwrap_or(theme.muted)
    };

    pixmap.fill(rgb_to_color(bg_outer));

    // Rounded card inset
    let pad = (sf * 0.055).max(3.0);
    let radius = (sf * 0.14).max(6.0);
    if let Some(path) = rounded_rect(pad, pad, sf - pad * 2.0, sf - pad * 2.0, radius) {
        let mut paint = Paint::default();
        paint.set_color(rgb_to_color(card_bg));
        paint.anti_alias = true;
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );

        // Crisp accent/muted border
        let border_color = if model.pressed || model.active {
            accent
        } else {
            theme.muted.lerp(accent, 0.30)
        };
        let mut stroke_paint = Paint::default();
        stroke_paint.set_color(rgb_to_color(border_color));
        stroke_paint.anti_alias = true;
        let stroke = Stroke {
            width: (sf * 0.018).max(1.5),
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);
    }

    // Accent bar along the top edge of the card
    let bar_w = sf * 0.36;
    let bar_h = (sf * 0.032).max(2.5);
    let bar_x = (sf - bar_w) * 0.5;
    let bar_y = pad + (sf * 0.065);
    if let Some(bar_path) = rounded_rect(bar_x, bar_y, bar_w, bar_h, bar_h * 0.5) {
        let mut paint = Paint::default();
        paint.set_color(rgb_to_color(if model.pressed {
            contrast_on(accent)
        } else {
            accent
        }));
        paint.anti_alias = true;
        pixmap.fill_path(
            &bar_path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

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

#[must_use]
pub fn contrast_on(bg: Rgb) -> Rgb {
    // Perceived luminance (Rec. 709)
    let lum = 0.2126 * f32::from(bg.r) + 0.7152 * f32::from(bg.g) + 0.0722 * f32::from(bg.b);
    if lum > 140.0 {
        Rgb::new(0x13, 0x14, 0x1c)
    } else {
        Rgb::WHITE
    }
}

#[must_use]
pub fn rgb_to_color(rgb: Rgb) -> Color {
    Color::from_rgba8(rgb.r, rgb.g, rgb.b, 255)
}

#[must_use]
pub fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

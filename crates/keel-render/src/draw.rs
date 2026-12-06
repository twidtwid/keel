use keel_core::{OmarchyTheme, Rgb};
use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

/// Resolved surface colors extracted from an `OmarchyTheme` for tile and screen UI.
#[derive(Debug, Clone, Copy)]
pub struct ThemeSurface {
    pub bg: Rgb,
    pub panel: Rgb,
    pub track: Rgb,
    pub fg: Rgb,
    pub muted: Rgb,
}

impl ThemeSurface {
    #[must_use]
    pub fn from_theme(theme: &OmarchyTheme) -> Self {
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
        let raw_muted = theme
            .colors
            .get("dark_foreground")
            .copied()
            .unwrap_or(theme.muted);
        // Ensure secondary labels stay comfortably legible on physical OLED/LCD glass
        // even when a theme's color8 sits close in luminance to its selection/panel color.
        let panel_lum = luminance(panel);
        let muted_lum = luminance(raw_muted);
        let muted = if (muted_lum - panel_lum).abs() < 75.0 {
            raw_muted.lerp(fg, 0.45)
        } else {
            raw_muted
        };
        // Recessed track / inactive pill surface with crisp definition on both dark and light themes.
        let track = if theme.mode == keel_core::ThemeMode::Light {
            panel.lerp(muted, 0.24)
        } else {
            bg.lerp(panel, 0.35)
        };
        Self {
            bg,
            panel,
            track,
            fg,
            muted,
        }
    }
}

#[must_use]
fn luminance(rgb: Rgb) -> f32 {
    0.2126 * f32::from(rgb.r) + 0.7152 * f32::from(rgb.g) + 0.0722 * f32::from(rgb.b)
}

#[must_use]
pub fn contrast_on(bg: Rgb) -> Rgb {
    // Perceived luminance (Rec. 709)
    if luminance(bg) > 140.0 {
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
pub fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.max(0.0).min(w * 0.5).min(h * 0.5);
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

pub fn fill_rounded(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgb) {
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

pub fn stroke_rounded(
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

/// Render an SVG file scaled to fit inside a `box_px × box_px` square at `(dst_x, dst_y)`.
/// Returns `true` if the SVG loaded and rendered successfully.
pub fn draw_svg_box(
    pm: &mut Pixmap,
    svg_path: &std::path::Path,
    dst_x: i32,
    dst_y: i32,
    box_px: u32,
) -> bool {
    if box_px == 0 {
        return false;
    }
    let Ok(svg_data) = std::fs::read(svg_path) else {
        return false;
    };
    let Ok(tree) = resvg::usvg::Tree::from_data(&svg_data, &resvg::usvg::Options::default()) else {
        return false;
    };
    let Some(mut icon_pm) = Pixmap::new(box_px, box_px) else {
        return false;
    };
    let tree_size = tree.size();
    let scale = (box_px as f32 / tree_size.width().max(1.0))
        .min(box_px as f32 / tree_size.height().max(1.0));
    let tx = (box_px as f32 - tree_size.width() * scale) * 0.5;
    let ty = (box_px as f32 - tree_size.height() * scale) * 0.5;
    resvg::render(
        &tree,
        Transform::from_scale(scale, scale).post_translate(tx, ty),
        &mut icon_pm.as_mut(),
    );
    pm.draw_pixmap(
        dst_x,
        dst_y,
        icon_pm.as_ref(),
        &tiny_skia::PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_rect_guards_non_positive_dimensions() {
        assert!(rounded_rect(0.0, 0.0, 0.0, 10.0, 4.0).is_none());
        assert!(rounded_rect(0.0, 0.0, 10.0, -2.0, 4.0).is_none());
        assert!(rounded_rect(0.0, 0.0, 20.0, 20.0, 50.0).is_some());
    }

    #[test]
    fn contrast_picks_dark_on_light_and_white_on_dark() {
        assert_eq!(contrast_on(Rgb::WHITE), Rgb::new(0x13, 0x14, 0x1c));
        assert_eq!(contrast_on(Rgb::new(0x1a, 0x1b, 0x26)), Rgb::WHITE);
    }
}

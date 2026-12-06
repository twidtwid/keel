use crate::draw::{fill_rounded, rgb_to_color, stroke_rounded};
use keel_core::Rgb;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// Built-in crisp minimalist monochrome glyphs for Stream Deck keys.
/// Always paired with clear localized text below (never bare ambiguous icons).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileGlyph {
    Prev,
    PlayPause,
    Next,
    VolDown,
    VolUp,
    Mute,
    Source,
    AudioOut,
    Refresh,
    Panel,
    Focus,
    Nightlight,
    Dnd,
    Remind,
    Theme,
    Style,
    Browser,
    Terminal,
    Files,
    Snap,
    Float,
    Full,
    Lock,
    Pulse,
    Workspace,
    PageNext,
}

/// Draw a clean, crisp architectural vector glyph centered at `(cx, cy)` inside a `size x size` box.
pub fn draw_tile_glyph(pm: &mut Pixmap, glyph: TileGlyph, cx: f32, cy: f32, size: f32, color: Rgb) {
    let r = size * 0.5;
    let sw = (size * 0.095).clamp(1.6, 3.0);
    let mut fill_paint = Paint::default();
    fill_paint.set_color(rgb_to_color(color));
    fill_paint.anti_alias = true;

    let stroke = Stroke {
        width: sw,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    match glyph {
        TileGlyph::Prev => {
            // Bar on left + left-pointing triangle
            fill_rounded(
                pm,
                cx - r * 0.72,
                cy - r * 0.60,
                sw * 1.15,
                r * 1.20,
                sw * 0.5,
                color,
            );
            let mut pb = PathBuilder::new();
            pb.move_to(cx + r * 0.72, cy - r * 0.60);
            pb.line_to(cx - r * 0.25, cy);
            pb.line_to(cx + r * 0.72, cy + r * 0.60);
            pb.close();
            if let Some(path) = pb.finish() {
                pm.fill_path(
                    &path,
                    &fill_paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        TileGlyph::Next => {
            // Right-pointing triangle + bar on right
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r * 0.72, cy - r * 0.60);
            pb.line_to(cx + r * 0.25, cy);
            pb.line_to(cx - r * 0.72, cy + r * 0.60);
            pb.close();
            if let Some(path) = pb.finish() {
                pm.fill_path(
                    &path,
                    &fill_paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
            fill_rounded(
                pm,
                cx + r * 0.72 - sw * 1.15,
                cy - r * 0.60,
                sw * 1.15,
                r * 1.20,
                sw * 0.5,
                color,
            );
        }
        TileGlyph::PlayPause => {
            // Play triangle (left) + two pause bars (right)
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r * 0.80, cy - r * 0.58);
            pb.line_to(cx + r * 0.02, cy);
            pb.line_to(cx - r * 0.80, cy + r * 0.58);
            pb.close();
            if let Some(path) = pb.finish() {
                pm.fill_path(
                    &path,
                    &fill_paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
            let bw = (r * 0.22).max(2.5);
            fill_rounded(
                pm,
                cx + r * 0.20,
                cy - r * 0.56,
                bw,
                r * 1.12,
                bw * 0.4,
                color,
            );
            fill_rounded(
                pm,
                cx + r * 0.56,
                cy - r * 0.56,
                bw,
                r * 1.12,
                bw * 0.4,
                color,
            );
        }
        TileGlyph::VolDown => {
            draw_speaker(pm, cx - r * 0.25, cy, r * 0.85, &fill_paint);
            draw_line(
                pm,
                cx + r * 0.28,
                cy,
                cx + r * 0.78,
                cy,
                &fill_paint,
                &stroke,
            );
        }
        TileGlyph::VolUp => {
            draw_speaker(pm, cx - r * 0.25, cy, r * 0.85, &fill_paint);
            draw_line(
                pm,
                cx + r * 0.25,
                cy,
                cx + r * 0.80,
                cy,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx + r * 0.525,
                cy - r * 0.275,
                cx + r * 0.525,
                cy + r * 0.275,
                &fill_paint,
                &stroke,
            );
        }
        TileGlyph::Mute => {
            draw_speaker(pm, cx - r * 0.25, cy, r * 0.85, &fill_paint);
            draw_line(
                pm,
                cx + r * 0.26,
                cy - r * 0.26,
                cx + r * 0.76,
                cy + r * 0.26,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx + r * 0.76,
                cy - r * 0.26,
                cx + r * 0.26,
                cy + r * 0.26,
                &fill_paint,
                &stroke,
            );
        }
        TileGlyph::Source => {
            // Two opposed horizontal swap arrows
            draw_line(
                pm,
                cx - r * 0.65,
                cy - r * 0.26,
                cx + r * 0.65,
                cy - r * 0.26,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx + r * 0.35,
                cy - r * 0.54,
                cx + r * 0.65,
                cy - r * 0.26,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx + r * 0.35,
                cy + r * 0.02,
                cx + r * 0.65,
                cy - r * 0.26,
                &fill_paint,
                &stroke,
            );

            draw_line(
                pm,
                cx + r * 0.65,
                cy + r * 0.28,
                cx - r * 0.65,
                cy + r * 0.28,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx - r * 0.35,
                cy + r * 0.00,
                cx - r * 0.65,
                cy + r * 0.28,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx - r * 0.35,
                cy + r * 0.56,
                cx - r * 0.65,
                cy + r * 0.28,
                &fill_paint,
                &stroke,
            );
        }
        TileGlyph::AudioOut => {
            // Minimal headphones arch + earcups
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r * 0.68, cy + r * 0.10);
            pb.cubic_to(
                cx - r * 0.68,
                cy - r * 0.82,
                cx + r * 0.68,
                cy - r * 0.82,
                cx + r * 0.68,
                cy + r * 0.10,
            );
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &fill_paint, &stroke, Transform::identity(), None);
            }
            let cup_w = r * 0.30;
            let cup_h = r * 0.56;
            fill_rounded(
                pm,
                cx - r * 0.78,
                cy + r * 0.04,
                cup_w,
                cup_h,
                cup_w * 0.4,
                color,
            );
            fill_rounded(
                pm,
                cx + r * 0.78 - cup_w,
                cy + r * 0.04,
                cup_w,
                cup_h,
                cup_w * 0.4,
                color,
            );
        }
        TileGlyph::Refresh => {
            // Circular open arrow
            let rad = r * 0.66;
            let mut pb = PathBuilder::new();
            let steps = 20;
            for i in 0..=steps {
                let ang = -0.35 + (i as f32 / steps as f32) * 4.85;
                let px = cx + rad * ang.cos();
                let py = cy + rad * ang.sin();
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &fill_paint, &stroke, Transform::identity(), None);
            }
            // Arrowhead at top-right
            let ax = cx + rad * (-0.35f32).cos();
            let ay = cy + rad * (-0.35f32).sin();
            draw_line(
                pm,
                ax - r * 0.32,
                ay - r * 0.08,
                ax,
                ay,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                ax - r * 0.02,
                ay - r * 0.36,
                ax,
                ay,
                &fill_paint,
                &stroke,
            );
        }
        TileGlyph::Panel => {
            // Split dashboard frame (sidebar + content)
            stroke_rounded(
                pm,
                (cx - r * 0.78, cy - r * 0.62, r * 1.56, r * 1.24),
                r * 0.16,
                color,
                sw,
            );
            draw_line(
                pm,
                cx - r * 0.20,
                cy - r * 0.60,
                cx - r * 0.20,
                cy + r * 0.60,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx + r * 0.04,
                cy - r * 0.20,
                cx + r * 0.54,
                cy - r * 0.20,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx + r * 0.04,
                cy + r * 0.20,
                cx + r * 0.42,
                cy + r * 0.20,
                &fill_paint,
                &stroke,
            );
        }
        TileGlyph::Focus => {
            // Minimal timer dial (circle + top crown + hands)
            let d = r * 1.32;
            stroke_rounded(
                pm,
                (cx - d * 0.5, cy - d * 0.5 + r * 0.08, d, d),
                d * 0.5,
                color,
                sw,
            );
            draw_line(
                pm,
                cx - r * 0.24,
                cy - r * 0.78,
                cx + r * 0.24,
                cy - r * 0.78,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx,
                cy + r * 0.08,
                cx,
                cy - r * 0.30,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx,
                cy + r * 0.08,
                cx + r * 0.28,
                cy + r * 0.22,
                &fill_paint,
                &stroke,
            );
        }
        TileGlyph::Nightlight => {
            // Crisp crescent moon (stroked arc)
            let rad = r * 0.68;
            let mut pb = PathBuilder::new();
            let steps = 18;
            for i in 0..=steps {
                let ang = 0.55 + (i as f32 / steps as f32) * 4.55;
                let px = cx + rad * ang.cos();
                let py = cy + rad * ang.sin();
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &fill_paint, &stroke, Transform::identity(), None);
            }
            // Inner curve completing crescent
            let mut pb2 = PathBuilder::new();
            let s0 = 0.55f32;
            let s1 = 5.10f32;
            pb2.move_to(cx + rad * s0.cos(), cy + rad * s0.sin());
            pb2.quad_to(cx - r * 0.10, cy, cx + rad * s1.cos(), cy + rad * s1.sin());
            if let Some(path) = pb2.finish() {
                pm.stroke_path(&path, &fill_paint, &stroke, Transform::identity(), None);
            }
        }
        TileGlyph::Dnd => {
            // Circle with horizontal minus bar (Do Not Disturb)
            let d = r * 1.44;
            stroke_rounded(pm, (cx - d * 0.5, cy - d * 0.5, d, d), d * 0.5, color, sw);
            draw_line(
                pm,
                cx - r * 0.38,
                cy,
                cx + r * 0.38,
                cy,
                &fill_paint,
                &stroke,
            );
        }
        TileGlyph::Remind => {
            // Minimal bell outline + clapper
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r * 0.56, cy + r * 0.38);
            pb.line_to(cx - r * 0.44, cy - r * 0.14);
            pb.cubic_to(
                cx - r * 0.44,
                cy - r * 0.72,
                cx + r * 0.44,
                cy - r * 0.72,
                cx + r * 0.44,
                cy - r * 0.14,
            );
            pb.line_to(cx + r * 0.56, cy + r * 0.38);
            pb.close();
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &fill_paint, &stroke, Transform::identity(), None);
            }
            fill_rounded(
                pm,
                cx - r * 0.14,
                cy + r * 0.50,
                r * 0.28,
                r * 0.22,
                r * 0.11,
                color,
            );
        }
        TileGlyph::Theme => {
            // Half-filled contrast circle
            let d = r * 1.44;
            stroke_rounded(pm, (cx - d * 0.5, cy - d * 0.5, d, d), d * 0.5, color, sw);
            fill_rounded(pm, cx, cy - r * 0.58, r * 0.56, r * 1.16, r * 0.28, color);
        }
        TileGlyph::Style => {
            // 3 vertical equalizer/swatch bars of stepped heights
            let bw = (r * 0.28).max(3.0);
            let gap = r * 0.22;
            fill_rounded(
                pm,
                cx - bw * 1.5 - gap,
                cy - r * 0.20,
                bw,
                r * 0.88,
                bw * 0.4,
                color,
            );
            fill_rounded(
                pm,
                cx - bw * 0.5,
                cy - r * 0.64,
                bw,
                r * 1.32,
                bw * 0.4,
                color,
            );
            fill_rounded(
                pm,
                cx + bw * 0.5 + gap,
                cy - r * 0.40,
                bw,
                r * 1.08,
                bw * 0.4,
                color,
            );
        }
        TileGlyph::Browser => {
            // Globe (circle + equator + meridian)
            let d = r * 1.44;
            stroke_rounded(pm, (cx - d * 0.5, cy - d * 0.5, d, d), d * 0.5, color, sw);
            draw_line(
                pm,
                cx - r * 0.70,
                cy,
                cx + r * 0.70,
                cy,
                &fill_paint,
                &stroke,
            );
            stroke_rounded(
                pm,
                (cx - r * 0.34, cy - r * 0.70, r * 0.68, r * 1.40),
                r * 0.34,
                color,
                sw * 0.85,
            );
        }
        TileGlyph::Terminal => {
            // Frame + `>_`
            stroke_rounded(
                pm,
                (cx - r * 0.80, cy - r * 0.62, r * 1.60, r * 1.24),
                r * 0.14,
                color,
                sw,
            );
            draw_line(
                pm,
                cx - r * 0.44,
                cy - r * 0.22,
                cx - r * 0.12,
                cy + r * 0.02,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx - r * 0.44,
                cy + r * 0.26,
                cx - r * 0.12,
                cy + r * 0.02,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx + r * 0.06,
                cy + r * 0.26,
                cx + r * 0.46,
                cy + r * 0.26,
                &fill_paint,
                &stroke,
            );
        }
        TileGlyph::Files => {
            // Crisp folder outline
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r * 0.76, cy - r * 0.52);
            pb.line_to(cx - r * 0.18, cy - r * 0.52);
            pb.line_to(cx - r * 0.02, cy - r * 0.30);
            pb.line_to(cx + r * 0.76, cy - r * 0.30);
            pb.line_to(cx + r * 0.76, cy + r * 0.58);
            pb.line_to(cx - r * 0.76, cy + r * 0.58);
            pb.close();
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &fill_paint, &stroke, Transform::identity(), None);
            }
        }
        TileGlyph::Snap => {
            // Camera viewfinder corners + center lens dot
            let s = r * 0.70;
            let leg = r * 0.34;
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                draw_line(
                    pm,
                    cx + sx * s,
                    cy + sy * s,
                    cx + sx * (s - leg),
                    cy + sy * s,
                    &fill_paint,
                    &stroke,
                );
                draw_line(
                    pm,
                    cx + sx * s,
                    cy + sy * s,
                    cx + sx * s,
                    cy + sy * (s - leg),
                    &fill_paint,
                    &stroke,
                );
            }
            let d = r * 0.42;
            fill_rounded(pm, cx - d * 0.5, cy - d * 0.5, d, d, d * 0.5, color);
        }
        TileGlyph::Float => {
            // Overlapping tiled + floating window
            stroke_rounded(
                pm,
                (cx - r * 0.76, cy - r * 0.62, r * 1.04, r * 0.88),
                r * 0.10,
                color,
                sw * 0.9,
            );
            stroke_rounded(
                pm,
                (cx - r * 0.24, cy - r * 0.22, r * 1.00, r * 0.84),
                r * 0.10,
                color,
                sw,
            );
        }
        TileGlyph::Full => {
            // Four outward corner brackets
            let s = r * 0.72;
            let leg = r * 0.36;
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                draw_line(
                    pm,
                    cx + sx * s,
                    cy + sy * s,
                    cx + sx * (s - leg),
                    cy + sy * s,
                    &fill_paint,
                    &stroke,
                );
                draw_line(
                    pm,
                    cx + sx * s,
                    cy + sy * s,
                    cx + sx * s,
                    cy + sy * (s - leg),
                    &fill_paint,
                    &stroke,
                );
            }
        }
        TileGlyph::Lock => {
            // Padlock shackle + body
            stroke_rounded(
                pm,
                (cx - r * 0.56, cy - r * 0.06, r * 1.12, r * 0.78),
                r * 0.12,
                color,
                sw,
            );
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r * 0.34, cy - r * 0.06);
            pb.line_to(cx - r * 0.34, cy - r * 0.36);
            pb.cubic_to(
                cx - r * 0.34,
                cy - r * 0.82,
                cx + r * 0.34,
                cy - r * 0.82,
                cx + r * 0.34,
                cy - r * 0.36,
            );
            pb.line_to(cx + r * 0.34, cy - r * 0.06);
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &fill_paint, &stroke, Transform::identity(), None);
            }
        }
        TileGlyph::Pulse => {
            // Crisp waveform pulse
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r * 0.82, cy);
            pb.line_to(cx - r * 0.42, cy);
            pb.line_to(cx - r * 0.18, cy - r * 0.62);
            pb.line_to(cx + r * 0.14, cy + r * 0.58);
            pb.line_to(cx + r * 0.40, cy);
            pb.line_to(cx + r * 0.82, cy);
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &fill_paint, &stroke, Transform::identity(), None);
            }
        }
        TileGlyph::Workspace => {
            // 2x2 crisp workspace grid
            let cell = r * 0.58;
            let gap = r * 0.20;
            stroke_rounded(
                pm,
                (cx - cell - gap * 0.5, cy - cell - gap * 0.5, cell, cell),
                r * 0.10,
                color,
                sw * 0.9,
            );
            stroke_rounded(
                pm,
                (cx + gap * 0.5, cy - cell - gap * 0.5, cell, cell),
                r * 0.10,
                color,
                sw * 0.9,
            );
            stroke_rounded(
                pm,
                (cx - cell - gap * 0.5, cy + gap * 0.5, cell, cell),
                r * 0.10,
                color,
                sw * 0.9,
            );
            fill_rounded(
                pm,
                cx + gap * 0.5,
                cy + gap * 0.5,
                cell,
                cell,
                r * 0.10,
                color,
            );
        }
        TileGlyph::PageNext => {
            // Stacked page arrow
            draw_line(
                pm,
                cx - r * 0.62,
                cy,
                cx + r * 0.62,
                cy,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx + r * 0.18,
                cy - r * 0.44,
                cx + r * 0.62,
                cy,
                &fill_paint,
                &stroke,
            );
            draw_line(
                pm,
                cx + r * 0.18,
                cy + r * 0.44,
                cx + r * 0.62,
                cy,
                &fill_paint,
                &stroke,
            );
        }
    }
}

fn draw_speaker(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, paint: &Paint<'_>) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - r * 0.58, cy - r * 0.28);
    pb.line_to(cx - r * 0.16, cy - r * 0.28);
    pb.line_to(cx + r * 0.36, cy - r * 0.68);
    pb.line_to(cx + r * 0.36, cy + r * 0.68);
    pb.line_to(cx - r * 0.16, cy + r * 0.28);
    pb.line_to(cx - r * 0.58, cy + r * 0.28);
    pb.close();
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_line(
    pm: &mut Pixmap,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    paint: &Paint<'_>,
    stroke: &Stroke,
) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, paint, stroke, Transform::identity(), None);
    }
}

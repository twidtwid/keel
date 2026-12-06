use anyhow::{Context, Result};
use fontdue::{Font, FontSettings};
use std::fs;
use std::path::Path;

pub struct FontSet {
    pub regular: Font,
    pub bold: Font,
}

const BOLD_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/noto/NotoSans-SemiBold.ttf",
    "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Bold.ttf",
    "/usr/share/fonts/Adwaita/AdwaitaSans-Bold.ttf",
];

const REGULAR_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/noto/NotoSans-Medium.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Regular.ttf",
    "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
];

impl FontSet {
    pub fn load_system() -> Result<Self> {
        let regular_bytes = find_first_font(REGULAR_CANDIDATES);
        let bold_bytes = find_first_font(BOLD_CANDIDATES);

        let (regular_bytes, bold_bytes) = match (regular_bytes, bold_bytes) {
            (Some(r), Some(b)) => (r, Some(b)),
            (Some(r), None) => (r, None),
            (None, Some(b)) => (b, None),
            (None, None) => {
                anyhow::bail!("no system TTF/OTF font found in /usr/share/fonts");
            }
        };

        let regular = Font::from_bytes(regular_bytes, FontSettings::default())
            .map_err(|e| anyhow::anyhow!("failed to parse regular font: {e}"))?;
        let bold = match bold_bytes {
            Some(bytes) => Font::from_bytes(bytes, FontSettings::default())
                .map_err(|e| anyhow::anyhow!("failed to parse bold font: {e}"))?,
            None => regular.clone(),
        };
        Ok(Self { regular, bold })
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        let bytes =
            fs::read(path).with_context(|| format!("failed to read font at {}", path.display()))?;
        let font = Font::from_bytes(bytes, FontSettings::default())
            .map_err(|e| anyhow::anyhow!("failed to parse font: {e}"))?;
        Ok(Self {
            bold: font.clone(),
            regular: font,
        })
    }
}

fn find_first_font(candidates: &[&str]) -> Option<Vec<u8>> {
    for path in candidates {
        if let Ok(bytes) = fs::read(path) {
            return Some(bytes);
        }
    }
    None
}

/// Measure single-line text width in pixels.
#[must_use]
pub fn measure_text(font: &Font, size: f32, text: &str) -> f32 {
    text.chars()
        .map(|ch| font.metrics(ch, size).advance_width)
        .sum()
}

/// Draw anti-aliased text onto a `tiny_skia::Pixmap` at `(x, baseline_y)`.
pub fn draw_text(
    pixmap: &mut tiny_skia::Pixmap,
    font: &Font,
    size: f32,
    text: &str,
    x: f32,
    baseline_y: f32,
    color: keel_core::Rgb,
) {
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    let pixels = pixmap.pixels_mut();
    let mut cursor_x = x;

    for ch in text.chars() {
        let (metrics, bitmap) = font.rasterize(ch, size);
        let gx = cursor_x.round() as i32 + metrics.xmin;
        let gy = baseline_y.round() as i32 - metrics.height as i32 - metrics.ymin;

        for row in 0..metrics.height {
            let py = gy + row as i32;
            if py < 0 || py >= ph {
                continue;
            }
            for col in 0..metrics.width {
                let px = gx + col as i32;
                if px < 0 || px >= pw {
                    continue;
                }
                let cov = bitmap[row * metrics.width + col];
                if cov == 0 {
                    continue;
                }
                let idx = (py as usize) * (pw as usize) + (px as usize);
                let dst = pixels[idx].demultiply();
                let a = f32::from(cov) / 255.0;
                let inv = 1.0 - a;
                let r = (f32::from(color.r) * a + f32::from(dst.red()) * inv).round() as u8;
                let g = (f32::from(color.g) * a + f32::from(dst.green()) * inv).round() as u8;
                let b = (f32::from(color.b) * a + f32::from(dst.blue()) * inv).round() as u8;
                if let Some(pm) = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, 255) {
                    pixels[idx] = pm;
                }
            }
        }
        cursor_x += metrics.advance_width;
    }
}

pub fn draw_centered_text(
    pixmap: &mut tiny_skia::Pixmap,
    font: &Font,
    size: f32,
    text: &str,
    center_x: f32,
    baseline_y: f32,
    color: keel_core::Rgb,
) {
    let w = measure_text(font, size, text);
    draw_text(
        pixmap,
        font,
        size,
        text,
        center_x - w * 0.5,
        baseline_y,
        color,
    );
}

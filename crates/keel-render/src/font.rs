use anyhow::{Context, Result};
use fontdue::{Font, FontSettings};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

/// A Latin/symbol font face paired with lazy CJK fallback so Japanese UI copy
/// and CJK media titles render cleanly without paying 19 MB load cost when unused.
pub struct FontFace {
    primary: Font,
    cjk_candidates: &'static [&'static str],
    cjk_fallback: OnceLock<Option<Font>>,
}

impl FontFace {
    fn new(primary: Font, cjk_candidates: &'static [&'static str]) -> Self {
        Self {
            primary,
            cjk_candidates,
            cjk_fallback: OnceLock::new(),
        }
    }

    fn font_for(&self, ch: char) -> &Font {
        if ch.is_ascii() || self.primary.lookup_glyph_index(ch) != 0 {
            return &self.primary;
        }
        let fallback = self
            .cjk_fallback
            .get_or_init(|| load_cjk_font(self.cjk_candidates));
        if let Some(cjk) = fallback
            && cjk.lookup_glyph_index(ch) != 0
        {
            return cjk;
        }
        &self.primary
    }
}

pub struct FontSet {
    pub regular: FontFace,
    pub bold: FontFace,
}

const BOLD_CANDIDATES: &[&str] = &[
    #[cfg(target_os = "macos")]
    "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
    "/usr/share/fonts/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/noto/NotoSans-SemiBold.ttf",
    "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Bold.ttf",
    "/usr/share/fonts/Adwaita/AdwaitaSans-Bold.ttf",
];

const REGULAR_CANDIDATES: &[&str] = &[
    #[cfg(target_os = "macos")]
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    #[cfg(target_os = "macos")]
    "/System/Library/Fonts/Helvetica.ttc",
    "/usr/share/fonts/noto/NotoSans-Medium.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Regular.ttf",
    "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
];

const CJK_BOLD_CANDIDATES: &[&str] = &[
    #[cfg(target_os = "macos")]
    "/System/Library/Fonts/ヒラギノ角ゴシック W6.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Medium.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
];

const CJK_REGULAR_CANDIDATES: &[&str] = &[
    #[cfg(target_os = "macos")]
    "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Medium.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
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
                anyhow::bail!("no supported system font found");
            }
        };

        let regular = Font::from_bytes(regular_bytes, FontSettings::default())
            .map_err(|e| anyhow::anyhow!("failed to parse regular font: {e}"))?;
        let bold = match bold_bytes {
            Some(bytes) => Font::from_bytes(bytes, FontSettings::default())
                .map_err(|e| anyhow::anyhow!("failed to parse bold font: {e}"))?,
            None => regular.clone(),
        };
        Ok(Self {
            regular: FontFace::new(regular, CJK_REGULAR_CANDIDATES),
            bold: FontFace::new(bold, CJK_BOLD_CANDIDATES),
        })
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        let bytes =
            fs::read(path).with_context(|| format!("failed to read font at {}", path.display()))?;
        let font = Font::from_bytes(bytes, FontSettings::default())
            .map_err(|e| anyhow::anyhow!("failed to parse font: {e}"))?;
        Ok(Self {
            bold: FontFace::new(font.clone(), CJK_BOLD_CANDIDATES),
            regular: FontFace::new(font, CJK_REGULAR_CANDIDATES),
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

fn load_cjk_font(candidates: &[&str]) -> Option<Font> {
    let settings = FontSettings {
        collection_index: 0, // Index 0 in NotoSansCJK-*.ttc is Noto Sans CJK JP
        ..FontSettings::default()
    };
    for path in candidates {
        if let Ok(bytes) = fs::read(path)
            && let Ok(font) = Font::from_bytes(bytes, settings)
        {
            return Some(font);
        }
    }
    None
}

/// Measure single-line text width in pixels (with per-character CJK fallback).
#[must_use]
pub fn measure_text(face: &FontFace, size: f32, text: &str) -> f32 {
    text.chars()
        .map(|ch| face.font_for(ch).metrics(ch, size).advance_width)
        .sum()
}

/// Draw anti-aliased text onto a `tiny_skia::Pixmap` at `(x, baseline_y)`.
pub fn draw_text(
    pixmap: &mut tiny_skia::Pixmap,
    face: &FontFace,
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
        let font = face.font_for(ch);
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
    face: &FontFace,
    size: f32,
    text: &str,
    center_x: f32,
    baseline_y: f32,
    color: keel_core::Rgb,
) {
    let w = measure_text(face, size, text);
    draw_text(
        pixmap,
        face,
        size,
        text,
        center_x - w * 0.5,
        baseline_y,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_system_font_and_measures_latin_and_cjk() {
        let Ok(fonts) = FontSet::load_system() else {
            return; // headless container without system fonts
        };
        assert!(measure_text(&fonts.bold, 20.0, "Omarchy") > 20.0);
        assert!(measure_text(&fonts.bold, 20.0, "再生中") > 20.0);
    }
}

use crate::draw::{
    ThemeSurface, contrast_on, draw_svg_box, fill_rounded, rgb_to_color, rounded_rect,
    stroke_rounded,
};
use crate::font::{FontSet, draw_centered_text, draw_text, measure_text};
use crate::tile::{KeyTileModel, render_key_tile};
use chrono::Local;
use keel_core::{DeckSpec, OmarchyTheme, Rgb, ScreenLayout, threshold_color};
use std::path::PathBuf;
use std::sync::Arc;
use tiny_skia::{FillRule, FilterQuality, Mask, Pixmap, PixmapPaint, Transform};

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

/// Decoded album artwork ready for fast rounded-corner compositing on LCD screens.
#[derive(Clone)]
pub struct AlbumArt {
    pixmap: Arc<Pixmap>,
    pub accent: Option<Rgb>,
}

impl std::fmt::Debug for AlbumArt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AlbumArt")
            .field("width", &self.pixmap.width())
            .field("height", &self.pixmap.height())
            .field("accent", &self.accent)
            .finish()
    }
}

impl AlbumArt {
    /// Decode PNG bytes into a reusable premultiplied RGBA `Pixmap` and extract a vibrant accent color.
    #[must_use]
    pub fn from_png_bytes(bytes: &[u8]) -> Option<Self> {
        let pm = Pixmap::decode_png(bytes).ok()?;
        if pm.width() == 0 || pm.height() == 0 {
            return None;
        }
        let accent = extract_vibrant_accent(&pm);
        Some(Self {
            pixmap: Arc::new(pm),
            accent,
        })
    }
}

/// Live media metadata + subtle spectrum levels displayed on `ScreenLayout::Media`.
#[derive(Debug, Clone, Default)]
pub struct MediaNowPlaying {
    pub has_media: bool,
    pub playing: bool,
    pub source: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art: Option<AlbumArt>,
    pub levels: Vec<f32>,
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
    pub media: Option<MediaNowPlaying>,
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
            ScreenLayout::Media => render_tall_media_screen(width, height, model, theme, fonts),
        }
    } else {
        match model.layout {
            ScreenLayout::Default | ScreenLayout::Media => {
                render_touchstrip(width, height, model, theme, fonts)
            }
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

    let pad = 24.0;
    let now = Local::now();

    // Compact dial pills anchored at top-left and top-right directly beneath Galleon's two top dials
    draw_tall_top_dials(
        &mut pm, pad, wf, accent, theme.red, panel, fg, muted, model, None, fonts,
    );

    // Center hero: either transient toast notification OR spacious clock + date
    if let Some((title, body)) = &model.notification {
        draw_tall_toast(
            &mut pm, pad, wf, hf, accent, panel, fg, muted, title, body, fonts,
        );
    } else {
        let time_str = now.format("%H:%M").to_string();
        draw_centered_text(&mut pm, &fonts.bold, 134.0, &time_str, wf * 0.5, 240.0, fg);

        let date_str = now.format("%A, %b %-d").to_string();
        draw_centered_text(
            &mut pm,
            &fonts.regular,
            26.0,
            &date_str,
            wf * 0.5,
            296.0,
            muted,
        );
    }

    pm
}

/// Tall 720×384 AI Agents dashboard (Galleon 100 SD OLED):
/// Compact top-left/top-right dial pills directly under the physical dials, center clock,
/// and 3 spacious provider rows (Claude, Codex, Gemini) with SVG marks, Session/Weekly bars,
/// reset countdowns, live Context %, and Fast Mode badges.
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

    let pad = 24.0;
    let now = Local::now();
    let clock_str = now.format("%H:%M · %a %-d").to_string();

    // Compact dial pills anchored top-left & top-right under Galleon's dials, subtle clock centered
    draw_tall_top_dials(
        &mut pm,
        pad,
        wf,
        accent,
        theme.red,
        panel,
        fg,
        muted,
        model,
        Some(&clock_str),
        fonts,
    );

    if let Some((title, body)) = &model.notification {
        draw_tall_toast(
            &mut pm, pad, wf, hf, accent, panel, fg, muted, title, body, fonts,
        );
    } else {
        let rows = &model.agents[..model.agents.len().min(3)];
        let top_y = 74.0;
        let row_h = 88.0;
        let gap = 12.0;
        let card_w = wf - pad * 2.0;

        for (idx, row) in rows.iter().enumerate() {
            let y = top_y + (idx as f32) * (row_h + gap);
            fill_rounded(&mut pm, pad, y, card_w, row_h, 14.0, panel);
            let bar_col = row.primary_pct.map_or(row.accent, |p| {
                threshold_color(p, row.accent, theme.yellow, theme.red)
            });
            fill_rounded(
                &mut pm,
                pad + 12.0,
                y + 14.0,
                5.0,
                row_h - 28.0,
                2.5,
                bar_col,
            );

            // Logo + Name + optional FAST badge / secondary limit
            let mut name_x = pad + 28.0;
            if let Some(logo) = &row.logo_svg
                && draw_svg_box(&mut pm, logo, name_x as i32, (y + 25.0) as i32, 36)
            {
                name_x += 48.0;
            }
            draw_text(&mut pm, &fonts.bold, 24.0, &row.name, name_x, y + 39.0, fg);

            let mut sub_x = name_x;
            if row.fast_mode == Some(true) {
                let fast_w = 56.0;
                fill_rounded(&mut pm, sub_x, y + 50.0, fast_w, 20.0, 10.0, row.accent);
                draw_centered_text(
                    &mut pm,
                    &fonts.bold,
                    12.5,
                    "FAST",
                    sub_x + fast_w * 0.5,
                    y + 64.5,
                    contrast_on(row.accent),
                );
                sub_x += fast_w + 8.0;
            }
            if let (Some(sec_lbl), Some(sec_pct)) = (&row.secondary_label, row.secondary_pct) {
                let sec_txt = format!("{sec_lbl} {sec_pct}%");
                draw_text(
                    &mut pm,
                    &fonts.regular,
                    16.5,
                    &sec_txt,
                    sub_x,
                    y + 66.0,
                    muted,
                );
            } else if !row.status_text.is_empty() && row.primary_pct.is_some() {
                draw_text(
                    &mut pm,
                    &fonts.regular,
                    16.5,
                    &row.status_text,
                    sub_x,
                    y + 66.0,
                    muted,
                );
            }

            // Center progress bar + primary percentage
            let meter_x = pad + 244.0;
            let meter_w = 266.0;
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
                    19.0,
                    &hdr,
                    meter_x,
                    y + 37.0,
                    if row.stale { theme.yellow } else { fg },
                );

                let track_y = y + 51.0;
                let track_h = 14.0;
                fill_rounded(
                    &mut pm,
                    meter_x,
                    track_y,
                    meter_w,
                    track_h,
                    7.0,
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
                        7.0,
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
                    19.0,
                    &msg,
                    meter_x,
                    y + 51.0,
                    muted,
                );
            }

            // Right pill: live CTX % (if available), otherwise TODAY tokens or placeholder
            let right_w = 128.0;
            let right_x = pad + card_w - right_w - 14.0;
            let right_y = y + 14.0;
            let right_h = row_h - 28.0;
            fill_rounded(
                &mut pm,
                right_x,
                right_y,
                right_w,
                right_h,
                11.0,
                bg.lerp(panel, 0.35),
            );
            if let Some(ctx) = row.context_pct {
                let ctx_col = threshold_color(ctx, theme.green, theme.yellow, theme.red);
                draw_centered_text(
                    &mut pm,
                    &fonts.regular,
                    13.0,
                    "CONTEXT",
                    right_x + right_w * 0.5,
                    right_y + 21.0,
                    muted,
                );
                draw_centered_text(
                    &mut pm,
                    &fonts.bold,
                    24.0,
                    &format!("{ctx}%"),
                    right_x + right_w * 0.5,
                    right_y + 48.0,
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
                    13.0,
                    if row.primary_pct.is_some() && !row.status_text.is_empty() {
                        "TODAY"
                    } else {
                        "CONTEXT"
                    },
                    right_x + right_w * 0.5,
                    right_y + 21.0,
                    muted,
                );
                draw_centered_text(
                    &mut pm,
                    &fonts.bold,
                    20.0,
                    fallback,
                    right_x + right_w * 0.5,
                    right_y + 47.0,
                    muted,
                );
            }
        }
    }

    pm
}

/// Tall 720×384 Now Playing display (Galleon 100 SD OLED):
/// Top dial pills directly under the physical dials, large rounded album art (cover-cropped),
/// player source + playback badge, 2-line track title, artist/album, and a subtle low-profile
/// 18-bar spectrum visualizer. Falls back cleanly to the clock when no media is active.
fn render_tall_media_screen(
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
    let base_accent = model.page_accent.unwrap_or(theme.accent);
    let media_active = model.media.as_ref().filter(|m| m.has_media);
    let art_accent = media_active.and_then(|m| m.art.as_ref().and_then(|a| a.accent));
    let accent = art_accent.map_or(base_accent, |a| a.lerp(base_accent, 0.22));

    pm.fill(rgb_to_color(bg));
    fill_rounded(&mut pm, 0.0, 0.0, wf, 5.0, 0.0, accent);

    let pad = 24.0;
    let now = Local::now();
    let clock_str = now.format("%H:%M · %a %-d").to_string();

    draw_tall_top_dials(
        &mut pm,
        pad,
        wf,
        accent,
        theme.red,
        panel,
        fg,
        muted,
        model,
        media_active.map(|_| clock_str.as_str()),
        fonts,
    );

    if let Some((title, body)) = &model.notification {
        draw_tall_toast(
            &mut pm, pad, wf, hf, accent, panel, fg, muted, title, body, fonts,
        );
        return pm;
    }

    let Some(media) = media_active else {
        // Serene fallback clock when nothing is playing
        let time_str = now.format("%H:%M").to_string();
        draw_centered_text(&mut pm, &fonts.bold, 126.0, &time_str, wf * 0.5, 224.0, fg);
        let date_str = now.format("%A, %b %-d").to_string();
        draw_centered_text(
            &mut pm,
            &fonts.regular,
            24.0,
            &date_str,
            wf * 0.5,
            274.0,
            muted,
        );
        let pill_w = 216.0;
        let pill_h = 32.0;
        let pill_x = (wf - pill_w) * 0.5;
        let pill_y = 308.0;
        fill_rounded(&mut pm, pill_x, pill_y, pill_w, pill_h, 16.0, panel);
        draw_centered_text(
            &mut pm,
            &fonts.regular,
            15.5,
            "No media playing",
            wf * 0.5,
            pill_y + 21.0,
            muted,
        );
        return pm;
    };

    // Main Now Playing card subtly tinted with artwork accent
    let card_x = pad;
    let card_y = 74.0;
    let card_w = wf - pad * 2.0;
    let card_h = (hf - card_y - 22.0).max(240.0);
    let card_bg = panel.lerp(accent, 0.05);
    fill_rounded(&mut pm, card_x, card_y, card_w, card_h, 16.0, card_bg);

    // Left: crisp 240×240 cover-cropped rounded album art
    let art_size = (card_h - 44.0).clamp(180.0, 244.0);
    let art_x = card_x + 22.0;
    let art_y = card_y + (card_h - art_size) * 0.5;
    let art_r = 14.0;
    if let Some(art) = &media.art {
        draw_rounded_album_art(&mut pm, &art.pixmap, art_x, art_y, art_size, art_r);
        stroke_rounded(
            &mut pm,
            (art_x, art_y, art_size, art_size),
            art_r,
            accent.lerp(panel, 0.55),
            1.5,
        );
    } else {
        draw_album_art_placeholder(&mut pm, art_x, art_y, art_size, art_r, bg, panel, accent);
    }

    // Right column: Source badge, 2-line track title, artist/album, subtle visualizer
    let info_x = art_x + art_size + 26.0;
    let info_w = (card_x + card_w - 24.0 - info_x).max(160.0);

    // Status dot + Player source (left) + PLAYING/PAUSED (right)
    let badge_y = art_y + 18.0;
    let dot_col = if media.playing { accent } else { muted };
    fill_rounded(&mut pm, info_x, badge_y - 10.0, 9.0, 9.0, 4.5, dot_col);
    let src_label = if media.source.is_empty() {
        "MEDIA".to_string()
    } else {
        media.source.to_ascii_uppercase()
    };
    let src_max_w = info_w - 92.0;
    let src_fit = truncate_text(&fonts.bold, 14.5, &src_label, src_max_w);
    draw_text(
        &mut pm,
        &fonts.bold,
        14.5,
        &src_fit,
        info_x + 17.0,
        badge_y,
        accent,
    );

    let state_txt = if media.playing { "PLAYING" } else { "PAUSED" };
    let state_w = measure_text(&fonts.bold, 12.5, state_txt);
    draw_text(
        &mut pm,
        &fonts.bold,
        12.5,
        state_txt,
        info_x + info_w - state_w,
        badge_y - 0.5,
        muted,
    );

    // Track title (up to 2 cleanly wrapped lines with ellipsis)
    let title_raw = if media.title.is_empty() {
        "Unknown Track"
    } else {
        media.title.as_str()
    };
    let title_size = 26.0;
    let title_lines = wrap_and_truncate(&fonts.bold, title_size, title_raw, info_w, 2);
    let title_y0 = art_y + 58.0;
    let title_step = 33.0;
    for (i, line) in title_lines.iter().enumerate() {
        draw_text(
            &mut pm,
            &fonts.bold,
            title_size,
            line,
            info_x,
            title_y0 + (i as f32) * title_step,
            fg,
        );
    }

    // Artist + optional Album
    let mut meta_y = title_y0 + (title_lines.len() as f32) * title_step + 4.0;
    if !media.artist.is_empty() {
        let artist_fit = truncate_text(&fonts.regular, 20.0, &media.artist, info_w);
        draw_text(
            &mut pm,
            &fonts.regular,
            20.0,
            &artist_fit,
            info_x,
            meta_y,
            fg.lerp(muted, 0.25),
        );
        meta_y += 26.0;
    }
    if !media.album.is_empty()
        && !media.album.eq_ignore_ascii_case(&media.title)
        && !media.album.eq_ignore_ascii_case(&media.artist)
    {
        let album_fit = truncate_text(&fonts.regular, 16.0, &media.album, info_w);
        draw_text(
            &mut pm,
            &fonts.regular,
            16.0,
            &album_fit,
            info_x,
            meta_y,
            muted,
        );
    }

    // Subtle low-profile 18-bar spectrum visualizer tucked along the bottom of the right column
    let viz_bars = 18usize;
    let viz_max_h = 34.0;
    let viz_min_h = 4.0;
    let viz_bottom = art_y + art_size - 4.0;
    let gap = 8.0;
    let bar_w = ((info_w - gap * ((viz_bars - 1) as f32)) / viz_bars as f32).max(4.0);
    let resting_col = muted.lerp(card_bg, 0.48);

    for i in 0..viz_bars {
        let level = if media.playing {
            media.levels.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let bh = viz_min_h + level * (viz_max_h - viz_min_h);
        let bx = info_x + (i as f32) * (bar_w + gap);
        let by = viz_bottom - bh;
        let col = if level > 0.02 {
            resting_col.lerp(accent, 0.35 + 0.55 * level)
        } else {
            resting_col
        };
        fill_rounded(&mut pm, bx, by, bar_w, bh, bar_w * 0.5, col);
    }

    pm
}

fn draw_rounded_album_art(
    pm: &mut Pixmap,
    src: &Pixmap,
    dst_x: f32,
    dst_y: f32,
    dst_size: f32,
    radius: f32,
) {
    let sw = src.width() as f32;
    let sh = src.height() as f32;
    if sw <= 0.0 || sh <= 0.0 {
        return;
    }

    // Cover-crop into a centered square so 16:9 or 1:1 artwork fills the frame cleanly.
    let scale = (dst_size / sw).max(dst_size / sh);
    let tx = dst_x + (dst_size - sw * scale) * 0.5;
    let ty = dst_y + (dst_size - sh * scale) * 0.5;

    let mut mask = Mask::new(pm.width(), pm.height());
    if let (Some(mask), Some(path)) = (
        mask.as_mut(),
        rounded_rect(dst_x, dst_y, dst_size, dst_size, radius),
    ) {
        mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
        let paint = PixmapPaint {
            opacity: 1.0,
            blend_mode: tiny_skia::BlendMode::SourceOver,
            quality: FilterQuality::Bilinear,
        };
        pm.draw_pixmap(
            0,
            0,
            src.as_ref(),
            &paint,
            Transform::from_scale(scale, scale).post_translate(tx, ty),
            Some(mask),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_album_art_placeholder(
    pm: &mut Pixmap,
    x: f32,
    y: f32,
    size: f32,
    radius: f32,
    bg: Rgb,
    panel: Rgb,
    accent: Rgb,
) {
    let tile_bg = bg.lerp(accent, 0.12);
    fill_rounded(pm, x, y, size, size, radius, tile_bg);
    stroke_rounded(
        pm,
        (x, y, size, size),
        radius,
        accent.lerp(panel, 0.55),
        1.5,
    );
    // Minimalist vinyl-groove concentric rings
    let cx = x + size * 0.5;
    let cy = y + size * 0.5;
    for (frac, alpha) in [(0.70, 0.20), (0.48, 0.28), (0.24, 0.45)] {
        let d = size * frac;
        stroke_rounded(
            pm,
            (cx - d * 0.5, cy - d * 0.5, d, d),
            d * 0.5,
            tile_bg.lerp(accent, alpha),
            2.0,
        );
    }
    let dot = size * 0.10;
    fill_rounded(
        pm,
        cx - dot * 0.5,
        cy - dot * 0.5,
        dot,
        dot,
        dot * 0.5,
        accent,
    );
}

/// Extract a comfortably bright, saturated accent color from album artwork pixels.
fn extract_vibrant_accent(pm: &Pixmap) -> Option<Rgb> {
    let data = pm.data();
    let total_px = (pm.width() as usize).saturating_mul(pm.height() as usize);
    if total_px == 0 {
        return None;
    }
    let step = (total_px / 900).max(1);

    // 12 hue buckets (30° each) weighted by saturation and pleasant mid-high luminance
    let mut sum_r = [0.0f64; 12];
    let mut sum_g = [0.0f64; 12];
    let mut sum_b = [0.0f64; 12];
    let mut weight = [0.0f64; 12];

    for idx in (0..total_px).step_by(step) {
        let off = idx * 4;
        let a = data[off + 3];
        if a < 180 {
            continue;
        }
        let af = f32::from(a) / 255.0;
        let r = (f32::from(data[off]) / af).clamp(0.0, 255.0);
        let g = (f32::from(data[off + 1]) / af).clamp(0.0, 255.0);
        let b = (f32::from(data[off + 2]) / af).clamp(0.0, 255.0);

        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        if delta < 28.0 || max < 65.0 || min > 235.0 {
            continue;
        }
        let sat = delta / max;
        let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0;
        let lum_score = 1.0 - (lum - 0.58).abs() * 1.4;
        if lum_score <= 0.05 {
            continue;
        }
        let hue = if (max - r).abs() < 0.01 {
            60.0 * (((g - b) / delta).rem_euclid(6.0))
        } else if (max - g).abs() < 0.01 {
            60.0 * (((b - r) / delta) + 2.0)
        } else {
            60.0 * (((r - g) / delta) + 4.0)
        };
        let bucket = ((hue / 30.0).floor() as usize) % 12;
        let w = f64::from(sat * sat * lum_score);
        sum_r[bucket] += f64::from(r) * w;
        sum_g[bucket] += f64::from(g) * w;
        sum_b[bucket] += f64::from(b) * w;
        weight[bucket] += w;
    }

    let (best_idx, best_w) = weight
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    if best_w < 1.5 {
        return None;
    }
    let mut rgb = Rgb::new(
        (sum_r[best_idx] / best_w).round().clamp(0.0, 255.0) as u8,
        (sum_g[best_idx] / best_w).round().clamp(0.0, 255.0) as u8,
        (sum_b[best_idx] / best_w).round().clamp(0.0, 255.0) as u8,
    );
    // Gently lift very dark accents so text/bars stay legible on dark OLED glass
    let lum = 0.2126 * f32::from(rgb.r) + 0.7152 * f32::from(rgb.g) + 0.0722 * f32::from(rgb.b);
    if lum < 105.0 {
        rgb = rgb.lerp(Rgb::WHITE, 0.28);
    }
    Some(rgb)
}

fn truncate_text(font: &fontdue::Font, size: f32, text: &str, max_w: f32) -> String {
    if measure_text(font, size, text) <= max_w {
        return text.to_string();
    }
    let ellipsis = "...";
    let mut out = String::new();
    for ch in text.chars() {
        let mut candidate = out.clone();
        candidate.push(ch);
        candidate.push_str(ellipsis);
        if measure_text(font, size, &candidate) > max_w {
            break;
        }
        out.push(ch);
    }
    let trimmed = out.trim_end();
    format!("{trimmed}{ellipsis}")
}

fn wrap_and_truncate(
    font: &fontdue::Font,
    size: f32,
    text: &str,
    max_w: f32,
    max_lines: usize,
) -> Vec<String> {
    if max_lines <= 1 || measure_text(font, size, text) <= max_w {
        return vec![truncate_text(font, size, text, max_w)];
    }

    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() <= 1 {
        return vec![truncate_text(font, size, text, max_w)];
    }

    let mut lines = Vec::new();
    let mut current = String::new();
    let mut idx = 0;
    while idx < words.len() {
        let w = words[idx];
        let candidate = if current.is_empty() {
            w.to_string()
        } else {
            format!("{current} {w}")
        };
        if measure_text(font, size, &candidate) <= max_w || current.is_empty() {
            current = candidate;
            idx += 1;
        } else {
            lines.push(current);
            current = String::new();
            if lines.len() + 1 == max_lines {
                let rest = words[idx..].join(" ");
                lines.push(truncate_text(font, size, &rest, max_w));
                return lines;
            }
        }
    }
    if !current.is_empty() {
        lines.push(truncate_text(font, size, &current, max_w));
    }
    lines
}

/// Compact top-left and top-right dial pills anchored directly beneath Galleon 100 SD's
/// physical rotary dials (Dial 0 left, Dial 1 right), with an optional subtle centered label.
#[allow(clippy::too_many_arguments)]
fn draw_tall_top_dials(
    pm: &mut Pixmap,
    pad: f32,
    wf: f32,
    accent: Rgb,
    danger: Rgb,
    panel: Rgb,
    fg: Rgb,
    muted: Rgb,
    model: &ScreenModel,
    center_label: Option<&str>,
    fonts: &FontSet,
) {
    let pill_y = 18.0;
    let pill_h = 38.0;

    // Left dial pill (defaults to current Page)
    let (left_k, left_v, left_accent) = match model.dials.first() {
        Some(d) => (
            short_dial_tag(&d.title),
            d.value.as_str(),
            d.accent.unwrap_or(accent),
        ),
        None => ("PAGE", model.page_name.as_str(), accent),
    };
    draw_top_dial_pill(
        pm,
        pad,
        pill_y,
        pill_h,
        left_k,
        left_v,
        left_accent,
        panel,
        fg,
        muted,
        false,
        fonts,
    );

    // Optional centered clock/date between the two top dial pills
    if let Some(center) = center_label {
        draw_centered_text(
            pm,
            &fonts.regular,
            19.0,
            center,
            wf * 0.5,
            pill_y + 25.0,
            muted,
        );
    }

    // Right dial pill (e.g. VOL · 68% or VOL · Muted)
    if let Some(right) = model.dials.get(1) {
        let right_k = short_dial_tag(&right.title);
        let is_muted = right.value.eq_ignore_ascii_case("Muted")
            || (right.title.eq_ignore_ascii_case("Volume") && model.muted);
        let right_accent = if is_muted {
            danger
        } else {
            right.accent.unwrap_or(accent)
        };
        draw_top_dial_pill(
            pm,
            wf - pad,
            pill_y,
            pill_h,
            right_k,
            &right.value,
            right_accent,
            panel,
            if is_muted { danger } else { fg },
            muted,
            true,
            fonts,
        );
    }
}

fn short_dial_tag(title: &str) -> &str {
    if title.eq_ignore_ascii_case("Volume") {
        "VOL"
    } else if title.eq_ignore_ascii_case("Page") {
        "PAGE"
    } else {
        title
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_top_dial_pill(
    pm: &mut Pixmap,
    anchor_x: f32,
    y: f32,
    h: f32,
    key_label: &str,
    value_label: &str,
    accent: Rgb,
    panel: Rgb,
    fg: Rgb,
    muted: Rgb,
    right_aligned: bool,
    fonts: &FontSet,
) {
    let key_upper = key_label.to_ascii_uppercase();
    let k_w = measure_text(&fonts.bold, 13.5, &key_upper);
    let v_w = measure_text(&fonts.bold, 18.5, value_label);
    let inner_gap = 10.0;
    let bar_pad = 16.0;
    let pill_w = (bar_pad + k_w + inner_gap + v_w + 18.0).max(118.0);
    let x = if right_aligned {
        anchor_x - pill_w
    } else {
        anchor_x
    };

    fill_rounded(pm, x, y, pill_w, h, 10.0, panel);
    fill_rounded(pm, x + 8.0, y + 8.0, 4.0, h - 16.0, 2.0, accent);

    let text_x = x + bar_pad + 4.0;
    draw_text(pm, &fonts.bold, 13.5, &key_upper, text_x, y + 24.0, muted);
    draw_text(
        pm,
        &fonts.bold,
        18.5,
        value_label,
        text_x + k_w + inner_gap,
        y + 25.5,
        fg,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_tall_toast(
    pm: &mut Pixmap,
    pad: f32,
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
    let top_y = 84.0;
    let box_h = (hf - top_y - 28.0).max(180.0);
    fill_rounded(pm, pad, top_y, wf - pad * 2.0, box_h, 18.0, panel);
    stroke_rounded(pm, (pad, top_y, wf - pad * 2.0, box_h), 18.0, accent, 2.5);
    let mid_y = top_y + box_h * 0.5;
    if body.is_empty() {
        draw_centered_text(pm, &fonts.bold, 40.0, title, wf * 0.5, mid_y + 12.0, fg);
    } else {
        draw_centered_text(pm, &fonts.bold, 38.0, title, wf * 0.5, mid_y - 12.0, fg);
        draw_centered_text(
            pm,
            &fonts.regular,
            25.0,
            body,
            wf * 0.5,
            mid_y + 42.0,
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
        fill_rounded(&mut pm, x, 4.0, col_w, hf - 8.0, 10.0, panel);
        fill_rounded(&mut pm, x + 14.0, 9.0, col_w - 28.0, 3.5, 1.75, col_accent);

        draw_centered_text(
            &mut pm,
            &fonts.bold,
            13.0,
            &row.name.to_uppercase(),
            x + col_w * 0.5,
            27.0,
            row.accent,
        );

        if let Some(pct) = row.primary_pct {
            let val = match &row.primary_reset {
                Some(r) => format!("{} {pct}% · {r}", row.primary_label),
                None => format!("{} {pct}%", row.primary_label),
            };
            draw_centered_text(&mut pm, &fonts.bold, 17.5, &val, x + col_w * 0.5, 49.0, fg);
            let bar_x = x + 16.0;
            let bar_w = col_w - 32.0;
            fill_rounded(&mut pm, bar_x, 57.0, bar_w, 6.0, 3.0, bg.lerp(panel, 0.35));
            if pct > 0 {
                let fw = (bar_w * (f32::from(pct.min(100)) / 100.0)).max(6.0);
                fill_rounded(&mut pm, bar_x, 57.0, fw.min(bar_w), 6.0, 3.0, col_accent);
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
                16.0,
                txt,
                x + col_w * 0.5,
                52.0,
                muted,
            );
        }

        if let Some(dial) = model.dials.get(i) {
            draw_strip_dial_footer(&mut pm, x, col_w, bg, panel, muted, dial, fonts);
        }
    }

    // Column 4: active context remaining + fast mode summary + dial 3 footer
    let x = pad + 3.0 * (col_w + gap);
    let active_ctx = model
        .agents
        .iter()
        .find_map(|r| r.context_pct.map(|c| (r.name.as_str(), c)));
    let any_fast = model.agents.iter().any(|r| r.fast_mode == Some(true));
    let ctx_col = active_ctx.map_or(accent, |(_, c)| {
        threshold_color(c, theme.green, theme.yellow, theme.red)
    });
    fill_rounded(&mut pm, x, 4.0, col_w, hf - 8.0, 10.0, panel);
    fill_rounded(&mut pm, x + 14.0, 9.0, col_w - 28.0, 3.5, 1.75, ctx_col);
    draw_centered_text(
        &mut pm,
        &fonts.bold,
        13.0,
        if any_fast { "CTX · FAST" } else { "CONTEXT" },
        x + col_w * 0.5,
        27.0,
        ctx_col,
    );
    if let Some((who, pct)) = active_ctx {
        draw_centered_text(
            &mut pm,
            &fonts.bold,
            17.5,
            &format!("{who} {pct}%"),
            x + col_w * 0.5,
            49.0,
            fg,
        );
        let bar_x = x + 16.0;
        let bar_w = col_w - 32.0;
        fill_rounded(&mut pm, bar_x, 57.0, bar_w, 6.0, 3.0, bg.lerp(panel, 0.35));
        if pct > 0 {
            let fw = (bar_w * (f32::from(pct.min(100)) / 100.0)).max(6.0);
            fill_rounded(&mut pm, bar_x, 57.0, fw.min(bar_w), 6.0, 3.0, ctx_col);
        }
    } else {
        draw_centered_text(
            &mut pm,
            &fonts.bold,
            16.0,
            "IDLE",
            x + col_w * 0.5,
            52.0,
            muted,
        );
    }
    if let Some(dial) = model.dials.get(3) {
        draw_strip_dial_footer(&mut pm, x, col_w, bg, panel, muted, dial, fonts);
    }

    pm
}

#[allow(clippy::too_many_arguments)]
fn draw_strip_dial_footer(
    pm: &mut Pixmap,
    x: f32,
    col_w: f32,
    bg: Rgb,
    panel: Rgb,
    muted: Rgb,
    dial: &DialHint,
    fonts: &FontSet,
) {
    let pill_x = x + 10.0;
    let pill_w = col_w - 20.0;
    let pill_y = 69.0;
    let pill_h = 21.0;
    fill_rounded(
        pm,
        pill_x,
        pill_y,
        pill_w,
        pill_h,
        6.0,
        bg.lerp(panel, 0.42),
    );
    let label = if dial.value.is_empty()
        || dial.value.eq_ignore_ascii_case(&dial.title)
        || dial.value.eq_ignore_ascii_case("Ready")
    {
        dial.title.clone()
    } else {
        format!("{} · {}", dial.title, dial.value)
    };
    let max_w = pill_w - 10.0;
    let mut size = 12.0;
    let tw = measure_text(&fonts.regular, size, &label);
    if tw > max_w && tw > 1.0 {
        size = (size * max_w / tw).max(9.0);
    }
    draw_centered_text(
        pm,
        &fonts.regular,
        size,
        &label,
        x + col_w * 0.5,
        pill_y + 15.0,
        muted,
    );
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

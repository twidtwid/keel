use crate::draw::{
    ThemeSurface, contrast_on, draw_svg_box, fill_rounded, rgb_to_color, rounded_rect,
    stroke_rounded,
};
use crate::font::{FontFace, FontSet, draw_centered_text, draw_text, measure_text};
use crate::glyphs::{TileGlyph, draw_tile_glyph};
use crate::tile::{KeyTileModel, render_key_tile};
use chrono::Local;
use keel_core::{DeckSpec, Locale, OmarchyTheme, Rgb, ScreenLayout, ThemeMode, threshold_color};
use std::path::PathBuf;
use std::sync::Arc;
use tiny_skia::{FillRule, FilterQuality, Mask, Pixmap, PixmapPaint, Transform};

/// Contextual functional footer rendered in the lower zone of a Stream Deck+ touchstrip dial card.
#[derive(Debug, Clone)]
pub enum DialFooter {
    /// Continuous 0.0..=1.0 meter bar (Volume, RGB brightness, Focus timer).
    Progress(f32),
    /// Discrete page position segments (`active` 0-based index out of `total`).
    PageDots { active: usize, total: usize },
    /// Live 6-slot Hyprland workspace indicator strip.
    Workspaces {
        active: Option<i32>,
        occupied: Vec<i32>,
    },
    /// Compact contextual text line (live artist name or localized turn/action hint).
    Hint(String),
}

#[derive(Debug, Clone)]
pub struct DialHint {
    pub title: String,
    pub value: String,
    pub glyph: Option<TileGlyph>,
    /// Compact header-right chip showing live state or tap/press action (e.g. "1/4", "Mute", "Aurora").
    pub badge: Option<String>,
    pub accent: Option<Rgb>,
    /// Optional functional footer shown inside Stream Deck+ touchstrip dial columns.
    pub footer: Option<DialFooter>,
}

/// Live system & Omarchy focus state displayed on `ScreenLayout::System` (Galleon 100 SD OLED).
#[derive(Debug, Clone, Default)]
pub struct SystemHudModel {
    pub active_workspace: Option<i32>,
    pub occupied_workspaces: Vec<i32>,
    pub cpu_percent: u8,
    pub temp_c: Option<u8>,
    pub mem_used_gib: f32,
    pub mem_total_gib: f32,
    pub focus_running: bool,
    pub focus_remaining_secs: u32,
    pub focus_total_secs: u32,
    pub nightlight_on: bool,
    pub dnd_on: bool,
    pub rgb_style: String,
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
    pub locale: Locale,
    pub page_name: String,
    pub page_accent: Option<Rgb>,
    pub volume_percent: Option<u8>,
    pub muted: bool,
    pub notification: Option<(String, String)>,
    pub dials: Vec<DialHint>,
    pub agents: Vec<AgentDashboardRow>,
    pub media: Option<MediaNowPlaying>,
    pub system: Option<SystemHudModel>,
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
            ScreenLayout::System => render_tall_system_screen(width, height, model, theme, fonts),
        }
    } else {
        match model.layout {
            ScreenLayout::Default | ScreenLayout::Media | ScreenLayout::System => {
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
        track,
        fg,
        muted,
    } = ThemeSurface::from_theme(theme);
    let _ = track;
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

    // Center hero: either transient toast notification OR spacious clock + localized date
    if let Some((title, body)) = &model.notification {
        draw_tall_toast(
            &mut pm, pad, wf, hf, accent, panel, fg, muted, title, body, fonts,
        );
    } else {
        let time_str = now.format("%H:%M").to_string();
        draw_centered_text(&mut pm, &fonts.bold, 134.0, &time_str, wf * 0.5, 240.0, fg);

        let date_str = model.locale.format_long_date(now);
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
        track,
        fg,
        muted,
    } = ThemeSurface::from_theme(theme);
    let _ = track;
    let accent = model.page_accent.unwrap_or(theme.accent);

    pm.fill(rgb_to_color(bg));
    fill_rounded(&mut pm, 0.0, 0.0, wf, 5.0, 0.0, accent);

    let pad = 24.0;
    let now = Local::now();
    let clock_str = model.locale.format_compact_clock(now);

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
        let tr = model.locale.strings();
        let top_y = 74.0;
        let row_h = 88.0;
        let gap = 12.0;
        let card_w = wf - pad * 2.0;

        for (idx, row) in rows.iter().enumerate() {
            let y = top_y + (idx as f32) * (row_h + gap);
            fill_rounded(&mut pm, pad, y, card_w, row_h, 8.0, panel);
            let bar_col = row.primary_pct.map_or(row.accent, |p| {
                threshold_color(p, row.accent, theme.yellow, theme.red)
            });
            fill_rounded(
                &mut pm,
                pad + 12.0,
                y + 14.0,
                5.0,
                row_h - 28.0,
                2.0,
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
                let fast_w = (measure_text(&fonts.bold, 12.5, tr.fast) + 18.0).max(52.0);
                fill_rounded(&mut pm, sub_x, y + 50.0, fast_w, 20.0, 5.0, row.accent);
                draw_centered_text(
                    &mut pm,
                    &fonts.bold,
                    12.5,
                    tr.fast,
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
                fill_rounded(&mut pm, meter_x, track_y, meter_w, track_h, 7.0, track);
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
            let right_w = 132.0;
            let right_x = pad + card_w - right_w - 14.0;
            let right_y = y + 14.0;
            let right_h = row_h - 28.0;
            fill_rounded(
                &mut pm,
                right_x,
                right_y,
                right_w,
                right_h,
                6.0,
                bg.lerp(panel, 0.35),
            );
            if let Some(ctx) = row.context_pct {
                let ctx_col = threshold_color(ctx, theme.green, theme.yellow, theme.red);
                let mut hdr_sz = 12.5;
                let hw = measure_text(&fonts.regular, hdr_sz, tr.context);
                if hw > right_w - 14.0 && hw > 1.0 {
                    hdr_sz = (hdr_sz * (right_w - 14.0) / hw).max(9.0);
                }
                draw_centered_text(
                    &mut pm,
                    &fonts.regular,
                    hdr_sz,
                    tr.context,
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
                let is_today = row.primary_pct.is_some() && !row.status_text.is_empty();
                let fallback = if is_today {
                    row.status_text.as_str()
                } else {
                    "—"
                };
                let pill_hdr = if is_today { tr.today } else { tr.context };
                let mut hdr_sz = 12.5;
                let hw = measure_text(&fonts.regular, hdr_sz, pill_hdr);
                if hw > right_w - 14.0 && hw > 1.0 {
                    hdr_sz = (hdr_sz * (right_w - 14.0) / hw).max(9.0);
                }
                draw_centered_text(
                    &mut pm,
                    &fonts.regular,
                    hdr_sz,
                    pill_hdr,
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
        track,
        fg,
        muted,
    } = ThemeSurface::from_theme(theme);
    let _ = track;
    let base_accent = model.page_accent.unwrap_or(theme.accent);
    let media_active = model.media.as_ref().filter(|m| m.has_media);
    let art_accent = media_active.and_then(|m| m.art.as_ref().and_then(|a| a.accent));
    let accent = art_accent.map_or(base_accent, |a| a.lerp(base_accent, 0.22));

    pm.fill(rgb_to_color(bg));
    fill_rounded(&mut pm, 0.0, 0.0, wf, 5.0, 0.0, accent);

    let pad = 24.0;
    let now = Local::now();
    let clock_str = model.locale.format_compact_clock(now);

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
        let tr = model.locale.strings();
        let time_str = now.format("%H:%M").to_string();
        draw_centered_text(&mut pm, &fonts.bold, 126.0, &time_str, wf * 0.5, 224.0, fg);
        let date_str = model.locale.format_long_date(now);
        draw_centered_text(
            &mut pm,
            &fonts.regular,
            24.0,
            &date_str,
            wf * 0.5,
            274.0,
            muted,
        );
        let pill_w = (measure_text(&fonts.regular, 15.5, tr.no_media) + 42.0).max(200.0);
        let pill_h = 32.0;
        let pill_x = (wf - pill_w) * 0.5;
        let pill_y = 308.0;
        fill_rounded(&mut pm, pill_x, pill_y, pill_w, pill_h, 6.0, panel);
        draw_centered_text(
            &mut pm,
            &fonts.regular,
            15.5,
            tr.no_media,
            wf * 0.5,
            pill_y + 21.0,
            muted,
        );
        return pm;
    };

    let tr = model.locale.strings();
    // Main Now Playing card subtly tinted with artwork accent (crisp Omarchy 8px radius)
    let card_x = pad;
    let card_y = 74.0;
    let card_w = wf - pad * 2.0;
    let card_h = (hf - card_y - 22.0).max(240.0);
    let card_bg = panel.lerp(accent, 0.05);
    fill_rounded(&mut pm, card_x, card_y, card_w, card_h, 8.0, card_bg);

    // Left: crisp 240×240 cover-cropped rounded album art
    let art_size = (card_h - 44.0).clamp(180.0, 244.0);
    let art_x = card_x + 22.0;
    let art_y = card_y + (card_h - art_size) * 0.5;
    let art_r = 8.0;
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

    let state_txt = if media.playing { tr.playing } else { tr.paused };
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
        tr.unknown_track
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
    let viz_max_h = 46.0;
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

/// Tall 720×384 Omarchy System & Focus HUD (Galleon 100 SD OLED):
/// Top dial pills, live Hyprland workspace strip, and a clean 2×2 functional grid
/// (CPU, Memory, Focus Timer, and Omarchy Nightlight / DND / RGB Style status).
fn render_tall_system_screen(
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
        track,
        fg,
        muted,
    } = ThemeSurface::from_theme(theme);
    let _ = track;
    let accent = model.page_accent.unwrap_or(theme.accent);
    let tr = model.locale.strings();

    pm.fill(rgb_to_color(bg));
    fill_rounded(&mut pm, 0.0, 0.0, wf, 5.0, 0.0, accent);

    let pad = 24.0;
    let now = Local::now();
    let clock_str = model.locale.format_compact_clock(now);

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
        return pm;
    }

    let sys = model.system.clone().unwrap_or_default();
    let full_w = wf - pad * 2.0;

    // 1. Live Hyprland workspace strip (y = 70..120)
    let ws_y = 70.0;
    let ws_h = 50.0;
    fill_rounded(&mut pm, pad, ws_y, full_w, ws_h, 8.0, panel);
    let ws_label_fit = truncate_text(&fonts.bold, 13.5, tr.workspaces, 165.0);
    draw_text(
        &mut pm,
        &fonts.bold,
        13.5,
        &ws_label_fit,
        pad + 16.0,
        ws_y + 30.0,
        muted,
    );

    let pills_x = pad + 190.0;
    let pills_w = full_w - 206.0;
    let count = 6usize;
    let ws_gap = 10.0;
    let pill_w = (pills_w - ws_gap * ((count - 1) as f32)) / count as f32;
    let ws_start = match sys.active_workspace {
        Some(active) if active > count as i32 => active - (count as i32) + 1,
        _ => 1,
    };
    for slot in 0..count {
        let ws_id = ws_start + slot as i32;
        let px = pills_x + (slot as f32) * (pill_w + ws_gap);
        let is_active = sys.active_workspace == Some(ws_id);
        let is_occ = sys.occupied_workspaces.contains(&ws_id);
        let pill_bg = if is_active { accent } else { track };
        fill_rounded(&mut pm, px, ws_y + 9.0, pill_w, ws_h - 18.0, 6.0, pill_bg);
        if is_occ && !is_active {
            stroke_rounded(
                &mut pm,
                (px, ws_y + 9.0, pill_w, ws_h - 18.0),
                6.0,
                accent.lerp(muted, 0.45),
                1.5,
            );
        }
        draw_centered_text(
            &mut pm,
            &fonts.bold,
            17.0,
            &ws_id.to_string(),
            px + pill_w * 0.5,
            ws_y + 31.5,
            if is_active {
                contrast_on(accent)
            } else if is_occ {
                fg
            } else {
                muted
            },
        );
    }

    // 2. Functional 2×2 telemetry grid (y = 132..362)
    let grid_y = 132.0;
    let gap = 12.0;
    let cell_w = (full_w - gap) * 0.5;
    let cell_h = ((hf - grid_y - 20.0 - gap) * 0.5).max(96.0);

    // Top-left: CPU
    let cpu_col = if sys.cpu_percent >= 85 {
        theme.red
    } else if sys.cpu_percent >= 60 {
        theme.yellow
    } else {
        accent
    };
    let cpu_right = sys.temp_c.map_or_else(String::new, |t| format!("{t}°C"));
    draw_sys_meter_card(
        &mut pm,
        pad,
        grid_y,
        cell_w,
        cell_h,
        tr.cpu,
        &format!("{}%", sys.cpu_percent),
        &cpu_right,
        f32::from(sys.cpu_percent) / 100.0,
        cpu_col,
        bg,
        panel,
        fg,
        muted,
        fonts,
    );

    // Top-right: Memory
    let mem_frac = if sys.mem_total_gib > 0.1 {
        (sys.mem_used_gib / sys.mem_total_gib).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mem_col = if mem_frac >= 0.88 {
        theme.red
    } else if mem_frac >= 0.72 {
        theme.yellow
    } else {
        theme.cyan
    };
    let mem_val = if sys.mem_total_gib > 0.1 {
        format!("{:.1} / {:.0}G", sys.mem_used_gib, sys.mem_total_gib)
    } else {
        "—".to_string()
    };
    let mem_pct_txt = format!("{}%", (mem_frac * 100.0).round() as u8);
    draw_sys_meter_card(
        &mut pm,
        pad + cell_w + gap,
        grid_y,
        cell_w,
        cell_h,
        tr.memory,
        &mem_val,
        &mem_pct_txt,
        mem_frac,
        mem_col,
        bg,
        panel,
        fg,
        muted,
        fonts,
    );

    // Bottom-left: Focus Timer
    let row2_y = grid_y + cell_h + gap;
    let mins = sys.focus_remaining_secs / 60;
    let secs = sys.focus_remaining_secs % 60;
    let focus_val = format!("{mins:02}:{secs:02}");
    let focus_frac = if sys.focus_total_secs > 0 {
        1.0 - (sys.focus_remaining_secs as f32 / sys.focus_total_secs as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let focus_col = if sys.focus_running {
        theme.green
    } else {
        accent
    };
    let focus_badge = if sys.focus_running {
        tr.running
    } else {
        tr.ready
    };
    draw_sys_meter_card(
        &mut pm,
        pad,
        row2_y,
        cell_w,
        cell_h,
        tr.focus_timer,
        &focus_val,
        focus_badge,
        if sys.focus_running { focus_frac } else { 0.0 },
        focus_col,
        bg,
        panel,
        fg,
        muted,
        fonts,
    );

    // Bottom-right: Omarchy Status (Nightlight / DND / RGB Style)
    let sx = pad + cell_w + gap;
    fill_rounded(&mut pm, sx, row2_y, cell_w, cell_h, 8.0, panel);
    let inner_x = sx + 16.0;
    let inner_w = cell_w - 32.0;
    let chip_gap = 8.0;
    let chip_w = (inner_w - chip_gap * 2.0) / 3.0;
    let chip_y = row2_y + 14.0;
    let chip_h = cell_h - 28.0;

    let style_val = if sys.rgb_style.is_empty() {
        "PALETTE".to_string()
    } else {
        sys.rgb_style.to_ascii_uppercase()
    };
    let chips = [
        (
            tr.nightlight,
            if sys.nightlight_on { tr.on } else { tr.off },
            sys.nightlight_on,
            theme.yellow,
        ),
        (
            tr.dnd,
            if sys.dnd_on { tr.on } else { tr.off },
            sys.dnd_on,
            theme.red,
        ),
        (tr.style, style_val.as_str(), true, accent),
    ];
    for (ci, (lbl, val, lit, col)) in chips.iter().enumerate() {
        let cx = inner_x + (ci as f32) * (chip_w + chip_gap);
        fill_rounded(&mut pm, cx, chip_y, chip_w, chip_h, 6.0, track);
        if *lit {
            fill_rounded(
                &mut pm,
                cx + 10.0,
                chip_y + 5.0,
                chip_w - 20.0,
                3.0,
                1.5,
                *col,
            );
        }
        let max_cw = chip_w - 10.0;
        let mut l_sz = 11.5;
        let lw = measure_text(&fonts.regular, l_sz, lbl);
        if lw > max_cw && lw > 1.0 {
            l_sz = (l_sz * max_cw / lw).max(8.5);
        }
        draw_centered_text(
            &mut pm,
            &fonts.regular,
            l_sz,
            lbl,
            cx + chip_w * 0.5,
            chip_y + 27.0,
            muted,
        );
        let mut v_sz = 15.5;
        let vw = measure_text(&fonts.bold, v_sz, val);
        if vw > max_cw && vw > 1.0 {
            v_sz = (v_sz * max_cw / vw).max(9.5);
        }
        draw_centered_text(
            &mut pm,
            &fonts.bold,
            v_sz,
            val,
            cx + chip_w * 0.5,
            chip_y + 54.0,
            if *lit { *col } else { muted },
        );
    }

    pm
}

#[allow(clippy::too_many_arguments)]
fn draw_sys_meter_card(
    pm: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    title: &str,
    value: &str,
    right_tag: &str,
    frac: f32,
    bar_col: Rgb,
    bg: Rgb,
    panel: Rgb,
    fg: Rgb,
    muted: Rgb,
    fonts: &FontSet,
) {
    fill_rounded(pm, x, y, w, h, 8.0, panel);
    fill_rounded(pm, x + 12.0, y + 14.0, 4.0, h - 28.0, 2.0, bar_col);
    let tx = x + 28.0;
    let right_x = x + w - 16.0;

    draw_text(pm, &fonts.bold, 13.5, title, tx, y + 29.0, muted);
    if !right_tag.is_empty() {
        let rw = measure_text(&fonts.bold, 13.5, right_tag);
        draw_text(
            pm,
            &fonts.bold,
            13.5,
            right_tag,
            right_x - rw,
            y + 29.0,
            bar_col,
        );
    }

    let val_fit = truncate_text(&fonts.bold, 28.0, value, w - 44.0);
    draw_text(pm, &fonts.bold, 28.0, &val_fit, tx, y + 66.0, fg);

    let bar_w = w - 44.0;
    let bar_y = y + h - 22.0;
    fill_rounded(pm, tx, bar_y, bar_w, 8.0, 4.0, bg.lerp(panel, 0.35));
    let f = frac.clamp(0.0, 1.0);
    if f > 0.01 {
        let fw = (bar_w * f).max(8.0);
        fill_rounded(pm, tx, bar_y, fw.min(bar_w), 8.0, 4.0, bar_col);
    }
}

fn truncate_text(font: &FontFace, size: f32, text: &str, max_w: f32) -> String {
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
    font: &FontFace,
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
    let tr = model.locale.strings();
    let (left_k, left_v, left_accent) = match model.dials.first() {
        Some(d) => (
            tr.localize_dial_title(&d.title),
            d.value.as_str(),
            d.accent.unwrap_or(accent),
        ),
        None => (tr.page_tag, model.page_name.as_str(), accent),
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
        let right_k = tr.localize_dial_title(&right.title);
        let is_muted = right.value.eq_ignore_ascii_case("Muted")
            || right.value == tr.muted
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
    let key_upper = key_label.to_uppercase();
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

    fill_rounded(pm, x, y, pill_w, h, 6.0, panel);
    fill_rounded(pm, x + 7.0, y + 7.0, 4.0, h - 14.0, 2.0, accent);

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
        track,
        fg,
        muted,
    } = ThemeSurface::from_theme(theme);
    let _ = track;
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
        let has_override = dial.accent.is_some();
        let card_bg = if has_override {
            panel.lerp(col_accent, 0.11)
        } else {
            panel
        };
        let border = if has_override {
            col_accent.lerp(panel, 0.25)
        } else if theme.mode == ThemeMode::Light {
            theme.muted.lerp(fg, 0.22)
        } else {
            theme.muted.lerp(panel, 0.45)
        };
        fill_rounded(&mut pm, x, 6.0, col_w, hf - 12.0, 7.0, card_bg);
        stroke_rounded(&mut pm, (x, 6.0, col_w, hf - 12.0), 7.0, border, 1.25);

        let inner_pad = 12.0;
        let inner_x = x + inner_pad;
        let inner_w = col_w - inner_pad * 2.0;

        // 1. Header row: optional right-aligned state/tap badge + left glyph & uppercase title
        let mut badge_reserved = 0.0;
        if let Some(badge) = dial.badge.as_deref()
            && !badge.is_empty()
        {
            let max_pill_w = inner_w * 0.48;
            let mut b_size = 10.5;
            let mut b_text = badge.to_string();
            let max_b_text = (max_pill_w - 10.0).max(16.0);
            let bw = measure_text(&fonts.bold, b_size, &b_text);
            if bw > max_b_text && bw > 1.0 {
                b_size = (b_size * max_b_text / bw).max(8.5);
                if measure_text(&fonts.bold, b_size, &b_text) > max_b_text {
                    b_text = truncate_text(&fonts.bold, b_size, &b_text, max_b_text);
                }
            }
            let final_bw = measure_text(&fonts.bold, b_size, &b_text);
            let pill_w = (final_bw + 11.0).min(max_pill_w);
            let pill_h = 17.0;
            let pill_x = x + col_w - inner_pad - pill_w;
            let pill_y = 13.0;
            let (pill_bg, pill_fg) = if has_override {
                (col_accent, contrast_on(col_accent))
            } else {
                (
                    track,
                    if theme.mode == ThemeMode::Light {
                        fg.lerp(muted, 0.25)
                    } else {
                        fg.lerp(muted, 0.30)
                    },
                )
            };
            fill_rounded(&mut pm, pill_x, pill_y, pill_w, pill_h, 4.0, pill_bg);
            draw_centered_text(
                &mut pm,
                &fonts.bold,
                b_size,
                &b_text,
                pill_x + pill_w * 0.5,
                pill_y + 12.0,
                pill_fg,
            );
            badge_reserved = pill_w + 6.0;
        }

        let title_x = if let Some(glyph) = dial.glyph {
            let glyph_col = if has_override {
                col_accent
            } else {
                fg.lerp(col_accent, 0.50)
            };
            draw_tile_glyph(&mut pm, glyph, inner_x + 7.5, 21.5, 14.5, glyph_col);
            inner_x + 20.0
        } else {
            inner_x
        };

        let title_str = dial.title.to_uppercase();
        let title_max_w = (inner_w - (title_x - inner_x) - badge_reserved).max(20.0);
        let mut t_size = 11.5;
        let tw = measure_text(&fonts.bold, t_size, &title_str);
        let title_draw = if tw > title_max_w && tw > 1.0 {
            t_size = (t_size * title_max_w / tw).max(9.0);
            if measure_text(&fonts.bold, t_size, &title_str) > title_max_w {
                truncate_text(&fonts.bold, t_size, &title_str, title_max_w)
            } else {
                title_str
            }
        } else {
            title_str
        };
        draw_text(
            &mut pm,
            &fonts.bold,
            t_size,
            &title_draw,
            title_x,
            25.5,
            if has_override { col_accent } else { muted },
        );

        // 2. Hero live value (left-aligned to match Omarchy dashboard cards)
        let val_y = if dial.footer.is_some() { 57.5 } else { 63.0 };
        let mut v_size = 21.5;
        let vw = measure_text(&fonts.bold, v_size, &dial.value);
        let val_draw = if vw > inner_w && vw > 1.0 {
            v_size = (v_size * inner_w / vw).max(15.5);
            if measure_text(&fonts.bold, v_size, &dial.value) > inner_w {
                truncate_text(&fonts.bold, v_size, &dial.value, inner_w)
            } else {
                dial.value.clone()
            }
        } else {
            dial.value.clone()
        };
        let val_color = if dial.accent == Some(theme.red) {
            col_accent
        } else {
            fg
        };
        draw_text(
            &mut pm,
            &fonts.bold,
            v_size,
            &val_draw,
            inner_x,
            val_y,
            val_color,
        );

        // 3. Contextual functional footer (progress meter / page dots / live workspaces / hint)
        match &dial.footer {
            Some(DialFooter::Progress(frac)) => {
                let bar_y = hf - 21.0;
                let bar_h = 6.0;
                fill_rounded(&mut pm, inner_x, bar_y, inner_w, bar_h, 3.0, track);
                let f = frac.clamp(0.0, 1.0);
                if f > 0.01 {
                    let fw = (inner_w * f).max(bar_h);
                    fill_rounded(
                        &mut pm,
                        inner_x,
                        bar_y,
                        fw.min(inner_w),
                        bar_h,
                        3.0,
                        col_accent,
                    );
                }
            }
            Some(DialFooter::PageDots { active, total }) => {
                let n = (*total).clamp(1, 8);
                let dot_gap = 5.0;
                let seg_w = (inner_w - dot_gap * (n.saturating_sub(1) as f32)) / n as f32;
                let seg_y = hf - 20.0;
                let seg_h = 5.0;
                for idx in 0..n {
                    let sx = inner_x + (idx as f32) * (seg_w + dot_gap);
                    let col = if idx == *active { col_accent } else { track };
                    fill_rounded(&mut pm, sx, seg_y, seg_w, seg_h, 2.5, col);
                }
            }
            Some(DialFooter::Workspaces { active, occupied }) => {
                let count = 6usize;
                let ws_gap = 4.0;
                let pill_w = (inner_w - ws_gap * (count as f32 - 1.0)) / count as f32;
                let pill_y = hf - 29.0;
                let pill_h = 16.5;
                let ws_start = match *active {
                    Some(a) if a > count as i32 => a - (count as i32) + 1,
                    _ => 1,
                };
                for slot in 0..count {
                    let ws_id = ws_start + slot as i32;
                    let px = inner_x + (slot as f32) * (pill_w + ws_gap);
                    let is_active = *active == Some(ws_id);
                    let is_occ = occupied.contains(&ws_id);
                    let pill_bg = if is_active {
                        col_accent
                    } else if is_occ {
                        track
                    } else {
                        bg.lerp(card_bg, 0.42)
                    };
                    fill_rounded(&mut pm, px, pill_y, pill_w, pill_h, 3.5, pill_bg);
                    if is_occ && !is_active {
                        stroke_rounded(
                            &mut pm,
                            (px, pill_y, pill_w, pill_h),
                            3.5,
                            col_accent.lerp(muted, 0.45),
                            1.0,
                        );
                    }
                    draw_centered_text(
                        &mut pm,
                        &fonts.bold,
                        10.5,
                        &ws_id.to_string(),
                        px + pill_w * 0.5,
                        pill_y + 12.0,
                        if is_active {
                            contrast_on(col_accent)
                        } else if is_occ {
                            fg
                        } else {
                            muted
                        },
                    );
                }
            }
            Some(DialFooter::Hint(text)) if !text.is_empty() => {
                let hint_draw = truncate_text(&fonts.regular, 11.5, text, inner_w);
                draw_text(
                    &mut pm,
                    &fonts.regular,
                    11.5,
                    &hint_draw,
                    inner_x,
                    hf - 15.5,
                    if theme.mode == ThemeMode::Light {
                        fg.lerp(muted, 0.35)
                    } else {
                        muted
                    },
                );
            }
            _ => {}
        }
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
        track,
        fg,
        muted,
    } = ThemeSurface::from_theme(theme);
    let _ = track;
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
        fill_rounded(&mut pm, x, 4.0, col_w, hf - 8.0, 8.0, panel);
        stroke_rounded(
            &mut pm,
            (x, 4.0, col_w, hf - 8.0),
            8.0,
            col_accent.lerp(panel, 0.35),
            1.25,
        );

        draw_centered_text(
            &mut pm,
            &fonts.bold,
            13.0,
            &row.name.to_uppercase(),
            x + col_w * 0.5,
            24.0,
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
    fill_rounded(&mut pm, x, 4.0, col_w, hf - 8.0, 8.0, panel);
    stroke_rounded(
        &mut pm,
        (x, 4.0, col_w, hf - 8.0),
        8.0,
        ctx_col.lerp(panel, 0.35),
        1.25,
    );
    draw_centered_text(
        &mut pm,
        &fonts.bold,
        13.0,
        if any_fast { "CTX · FAST" } else { "CONTEXT" },
        x + col_w * 0.5,
        24.0,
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
                glyph: None,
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

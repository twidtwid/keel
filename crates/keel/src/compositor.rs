use crate::ipc::{KeyEffect, PulseStyle};
use anyhow::{Result, bail};
use keel_bragi::{KeyZone, is_alpha_led, led_position, led_zone, resolve_key_led};
use keel_core::{OmarchyTheme, Rgb, RgbConfig, RgbMode, ThemeStyle};
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
enum OverlayKind {
    FullPulse {
        color: Rgb,
        style: PulseStyle,
        origin: (f32, f32),
        cycles: f32,
    },
    KeyHighlight {
        leds: Vec<usize>,
        color: Rgb,
        effect: KeyEffect,
    },
}

#[derive(Debug, Clone)]
struct TimedOverlay {
    started_at: Instant,
    duration: Duration,
    kind: OverlayKind,
}

impl TimedOverlay {
    fn is_expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started_at) >= self.duration
    }

    fn is_animated(&self) -> bool {
        match &self.kind {
            OverlayKind::FullPulse { .. } => true,
            OverlayKind::KeyHighlight { effect, .. } => *effect == KeyEffect::Pulse,
        }
    }

    fn remaining(&self, now: Instant) -> Duration {
        self.duration
            .saturating_sub(now.saturating_duration_since(self.started_at))
    }
}

/// Explicit render scheduling state owned by `RgbCompositor`.
/// Eliminates manual `rgb_dirty` bookkeeping across callers and avoids 30 fps frame
/// computation when all RGB devices are yielded or disconnected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RgbRenderState {
    /// Hardware matches compositor output; no animations are running.
    Idle,
    /// Visual state changed; flush immediately on the next event-loop turn.
    Dirty,
    /// Animated overlay active and at least one RGB device can accept frames.
    Animating { next_frame: Instant },
}

/// Layered RGB compositor:
///   1. Base layer (`Theme`, `Solid`, or `Onboard`)
///   2. Timed overlays (`FullPulse` with spatial 2D effects, `KeyHighlight`)
pub struct RgbCompositor {
    mode: RgbMode,
    style: ThemeStyle,
    brightness: u8,
    solid_color: Rgb,
    theme: OmarchyTheme,
    started_at: Instant,
    muted_indicator: bool,
    focus_indicator: bool,
    overlays: Vec<TimedOverlay>,
    render_state: RgbRenderState,
}

impl RgbCompositor {
    pub fn new(cfg: &RgbConfig, theme: OmarchyTheme) -> Self {
        let solid_color = Rgb::parse_spec(&cfg.color).unwrap_or(theme.accent);
        Self {
            mode: cfg.mode,
            style: cfg.style,
            brightness: cfg.brightness.min(100),
            solid_color,
            theme,
            started_at: Instant::now(),
            muted_indicator: false,
            focus_indicator: false,
            overlays: Vec::new(),
            render_state: RgbRenderState::Dirty,
        }
    }

    #[must_use]
    pub const fn mode(&self) -> RgbMode {
        self.mode
    }

    #[must_use]
    pub const fn style(&self) -> ThemeStyle {
        self.style
    }

    #[must_use]
    pub const fn brightness(&self) -> u8 {
        self.brightness
    }

    #[must_use]
    pub const fn solid_color(&self) -> Rgb {
        self.solid_color
    }

    #[must_use]
    pub const fn theme(&self) -> &OmarchyTheme {
        &self.theme
    }

    #[cfg(test)]
    #[must_use]
    pub const fn render_state(&self) -> RgbRenderState {
        self.render_state
    }

    #[must_use]
    pub fn should_flush(&self, now: Instant) -> bool {
        match self.render_state {
            RgbRenderState::Idle => false,
            RgbRenderState::Dirty => true,
            RgbRenderState::Animating { next_frame } => now >= next_frame,
        }
    }

    #[must_use]
    pub const fn next_frame_at(&self) -> Option<Instant> {
        match self.render_state {
            RgbRenderState::Animating { next_frame } => Some(next_frame),
            RgbRenderState::Idle | RgbRenderState::Dirty => None,
        }
    }

    pub fn mark_dirty(&mut self) {
        self.render_state = RgbRenderState::Dirty;
    }

    /// Record completion of an RGB flush. Only arms the 30 fps animation timer when an
    /// animated overlay is active AND at least one RGB device can currently accept frames.
    pub fn finish_flush(
        &mut self,
        started: Instant,
        frame_interval: Duration,
        devices_ready: bool,
    ) {
        self.render_state = if self.has_animation() && devices_ready {
            let target = started + frame_interval;
            RgbRenderState::Animating {
                next_frame: target.max(Instant::now()),
            }
        } else {
            RgbRenderState::Idle
        };
    }

    pub fn apply_config(&mut self, cfg: &RgbConfig) {
        self.mode = cfg.mode;
        self.style = cfg.style;
        self.brightness = cfg.brightness.min(100);
        if let Ok(c) = Rgb::parse_spec(&cfg.color) {
            self.solid_color = c;
        }
        self.render_state = RgbRenderState::Dirty;
    }

    /// Update theme and, if the palette actually changed while in `RgbMode::Theme`,
    /// launch a crisp 1.1s radial wave celebrating the new Omarchy theme.
    pub fn set_theme_animated(&mut self, theme: OmarchyTheme, led_count: usize, now: Instant) {
        let changed = theme.accent != self.theme.accent
            || theme.background != self.theme.background
            || theme.mode != self.theme.mode;
        self.theme = theme;
        if changed && self.mode == RgbMode::Theme {
            let _ = self.add_pulse(
                "accent",
                PulseStyle::Ripple,
                None,
                1.0,
                1.15,
                led_count,
                now,
            );
        }
        self.render_state = RgbRenderState::Dirty;
    }

    /// Switch RGB theme style (entering `RgbMode::Theme`) and return the active style.
    pub fn set_style(&mut self, style: ThemeStyle) -> ThemeStyle {
        self.mode = RgbMode::Theme;
        self.style = style;
        self.render_state = RgbRenderState::Dirty;
        style
    }

    /// Update subtle live hardware indicators on LampArray dial rings (muted / active focus).
    pub fn set_dial_indicators(&mut self, muted: bool, focus_active: bool) {
        if self.muted_indicator != muted || self.focus_indicator != focus_active {
            self.muted_indicator = muted;
            self.focus_indicator = focus_active;
            self.render_state = RgbRenderState::Dirty;
        }
    }

    pub fn set_mode(&mut self, mode: RgbMode) {
        self.mode = mode;
        self.render_state = RgbRenderState::Dirty;
    }

    pub fn set_solid(&mut self, color: Option<&str>) {
        if let Some(c) = color
            && let Ok(rgb) = self.theme.resolve_color(c)
        {
            self.solid_color = rgb;
        }
        self.mode = RgbMode::Solid;
        self.render_state = RgbRenderState::Dirty;
    }

    /// Atomically validate and apply an `RgbSet` request. If any parameter fails validation
    /// (e.g. invalid color or brightness > 100), zero compositor fields are mutated.
    /// Returns `Ok(true)` if `brightness` changed.
    pub fn apply_rgb_set(
        &mut self,
        mode: RgbMode,
        color: Option<&str>,
        style: Option<ThemeStyle>,
        brightness: Option<u8>,
    ) -> Result<bool> {
        let parsed_color = match color {
            Some(c) => Some(self.theme.resolve_color(c)?),
            None => None,
        };
        if let Some(b) = brightness
            && b > 100
        {
            bail!("brightness must be 0..=100");
        }

        let mut brightness_changed = false;
        if let Some(rgb) = parsed_color {
            self.solid_color = rgb;
        }
        if let Some(s) = style {
            self.style = s;
        }
        if let Some(b) = brightness {
            brightness_changed = b != self.brightness;
            self.brightness = b;
        }
        self.mode = mode;
        self.render_state = RgbRenderState::Dirty;
        Ok(brightness_changed)
    }

    /// Set absolute brightness (`0..=100`). Returns `Ok(true)` if changed.
    pub fn set_brightness(&mut self, value: u8) -> Result<bool> {
        if value > 100 {
            bail!("brightness must be 0..=100");
        }
        if value != self.brightness {
            self.brightness = value;
            self.render_state = RgbRenderState::Dirty;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Adjust brightness by `delta`, clamped to `0..=100`. Returns `true` if changed.
    pub fn adjust_brightness(&mut self, delta: i32) -> bool {
        let next = (i32::from(self.brightness) + delta).clamp(0, 100) as u8;
        if next != self.brightness {
            self.brightness = next;
            self.render_state = RgbRenderState::Dirty;
            true
        } else {
            false
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_pulse(
        &mut self,
        color_spec: &str,
        style: PulseStyle,
        origin_key: Option<&str>,
        cycles: f32,
        duration_secs: f32,
        led_count: usize,
        now: Instant,
    ) -> Result<()> {
        if !(0.2..=60.0).contains(&duration_secs) {
            bail!("pulse duration must be between 0.2 and 60 seconds");
        }
        if !(0.25..=20.0).contains(&cycles) {
            bail!("pulse cycles must be between 0.25 and 20");
        }
        let color = self.theme.resolve_color(color_spec)?;
        let origin = match origin_key {
            None | Some("center") => (0.45, 0.54),
            Some(k) => {
                let idx = resolve_key_led(k, led_count)?;
                led_position(idx, led_count)
            }
        };
        // Replace any existing full-board pulse so repeated presses restart cleanly.
        self.overlays
            .retain(|o| !matches!(o.kind, OverlayKind::FullPulse { .. }));
        self.overlays.push(TimedOverlay {
            started_at: now,
            duration: Duration::from_secs_f32(duration_secs),
            kind: OverlayKind::FullPulse {
                color,
                style,
                origin,
                cycles,
            },
        });
        self.render_state = RgbRenderState::Dirty;
        Ok(())
    }

    pub fn add_key_highlight(
        &mut self,
        keys: &[String],
        color_spec: &str,
        effect: KeyEffect,
        duration_secs: f32,
        led_count: usize,
        now: Instant,
    ) -> Result<Vec<usize>> {
        if keys.is_empty() {
            bail!("at least one key is required");
        }
        if !(0.1..=86_400.0).contains(&duration_secs) {
            bail!("key highlight duration must be between 0.1 and 86400 seconds");
        }
        let color = self.theme.resolve_color(color_spec)?;
        let mut leds = Vec::with_capacity(keys.len());
        for k in keys {
            leds.push(resolve_key_led(k, led_count)?);
        }
        self.overlays.push(TimedOverlay {
            started_at: now,
            duration: Duration::from_secs_f32(duration_secs),
            kind: OverlayKind::KeyHighlight {
                leds: leds.clone(),
                color,
                effect,
            },
        });
        self.render_state = RgbRenderState::Dirty;
        Ok(leds)
    }

    pub fn clear_overlays(&mut self) {
        self.overlays.clear();
        self.render_state = RgbRenderState::Dirty;
    }

    /// Prune expired overlays. Returns `true` if any overlay expired (marking compositor Dirty).
    pub fn prune_expired(&mut self, now: Instant) -> bool {
        let before = self.overlays.len();
        self.overlays.retain(|o| !o.is_expired(now));
        let changed = self.overlays.len() != before;
        if changed {
            self.render_state = RgbRenderState::Dirty;
        }
        changed
    }

    #[must_use]
    pub fn active_overlay_count(&self) -> usize {
        self.overlays.len()
    }

    #[must_use]
    pub fn needs_host_control(&self) -> bool {
        self.mode != RgbMode::Onboard || !self.overlays.is_empty()
    }

    #[must_use]
    pub fn has_animation(&self) -> bool {
        (self.mode == RgbMode::Theme && self.style == ThemeStyle::Aurora)
            || self.overlays.iter().any(TimedOverlay::is_animated)
    }

    #[must_use]
    pub fn next_expiry(&self, now: Instant) -> Option<Duration> {
        self.overlays.iter().map(|o| o.remaining(now)).min()
    }

    #[must_use]
    pub fn render_keyboard(&self, led_count: usize, now: Instant) -> Vec<Rgb> {
        let mut frame = vec![Rgb::BLACK; led_count];
        match self.mode {
            RgbMode::Theme => match self.style {
                ThemeStyle::Accent => {
                    let c = self
                        .theme
                        .keyboard_rgb
                        .map(Rgb::to_led)
                        .unwrap_or_else(|| self.theme.led_accent())
                        .scale_percent(self.brightness);
                    frame.fill(c);
                }
                ThemeStyle::Duotone => {
                    let base = self
                        .theme
                        .keyboard_base_color()
                        .scale_percent(self.brightness);
                    let accent = self.theme.led_accent().scale_percent(self.brightness);
                    for (idx, slot) in frame.iter_mut().enumerate() {
                        *slot = if is_alpha_led(idx) { base } else { accent };
                    }
                }
                ThemeStyle::Palette => {
                    let alpha_l = self.theme.led_alpha_left();
                    let alpha_r = self.theme.led_alpha_right();
                    let magenta = self.theme.led_magenta();
                    let accent = self.theme.led_accent();
                    let cyan = self.theme.led_cyan();
                    let red = self.theme.led_red();

                    for (idx, slot) in frame.iter_mut().enumerate() {
                        let (x, _) = led_position(idx, led_count);
                        let raw = match led_zone(idx) {
                            KeyZone::Alpha => {
                                let t = ((x - 0.08) / 0.72).clamp(0.0, 1.0);
                                alpha_l.lerp(alpha_r, t)
                            }
                            KeyZone::Modifier => magenta,
                            KeyZone::Escape => red,
                            KeyZone::Enter => cyan,
                            KeyZone::Function => {
                                if idx >= 0x46 {
                                    cyan
                                } else {
                                    accent
                                }
                            }
                            KeyZone::Navigation => cyan,
                            KeyZone::AccentBar => sample_tri_gradient(magenta, accent, cyan, x),
                        };
                        *slot = raw.scale_percent(self.brightness);
                    }
                }
                ThemeStyle::Gradient => {
                    let magenta = self.theme.led_magenta();
                    let accent = self.theme.led_accent();
                    let cyan = self.theme.led_cyan();
                    for (idx, slot) in frame.iter_mut().enumerate() {
                        let (x, _) = led_position(idx, led_count);
                        let grad = sample_tri_gradient(magenta, accent, cyan, x);
                        let toned = if is_alpha_led(idx) {
                            grad.scale(0.58)
                        } else {
                            grad
                        };
                        *slot = toned.scale_percent(self.brightness);
                    }
                }
                ThemeStyle::Focus => {
                    // Calm, low-distraction coding layout: quiet alphas, crisp accent anchors.
                    let dim_alpha = self.theme.keyboard_base_color().scale(0.36);
                    let dim_mod = self.theme.keyboard_base_color().scale(0.58);
                    let accent = self.theme.led_accent();
                    let cyan = self.theme.led_cyan();
                    let red = self.theme.led_red();
                    for (idx, slot) in frame.iter_mut().enumerate() {
                        let raw = match led_zone(idx) {
                            KeyZone::Alpha => dim_alpha,
                            KeyZone::Modifier => dim_mod,
                            KeyZone::Escape => red.scale(0.85),
                            KeyZone::Enter => accent,
                            KeyZone::Function => accent.scale(0.75),
                            KeyZone::Navigation => cyan.scale(0.82),
                            KeyZone::AccentBar => accent.scale(0.65),
                        };
                        *slot = raw.scale_percent(self.brightness);
                    }
                }
                ThemeStyle::Aurora => {
                    // Slow, meditative 0.12 Hz spatial drift across the active Omarchy theme palette.
                    let t_sec = now.saturating_duration_since(self.started_at).as_secs_f32();
                    let phase = t_sec * 0.12 * TAU;
                    let magenta = self.theme.led_magenta();
                    let accent = self.theme.led_accent();
                    let cyan = self.theme.led_cyan();
                    for (idx, slot) in frame.iter_mut().enumerate() {
                        let (x, y) = led_position(idx, led_count);
                        let wave = 0.5 + 0.5 * ((x * 2.2 + y * 1.1) * TAU * 0.45 - phase).sin();
                        let base = sample_tri_gradient(magenta, accent, cyan, wave);
                        let toned = if is_alpha_led(idx) {
                            base.scale(0.54)
                        } else {
                            base.scale(0.92)
                        };
                        *slot = toned.scale_percent(self.brightness);
                    }
                }
            },
            RgbMode::Solid => {
                let c = self.solid_color.to_led().scale_percent(self.brightness);
                frame.fill(c);
            }
            RgbMode::Onboard => {}
        }

        for overlay in &self.overlays {
            if overlay.is_expired(now) {
                continue;
            }
            let elapsed = now
                .saturating_duration_since(overlay.started_at)
                .as_secs_f32();
            let total = overlay.duration.as_secs_f32().max(0.001);
            let progress = (elapsed / total).clamp(0.0, 1.0);

            match &overlay.kind {
                OverlayKind::FullPulse {
                    color,
                    style,
                    origin,
                    cycles,
                } => {
                    let duck = pulse_base_duck(progress, *style);
                    let vivid = color.scale_percent(self.brightness);
                    let hot = color.lerp(Rgb::WHITE, 0.58).scale_percent(self.brightness);
                    let onboard_mode = self.mode == RgbMode::Onboard;
                    for (idx, slot) in frame.iter_mut().enumerate() {
                        let pos = led_position(idx, led_count);
                        let (energy, crest) = sample_pulse(*style, pos, *origin, progress, *cycles);
                        *slot = compose_pulse_pixel(
                            *slot,
                            vivid,
                            hot,
                            energy,
                            crest,
                            duck,
                            onboard_mode,
                        );
                    }
                }
                OverlayKind::KeyHighlight {
                    leds,
                    color,
                    effect,
                } => {
                    let intensity = match effect {
                        KeyEffect::Steady => 1.0,
                        KeyEffect::Pulse => {
                            let phase = (elapsed / 1.6) * TAU;
                            0.2 + 0.8 * 0.5 * (1.0 - phase.cos())
                        }
                    };
                    let c = color.scale(intensity).scale_percent(self.brightness);
                    for &idx in leds {
                        if let Some(slot) = frame.get_mut(idx) {
                            *slot = c;
                        }
                    }
                }
            }
        }

        frame
    }

    #[must_use]
    pub fn render_dial_rings(&self, led_count: usize, now: Instant) -> Vec<Rgb> {
        let mut frame = vec![Rgb::BLACK; led_count];
        match self.mode {
            RgbMode::Theme => match self.style {
                ThemeStyle::Palette | ThemeStyle::Gradient => {
                    let magenta = self.theme.led_magenta().scale_percent(self.brightness);
                    let accent = self.theme.led_accent().scale_percent(self.brightness);
                    let cyan = self.theme.led_cyan().scale_percent(self.brightness);
                    for (i, slot) in frame.iter_mut().enumerate() {
                        let t = if led_count <= 1 {
                            0.5
                        } else {
                            i as f32 / (led_count - 1) as f32
                        };
                        *slot = sample_tri_gradient(magenta, accent, cyan, t);
                    }
                }
                ThemeStyle::Duotone | ThemeStyle::Accent | ThemeStyle::Focus => {
                    let base = self.theme.led_accent().scale_percent(self.brightness);
                    frame.fill(base);
                }
                ThemeStyle::Aurora => {
                    let t_sec = now.saturating_duration_since(self.started_at).as_secs_f32();
                    let phase = t_sec * 0.12 * TAU;
                    let magenta = self.theme.led_magenta().scale_percent(self.brightness);
                    let accent = self.theme.led_accent().scale_percent(self.brightness);
                    let cyan = self.theme.led_cyan().scale_percent(self.brightness);
                    for (i, slot) in frame.iter_mut().enumerate() {
                        let wave = 0.5 + 0.5 * ((i as f32) * 0.9 - phase).sin();
                        *slot = sample_tri_gradient(magenta, accent, cyan, wave);
                    }
                }
            },
            RgbMode::Solid => {
                frame.fill(self.solid_color.to_led().scale_percent(self.brightness));
            }
            RgbMode::Onboard => {}
        }

        // Subtle live status accents on Galleon's two dial rings (Dial 0 = Focus, Dial 1 = Muted)
        if self.mode != RgbMode::Onboard {
            if self.focus_indicator
                && let Some(slot) = frame.first_mut()
            {
                *slot = self.theme.led_green().scale_percent(self.brightness);
            }
            if self.muted_indicator
                && let Some(slot) = frame.get_mut(1)
            {
                *slot = self.theme.led_red().scale_percent(self.brightness);
            }
        }

        for overlay in &self.overlays {
            if overlay.is_expired(now) {
                continue;
            }
            let elapsed = now
                .saturating_duration_since(overlay.started_at)
                .as_secs_f32();
            let total = overlay.duration.as_secs_f32().max(0.001);
            let progress = (elapsed / total).clamp(0.0, 1.0);

            if let OverlayKind::FullPulse {
                color,
                style,
                origin,
                cycles,
            } = &overlay.kind
            {
                let duck = pulse_base_duck(progress, *style);
                let vivid = color.scale_percent(self.brightness);
                let hot = color.lerp(Rgb::WHITE, 0.58).scale_percent(self.brightness);
                let onboard_mode = self.mode == RgbMode::Onboard;
                for (i, slot) in frame.iter_mut().enumerate() {
                    // Place dial rings just past the keyboard's right edge so traveling waves
                    // physically roll off the keys and flare across Dial 0 -> Dial 1!
                    let pos = (1.06 + i as f32 * 0.08, 0.28);
                    let (energy, crest) = sample_pulse(*style, pos, *origin, progress, *cycles);
                    *slot =
                        compose_pulse_pixel(*slot, vivid, hot, energy, crest, duck, onboard_mode);
                }
            }
        }

        frame
    }
}

fn sample_tri_gradient(left: Rgb, mid: Rgb, right: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.5 {
        left.lerp(mid, t * 2.0)
    } else {
        mid.lerp(right, (t - 0.5) * 2.0)
    }
}

/// Smoothly ducks the underlying theme layer during dramatic pulses so the wavefront pops
/// with high contrast, then restores it seamlessly at the end of the animation.
fn pulse_base_duck(progress: f32, style: PulseStyle) -> f32 {
    if style == PulseStyle::Breathe {
        return 1.0;
    }
    let fade_in = (progress / 0.08).clamp(0.0, 1.0);
    let fade_out = ((1.0 - progress) / 0.20).clamp(0.0, 1.0);
    let active = fade_in.min(fade_out);
    1.0 - 0.78 * active
}

/// Compute `(plasma_energy, white_hot_crest)` in `0.0..=1.0` for a point `pos` at normalized time `progress`.
fn sample_pulse(
    style: PulseStyle,
    pos: (f32, f32),
    origin: (f32, f32),
    progress: f32,
    cycles: f32,
) -> (f32, f32) {
    // Aspect-corrected radial distance so circular shockwaves look circular on a wide keyboard.
    let dx = (pos.0 - origin.0) * 1.18;
    let dy = (pos.1 - origin.1) * 0.68;
    let dist = (dx * dx + dy * dy).sqrt();

    match style {
        PulseStyle::Ripple => {
            // Two overlapping radial shockwaves (primary + snappy harmonic echo)
            let wave_count = (cycles.round() as usize).clamp(1, 6);
            let stagger = if wave_count > 1 {
                0.34 / (wave_count as f32 - 1.0)
            } else {
                0.0
            };
            let span = 1.0 - stagger * (wave_count.saturating_sub(1) as f32);

            let mut best_energy = 0.0f32;
            let mut best_crest = 0.0f32;
            for w in 0..wave_count {
                let start = w as f32 * stagger;
                let local = (progress - start) / span.max(0.2);
                if !(0.0..=1.0).contains(&local) {
                    continue;
                }
                let radius = local.powf(0.80) * 1.48;
                let env = (1.0 - local.powf(2.4)).clamp(0.0, 1.0);
                // White-hot narrow leading shock crest
                let crest_d = (dist - radius) / 0.075;
                let crest = (-crest_d * crest_d).exp() * env;
                // Rich saturated plasma band right behind the crest
                let body_d = (dist - (radius - 0.09)) / 0.16;
                let body = (-body_d * body_d).exp() * env;
                // Subtle center flash on launch (must negate AFTER squaring so it decays!)
                let ignition = (-((local / 0.14).powi(2))).exp() * (-(dist / 0.22).powi(2)).exp();

                best_energy = best_energy.max((body * 1.05 + ignition * 0.9).min(1.0));
                best_crest = best_crest.max((crest * 0.95 + ignition * 0.5).min(1.0));
            }
            (best_energy, best_crest)
        }
        PulseStyle::Sweep => {
            // High-energy neon scanner sweeping left -> right -> left across x in [-0.15..1.25]
            let phase = progress * cycles;
            let cycle_idx = phase.floor() as u32;
            let frac = phase.fract();
            let head_x = if cycle_idx.is_multiple_of(2) {
                -0.15 + frac * 1.40
            } else {
                1.25 - frac * 1.40
            };
            let dir = if cycle_idx.is_multiple_of(2) {
                1.0
            } else {
                -1.0
            };
            let signed = (pos.0 - head_x) * dir;
            let crest = (-(signed / 0.065).powi(2)).exp();
            // Longer luminous tail behind the scanner beam
            let tail = if signed <= 0.0 {
                (-((-signed) / 0.24).powi(2)).exp()
            } else {
                (-(signed / 0.08).powi(2)).exp()
            };
            let env = ((1.0 - progress) / 0.15).clamp(0.0, 1.0);
            ((tail * env).clamp(0.0, 1.0), (crest * env).clamp(0.0, 1.0))
        }
        PulseStyle::Heartbeat => {
            // Punchy lub-DUB double-thump radiating from center with snappy attack + warm decay
            let c_pos = (progress * cycles).fract();
            let beat1 = thump_envelope(c_pos, 0.06, 0.20) * (-(dist / 0.95).powi(2)).exp();
            let beat2 = thump_envelope(c_pos, 0.28, 0.34) * (-(dist / 1.35).powi(2)).exp();
            let energy = (beat1 * 0.85 + beat2 * 1.0).clamp(0.0, 1.0);
            let crest = (beat2.powf(2.2) * 0.8 + beat1.powf(2.5) * 0.5).clamp(0.0, 1.0);
            (energy, crest)
        }
        PulseStyle::Breathe => {
            let phase = progress * cycles * TAU;
            let wave = 0.5 * (1.0 - phase.cos());
            (wave, 0.0)
        }
    }
}

fn thump_envelope(t: f32, peak_at: f32, decay_width: f32) -> f32 {
    if t < peak_at {
        let u = (t / peak_at.max(0.001)).clamp(0.0, 1.0);
        u * u
    } else {
        let dt = (t - peak_at) / decay_width.max(0.01);
        (-dt * dt * 2.4).exp()
    }
}

fn compose_pulse_pixel(
    base: Rgb,
    vivid: Rgb,
    hot: Rgb,
    energy: f32,
    crest: f32,
    base_duck: f32,
    onboard_mode: bool,
) -> Rgb {
    let dimmed_base = if onboard_mode {
        Rgb::BLACK
    } else {
        base.scale(base_duck)
    };
    let with_plasma = dimmed_base.lerp(vivid, energy.clamp(0.0, 1.0));
    with_plasma.lerp(hot, (crest * 0.85).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_duotone_differentiates_alphas_and_accent_keys() {
        let cfg = RgbConfig {
            mode: RgbMode::Theme,
            style: ThemeStyle::Duotone,
            brightness: 100,
            ..RgbConfig::default()
        };
        let theme = OmarchyTheme::default();
        let comp = RgbCompositor::new(&cfg, theme.clone());
        let frame = comp.render_keyboard(146, Instant::now());
        assert_eq!(frame[0x04], theme.keyboard_base_color()); // 'A'
        assert_eq!(frame[0x3a], theme.led_accent()); // 'F1'
    }

    #[test]
    fn theme_palette_uses_multi_zone_tokyo_night_colors() {
        let cfg = RgbConfig {
            mode: RgbMode::Theme,
            style: ThemeStyle::Palette,
            brightness: 100,
            ..RgbConfig::default()
        };
        let theme = OmarchyTheme::default();
        let comp = RgbCompositor::new(&cfg, theme.clone());
        let frame = comp.render_keyboard(146, Instant::now());
        assert_eq!(frame[0x29], theme.led_red()); // Esc
        assert_eq!(frame[0x2b], theme.led_magenta()); // Tab (modifier)
        assert_eq!(frame[0x3a], theme.led_accent()); // F1
        assert_eq!(frame[0x52], theme.led_cyan()); // Up arrow (navigation)
        assert_ne!(frame[0x04], frame[0x2b]); // Alphas distinct from modifiers
        let dials = comp.render_dial_rings(2, Instant::now());
        assert_eq!(dials[0], theme.led_magenta());
        assert_eq!(dials[1], theme.led_cyan());
    }

    #[test]
    fn onboard_mode_claims_host_only_while_overlay_is_active() {
        let cfg = RgbConfig {
            mode: RgbMode::Onboard,
            brightness: 100,
            ..RgbConfig::default()
        };
        let mut comp = RgbCompositor::new(&cfg, OmarchyTheme::default());
        assert!(!comp.needs_host_control());

        let t0 = Instant::now();
        comp.add_pulse("green", PulseStyle::Breathe, None, 2.0, 2.0, 146, t0)
            .unwrap();
        assert!(comp.needs_host_control());
        assert!(comp.has_animation());

        let mid = comp.render_keyboard(146, t0 + Duration::from_millis(500));
        assert_eq!(mid[0], OmarchyTheme::default().green);

        assert!(comp.prune_expired(t0 + Duration::from_secs(3)));
        assert!(!comp.needs_host_control());
    }

    #[test]
    fn ripple_pulse_expands_radially_from_center_to_edges() {
        let cfg = RgbConfig {
            mode: RgbMode::Onboard,
            brightness: 100,
            ..RgbConfig::default()
        };
        let mut comp = RgbCompositor::new(&cfg, OmarchyTheme::default());
        let t0 = Instant::now();
        comp.add_pulse("green", PulseStyle::Ripple, None, 1.0, 2.0, 146, t0)
            .unwrap();

        // Early in the ripple, center key H (0x0b) is brighter than far-right Pause (0x48)
        let early = comp.render_keyboard(146, t0 + Duration::from_millis(120));
        assert!(early[0x0b].g > early[0x48].g);

        // Later in the ripple (~780ms), the wavefront crest reaches far-right Pause (0x48)
        // while center key H (0x0b) has cooled back down after ignition/wavefront pass.
        let late = comp.render_keyboard(146, t0 + Duration::from_millis(780));
        assert!(late[0x48].g > 120);
        assert!(late[0x0b].g < 40);
    }

    #[test]
    fn rejects_nan_pulse_parameters() {
        let cfg = RgbConfig::default();
        let mut comp = RgbCompositor::new(&cfg, OmarchyTheme::default());
        assert!(
            comp.add_pulse(
                "green",
                PulseStyle::Ripple,
                None,
                f32::NAN,
                2.0,
                146,
                Instant::now()
            )
            .is_err()
        );
        assert!(
            comp.add_pulse(
                "green",
                PulseStyle::Ripple,
                None,
                2.0,
                f32::NAN,
                146,
                Instant::now()
            )
            .is_err()
        );
    }

    #[test]
    fn apply_rgb_set_is_atomic_on_error_and_stops_animating_when_yielded() {
        let cfg = RgbConfig {
            mode: RgbMode::Theme,
            style: ThemeStyle::Palette,
            brightness: 80,
            ..RgbConfig::default()
        };
        let mut comp = RgbCompositor::new(&cfg, OmarchyTheme::default());
        let t0 = Instant::now();
        comp.finish_flush(t0, Duration::from_millis(33), true);
        assert_eq!(comp.render_state(), RgbRenderState::Idle);

        // Invalid brightness must NOT mutate mode, style, or solid_color, nor mark Dirty.
        assert!(
            comp.apply_rgb_set(
                RgbMode::Solid,
                Some("#ff0000"),
                Some(ThemeStyle::Accent),
                Some(150)
            )
            .is_err()
        );
        assert_eq!(comp.mode(), RgbMode::Theme);
        assert_eq!(comp.style(), ThemeStyle::Palette);
        assert_eq!(comp.brightness(), 80);
        assert_eq!(comp.render_state(), RgbRenderState::Idle);

        // Animated pulse must stay Idle (not 30fps spinning) when all RGB devices are yielded.
        comp.add_pulse("green", PulseStyle::Ripple, None, 2.0, 2.0, 146, t0)
            .unwrap();
        assert_eq!(comp.render_state(), RgbRenderState::Dirty);
        comp.finish_flush(t0, Duration::from_millis(33), false);
        assert_eq!(comp.render_state(), RgbRenderState::Idle);

        // When a device is ready, animation schedules next_frame.
        comp.finish_flush(t0, Duration::from_millis(33), true);
        assert!(matches!(
            comp.render_state(),
            RgbRenderState::Animating { .. }
        ));
    }
}

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Self = Self::new(0, 0, 0);
    pub const WHITE: Self = Self::new(255, 255, 255);
    pub const RED: Self = Self::new(255, 0, 0);
    pub const GREEN: Self = Self::new(0, 255, 0);
    pub const BLUE: Self = Self::new(0, 0, 255);

    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    #[must_use]
    pub fn scale(self, factor: f32) -> Self {
        let f = factor.clamp(0.0, 1.0);
        Self {
            r: (f32::from(self.r) * f).round().clamp(0.0, 255.0) as u8,
            g: (f32::from(self.g) * f).round().clamp(0.0, 255.0) as u8,
            b: (f32::from(self.b) * f).round().clamp(0.0, 255.0) as u8,
        }
    }

    #[must_use]
    pub fn scale_percent(self, percent: u8) -> Self {
        self.scale(f32::from(percent.min(100)) / 100.0)
    }

    #[must_use]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        Self {
            r: (f32::from(self.r) * inv + f32::from(other.r) * t).round() as u8,
            g: (f32::from(self.g) * inv + f32::from(other.g) * t).round() as u8,
            b: (f32::from(self.b) * inv + f32::from(other.b) * t).round() as u8,
        }
    }

    /// Convert an sRGB theme color into a perceptually calibrated linear-LED RGB value.
    ///
    /// Monitor hex codes (e.g. Tokyo Night `#7aa2f7` or `#bb9af7`) are encoded for ~2.2-gamma
    /// displays. Sending them raw to linear keyboard RGB LEDs washes out saturation into pale
    /// pastels. Applying a perceptual gamma curve while preserving the dominant channel's
    /// intensity keeps hardware LEDs deep, vivid, and faithful to the on-screen palette.
    #[must_use]
    pub fn to_led(self) -> Self {
        let max_c = self.r.max(self.g).max(self.b);
        if max_c == 0 {
            return Self::BLACK;
        }
        let rf = f32::from(self.r) / 255.0;
        let gf = f32::from(self.g) / 255.0;
        let bf = f32::from(self.b) / 255.0;

        let rl = rf.powf(2.4);
        let gl = gf.powf(2.4);
        let bl = bf.powf(2.4);

        let max_lin = rl.max(gl).max(bl).max(1e-6);
        let target = (f32::from(max_c) / 255.0).powf(1.2);
        let gain = target / max_lin;

        Self {
            r: (rl * gain * 255.0).round().clamp(0.0, 255.0) as u8,
            g: (gl * gain * 255.0).round().clamp(0.0, 255.0) as u8,
            b: (bl * gain * 255.0).round().clamp(0.0, 255.0) as u8,
        }
    }

    #[must_use]
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Parse `#rrggbb`, `rrggbb`, or a common color name.
    pub fn parse_spec(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        let lower = trimmed.to_ascii_lowercase();
        let named = match lower.as_str() {
            "black" | "off" => Some(Self::BLACK),
            "white" => Some(Self::WHITE),
            "red" => Some(Self::new(255, 40, 40)),
            "green" => Some(Self::new(0, 255, 0)),
            "blue" => Some(Self::new(40, 120, 255)),
            "cyan" => Some(Self::new(0, 220, 255)),
            "magenta" | "purple" => Some(Self::new(200, 80, 255)),
            "yellow" => Some(Self::new(255, 220, 0)),
            "orange" => Some(Self::new(255, 130, 0)),
            "amber" => Some(Self::new(255, 175, 0)),
            "pink" => Some(Self::new(255, 90, 170)),
            _ => None,
        };
        if let Some(rgb) = named {
            return Ok(rgb);
        }

        let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("invalid color '{input}': expected #rrggbb or a named color");
        }
        let r = u8::from_str_radix(&hex[0..2], 16).context("red channel")?;
        let g = u8::from_str_radix(&hex[2..4], 16).context("green channel")?;
        let b = u8::from_str_radix(&hex[4..6], 16).context("blue channel")?;
        Ok(Self { r, g, b })
    }
}

impl FromStr for Rgb {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse_spec(s)
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_named_colors() {
        assert_eq!(
            Rgb::parse_spec("#7aa2f7").unwrap(),
            Rgb::new(0x7a, 0xa2, 0xf7)
        );
        assert_eq!(Rgb::parse_spec("00FF00").unwrap(), Rgb::GREEN);
        assert_eq!(Rgb::parse_spec("green").unwrap(), Rgb::GREEN);
        assert_eq!(Rgb::parse_spec("off").unwrap(), Rgb::BLACK);
        assert!(Rgb::parse_spec("#xyz123").is_err());
        assert!(Rgb::parse_spec("#fff").is_err());
    }

    #[test]
    fn scales_and_lerps_cleanly() {
        assert_eq!(Rgb::new(200, 100, 50).scale(0.5), Rgb::new(100, 50, 25));
        assert_eq!(Rgb::BLACK.lerp(Rgb::WHITE, 0.5), Rgb::new(128, 128, 128));
    }

    #[test]
    fn to_led_deepens_pastel_srgb_without_losing_hue() {
        let tn_blue = Rgb::parse_spec("#7aa2f7").unwrap().to_led();
        assert!(tn_blue.b > 220);
        assert!(tn_blue.r < 60);
        assert!(tn_blue.g < 110);
        assert_eq!(Rgb::BLACK.to_led(), Rgb::BLACK);
    }
}

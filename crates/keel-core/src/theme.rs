use crate::Rgb;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    Dark,
    Light,
}

/// Live Omarchy color palette parsed from `~/.local/state/omarchy/current/theme/colors.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmarchyTheme {
    pub mode: ThemeMode,
    pub accent: Rgb,
    pub background: Rgb,
    pub foreground: Rgb,
    pub selection: Rgb,
    pub muted: Rgb,
    pub red: Rgb,
    pub green: Rgb,
    pub yellow: Rgb,
    pub orange: Rgb,
    pub blue: Rgb,
    pub cyan: Rgb,
    pub magenta: Rgb,
    /// Optional explicit keyboard RGB hint from Omarchy's sibling `keyboard.rgb` file.
    #[serde(default)]
    pub keyboard_rgb: Option<Rgb>,
    pub colors: BTreeMap<String, Rgb>,
}

impl Default for OmarchyTheme {
    fn default() -> Self {
        // Omarchy's documented fallback palette when no theme file exists.
        Self {
            mode: ThemeMode::Dark,
            accent: Rgb::new(0xFF, 0xD6, 0x0A),
            background: Rgb::new(0x1A, 0x1B, 0x26),
            foreground: Rgb::new(0xC0, 0xCA, 0xF5),
            selection: Rgb::new(0x29, 0x2E, 0x42),
            muted: Rgb::new(0x41, 0x48, 0x68),
            red: Rgb::new(0xF7, 0x76, 0x8E),
            green: Rgb::new(0x9E, 0xCE, 0x6A),
            yellow: Rgb::new(0xE0, 0xAF, 0x68),
            orange: Rgb::new(0xEB, 0x92, 0x7B),
            blue: Rgb::new(0x7A, 0xA2, 0xF7),
            cyan: Rgb::new(0x44, 0x9D, 0xAB),
            magenta: Rgb::new(0xAD, 0x8E, 0xE6),
            keyboard_rgb: None,
            colors: BTreeMap::new(),
        }
    }
}

impl OmarchyTheme {
    #[must_use]
    pub fn default_path() -> PathBuf {
        if let Ok(state) = std::env::var("XDG_STATE_HOME")
            && !state.is_empty()
        {
            return PathBuf::from(state).join("omarchy/current/theme/colors.toml");
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home).join(".local/state/omarchy/current/theme/colors.toml")
    }

    /// Load and parse an Omarchy `colors.toml` (and optional sibling `keyboard.rgb` hint).
    /// Accepts quoted values, bare values, and trailing `#` comments per Omarchy conventions.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read Omarchy theme at {}", path.display()))?;
        let mut theme = Self::parse(&raw);
        if let Some(dir) = path.parent()
            && let Ok(kb_raw) = fs::read_to_string(dir.join("keyboard.rgb"))
            && let Some(first) = kb_raw
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with('#'))
            && let Ok(rgb) = Rgb::parse_spec(first)
        {
            theme.keyboard_rgb = Some(rgb);
        }
        Ok(theme)
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let mut theme = Self::default();

        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let val = clean_toml_value(val);
            if val.is_empty() {
                continue;
            }

            if key == "mode" {
                theme.mode = if val.eq_ignore_ascii_case("light") {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                };
                continue;
            }

            if let Ok(rgb) = Rgb::parse_spec(&val) {
                match key.as_str() {
                    "accent" => theme.accent = rgb,
                    "background" => theme.background = rgb,
                    "foreground" => theme.foreground = rgb,
                    "selection" => theme.selection = rgb,
                    "muted" => theme.muted = rgb,
                    "red" => theme.red = rgb,
                    "green" => theme.green = rgb,
                    "yellow" => theme.yellow = rgb,
                    "orange" => theme.orange = rgb,
                    "blue" => theme.blue = rgb,
                    "cyan" => theme.cyan = rgb,
                    "magenta" => theme.magenta = rgb,
                    _ => {}
                }
                theme.colors.insert(key, rgb);
            }
        }

        theme
    }

    /// Choose a pleasant, readable alpha-key base LED color for this theme.
    ///
    /// Uses perceptual LED gamma calibration so dark themes glow in their true moody
    /// midnight tint instead of washing out to pale blue/white on linear keyboard LEDs.
    #[must_use]
    pub fn keyboard_base_color(&self) -> Rgb {
        match self.mode {
            ThemeMode::Dark => {
                // Blend dark background + muted + accent for a moody, legible base tone.
                let seed = self
                    .background
                    .lerp(self.muted, 0.45)
                    .lerp(self.accent, 0.30);
                seed.to_led().scale(0.55)
            }
            ThemeMode::Light => self.cyan.lerp(self.accent, 0.40).to_led().scale(0.65),
        }
    }

    /// Deep, moody left-side alpha base for the multi-zone `palette` style.
    #[must_use]
    pub fn led_alpha_left(&self) -> Rgb {
        match self.mode {
            ThemeMode::Dark => self
                .background
                .lerp(self.magenta, 0.34)
                .to_led()
                .scale(0.52),
            ThemeMode::Light => self.magenta.lerp(self.accent, 0.35).to_led().scale(0.55),
        }
    }

    /// Deep, moody right-side alpha base for the multi-zone `palette` style.
    #[must_use]
    pub fn led_alpha_right(&self) -> Rgb {
        match self.mode {
            ThemeMode::Dark => self.background.lerp(self.accent, 0.38).to_led().scale(0.55),
            ThemeMode::Light => self.accent.lerp(self.cyan, 0.35).to_led().scale(0.55),
        }
    }

    #[must_use]
    pub fn led_accent(&self) -> Rgb {
        self.accent.to_led()
    }

    #[must_use]
    pub fn led_magenta(&self) -> Rgb {
        self.colors
            .get("bright_magenta")
            .copied()
            .unwrap_or(self.magenta)
            .to_led()
    }

    #[must_use]
    pub fn led_cyan(&self) -> Rgb {
        self.colors
            .get("bright_cyan")
            .copied()
            .unwrap_or(self.cyan)
            .to_led()
    }

    #[must_use]
    pub fn led_red(&self) -> Rgb {
        self.colors
            .get("bright_red")
            .copied()
            .unwrap_or(self.red)
            .to_led()
    }

    #[must_use]
    pub fn led_green(&self) -> Rgb {
        self.colors
            .get("bright_green")
            .copied()
            .unwrap_or(self.green)
            .to_led()
    }

    pub fn resolve_color(&self, name_or_hex: &str) -> Result<Rgb> {
        let lower = name_or_hex.trim().to_ascii_lowercase();
        match lower.as_str() {
            "accent" => Ok(self.accent),
            "background" => Ok(self.background),
            "foreground" => Ok(self.foreground),
            "selection" => Ok(self.selection),
            "muted" => Ok(self.muted),
            "red" => Ok(self.red),
            "green" => Ok(self.green),
            "yellow" => Ok(self.yellow),
            "orange" => Ok(self.orange),
            "blue" => Ok(self.blue),
            "cyan" => Ok(self.cyan),
            "magenta" => Ok(self.magenta),
            _ => {
                if let Some(&rgb) = self.colors.get(&lower) {
                    return Ok(rgb);
                }
                Rgb::parse_spec(name_or_hex)
            }
        }
    }
}

fn clean_toml_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('"')
        && let Some(end) = rest.find('"')
    {
        return rest[..end].trim().to_string();
    }
    if let Some(rest) = trimmed.strip_prefix('\'')
        && let Some(end) = rest.find('\'')
    {
        return rest[..end].trim().to_string();
    }
    // Bare value (possibly starting with `#rrggbb`) followed by optional trailing `# comment`.
    if let Some(rest) = trimmed.strip_prefix('#') {
        let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        return format!("#{hex}");
    }
    trimmed.split('#').next().unwrap_or("").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_bare_and_commented_colors_toml() {
        let sample = r##"
            # Tokyo Night
            mode = "dark"
            accent = "#7aa2f7" # primary accent
            background = #1a1b26 # bare hex with comment
            foreground = '#a9b1d6'
            green = "#9ece6a"
            bright_foreground = "#c0caf5"
        "##;
        let t = OmarchyTheme::parse(sample);
        assert_eq!(t.mode, ThemeMode::Dark);
        assert_eq!(t.accent, Rgb::new(0x7a, 0xa2, 0xf7));
        assert_eq!(t.background, Rgb::new(0x1a, 0x1b, 0x26));
        assert_eq!(t.foreground, Rgb::new(0xa9, 0xb1, 0xd6));
        assert_eq!(t.green, Rgb::new(0x9e, 0xce, 0x6a));
        assert_eq!(t.resolve_color("accent").unwrap(), t.accent);
        assert_eq!(
            t.resolve_color("bright_foreground").unwrap(),
            Rgb::new(0xc0, 0xca, 0xf5)
        );
    }

    #[test]
    fn handles_light_mode() {
        let t = OmarchyTheme::parse("mode = \"light\"\naccent = \"#1e66f5\"\n");
        assert_eq!(t.mode, ThemeMode::Light);
        assert_eq!(t.accent, Rgb::new(0x1e, 0x66, 0xf5));
    }
}

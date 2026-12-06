use anyhow::{Result, bail};

/// Resolve a human-readable key name (QWERTY physical position) or explicit LED index
/// (`led:58`, `0x3a`) to a Bragi 146-LED index.
///
/// On Corsair Galleon 100 SD, main key LEDs follow standard USB HID Keyboard/Keypad
/// Usage IDs (0x04 = A .. 0x52 = Up Arrow).
pub fn resolve_key_led(name: &str, led_count: usize) -> Result<usize> {
    let trimmed = name.trim();
    if let Some(raw) = trimmed
        .get(..4)
        .filter(|p| p.eq_ignore_ascii_case("led:"))
        .map(|_| &trimmed[4..])
    {
        let idx = parse_usize(raw)?;
        return check_bounds(idx, led_count, name);
    }
    if trimmed.starts_with("0x") || trimmed.starts_with("0X") {
        let idx = usize::from_str_radix(&trimmed[2..], 16)
            .map_err(|_| anyhow::anyhow!("invalid hex LED index '{name}'"))?;
        return check_bounds(idx, led_count, name);
    }

    let key = trimmed.to_ascii_lowercase().replace([' ', '_', '-'], "");
    let idx: Option<usize> = match key.as_str() {
        "a" => Some(0x04),
        "b" => Some(0x05),
        "c" => Some(0x06),
        "d" => Some(0x07),
        "e" => Some(0x08),
        "f" => Some(0x09),
        "g" => Some(0x0a),
        "h" => Some(0x0b),
        "i" => Some(0x0c),
        "j" => Some(0x0d),
        "k" => Some(0x0e),
        "l" => Some(0x0f),
        "m" => Some(0x10),
        "n" => Some(0x11),
        "o" => Some(0x12),
        "p" => Some(0x13),
        "q" => Some(0x14),
        "r" => Some(0x15),
        "s" => Some(0x16),
        "t" => Some(0x17),
        "u" => Some(0x18),
        "v" => Some(0x19),
        "w" => Some(0x1a),
        "x" => Some(0x1b),
        "y" => Some(0x1c),
        "z" => Some(0x1d),
        "1" => Some(0x1e),
        "2" => Some(0x1f),
        "3" => Some(0x20),
        "4" => Some(0x21),
        "5" => Some(0x22),
        "6" => Some(0x23),
        "7" => Some(0x24),
        "8" => Some(0x25),
        "9" => Some(0x26),
        "0" => Some(0x27),
        "enter" | "return" => Some(0x28),
        "esc" | "escape" => Some(0x29),
        "backspace" | "bksp" => Some(0x2a),
        "tab" => Some(0x2b),
        "space" | "spacebar" => Some(0x2c),
        "minus" | "-" => Some(0x2d),
        "equal" | "equals" | "=" => Some(0x2e),
        "leftbracket" | "lbracket" | "[" => Some(0x2f),
        "rightbracket" | "rbracket" | "]" => Some(0x30),
        "backslash" | "\\" => Some(0x31),
        "semicolon" | ";" => Some(0x33),
        "apostrophe" | "quote" | "'" => Some(0x34),
        "grave" | "tilde" | "`" => Some(0x35),
        "comma" | "," => Some(0x36),
        "period" | "dot" | "." => Some(0x37),
        "slash" | "/" => Some(0x38),
        "capslock" | "caps" => Some(0x39),
        "f1" => Some(0x3a),
        "f2" => Some(0x3b),
        "f3" => Some(0x3c),
        "f4" => Some(0x3d),
        "f5" => Some(0x3e),
        "f6" => Some(0x3f),
        "f7" => Some(0x40),
        "f8" => Some(0x41),
        "f9" => Some(0x42),
        "f10" => Some(0x43),
        "f11" => Some(0x44),
        "f12" => Some(0x45),
        "prtscn" | "printscreen" | "print" | "f13" => Some(0x46),
        "scrolllock" | "scrlk" | "f14" => Some(0x47),
        "pause" | "break" | "f15" => Some(0x48),
        "insert" | "ins" => Some(0x49),
        "home" => Some(0x4a),
        "pageup" | "pgup" => Some(0x4b),
        "delete" | "del" => Some(0x4c),
        "end" => Some(0x4d),
        "pagedown" | "pgdn" => Some(0x4e),
        "right" | "rightarrow" => Some(0x4f),
        "left" | "leftarrow" => Some(0x50),
        "down" | "downarrow" => Some(0x51),
        "up" | "uparrow" => Some(0x52),
        "lctrl" | "leftctrl" | "leftcontrol" => Some(0x69),
        "lshift" | "leftshift" => Some(0x6a),
        "lalt" | "leftalt" | "leftoption" => Some(0x6b),
        "lmeta" | "leftmeta" | "lwin" | "leftwin" | "leftsuper" | "leftcmd" => Some(0x6c),
        "rctrl" | "rightctrl" | "rightcontrol" => Some(0x6d),
        "rshift" | "rightshift" => Some(0x6e),
        "ralt" | "rightalt" | "rightoption" => Some(0x6f),
        "rmeta" | "rightmeta" | "rwin" | "rightwin" | "rightsuper" | "rightcmd" => Some(0x70),
        _ => None,
    };

    match idx {
        Some(i) => check_bounds(i, led_count, name),
        None => bail!(
            "unknown key '{name}' (use a key name like F1..F12, PrtScn, Esc, A..Z, or led:<index>)"
        ),
    }
}

/// Semantic keyboard zone for multi-color theme lighting (`ThemeStyle::Palette`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyZone {
    Alpha,
    Modifier,
    Escape,
    Enter,
    Function,
    Navigation,
    AccentBar,
}

/// Classify a Bragi LED index into its semantic keycap / lightbar zone.
#[must_use]
pub const fn led_zone(index: usize) -> KeyZone {
    match index {
        0x04..=0x27 | 0x2d..=0x38 => KeyZone::Alpha,
        0x29 => KeyZone::Escape,
        0x28 => KeyZone::Enter,
        0x2a | 0x2b | 0x2c | 0x39 | 0x68..=0x75 => KeyZone::Modifier,
        0x3a..=0x48 => KeyZone::Function,
        0x49..=0x52 => KeyZone::Navigation,
        _ => KeyZone::AccentBar,
    }
}

/// Returns `true` for main typing-block alphanumeric/punctuation LEDs (USB HID 0x04..=0x27,
/// 0x2d..=0x38), used by the `duotone` theme style to differentiate alphas from modifiers,
/// F-row, arrows, and the top lightbar.
#[must_use]
pub const fn is_alpha_led(index: usize) -> bool {
    matches!(led_zone(index), KeyZone::Alpha)
}

/// Normalized 2D `(x, y)` position in `[0.0..=1.0]` for a Bragi LED index on a standard
/// US ANSI keyboard layout (`x = 0.0` left edge, `x = 1.0` right edge; `y = 0.0` top edge,
/// `y = 1.0` bottom edge). Used for spatial lighting effects (radial ripples, sweeps).
#[must_use]
pub fn led_position(index: usize, led_count: usize) -> (f32, f32) {
    match index {
        // Row 0: Esc, F1-F12, PrtScn/ScrLk/Pause (y = 0.14)
        0x29 => (0.03, 0.14),                                       // Esc
        0x3a..=0x3d => (0.13 + (index - 0x3a) as f32 * 0.06, 0.14), // F1-F4
        0x3e..=0x41 => (0.40 + (index - 0x3e) as f32 * 0.06, 0.14), // F5-F8
        0x42..=0x45 => (0.67 + (index - 0x42) as f32 * 0.06, 0.14), // F9-F12
        0x46 => (0.90, 0.14),                                       // PrtScn / F13
        0x47 => (0.94, 0.14),                                       // ScrollLock
        0x48 => (0.98, 0.14),                                       // Pause

        // Row 1: ` 1..0 - = Backspace | Ins Home PgUp (y = 0.32)
        0x35 => (0.03, 0.32),                                       // `
        0x1e..=0x27 => (0.09 + (index - 0x1e) as f32 * 0.06, 0.32), // 1..0
        0x2d => (0.69, 0.32),                                       // -
        0x2e => (0.75, 0.32),                                       // =
        0x2a => (0.83, 0.32),                                       // Backspace
        0x49 => (0.90, 0.32),                                       // Insert
        0x4a => (0.94, 0.32),                                       // Home
        0x4b => (0.98, 0.32),                                       // PageUp

        // Row 2: Tab Q W E R T Y U I O P [ ] \ | Del End PgDn (y = 0.49)
        0x2b => (0.04, 0.49), // Tab
        0x14 => (0.11, 0.49), // Q
        0x1a => (0.17, 0.49), // W
        0x08 => (0.23, 0.49), // E
        0x15 => (0.29, 0.49), // R
        0x17 => (0.35, 0.49), // T
        0x1c => (0.41, 0.49), // Y
        0x18 => (0.47, 0.49), // U
        0x0c => (0.53, 0.49), // I
        0x12 => (0.59, 0.49), // O
        0x13 => (0.65, 0.49), // P
        0x2f => (0.71, 0.49), // [
        0x30 => (0.77, 0.49), // ]
        0x31 => (0.83, 0.49), // \
        0x4c => (0.90, 0.49), // Delete
        0x4d => (0.94, 0.49), // End
        0x4e => (0.98, 0.49), // PageDown

        // Row 3: Caps A S D F G H J K L ; ' Enter (y = 0.66)
        0x39 => (0.05, 0.66),  // CapsLock
        0x04 => (0.125, 0.66), // A
        0x16 => (0.185, 0.66), // S
        0x07 => (0.245, 0.66), // D
        0x09 => (0.305, 0.66), // F
        0x0a => (0.365, 0.66), // G
        0x0b => (0.425, 0.66), // H
        0x0d => (0.485, 0.66), // J
        0x0e => (0.545, 0.66), // K
        0x0f => (0.605, 0.66), // L
        0x33 => (0.665, 0.66), // ;
        0x34 => (0.725, 0.66), // '
        0x28 => (0.815, 0.66), // Enter

        // Row 4: Z X C V B N M , . / | Up (y = 0.82)
        0x1d => (0.155, 0.82), // Z
        0x1b => (0.215, 0.82), // X
        0x06 => (0.275, 0.82), // C
        0x19 => (0.335, 0.82), // V
        0x05 => (0.395, 0.82), // B
        0x11 => (0.455, 0.82), // N
        0x10 => (0.515, 0.82), // M
        0x36 => (0.575, 0.82), // ,
        0x37 => (0.635, 0.82), // .
        0x38 => (0.695, 0.82), // /
        0x52 => (0.94, 0.82),  // Up

        // Row 5: Space | Left Down Right (y = 0.96)
        0x2c => (0.41, 0.96), // Space
        0x50 => (0.90, 0.96), // Left
        0x51 => (0.94, 0.96), // Down
        0x4f => (0.98, 0.96), // Right

        // Modifier / edge / top-bar indices outside standard 0x04..=0x52:
        // Spread cleanly across the bottom/side edges & top lightbar so waves sweep smoothly.
        0x68..=0x75 => {
            // Bottom/side modifier cluster
            let t = (index - 0x68) as f32 / 13.0;
            (t * 0.84, 0.94)
        }
        other => {
            // Top lightbar & remaining edge indicators
            let span = led_count.saturating_sub(0x76).max(1) as f32;
            let t = ((other.saturating_sub(0x76)) as f32 / span).clamp(0.0, 1.0);
            (t, 0.03)
        }
    }
}

fn parse_usize(raw: &str) -> Result<usize> {
    let raw = raw.trim();
    if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        usize::from_str_radix(hex, 16).map_err(|_| anyhow::anyhow!("invalid hex index '{raw}'"))
    } else {
        raw.parse::<usize>()
            .map_err(|_| anyhow::anyhow!("invalid numeric LED index '{raw}'"))
    }
}

fn check_bounds(idx: usize, led_count: usize, name: &str) -> Result<usize> {
    if idx >= led_count {
        bail!("LED index {idx} for '{name}' is out of range (0..{led_count})");
    }
    Ok(idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_standard_keys_and_raw_indices() {
        assert_eq!(resolve_key_led("F1", 146).unwrap(), 0x3a);
        assert_eq!(resolve_key_led("PrtScn", 146).unwrap(), 0x46);
        assert_eq!(resolve_key_led("f13", 146).unwrap(), 0x46);
        assert_eq!(resolve_key_led("led:145", 146).unwrap(), 145);
        assert_eq!(resolve_key_led("0x3a", 146).unwrap(), 0x3a);
        assert!(resolve_key_led("led:146", 146).is_err());
        assert!(resolve_key_led("notakey", 146).is_err());
    }
}

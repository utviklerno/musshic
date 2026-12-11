//! Theme loading.
//!
//! `theme = "omarchy"` follows whichever theme Omarchy currently has applied,
//! by reading its `colors.toml`. A concrete name resolves against
//! `~/.config/musshic/themes/<name>.toml`, then Omarchy's user and stock theme
//! directories, so `theme = "catppuccin"` works without duplicating a palette.

use ratatui::style::Color;
use std::path::{Path, PathBuf};
use toml::Value;

#[derive(Debug, Clone)]
pub struct Theme {
    pub name: String,
    #[allow(dead_code)]
    pub light: bool,
    pub bg: Color,
    pub fg: Color,
    pub dim: Color,
    pub accent: Color,
    pub selection: Color,
    pub panel: Color,
    pub border: Color,
    pub error: Color,
    pub warn: Color,
    pub good: Color,
}

impl Default for Theme {
    fn default() -> Self {
        builtin_greyscale("greyscale")
    }
}

fn builtin_greyscale(name: &str) -> Theme {
    Theme {
        name: name.to_string(),
        light: false,
        bg: rgb("#0e0e0e"),
        fg: rgb("#e6e6e6"),
        dim: rgb("#8c8c8c"),
        accent: rgb("#ffffff"),
        selection: rgb("#2a2a2a"),
        panel: rgb("#181818"),
        border: rgb("#3d3d3d"),
        error: rgb("#ffffff"),
        warn: rgb("#d4d4d4"),
        good: rgb("#a3a3a3"),
    }
}

fn builtin_dark(name: &str) -> Theme {
    Theme {
        name: name.to_string(),
        light: false,
        bg: rgb("#101014"),
        fg: rgb("#d8dee9"),
        dim: rgb("#6c7086"),
        accent: rgb("#89b4fa"),
        selection: rgb("#313244"),
        panel: rgb("#1b1b22"),
        border: rgb("#45475a"),
        error: rgb("#f38ba8"),
        warn: rgb("#f9e2af"),
        good: rgb("#a6e3a1"),
    }
}

fn builtin_light(name: &str) -> Theme {
    Theme {
        name: name.to_string(),
        light: true,
        bg: rgb("#eff1f5"),
        fg: rgb("#4c4f69"),
        dim: rgb("#9ca0b0"),
        accent: rgb("#1e66f5"),
        selection: rgb("#ccd0da"),
        panel: rgb("#dce0e8"),
        border: rgb("#bcc0cc"),
        error: rgb("#d20f39"),
        warn: rgb("#df8e1d"),
        good: rgb("#40a02b"),
    }
}

pub fn rgb(hex: &str) -> Color {
    parse_hex(hex).unwrap_or(Color::Reset)
}

fn parse_hex(hex: &str) -> Option<Color> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some(Color::Rgb(r, g, b))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn state_theme_dir() -> Option<PathBuf> {
    let dir = home()?.join(".local/state/omarchy/current/theme");
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

fn legacy_current_theme_dir() -> Option<PathBuf> {
    let dir = home()?.join(".config/omarchy/current/theme");
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

fn current_theme_name() -> Option<String> {
    let path = home()?.join(".local/state/omarchy/current/theme.name");
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

impl Theme {
    pub fn load(name: &str) -> Theme {
        let name = name.trim();
        if name.eq_ignore_ascii_case("dark") {
            return builtin_dark("dark");
        }
        if name.eq_ignore_ascii_case("light") {
            return builtin_light("light");
        }
        if name.eq_ignore_ascii_case("omarchy") || name.eq_ignore_ascii_case("auto") {
            if let Some(theme) = load_omarchy() {
                return theme;
            }
            // macOS and other non-Omarchy systems have no Omarchy theme.
            // Stay neutral instead of imposing a coloured palette.
            return builtin_greyscale("greyscale");
        }
        if let Some(theme) = load_named(name) {
            return theme;
        }
        builtin_greyscale("greyscale")
    }
}

fn load_omarchy() -> Option<Theme> {
    let dir = state_theme_dir().or_else(legacy_current_theme_dir)?;
    let colors = dir.join("colors.toml");
    let text = std::fs::read_to_string(&colors).ok()?;
    let name = current_theme_name()
        .or_else(|| dir.file_name().map(|s| s.to_string_lossy().to_string()))
        .unwrap_or_else(|| "omarchy".into());
    from_colors(name, &text)
}

fn load_named(name: &str) -> Option<Theme> {
    let home = home()?;
    if name.starts_with('/') || name.starts_with('~') {
        let path = if let Some(rest) = name.strip_prefix("~/") {
            home.join(rest)
        } else {
            PathBuf::from(name)
        };
        return from_path(&path, name);
    }

    let candidates = [
        home.join(format!(".config/musshic/themes/{name}.toml")),
        home.join(format!(".config/omarchy/themes/{name}/colors.toml")),
        PathBuf::from(format!("/usr/share/omarchy/themes/{name}/colors.toml")),
    ];
    for path in candidates {
        if path.is_file() {
            return from_path(&path, name);
        }
    }
    None
}

fn from_path(path: &Path, name: &str) -> Option<Theme> {
    let text = std::fs::read_to_string(path).ok()?;
    let display = if name.starts_with('/') || name.starts_with('~') {
        path.file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| name.to_string())
    } else {
        name.to_string()
    };
    from_colors(display, &text)
}

fn from_colors(name: String, text: &str) -> Option<Theme> {
    let value: Value = toml::from_str(text).ok()?;
    let get = |key: &str| value.get(key).and_then(Value::as_str).and_then(parse_hex);

    let bg = get("background")?;
    let fg = get("foreground")?;
    let accent = get("accent").unwrap_or(fg);
    let mode_light = value
        .get("mode")
        .and_then(Value::as_str)
        .map(|m| m.eq_ignore_ascii_case("light"))
        .unwrap_or_else(|| luminance(bg) > 0.55);

    let panel = get("lighter_background").unwrap_or_else(|| blend(bg, fg, 0.06));
    let selection = get("selection").unwrap_or_else(|| blend(bg, fg, 0.16));
    let dim = get("dark_foreground")
        .or_else(|| get("muted"))
        .unwrap_or_else(|| blend(fg, bg, 0.45));
    let border = get("muted").unwrap_or(dim);

    let red = get("red").unwrap_or_else(|| rgb("#f38ba8"));
    let yellow = get("yellow").unwrap_or_else(|| rgb("#f9e2af"));
    let green = get("green").unwrap_or_else(|| rgb("#a6e3a1"));

    Some(Theme {
        name,
        light: mode_light,
        bg,
        fg,
        dim,
        accent,
        selection,
        panel,
        border,
        error: red,
        warn: yellow,
        good: green,
    })
}

pub fn luminance(color: Color) -> f32 {
    if let Color::Rgb(r, g, b) = color {
        (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
    } else {
        0.0
    }
}

pub fn blend(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    match (a, b) {
        (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => Color::Rgb(
            (r1 as f32 + (r2 as f32 - r1 as f32) * t).round() as u8,
            (g1 as f32 + (g2 as f32 - g1 as f32) * t).round() as u8,
            (b1 as f32 + (b2 as f32 - b1 as f32) * t).round() as u8,
        ),
        _ => a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greyscale_fallback_has_no_colour() {
        let theme = builtin_greyscale("greyscale");
        for color in [
            theme.bg,
            theme.fg,
            theme.dim,
            theme.accent,
            theme.selection,
            theme.panel,
            theme.border,
            theme.error,
            theme.warn,
            theme.good,
        ] {
            match color {
                Color::Rgb(r, g, b) => {
                    assert_eq!(r, g, "colour channel mismatch: {r} {g} {b}");
                    assert_eq!(g, b, "colour channel mismatch: {r} {g} {b}");
                }
                other => panic!("greyscale theme used non-RGB colour: {other:?}"),
            }
        }
    }
}


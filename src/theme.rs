//! Theme loading.
//!
//! `theme = "omarchy"` follows whichever theme Omarchy currently has applied,
//! by reading its `colors.toml`. A concrete name resolves against
//! `~/.config/musshic/themes/<name>.toml`, then Omarchy's user and stock theme
//! directories, so `theme = "catppuccin"` works without duplicating a palette.

use ratatui::style::Color;
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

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
    pub rainbow: bool,
}

impl Theme {
    /// True when the accent is green, such as Terminal Green or a green
    /// Omarchy theme.
    pub fn is_green(&self) -> bool {
        match self.accent {
            Color::Rgb(r, g, b) => g >= r.saturating_add(20) && g >= b.saturating_add(10),
            _ => false,
        }
    }

    pub fn header_bg(&self) -> Color {
        if self.is_green() {
            // Always base this on a near-black green so green Omarchy themes
            // with neutral backgrounds still get a dark green title bar.
            blend(rgb("#030803"), self.accent, 0.12)
        } else {
            rgb("#333333")
        }
    }

    pub fn header_fg(&self) -> Color {
        if self.is_green() {
            blend(self.fg, self.accent, 0.55)
        } else {
            Color::White
        }
    }

    pub fn track_text(&self) -> Color {
        if self.is_green() {
            blend(self.accent, self.bg, 0.15)
        } else {
            rgb("#dddddd")
        }
    }

    pub fn track_playing(&self) -> Color {
        if self.is_green() {
            blend(self.fg, self.accent, 0.60)
        } else {
            Color::White
        }
    }

    pub fn paren_color(&self) -> Color {
        if self.is_green() {
            blend(self.accent, self.bg, 0.35)
        } else {
            rgb("#777777")
        }
    }

    pub fn hint_text(&self) -> Color {
        if self.is_green() {
            blend(self.fg, self.accent, 0.60)
        } else {
            rgb("#eeeeee")
        }
    }

    /// Colour for a top help key badge. Rainbow themes cycle through pride
    /// colours; every other theme uses its accent.
    pub fn badge_color(&self, index: usize) -> Color {
        if self.rainbow {
            const RAINBOW: [&str; 6] = [
                "#ff3b5c", "#ff8c1a", "#ffd23f", "#3ddc84", "#3aa0ff", "#b45cff",
            ];
            rgb(RAINBOW[index % RAINBOW.len()])
        } else {
            self.accent
        }
    }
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
        rainbow: false,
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
        rainbow: false,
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
        rainbow: false,
    }
}

fn builtin_terminal_green(name: &str) -> Theme {
    Theme {
        name: name.to_string(),
        light: false,
        bg: rgb("#030803"),
        fg: rgb("#33ff66"),
        dim: rgb("#1e8a3a"),
        accent: rgb("#7dffa0"),
        selection: rgb("#0d2b14"),
        panel: rgb("#061008"),
        border: rgb("#145c28"),
        error: rgb("#b4ffc4"),
        warn: rgb("#66ff88"),
        good: rgb("#33cc55"),
        rainbow: false,
    }
}

fn builtin_super_pink(name: &str) -> Theme {
    Theme {
        name: name.to_string(),
        light: false,
        bg: rgb("#1a0713"),
        fg: rgb("#ffe3f1"),
        dim: rgb("#c56d99"),
        accent: rgb("#ff4fa3"),
        selection: rgb("#4d1234"),
        panel: rgb("#270a1b"),
        border: rgb("#8a2a5c"),
        error: rgb("#ff477e"),
        warn: rgb("#ffb3d9"),
        good: rgb("#ff8ac4"),
        rainbow: false,
    }
}

fn builtin_lgbt(name: &str) -> Theme {
    Theme {
        name: name.to_string(),
        light: false,
        bg: rgb("#120b1c"),
        fg: rgb("#fff4fb"),
        dim: rgb("#b596cf"),
        accent: rgb("#ff5ccf"),
        selection: rgb("#332056"),
        panel: rgb("#1c1230"),
        border: rgb("#6b46b8"),
        error: rgb("#ff4d5e"),
        warn: rgb("#ffd34e"),
        good: rgb("#4be07a"),
        rainbow: true,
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

fn config_home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    Some(home()?.join(".config"))
}

/// Directory for user-created themes, on the machine running the TUI.
pub fn themes_dir() -> Option<PathBuf> {
    Some(config_home()?.join("musshic/themes"))
}

/// Theme names from `~/.config/musshic/themes/*.toml|yaml|yml`.
pub fn custom_themes() -> Vec<String> {
    let Some(dir) = themes_dir() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            if !matches!(ext.as_str(), "toml" | "yaml" | "yml") {
                return None;
            }
            path.file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .filter(|name| !name.is_empty())
        })
        .collect();
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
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
        match name.to_ascii_lowercase().as_str() {
            "dark" => return builtin_dark("dark"),
            "light" => return builtin_light("light"),
            "greyscale" | "grayscale" | "grey" | "gray" => {
                return builtin_greyscale("greyscale")
            }
            "terminal-green" | "terminal green" | "green" => {
                return builtin_terminal_green("Terminal Green")
            }
            "super-pink" | "super pink" | "superpink" | "pink" | "hot-pink" => {
                return builtin_super_pink("Super Pink")
            }
            "lgbt" | "lgbtq" | "lgbtq+" | "pride" | "rainbow" => {
                return builtin_lgbt("LGBTQ+")
            }
            "omarchy" | "auto" | "system" => {
                if let Some(theme) = load_omarchy() {
                    return theme;
                }
                // macOS and other non-Omarchy systems have no Omarchy theme.
                // Stay neutral instead of imposing a coloured palette.
                return builtin_greyscale("greyscale");
            }
            _ => {}
        }
        if let Some(theme) = load_named(name) {
            return theme;
        }
        builtin_greyscale("greyscale")
    }
}

#[derive(Debug, Clone, Copy)]
enum ColorFormat {
    Toml,
    Yaml,
}

#[derive(Debug, Default, Deserialize)]
struct RawColors {
    #[serde(alias = "bg")]
    background: Option<String>,
    #[serde(alias = "fg", alias = "text")]
    foreground: Option<String>,
    accent: Option<String>,
    #[serde(alias = "panel")]
    lighter_background: Option<String>,
    selection: Option<String>,
    #[serde(alias = "dim")]
    dark_foreground: Option<String>,
    muted: Option<String>,
    border: Option<String>,
    mode: Option<String>,
    red: Option<String>,
    yellow: Option<String>,
    green: Option<String>,
    error: Option<String>,
    warn: Option<String>,
    good: Option<String>,
}

impl RawColors {
    fn into_theme(self, name: String) -> Option<Theme> {
        let parse = |value: &Option<String>| value.as_deref().and_then(parse_hex);
        let bg = parse(&self.background)?;
        let fg = parse(&self.foreground)?;
        let accent = parse(&self.accent).unwrap_or(fg);
        let mode_light = self
            .mode
            .as_deref()
            .map(|mode| mode.eq_ignore_ascii_case("light"))
            .unwrap_or_else(|| luminance(bg) > 0.55);

        let panel = parse(&self.lighter_background)
            .unwrap_or_else(|| blend(bg, fg, 0.06));
        let selection = parse(&self.selection).unwrap_or_else(|| blend(bg, fg, 0.16));
        let dim = parse(&self.dark_foreground)
            .or_else(|| parse(&self.muted))
            .unwrap_or_else(|| blend(fg, bg, 0.45));
        let border = parse(&self.border).or_else(|| parse(&self.muted)).unwrap_or(dim);

        let red = parse(&self.error)
            .or_else(|| parse(&self.red))
            .unwrap_or_else(|| rgb("#f38ba8"));
        let yellow = parse(&self.warn)
            .or_else(|| parse(&self.yellow))
            .unwrap_or_else(|| rgb("#f9e2af"));
        let green = parse(&self.good)
            .or_else(|| parse(&self.green))
            .unwrap_or_else(|| rgb("#a6e3a1"));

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
            rainbow: false,
        })
    }
}

fn load_omarchy() -> Option<Theme> {
    let dir = state_theme_dir().or_else(legacy_current_theme_dir)?;
    let colors = dir.join("colors.toml");
    let text = fs::read_to_string(&colors).ok()?;
    let name = current_theme_name()
        .or_else(|| dir.file_name().map(|s| s.to_string_lossy().to_string()))
        .unwrap_or_else(|| "omarchy".into());
    from_text(name, &text, ColorFormat::Toml)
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

    let mut candidates: Vec<(PathBuf, ColorFormat)> = Vec::new();
    if let Some(dir) = themes_dir() {
        candidates.push((dir.join(format!("{name}.toml")), ColorFormat::Toml));
        candidates.push((dir.join(format!("{name}.yaml")), ColorFormat::Yaml));
        candidates.push((dir.join(format!("{name}.yml")), ColorFormat::Yaml));
    }
    candidates.push((
        home.join(format!(".config/omarchy/themes/{name}/colors.toml")),
        ColorFormat::Toml,
    ));
    candidates.push((
        PathBuf::from(format!("/usr/share/omarchy/themes/{name}/colors.toml")),
        ColorFormat::Toml,
    ));
    for (path, format) in candidates {
        if path.is_file() {
            let text = fs::read_to_string(&path).ok()?;
            let display = if name.starts_with('/') || name.starts_with('~') {
                path.file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| name.to_string())
            } else {
                name.to_string()
            };
            return from_text(display, &text, format);
        }
    }
    None
}

fn from_path(path: &Path, name: &str) -> Option<Theme> {
    let text = fs::read_to_string(path).ok()?;
    let display = if name.starts_with('/') || name.starts_with('~') {
        path.file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| name.to_string())
    } else {
        name.to_string()
    };
    let format = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("yaml" | "yml") => ColorFormat::Yaml,
        _ => ColorFormat::Toml,
    };
    from_text(display, &text, format)
}

fn from_text(name: String, text: &str, format: ColorFormat) -> Option<Theme> {
    let raw: RawColors = match format {
        ColorFormat::Toml => toml::from_str(text).ok()?,
        ColorFormat::Yaml => serde_yaml::from_str(text).ok()?,
    };
    raw.into_theme(name)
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

    #[test]
    fn terminal_green_is_green() {
        let theme = builtin_terminal_green("Terminal Green");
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
                Color::Rgb(r, g, b) => assert!(
                    g >= r && g >= b,
                    "terminal green used a non-green colour: {r} {g} {b}"
                ),
                other => panic!("terminal green used non-RGB colour: {other:?}"),
            }
        }
    }

    #[test]
    fn pink_and_lgbt_themes_are_coloured() {
        let pink = Theme::load("super-pink");
        assert!(!pink.rainbow);
        assert_ne!(pink.accent, pink.bg);

        let lgbt = Theme::load("lgbt");
        assert!(lgbt.rainbow);
        assert_ne!(lgbt.badge_color(0), lgbt.badge_color(1));
        assert_eq!(lgbt.badge_color(0), lgbt.badge_color(6));
        assert_eq!(pink.badge_color(0), pink.accent);
    }

    #[test]
    fn green_theme_uses_green_chrome() {
        let green = builtin_terminal_green("Terminal Green");
        assert!(green.is_green());
        assert_ne!(green.header_bg(), rgb("#333333"));
        assert_ne!(green.track_text(), rgb("#dddddd"));
        assert_ne!(green.paren_color(), rgb("#777777"));

        let dark = builtin_dark("dark");
        assert!(!dark.is_green());
        assert_eq!(dark.header_bg(), rgb("#333333"));
    }

    #[test]
    fn loads_theme_files_from_toml_and_yaml() {
        let toml_text = r##"
            background = "#101010"
            foreground = "#e0e0e0"
            accent = "#ff0000"
            muted = "#808080"
        "##;
        let theme = from_text("toml-theme".into(), toml_text, ColorFormat::Toml).unwrap();
        assert_eq!(theme.bg, Color::Rgb(16, 16, 16));
        assert_eq!(theme.accent, Color::Rgb(255, 0, 0));
        assert_eq!(theme.dim, Color::Rgb(128, 128, 128));

        let yaml_text = r##"
            bg: "#101010"
            fg: "#e0e0e0"
            accent: "#00ff00"
            selection: "#303030"
        "##;
        let theme = from_text("yaml-theme".into(), yaml_text, ColorFormat::Yaml).unwrap();
        assert_eq!(theme.bg, Color::Rgb(16, 16, 16));
        assert_eq!(theme.accent, Color::Rgb(0, 255, 0));
        assert_eq!(theme.selection, Color::Rgb(0x30, 0x30, 0x30));
    }

    #[test]
    fn builtin_names_resolve_without_files() {
        assert_eq!(Theme::load("greyscale").name, "greyscale");
        assert_eq!(Theme::load("gray").name, "greyscale");
        assert_eq!(Theme::load("terminal-green").name, "Terminal Green");
        assert_eq!(Theme::load("super-pink").name, "Super Pink");
        assert_eq!(Theme::load("lgbt").name, "LGBTQ+");
        assert_eq!(Theme::load("dark").name, "dark");
        assert_eq!(Theme::load("light").name, "light");
    }

    #[test]
    fn from_path_reads_yaml_and_toml_files() {
        let dir = std::env::temp_dir().join(format!("musshic-theme-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();

        let yaml = dir.join("mine.yaml");
        fs::write(&yaml, "bg: \"#000000\"\nfg: \"#ffffff\"\naccent: \"#00ff00\"\n").unwrap();
        let theme = from_path(&yaml, "mine").unwrap();
        assert_eq!(theme.bg, Color::Rgb(0, 0, 0));
        assert_eq!(theme.accent, Color::Rgb(0, 255, 0));

        let toml_path = dir.join("other.toml");
        fs::write(
            &toml_path,
            "background = \"#ffffff\"\nforeground = \"#000000\"\n",
        )
        .unwrap();
        let theme = from_path(&toml_path, "other").unwrap();
        assert_eq!(theme.bg, Color::Rgb(255, 255, 255));
        assert_eq!(theme.fg, Color::Rgb(0, 0, 0));

        fs::remove_dir_all(&dir).ok();
    }
}


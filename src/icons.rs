//! Nerd Font detection and glyph selection.
//!
//! Terminals do not expose a reliable "does this glyph exist?" query, so we
//! infer support from the terminal's configured font and from installed
//! fonts. `ui.icons` or `MUSSHIC_ICONS` can always force a choice.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, Copy)]
pub struct Icons {
    pub nerd: bool,
    /// Filled heart used for favourites.
    pub heart: &'static str,
    /// Outlined heart used when a row is not a favourite.
    pub heart_off: &'static str,
    /// Icon followed by spacing, for folder rows. Nerd Font glyphs often draw
    /// wider than their advance, so the cell includes spare blank columns.
    pub folder_cell: &'static str,
    /// Icon followed by spacing, for track rows.
    pub track_cell: &'static str,
    /// Display width of both icon cells.
    pub cell_width: usize,
    pub play: &'static str,
    pub pause: &'static str,
    pub stop: &'static str,
    pub close: &'static str,
    pub search: &'static str,
    pub caret: &'static str,
}

impl Icons {
    /// Pick the icon set. `preference` is `auto`, `nerd` or `ascii`; the
    /// `MUSSHIC_ICONS` environment variable takes precedence.
    pub fn detect(preference: &str) -> Self {
        let mode = env::var("MUSSHIC_ICONS").unwrap_or_else(|_| preference.to_string());
        let nerd = match mode.trim().to_ascii_lowercase().as_str() {
            "nerd" | "nerd-font" | "nerdfont" | "on" | "true" | "1" => true,
            "ascii" | "plain" | "off" | "false" | "0" | "none" => false,
            _ => nerd_font_available(),
        };
        Self::new(nerd)
    }

    pub fn new(nerd: bool) -> Self {
        if nerd {
            Self {
                nerd,
                // Standard Unicode hearts rather than Nerd Font private-use
                // glyphs: they render in every terminal font, including the
                // fallback used when detection guesses wrong.
                heart: "\u{2665}",
                heart_off: "\u{2661}",
                folder_cell: "\u{ea83}  ",
                track_cell: "\u{f001}  ",
                cell_width: 3,
                play: "\u{f04b} ",
                pause: "\u{f04c} ",
                stop: "\u{f04d} ",
                close: "\u{f00d} ",
                search: "\u{f002} ",
                caret: "\u{f0da} ",
            }
        } else {
            Self {
                nerd,
                heart: "\u{2665}",
                heart_off: "\u{2661}",
                folder_cell: ">   ",
                track_cell: "-   ",
                cell_width: 4,
                play: "> ",
                pause: "| ",
                stop: "# ",
                close: "x ",
                search: "> ",
                caret: "> ",
            }
        }
    }

    pub fn label(&self) -> &'static str {
        if self.nerd {
            "Nerd Font"
        } else {
            "Plain"
        }
    }
}

fn nerd_font_available() -> bool {
    if let Ok(value) = env::var("MUSSHIC_NERD_FONT") {
        match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => return true,
            "0" | "false" | "no" | "off" => return false,
            _ => {}
        }
    }
    if let Some(is_nerd) = configured_font_is_nerd() {
        return is_nerd;
    }
    installed_nerd_font()
}

/// Read the active terminal's configured font families. Returns `None` when
/// the terminal or its config cannot be identified.
fn configured_fonts() -> Option<Vec<String>> {
    let term = env::var("TERM").unwrap_or_default();
    let program = env::var("TERM_PROGRAM").unwrap_or_default();
    let names = if program.eq_ignore_ascii_case("ghostty") {
        config_file(&["ghostty", "config"])
            // macOS builds keep their default config in Application Support.
            .or_else(|| app_support_file("com.mitchellh.ghostty/config"))
            .and_then(|path| read_fonts(&path, "font-family"))
    } else if term.contains("kitty") || program.eq_ignore_ascii_case("kitty") {
        config_file(&["kitty", "kitty.conf"])
            .and_then(|path| read_fonts(&path, "font_family"))
    } else if term.contains("alacritty") || program.eq_ignore_ascii_case("alacritty") {
        config_file(&["alacritty", "alacritty.toml"])
            .or_else(|| config_file(&["alacritty", "alacritty.yml"]))
            .and_then(|path| read_fonts(&path, "family"))
    } else if term.contains("wezterm") || program.eq_ignore_ascii_case("wezterm") {
        config_file(&["wezterm", "wezterm.lua"])
            .or_else(|| app_support_file("wezterm/wezterm.lua"))
            .and_then(|path| read_fonts(&path, "font"))
    } else if term == "foot" || term == "foot-extra" {
        config_file(&["foot", "foot.ini"]).and_then(|path| read_fonts(&path, "font"))
    } else {
        None
    }?;
    if names.is_empty() {
        return None;
    }
    Some(names)
}

fn configured_font_is_nerd() -> Option<bool> {
    configured_fonts().map(|names| names.iter().any(|name| is_nerd_font_name(name)))
}

/// True when the active terminal font is known to contain the Unicode 16
/// peak stems (U+1CE49–U+1CE4C). Adwaita Mono ships them; the common macOS
/// terminal fonts do not, so they would render as replacement boxes.
pub fn legacy_peak_glyphs_available() -> bool {
    configured_fonts()
        .map(|fonts| fonts_have_legacy_peak_glyphs(&fonts))
        .unwrap_or(false)
}

fn fonts_have_legacy_peak_glyphs(fonts: &[String]) -> bool {
    fonts.iter().any(|name| {
        let lower = name.to_ascii_lowercase();
        lower.contains("adwaita")
    })
}

fn config_file(parts: &[&str]) -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    let path = parts.iter().fold(base, |path, part| path.join(part));
    path.is_file().then_some(path)
}

/// macOS terminals that do not follow XDG store their config under
/// `~/Library/Application Support/<app>/`.
fn app_support_file(relative: &str) -> Option<PathBuf> {
    let home = env::var_os("HOME")?;
    let path = PathBuf::from(home)
        .join("Library/Application Support")
        .join(relative);
    path.is_file().then_some(path)
}

/// Extract quoted or trailing values for `key` from a simple config file.
/// This covers the flat key/value syntax used by Ghostty, kitty, Alacritty
/// and foot; WezTerm's `wezterm.font("Name")` calls are handled as well.
fn read_fonts(path: &PathBuf, key: &str) -> Option<Vec<String>> {
    let text = fs::read_to_string(path).ok()?;
    let mut fonts = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        let key_lower = key.to_ascii_lowercase();
        let matched = lower.starts_with(&key_lower)
            || lower.contains(&format!("{key_lower} ="))
            || lower.contains(&format!("{key_lower}="));
        if !matched {
            continue;
        }
        let value = line.split_once('=').map(|(_, value)| value).unwrap_or(line);
        let value = value.trim().trim_matches('"').trim();
        if value.is_empty() {
            continue;
        }
        for part in value.split(',') {
            let part = part.trim().trim_matches('"');
            let name = part
                .split([':', ';'])
                .next()
                .unwrap_or(part)
                .trim();
            if !name.is_empty() && name != "{" && name != "}" {
                fonts.push(name.to_string());
            }
        }
    }
    Some(fonts)
}

fn is_nerd_font_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("nerd") {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| token == "nf")
}

fn installed_nerd_font() -> bool {
    if fc_list_has_nerd_font() {
        return true;
    }
    scan_font_dirs()
}

fn fc_list_has_nerd_font() -> bool {
    for command in ["fc-list", "/usr/bin/fc-list", "/bin/fc-list"] {
        let Ok(output) = Command::new(command).arg(":family").output() else {
            continue;
        };
        if output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(is_nerd_font_name)
        {
            return true;
        }
    }
    false
}

fn scan_font_dirs() -> bool {
    let mut roots = vec![
        PathBuf::from("/usr/share/fonts"),
        PathBuf::from("/usr/local/share/fonts"),
        // macOS system and user font locations.
        PathBuf::from("/System/Library/Fonts"),
        PathBuf::from("/Library/Fonts"),
    ];
    if let Some(home) = env::var_os("HOME") {
        let home = PathBuf::from(home);
        roots.push(home.join(".fonts"));
        roots.push(home.join(".local/share/fonts"));
        roots.push(home.join("Library/Fonts"));
    }
    roots.iter().any(|root| scan_font_dir(root, 0))
}

fn scan_font_dir(dir: &PathBuf, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.contains("nerd") {
            return true;
        }
        if path.is_dir() && scan_font_dir(&path, depth + 1) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_nerd_font_families() {
        assert!(is_nerd_font_name("UbuntuMono Nerd Font"));
        assert!(is_nerd_font_name("JetBrainsMono NF"));
        assert!(is_nerd_font_name("Symbols Nerd Font Mono"));
        assert!(!is_nerd_font_name("Ubuntu Mono"));
        assert!(!is_nerd_font_name("DejaVu Sans"));
    }

    #[test]
    fn detects_fonts_with_the_legacy_peak_stems() {
        let adwaita = vec!["Adwaita Mono".to_string(), "monospace".to_string()];
        assert!(fonts_have_legacy_peak_glyphs(&adwaita));
        let jetbrains = vec!["JetBrains Mono".to_string()];
        assert!(!fonts_have_legacy_peak_glyphs(&jetbrains));
        assert!(!fonts_have_legacy_peak_glyphs(&[]));
    }

    #[test]
    fn plain_icons_avoid_private_use_glyphs() {
        let icons = Icons::new(false);
        for cell in [
            icons.heart,
            icons.heart_off,
            icons.folder_cell,
            icons.track_cell,
            icons.play,
            icons.pause,
            icons.stop,
            icons.close,
            icons.search,
            icons.caret,
        ] {
            assert!(cell.chars().all(|c| !is_private_use(c)));
        }
    }

    fn is_private_use(c: char) -> bool {
        let c = c as u32;
        (0xe000..=0xf8ff).contains(&c)
            || (0xf0000..=0xffffd).contains(&c)
            || (0x100000..=0x10fffd).contains(&c)
    }

    #[test]
    fn hearts_are_standard_unicode_in_both_modes() {
        for icons in [Icons::new(true), Icons::new(false)] {
            assert_eq!(icons.heart, "\u{2665}");
            assert_eq!(icons.heart_off, "\u{2661}");
        }
        let icons = Icons::new(true);
        assert_eq!(icons.folder_cell.chars().next(), Some('\u{ea83}'));
        assert_eq!(icons.track_cell.chars().next(), Some('\u{f001}'));
    }
}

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
    /// Filled heart followed by a space, for the left marker column.
    pub heart_cell: &'static str,
    /// Outlined heart followed by a space, for the left marker column.
    pub heart_cell_off: &'static str,
    /// Four-column icon cell for folders.
    pub folder_cell: &'static str,
    /// Four-column icon cell for tracks.
    pub track_cell: &'static str,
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
                heart: "\u{f004}",
                heart_off: "\u{eb05}",
                heart_cell: "\u{f004} ",
                heart_cell_off: "\u{eb05} ",
                folder_cell: "\u{ea83}   ",
                track_cell: "\u{ec1b}   ",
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
                heart_cell: "\u{2665} ",
                heart_cell_off: "\u{2661} ",
                folder_cell: "\u{25b8}   ",
                track_cell: "\u{1f3b5}  ",
                play: "\u{25b6} ",
                pause: "\u{23f8} ",
                stop: "\u{25a0} ",
                close: "\u{2715} ",
                search: "\u{25b8} ",
                caret: "\u{25b8} ",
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

/// Read the active terminal's font configuration. Returns `None` when the
/// terminal or its config cannot be identified.
fn configured_font_is_nerd() -> Option<bool> {
    let term = env::var("TERM").unwrap_or_default();
    let program = env::var("TERM_PROGRAM").unwrap_or_default();
    let names = if program.eq_ignore_ascii_case("ghostty") {
        config_file(&["ghostty", "config"])
            .and_then(|path| read_fonts(&path, "font-family"))
    } else if term.contains("kitty") || program.eq_ignore_ascii_case("kitty") {
        config_file(&["kitty", "kitty.conf"])
            .and_then(|path| read_fonts(&path, "font_family"))
    } else if program.eq_ignore_ascii_case("alacritty") {
        config_file(&["alacritty", "alacritty.toml"])
            .or_else(|| config_file(&["alacritty", "alacritty.yml"]))
            .and_then(|path| read_fonts(&path, "family"))
    } else if program.eq_ignore_ascii_case("wezterm") {
        config_file(&["wezterm", "wezterm.lua"])
            .and_then(|path| read_fonts(&path, "font"))
    } else if term == "foot" || term == "foot-extra" {
        config_file(&["foot", "foot.ini"]).and_then(|path| read_fonts(&path, "font"))
    } else {
        None
    }?;
    if names.is_empty() {
        return None;
    }
    Some(names.iter().any(|name| is_nerd_font_name(name)))
}

fn config_file(parts: &[&str]) -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    let path = parts.iter().fold(base, |path, part| path.join(part));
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
    let Ok(output) = Command::new("fc-list").arg(":family").output() else {
        return false;
    };
    output.status.success()
        && String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(is_nerd_font_name)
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
    fn plain_icons_avoid_private_use_glyphs() {
        let icons = Icons::new(false);
        for cell in [
            icons.heart,
            icons.heart_off,
            icons.heart_cell,
            icons.heart_cell_off,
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
    fn nerd_icons_use_the_private_use_area() {
        let icons = Icons::new(true);
        assert_eq!(icons.heart, "\u{f004}");
        assert_eq!(icons.heart_off, "\u{eb05}");
        assert_eq!(icons.folder_cell.chars().next(), Some('\u{ea83}'));
        assert_eq!(icons.track_cell.chars().next(), Some('\u{ec1b}'));
    }
}

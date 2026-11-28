//! Playlist helpers. The on-disk format is M3U, so playlists stay portable:
//! an exported playlist can be played with mpv/VLC on the server itself.

use std::path::Path;

pub fn render(tracks: &[String]) -> String {
    let mut out = String::from("#EXTM3U\n");
    for path in tracks {
        out.push_str("#EXTINF:-1,");
        out.push_str(&title_for(path));
        out.push('\n');
        out.push_str(path);
        out.push('\n');
    }
    out
}

pub fn parse(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        out.push(line.to_string());
    }
    out
}

pub fn title_for(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().replace('_', " "))
        .unwrap_or_else(|| path.replace('_', " "))
}

pub fn is_audio(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "mp3" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "wav" | "aiff" | "aif"
            | "wma" | "ape" | "mka" | "alac" | "mpc" | "wv"
    )
}

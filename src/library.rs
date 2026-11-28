//! Library index used by the filter view. Artist/album are derived from the
//! folder layout (Artist/Album/track), with multi-disc folders handled.
//! The index is cached per host + resource because walking a large SSH library
//! is the expensive part.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use crate::config;
use crate::playlist;
use crate::transport::WalkedFile;

#[derive(Debug, Clone)]
pub struct IndexedTrack {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub mtime: f64,
}

#[derive(Debug, Clone, Default)]
pub struct LibraryIndex {
    pub tracks: Vec<IndexedTrack>,
}

impl LibraryIndex {
    pub fn build(root: &str, files: Vec<WalkedFile>) -> Self {
        let mut tracks: Vec<IndexedTrack> = files
            .into_iter()
            .map(|file| {
                let (artist, album) = derive_artist_album(root, &file.path);
                IndexedTrack {
                    title: playlist::title_for(&file.path),
                    path: file.path,
                    artist,
                    album,
                    mtime: file.mtime,
                }
            })
            .collect();
        tracks.sort_by(|a, b| {
            a.artist
                .to_lowercase()
                .cmp(&b.artist.to_lowercase())
                .then_with(|| a.album.to_lowercase().cmp(&b.album.to_lowercase()))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        Self { tracks }
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }
}

fn clean(value: &str) -> String {
    let value = value.trim().replace('_', " ");
    let value = value.trim().to_string();
    if value.is_empty() {
        "Unknown".into()
    } else {
        value
    }
}

fn is_disc_dir(name: &str) -> bool {
    let lower = name.to_lowercase();
    let rest = ["disc", "disk", "cd", "dvd"]
        .iter()
        .find_map(|prefix| lower.strip_prefix(prefix))
        .or_else(|| lower.strip_prefix("disc "));
    match rest {
        Some(rest) => {
            let rest = rest.trim_start_matches([' ', '-', '_', '.']);
            !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
        }
        None => false,
    }
}

pub fn derive_artist_album(root: &str, path: &str) -> (String, String) {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let mut parts: Vec<&str> = relative
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    if !parts.is_empty() {
        // Drop the file name.
        parts.pop();
    }

    if parts.is_empty() {
        return ("Unknown Artist".into(), "Unknown Album".into());
    }
    if parts.len() == 1 {
        return ("Unknown Artist".into(), clean(parts[0]));
    }

    let mut album_index = parts.len() - 1;
    if is_disc_dir(parts[album_index]) && album_index >= 2 {
        album_index -= 1;
    }
    let album = clean(parts[album_index]);
    let artist = if album_index >= 1 {
        clean(parts[album_index - 1])
    } else {
        "Unknown Artist".into()
    };
    (artist, album)
}

/// Directory that represents the album for a track (skips disc folders).
pub fn album_dir(track_path: &str) -> String {
    let mut directory = std::path::Path::new(track_path).parent();
    if let Some(parent) = directory {
        if parent
            .file_name()
            .map(|name| is_disc_dir(&name.to_string_lossy()))
            .unwrap_or(false)
        {
            directory = parent.parent();
        }
    }
    directory
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|| track_path.to_string())
}

fn cache_file(label: &str, root: &str) -> Option<PathBuf> {
    let dir = config::cache_dir().ok()?;
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    let hash = hasher.finish();
    let safe: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    Some(dir.join(format!("index-{safe}-{hash:016x}.tsv")))
}

pub fn load_cache(label: &str, root: &str) -> Option<Vec<WalkedFile>> {
    let path = cache_file(label, root)?;
    let text = fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    let header = lines.next()?;
    if header != format!("#root\t{root}") {
        return None;
    }
    let mut files = Vec::new();
    for line in lines {
        let mut parts = line.splitn(3, '\t');
        let mtime = parts.next()?.parse::<f64>().ok()?;
        let size = parts.next()?.parse::<u64>().ok()?;
        let path = parts.next()?.to_string();
        if !path.is_empty() {
            files.push(WalkedFile { path, mtime, size });
        }
    }
    Some(files)
}

pub fn save_cache(label: &str, root: &str, files: &[WalkedFile]) {
    let path = match cache_file(label, root) {
        Some(path) => path,
        None => return,
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut text = format!("#root\t{root}\n");
    for file in files {
        text.push_str(&format!(
            "{:.3}\t{}\t{}\n",
            file.mtime, file.size, file.path
        ));
    }
    let tmp = path.with_extension("tsv.tmp");
    if fs::write(&tmp, text).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

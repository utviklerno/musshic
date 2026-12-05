//! Persistent tree index and fuzzy search for the F1 overlay.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use crate::config;
use crate::transport::TreeEntry;

const CACHE_VERSION: u32 = 1;

#[derive(Debug, Clone)]
pub struct SearchEntry {
    pub path: String,
    pub rel: String,
    pub name: String,
    pub is_dir: bool,
    pub mtime: f64,
}

#[derive(Debug, Clone)]
pub struct SearchIndex {
    pub root: String,
    pub entries: Vec<SearchEntry>,
}

impl SearchIndex {
    pub fn build(root: &str, tree: Vec<TreeEntry>) -> Self {
        let mut entries = Vec::with_capacity(tree.len());
        for item in tree {
            let rel = item
                .path
                .strip_prefix(root)
                .unwrap_or(&item.path)
                .trim_start_matches('/')
                .to_string();
            if rel.is_empty() {
                continue;
            }
            let name = rel
                .rsplit('/')
                .next()
                .unwrap_or(&rel)
                .to_string();
            entries.push(SearchEntry {
                path: item.path,
                rel,
                name,
                is_dir: item.is_dir,
                mtime: item.mtime,
            });
        }
        Self {
            root: root.to_string(),
            entries,
        }
    }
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
    Some(dir.join(format!("tree-{safe}-{hash:016x}.tsv")))
}

pub fn load_cache(label: &str, root: &str) -> Option<SearchIndex> {
    let path = cache_file(label, root)?;
    let text = fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    let header = lines.next()?;
    let expected = format!("#musshic-tree\t{CACHE_VERSION}\t{root}");
    if header != expected {
        return None;
    }
    let mut entries = Vec::new();
    for line in lines {
        let mut parts = line.splitn(3, '\t');
        let kind = parts.next()?;
        let mtime = parts.next()?.parse::<f64>().ok()?;
        let path = parts.next()?.to_string();
        if path.is_empty() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .trim_start_matches('/')
            .to_string();
        if rel.is_empty() {
            continue;
        }
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        entries.push(SearchEntry {
            path,
            rel,
            name,
            is_dir: kind == "d",
            mtime,
        });
    }
    Some(SearchIndex {
        root: root.to_string(),
        entries,
    })
}

pub fn save_cache(label: &str, index: &SearchIndex) {
    let path = match cache_file(label, &index.root) {
        Some(path) => path,
        None => return,
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut text = format!("#musshic-tree\t{CACHE_VERSION}\t{}\n", index.root);
    for entry in &index.entries {
        text.push_str(if entry.is_dir { "d" } else { "f" });
        text.push('\t');
        text.push_str(&format!("{:.3}\t{}\n", entry.mtime, entry.path));
    }
    let tmp = path.with_extension("tsv.tmp");
    if fs::write(&tmp, text).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

fn subsequence_score(query: &str, text: &str) -> Option<i32> {
    let mut position = 0;
    let mut previous: Option<usize> = None;
    let mut score = 0;
    for query_char in query.chars() {
        let rest = &text[position..];
        let found = rest.char_indices().find(|(_, c)| *c == query_char)?;
        let index = position + found.0;
        if previous == Some(index.saturating_sub(1)) {
            score += 12;
        } else {
            score += 2;
        }
        if index == 0
            || matches!(
                text[..index].chars().next_back(),
                Some('/' | ' ' | '-' | '_' | '.')
            )
        {
            score += 15;
        }
        previous = Some(index);
        position = index + query_char.len_utf8();
    }
    Some(80 + score)
}

fn score_token(token: &str, entry: &SearchEntry) -> Option<i32> {
    let name = entry.name.to_lowercase();
    let rel = entry.rel.to_lowercase();

    let mut score = if name == token {
        Some(1200)
    } else if name.starts_with(token) {
        Some(1000 - (name.len().saturating_sub(token.len())).min(100) as i32)
    } else if let Some(position) = name.find(token) {
        let boundary = position == 0
            || matches!(
                name[..position].chars().next_back(),
                Some(' ' | '-' | '_' | '.' | '/')
            );
        Some(800 + if boundary { 120 } else { 0 } - position.min(100) as i32)
    } else {
        // Loose subsequences are useful, but only within the entry's name.
        subsequence_score(token, &name)
    };

    // A contiguous path match helps, but scattered path letters are too noisy.
    if rel.contains(token) {
        score = Some(score.unwrap_or(0).max(250));
    }
    score
}

pub fn search(index: &SearchIndex, query: &str, limit: usize) -> Vec<usize> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect();
    let mut hits: Vec<(bool, bool, i32, String, usize)> = index
        .entries
        .iter()
        .enumerate()
        .filter_map(|(position, entry)| {
            let name = entry.name.to_lowercase();
            let rel = entry.rel.to_lowercase();
            let mut total = 0;
            for token in &tokens {
                total += score_token(token, entry)?;
            }
            if entry.is_dir {
                total += 25;
            }
            // "direct" means every token appears contiguously somewhere.
            // Direct matches always outrank loose fuzzy matches, so a real
            // "Everybody Hurts" track is not buried under fuzzy folders.
            let direct = tokens
                .iter()
                .all(|token| name.contains(token) || rel.contains(token));
            Some((direct, entry.is_dir, total, rel, position))
        })
        .collect();

    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)                       // direct matches first
            .then_with(|| b.1.cmp(&a.1))    // then folders before tracks
            .then_with(|| b.2.cmp(&a.2))    // then score
            .then_with(|| a.3.cmp(&b.3))
    });
    hits.truncate(limit);
    hits.into_iter().map(|(_, _, _, _, position)| position).collect()
}


#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, name: &str, is_dir: bool) -> SearchEntry {
        SearchEntry {
            path: path.into(),
            rel: path.into(),
            name: name.into(),
            is_dir,
            mtime: 0.0,
        }
    }

    #[test]
    fn strong_track_beats_weak_folder() {
        let root = "/music".to_string();
        let entries = vec![
            entry(
                "House Under Red Trees",
                "House Under Red Trees",
                true,
            ),
            entry(
                "REM/Everybody Hurts.mp3",
                "Everybody Hurts.mp3",
                false,
            ),
        ];
        let index = SearchIndex { root, entries };
        let results = search(&index, "hurts", 10);
        assert_eq!(results.first().copied(), Some(1), "track should win");
    }

    #[test]
    fn track_direct_beats_many_fuzzy_folders() {
        let root = "/music".to_string();
        let mut entries = Vec::new();
        for i in 0..100 {
            entries.push(entry(
                &format!("House Under Red Trees {i}"),
                &format!("House Under Red Trees {i}"),
                true,
            ));
        }
        entries.push(entry("REM/Everybody Hurts.mp3", "Everybody Hurts.mp3", false));
        let index = SearchIndex { root, entries };
        let results = search(&index, "hurts", 250);
        assert_eq!(results.first().copied(), Some(100), "direct track should be first");
    }

    #[test]
    fn exact_folder_still_comes_first() {
        let root = "/music".to_string();
        let entries = vec![
            entry("Hurts", "Hurts", true),
            entry("REM/Everybody Hurts.mp3", "Everybody Hurts.mp3", false),
        ];
        let index = SearchIndex { root, entries };
        let results = search(&index, "hurts", 10);
        assert_eq!(results.first().copied(), Some(0), "exact folder should win");
    }
}

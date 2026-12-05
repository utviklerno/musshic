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
    let mut best = if name == token {
        Some(1200)
    } else if name.starts_with(token) {
        Some(1000 - (name.len().saturating_sub(token.len())).min(100) as i32)
    } else if let Some(position) = name.find(token) {
        Some(800 - position.min(100) as i32)
    } else {
        subsequence_score(token, &name)
    };

    let rel_score = if rel.contains(token) {
        Some(300)
    } else {
        subsequence_score(token, &rel)
    };
    if let Some(score) = rel_score {
        best = Some(best.unwrap_or(0).max(score));
    }
    best
}

pub fn search(index: &SearchIndex, query: &str, limit: usize) -> Vec<usize> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect();
    let mut hits: Vec<(bool, i32, String, usize)> = index
        .entries
        .iter()
        .enumerate()
        .filter_map(|(position, entry)| {
            let mut total = 0;
            for token in &tokens {
                total += score_token(token, entry)?;
            }
            Some((entry.is_dir, total, entry.rel.to_lowercase(), position))
        })
        .collect();

    // Folders are always listed before tracks; within each group rank by score.
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    hits.truncate(limit);
    hits.into_iter().map(|(_, _, _, position)| position).collect()
}

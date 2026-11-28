//! Liked songs and albums, stored on the server so they follow the SSH login
//! between workstations.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LikedSong {
    pub path: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LikedAlbum {
    pub path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub artist: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Likes {
    #[serde(default)]
    pub songs: Vec<LikedSong>,
    #[serde(default)]
    pub albums: Vec<LikedAlbum>,
}

impl Likes {
    pub fn from_toml(text: &str) -> Result<Self> {
        toml::from_str(text).context("parsing liked.toml")
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn is_song_liked(&self, path: &str) -> bool {
        self.songs.iter().any(|song| song.path == path)
    }

    pub fn is_album_liked(&self, path: &str) -> bool {
        self.albums.iter().any(|album| album.path == path)
    }

    /// Returns false when the song was already liked.
    pub fn add_song(&mut self, song: LikedSong) -> bool {
        if self.is_song_liked(&song.path) {
            return false;
        }
        self.songs.insert(0, song);
        true
    }

    pub fn remove_song(&mut self, path: &str) -> bool {
        let before = self.songs.len();
        self.songs.retain(|song| song.path != path);
        self.songs.len() != before
    }

    /// Returns false when the album was already liked.
    pub fn add_album(&mut self, album: LikedAlbum) -> bool {
        if self.is_album_liked(&album.path) {
            return false;
        }
        self.albums.insert(0, album);
        true
    }

    pub fn remove_album(&mut self, path: &str) -> bool {
        let before = self.albums.len();
        self.albums.retain(|album| album.path != path);
        self.albums.len() != before
    }
}

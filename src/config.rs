use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub fn home_dir() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .context("HOME is not set")
}

fn base_dir(env: &str, fallback: &str) -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os(env) {
        if !dir.is_empty() {
            return Ok(PathBuf::from(dir));
        }
    }
    Ok(home_dir()?.join(fallback))
}

pub fn config_dir() -> Result<PathBuf> {
    Ok(base_dir("XDG_CONFIG_HOME", ".config")?.join("musshic"))
}

pub fn cache_dir() -> Result<PathBuf> {
    Ok(base_dir("XDG_CACHE_HOME", ".cache")?.join("musshic"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostConfig {
    pub name: String,
    /// `None` means the local machine; `Some(target)` is passed to `ssh`.
    #[serde(default)]
    pub target: Option<String>,
}

impl HostConfig {
    pub fn local() -> Self {
        Self {
            name: "local".into(),
            target: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalConfig {
    #[serde(default = "default_host_name")]
    pub default_host: String,
    #[serde(default)]
    pub hosts: Vec<HostConfig>,
}

fn default_host_name() -> String {
    "local".into()
}

impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            default_host: "local".into(),
            hosts: vec![HostConfig::local()],
        }
    }
}

pub fn local_config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("config.toml"))
}

pub fn load_local() -> Result<LocalConfig> {
    let path = local_config_path()?;
    if !path.exists() {
        let cfg = LocalConfig::default();
        save_local(&cfg)?;
        return Ok(cfg);
    }
    let text = fs::read_to_string(&path)
        .with_context(|| format!("reading {}", path.display()))?;
    let mut cfg: LocalConfig = toml::from_str(&text)
        .with_context(|| format!("parsing {}", path.display()))?;
    if cfg.hosts.is_empty() {
        cfg.hosts.push(HostConfig::local());
    }
    Ok(cfg)
}

pub fn save_local(cfg: &LocalConfig) -> Result<()> {
    let path = local_config_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = toml::to_string_pretty(cfg)?;
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceConfig {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryConfig {
    /// Named roots the player may browse. Empty means nothing is accessible.
    #[serde(default)]
    pub resources: Vec<ResourceConfig>,
    /// Name of the resource opened on startup / used as the default view.
    #[serde(default)]
    pub default: Option<String>,
}

impl LibraryConfig {
    pub fn default_index(&self) -> Option<usize> {
        if self.resources.is_empty() {
            return None;
        }
        if let Some(name) = &self.default {
            if let Some(index) = self
                .resources
                .iter()
                .position(|resource| resource.name.eq_ignore_ascii_case(name))
            {
                return Some(index);
            }
        }
        Some(0)
    }

    /// Normalise the stored default after add/remove operations.
    pub fn repair_default(&mut self) {
        if self.resources.is_empty() {
            self.default = None;
            return;
        }
        let valid = self
            .default
            .as_ref()
            .map(|name| {
                self.resources
                    .iter()
                    .any(|resource| resource.name.eq_ignore_ascii_case(name))
            })
            .unwrap_or(false);
        if !valid {
            self.default = Some(self.resources[0].name.clone());
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_visualizer")]
    pub visualizer: String,
    #[serde(default = "default_icons")]
    pub icons: String,
    /// Peak marker glyphs: `auto`, `legacy`, `blocks` or `off`.
    #[serde(default = "default_spectrum_peaks")]
    pub spectrum_peaks: String,
}

fn default_theme() -> String {
    "omarchy".into()
}

fn default_visualizer() -> String {
    "bars".into()
}

fn default_icons() -> String {
    "auto".into()
}

fn default_spectrum_peaks() -> String {
    "auto".into()
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            visualizer: default_visualizer(),
            icons: default_icons(),
            spectrum_peaks: default_spectrum_peaks(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackConfig {
    #[serde(default = "default_volume")]
    pub volume: f32,
}

fn default_volume() -> f32 {
    0.8
}

impl Default for PlaybackConfig {
    fn default() -> Self {
        Self {
            volume: default_volume(),
        }
    }
}

/// Lives at `~/.musshic/config.toml` on the connected host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub library: LibraryConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub playback: PlaybackConfig,
}

fn default_version() -> u32 {
    2
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            version: 1,
            library: LibraryConfig::default(),
            ui: UiConfig::default(),
            playback: PlaybackConfig::default(),
        }
    }
}

impl ServerConfig {
    pub fn from_toml(text: &str) -> Result<Self> {
        let mut cfg: ServerConfig = toml::from_str(text).context("parsing server config")?;
        cfg.library.repair_default();
        Ok(cfg)
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }
}

/// Resolve `--host` against the local registry. Unknown names are treated as
/// raw SSH targets, so `musshic alice@server` works without configuration.
pub fn resolve_host(local: &LocalConfig, arg: Option<&str>) -> HostConfig {
    if let Some(name) = arg {
        if let Some(host) = local.hosts.iter().find(|host| host.name == name) {
            return host.clone();
        }
        if name == "local" {
            return HostConfig::local();
        }
        return HostConfig {
            name: name.to_string(),
            target: Some(name.to_string()),
        };
    }
    if let Some(host) = local
        .hosts
        .iter()
        .find(|host| host.name == local.default_host)
    {
        return host.clone();
    }
    local
        .hosts
        .first()
        .cloned()
        .unwrap_or_else(HostConfig::local)
}

/// Trim a user-supplied path and drop trailing slashes (except for `/`).
pub fn normalize_path(path: &str) -> String {
    let mut path = path.trim().to_string();
    while path.len() > 1 && path.ends_with('/') {
        path.pop();
    }
    path
}

pub fn cache_file() -> Result<PathBuf> {
    Ok(cache_dir()?.join("durations.tsv"))
}

pub fn durations_path() -> Result<PathBuf> {
    cache_file()
}

pub fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

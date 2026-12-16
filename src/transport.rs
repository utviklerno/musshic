//! Transport layer: the local machine or a remote host reached over SSH.
//!
//! Remote hosts never need a package installed. On first connect a small POSIX
//! shell agent is written to `~/.musshic/agent.sh`, which owns listings, config
//! and playlist I/O with atomic writes and private permissions. Audio is
//! streamed separately by piping ffmpeg's raw PCM output over the same SSH
//! connection.

use anyhow::{bail, Context, Result};
use base64::Engine;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::{self, HostConfig};

const AGENT: &str = include_str!("agent.sh");
const AGENT_VERSION: &str = "6";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    Dir,
    File,
    Missing,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    #[allow(dead_code)]
    pub size: u64,
    #[allow(dead_code)]
    pub mtime: u64,
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct TreeEntry {
    pub path: String,
    pub is_dir: bool,
    pub mtime: f64,
}

#[derive(Debug, Clone, Default)]
pub struct TrackInfo {
    pub path: String,
    pub format: String,
    pub codec: String,
    pub duration: Option<f64>,
    pub bit_rate: Option<u64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub channel_layout: String,
    pub bit_depth: Option<u32>,
    pub size: Option<u64>,
    pub tags: Vec<(String, String)>,
    pub has_cover: bool,
}

#[derive(Debug, Clone)]
pub struct WalkedFile {
    pub path: String,
    pub mtime: f64,
    pub size: u64,
}

#[derive(Clone)]
pub struct Transport {
    pub label: String,
    kind: Kind,
}

#[derive(Clone)]
enum Kind {
    Local { home: PathBuf },
    Ssh { target: String, home: PathBuf },
}

impl Transport {
    pub fn connect(host: &HostConfig) -> Result<Self> {
        match &host.target {
            None => {
                let home = config::home_dir()?;
                let t = Transport {
                    label: "local".into(),
                    kind: Kind::Local { home: home.clone() },
                };
                t.ensure_local_layout()?;
                Ok(t)
            }
            Some(target) => Self::connect_ssh(target.clone(), host.name.clone()),
        }
    }

    fn connect_ssh(target: String, label: String) -> Result<Self> {
        let mut t = Transport {
            label,
            kind: Kind::Ssh {
                target: target.clone(),
                home: PathBuf::new(),
            },
        };

        if !t.ping().unwrap_or(false) {
            t.install_agent()?;
        }

        let out = t.agent_checked(&["init"])?;
        let text = String::from_utf8_lossy(&out);
        let mut lines = text.lines();
        let first = lines.next().unwrap_or("").trim();
        if first != "OK" {
            bail!("agent init returned: {first}");
        }
        let home = lines.next().unwrap_or("").trim().to_string();
        if home.is_empty() {
            bail!("agent init did not report a home directory");
        }

        if let Kind::Ssh { home: h, .. } = &mut t.kind {
            *h = PathBuf::from(&home);
        }
        Ok(t)
    }

    /// No agent install path for local hosts: create the same layout directly.
    fn ensure_local_layout(&self) -> Result<()> {
        let root = self.home().join(".musshic");
        if root
            .symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            bail!("{} is a symlink; refusing to use it", root.display());
        }
        fs::create_dir_all(root.join("playlists"))
            .with_context(|| format!("creating {}", root.display()))?;
        fs::create_dir_all(root.join("cache"))?;
        set_mode(&root, 0o700)?;
        set_mode(&root.join("playlists"), 0o700)?;
        set_mode(&root.join("cache"), 0o700)?;
        Ok(())
    }

    pub fn is_remote(&self) -> bool {
        matches!(self.kind, Kind::Ssh { .. })
    }

    pub fn ssh_target(&self) -> Option<&str> {
        match &self.kind {
            Kind::Ssh { target, .. } => Some(target),
            _ => None,
        }
    }

    /// Run a shell snippet on the remote host, optionally feeding stdin.
    pub fn run_remote_script(&self, script: &str, input: Option<&[u8]>) -> Result<Output> {
        match &self.kind {
            Kind::Ssh { target, .. } => remote_run(target, script, input),
            _ => bail!("remote commands require an SSH transport"),
        }
    }

    pub fn home(&self) -> PathBuf {
        match &self.kind {
            Kind::Local { home } | Kind::Ssh { home, .. } => home.clone(),
        }
    }

    pub fn home_str(&self) -> String {
        self.home().to_string_lossy().to_string()
    }

    pub fn expand(&self, path: &str) -> String {
        let home = self.home_str();
        if path == "~" {
            return home;
        }
        if let Some(rest) = path.strip_prefix("~/") {
            return format!("{}/{}", home.trim_end_matches('/'), rest);
        }
        if path.is_empty() {
            return home;
        }
        if path.starts_with('/') {
            path.to_string()
        } else {
            // SSH sessions and the agent both start in $HOME, so relative
            // resource paths are resolved there.
            format!("{}/{}", home.trim_end_matches('/'), path)
        }
    }

    pub fn config_path(&self) -> String {
        format!("{}/.musshic/config.toml", self.home_str())
    }

    pub fn playlists_dir(&self) -> String {
        format!("{}/.musshic/playlists", self.home_str())
    }

    /// Build an SSH command that executes `script` with piped stdio.
    pub fn ssh_process(&self, script: &str) -> Result<Command> {
        match &self.kind {
            Kind::Ssh { target, .. } => {
                Ok(ssh_script(target, script))
            }
            _ => bail!("remote processes require an SSH transport"),
        }
    }

    pub fn read_config(&self) -> Result<Option<String>> {
        match &self.kind {
            Kind::Local { home } => {
                let path = home.join(".musshic/config.toml");
                match fs::read_to_string(&path) {
                    Ok(text) => Ok(Some(text)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
                }
            }
            Kind::Ssh { .. } => {
                let out = self.agent(&["config-read"], None)?;
                if out.status.code() == Some(4) {
                    return Ok(None);
                }
                let out = check(out, "reading remote config")?;
                Ok(Some(String::from_utf8_lossy(&out.stdout).to_string()))
            }
        }
    }

    pub fn write_config(&self, text: &str) -> Result<()> {
        match &self.kind {
            Kind::Local { home } => {
                let root = home.join(".musshic");
                fs::create_dir_all(&root)?;
                set_mode(&root, 0o700)?;
                atomic_write(&root.join("config.toml"), text.as_bytes(), 0o600)
            }
            Kind::Ssh { .. } => {
                let out = self.agent(&["config-write"], Some(text.as_bytes()))?;
                check(out, "writing remote config").map(|_| ())
            }
        }
    }

    /// Classify a path without listing its contents (cheap even for huge dirs).
    pub fn path_kind(&self, path: &str) -> Result<PathKind> {
        match &self.kind {
            Kind::Local { .. } => match fs::metadata(path) {
                Ok(meta) if meta.is_dir() => Ok(PathKind::Dir),
                Ok(_) => Ok(PathKind::File),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(PathKind::Missing),
                Err(err) => Err(err).with_context(|| format!("checking {path}")),
            },
            Kind::Ssh { .. } => {
                let out = self.agent_checked(&["stat", path])?;
                match String::from_utf8_lossy(&out).trim() {
                    "dir" => Ok(PathKind::Dir),
                    "file" => Ok(PathKind::File),
                    _ => Ok(PathKind::Missing),
                }
            }
        }
    }

    /// Resolve a directory to a canonical absolute path (symlinks resolved).
    /// Used to keep browsing inside a resource even when it contains symlinks.
    pub fn canonical_dir(&self, path: &str) -> Result<String> {
        match &self.kind {
            Kind::Local { .. } => {
                let real = fs::canonicalize(path)
                    .with_context(|| format!("resolving {path}"))?;
                if !real.is_dir() {
                    bail!("not a directory: {path}");
                }
                Ok(real.to_string_lossy().to_string())
            }
            Kind::Ssh { .. } => {
                let out = self.agent_checked(&["realpath", path])?;
                let text = String::from_utf8_lossy(&out).trim().to_string();
                if text.is_empty() {
                    bail!("cannot resolve {path}");
                }
                Ok(text)
            }
        }
    }

    pub fn list_dir(&self, path: &str) -> Result<Vec<Entry>> {        match &self.kind {
            Kind::Local { .. } => list_dir_local(path),
            Kind::Ssh { .. } => {
                let out = self.agent(&["ls", path], None)?;
                let out = check(out, "listing remote directory")?;
                parse_listing(path, &String::from_utf8_lossy(&out.stdout))
            }
        }
    }

    /// Recursively list audio files below `path`, for the library filter.
    pub fn walk_files(&self, path: &str) -> Result<Vec<WalkedFile>> {
        self.walk_files_with_progress(path, |_| {})
    }

    /// Recursively list folders and audio files, with progress.
    pub fn walk_tree_with_progress<F: FnMut(usize)>(
        &self,
        path: &str,
        mut progress: F,
    ) -> Result<Vec<TreeEntry>> {
        match &self.kind {
            Kind::Local { .. } => {
                let mut entries = Vec::new();
                tree_local(Path::new(path), &mut entries, &mut progress);
                progress(entries.len());
                Ok(entries)
            }
            Kind::Ssh { .. } => {
                let script = format!(
                    "\"$HOME/.musshic/agent.sh\" tree {}",
                    shell_quote(path)
                );
                let mut cmd = self.ssh_process(&script)?;
                cmd.stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null());
                let mut child = cmd.spawn().context("starting remote tree")?;
                let stdout = child.stdout.take().context("tree stdout unavailable")?;
                let reader = BufReader::new(stdout);
                let mut entries = Vec::new();
                for line in reader.lines() {
                    let line = line?;
                    if let Some(entry) = parse_tree_line(&line) {
                        entries.push(entry);
                        if entries.len() % 100 == 0 {
                            progress(entries.len());
                        }
                    }
                }
                progress(entries.len());
                let status = child.wait().context("waiting for remote tree")?;
                if !status.success() {
                    bail!("remote tree failed ({status})");
                }
                Ok(entries)
            }
        }
    }

    /// Same as `walk_files`, but reports the number of files found so far.
    pub fn walk_files_with_progress<F: FnMut(usize)>(
        &self,
        path: &str,
        mut progress: F,
    ) -> Result<Vec<WalkedFile>> {
        match &self.kind {
            Kind::Local { .. } => {
                let mut files = Vec::new();
                walk_local(Path::new(path), &mut files, &mut progress)?;
                progress(files.len());
                Ok(files)
            }
            Kind::Ssh { .. } => {
                let script = format!(
                    "\"$HOME/.musshic/agent.sh\" walk {}",
                    shell_quote(path)
                );
                let mut cmd = self.ssh_process(&script)?;
                cmd.stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null());
                let mut child = cmd.spawn().context("starting remote walk")?;
                let stdout = child.stdout.take().context("walk stdout unavailable")?;
                let reader = BufReader::new(stdout);
                let mut files = Vec::new();
                for line in reader.lines() {
                    let line = line?;
                    if let Some(file) = parse_walk_line(&line) {
                        files.push(file);
                        if files.len() % 50 == 0 {
                            progress(files.len());
                        }
                    }
                }
                progress(files.len());
                let status = child.wait().context("waiting for remote walk")?;
                if !status.success() {
                    bail!("remote walk failed ({status})");
                }
                Ok(files)
            }
        }
    }

    pub fn read_likes(&self) -> Result<Option<String>> {
        match &self.kind {
            Kind::Local { home } => {
                let path = home.join(".musshic/liked.toml");
                match fs::read_to_string(&path) {
                    Ok(text) => Ok(Some(text)),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(err) => Err(err).with_context(|| format!("reading {}", path.display())),
                }
            }
            Kind::Ssh { .. } => {
                let out = self.agent(&["liked-read"], None)?;
                if out.status.code() == Some(4) {
                    return Ok(None);
                }
                let out = check(out, "reading liked songs")?;
                Ok(Some(String::from_utf8_lossy(&out.stdout).to_string()))
            }
        }
    }

    pub fn write_likes(&self, text: &str) -> Result<()> {
        match &self.kind {
            Kind::Local { home } => {
                let root = home.join(".musshic");
                fs::create_dir_all(&root)?;
                set_mode(&root, 0o700)?;
                atomic_write(&root.join("liked.toml"), text.as_bytes(), 0o600)
            }
            Kind::Ssh { .. } => {
                let out = self.agent(&["liked-write"], Some(text.as_bytes()))?;
                check(out, "writing liked songs").map(|_| ())
            }
        }
    }

    pub fn list_playlists(&self) -> Result<Vec<String>> {        match &self.kind {
            Kind::Local { home } => {
                let dir = home.join(".musshic/playlists");
                if !dir.is_dir() {
                    return Ok(Vec::new());
                }
                let mut names = Vec::new();
                for entry in fs::read_dir(dir)? {
                    let entry = entry?;
                    let name = entry.file_name().to_string_lossy().to_string();
                    if let Some(stem) = name.strip_suffix(".m3u") {
                        if entry.file_type()?.is_file() {
                            names.push(stem.to_string());
                        }
                    }
                }
                names.sort_by_key(|n| n.to_lowercase());
                Ok(names)
            }
            Kind::Ssh { .. } => {
                let out = self.agent_checked(&["playlist-list"])?;
                let mut names = Vec::new();
                for line in String::from_utf8_lossy(&out).lines() {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    names.push(decode_b64(line)?);
                }
                names.sort_by_key(|n| n.to_lowercase());
                Ok(names)
            }
        }
    }

    pub fn read_playlist(&self, name: &str) -> Result<String> {
        validate_playlist_name(name)?;
        match &self.kind {
            Kind::Local { home } => {
                let path = home.join(".musshic/playlists").join(format!("{name}.m3u"));
                fs::read_to_string(&path)
                    .with_context(|| format!("reading playlist {}", path.display()))
            }
            Kind::Ssh { .. } => {
                let out = self.agent_checked(&["playlist-read", name])?;
                Ok(String::from_utf8_lossy(&out).to_string())
            }
        }
    }

    pub fn write_playlist(&self, name: &str, text: &str) -> Result<()> {
        validate_playlist_name(name)?;
        match &self.kind {
            Kind::Local { home } => {
                let dir = home.join(".musshic/playlists");
                fs::create_dir_all(&dir)?;
                set_mode(&dir, 0o700)?;
                atomic_write(&dir.join(format!("{name}.m3u")), text.as_bytes(), 0o600)
            }
            Kind::Ssh { .. } => {
                let out = self.agent(&["playlist-write", name], Some(text.as_bytes()))?;
                check(out, "writing remote playlist").map(|_| ())
            }
        }
    }

    pub fn delete_playlist(&self, name: &str) -> Result<()> {
        validate_playlist_name(name)?;
        match &self.kind {
            Kind::Local { home } => {
                let path = home.join(".musshic/playlists").join(format!("{name}.m3u"));
                fs::remove_file(&path)
                    .with_context(|| format!("deleting {}", path.display()))
            }
            Kind::Ssh { .. } => {
                let out = self.agent(&["playlist-delete", name], None)?;
                check(out, "deleting remote playlist").map(|_| ())
            }
        }
    }

    pub fn probe_duration(&self, path: &str) -> Result<f64> {
        let args = [
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=nw=1:nk=1",
            path,
        ];
        let out = match &self.kind {
            Kind::Local { .. } => Command::new("ffprobe")
                .args(args)
                .output()
                .context("running ffprobe")?,
            Kind::Ssh { target, .. } => {
                let line = std::iter::once("ffprobe")
                    .chain(args.iter().copied())
                    .map(shell_quote)
                    .collect::<Vec<_>>()
                    .join(" ");
                remote_run(target, &line, None)?
            }
        };
        let out = check(out, "ffprobe")?;
        let text = String::from_utf8_lossy(&out.stdout);
        let value = text.trim().lines().next().unwrap_or("").trim();
        value
            .parse::<f64>()
            .with_context(|| format!("ffprobe returned no duration ({value:?})"))
    }

    /// Read tags and technical details for the track info panel.
    pub fn probe_track_info(&self, path: &str) -> Result<TrackInfo> {
        let args = [
            "-v",
            "error",
            "-show_format",
            "-show_streams",
            "-of",
            "json",
            path,
        ];
        let out = match &self.kind {
            Kind::Local { .. } => Command::new("ffprobe")
                .args(args)
                .output()
                .context("running ffprobe")?,
            Kind::Ssh { target, .. } => {
                let line = std::iter::once("ffprobe")
                    .chain(args.iter().copied())
                    .map(shell_quote)
                    .collect::<Vec<_>>()
                    .join(" ");
                remote_run(target, &line, None)?
            }
        };
        let out = check(out, "ffprobe")?;
        let value: serde_json::Value = serde_json::from_slice(&out.stdout)
            .context("parsing ffprobe metadata")?;
        Ok(parse_track_info(path, &value))
    }

    /// Probe many durations at once. Remote hosts get one SSH call per chunk
    /// (and one ffprobe per file), instead of one round trip per track.
    pub fn probe_durations(&self, paths: &[String]) -> Result<HashMap<String, f64>> {
        let mut durations = HashMap::new();
        match &self.kind {
            Kind::Local { .. } => {
                let workers = 4.min(paths.len().max(1));
                let chunk_size = paths.len().div_ceil(workers).max(1);
                let transport = self.clone();
                let results = std::sync::Mutex::new(HashMap::new());
                std::thread::scope(|scope| {
                    for chunk in paths.chunks(chunk_size) {
                        let transport = &transport;
                        let results = &results;
                        scope.spawn(move || {
                            for path in chunk {
                                if let Ok(seconds) = transport.probe_duration(path) {
                                    if seconds > 0.0 {
                                        if let Ok(mut map) = results.lock() {
                                            map.insert(path.clone(), seconds);
                                        }
                                    }
                                }
                            }
                        });
                    }
                });
                durations.extend(results.into_inner().unwrap_or_default());
            }
            Kind::Ssh { target, .. } => {
                for chunk in paths.chunks(40) {
                    let mut script = String::new();
                    for path in chunk {
                        let encoded = base64::engine::general_purpose::STANDARD
                            .encode(path.as_bytes());
                        script.push_str(&format!(
                            "printf '%s\t' {}; ffprobe -v error -show_entries format=duration -of default=nw=1:nk=1 {} 2>/dev/null || printf '0'; printf '\n'
",
                            shell_quote(&encoded),
                            shell_quote(path)
                        ));
                    }
                    let out = remote_run(target, &script, None)?;
                    let out = check(out, "probing durations")?;
                    for line in String::from_utf8_lossy(&out.stdout).lines() {
                        let mut parts = line.splitn(2, '\t');
                        let encoded = parts.next().unwrap_or("");
                        let value = parts.next().unwrap_or("").trim();
                        let path = decode_b64(encoded).unwrap_or_default();
                        if path.is_empty() {
                            continue;
                        }
                        if let Ok(seconds) = value.parse::<f64>() {
                            if seconds > 0.0 {
                                durations.insert(path, seconds);
                            }
                        }
                    }
                }
            }
        }
        Ok(durations)
    }

    /// Build the ffmpeg invocation that streams 48 kHz stereo s16le PCM.
    pub fn play_command(&self, path: &str, seek: f64) -> Command {
        let args = Self::decoder_args(path, seek);
        match &self.kind {
            Kind::Local { .. } => {
                let mut cmd = Command::new("ffmpeg");
                cmd.args(&args);
                cmd
            }
            Kind::Ssh { target, .. } => {
                let line = std::iter::once("ffmpeg")
                    .chain(args.iter().map(String::as_str))
                    .map(shell_quote)
                    .collect::<Vec<_>>()
                    .join(" ");
                ssh_script(target, &line)
            }
        }
    }

    pub fn decoder_args(path: &str, seek: f64) -> Vec<String> {
        let mut args: Vec<String> = vec![
            "-nostdin".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
        ];
        if seek > 0.01 {
            args.push("-ss".into());
            args.push(format!("{seek:.3}"));
        }
        args.push("-i".into());
        args.push(path.to_string());
        for arg in [
            "-map", "0:a:0?", "-vn", "-f", "s16le", "-ac", "2", "-ar", "48000", "-",
        ] {
            args.push(arg.into());
        }
        args
    }

    pub fn local_decoder_command(path: &str, seek: f64) -> Command {
        let mut cmd = Command::new("ffmpeg");
        cmd.args(Self::decoder_args(path, seek));
        cmd
    }

    fn ping(&self) -> Result<bool> {
        let out = self.agent(&["ping"], None)?;
        Ok(out.status.success()
            && String::from_utf8_lossy(&out.stdout).trim() == format!("OK {AGENT_VERSION}"))
    }

    fn install_agent(&self) -> Result<()> {
        let target = match &self.kind {
            Kind::Ssh { target, .. } => target,
            _ => bail!("agent install is only used for SSH hosts"),
        };
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let marker = format!("MUSSHIC_AGENT_EOF_{}_{}", std::process::id(), nanos);
        let script = format!(
            "umask 077\n\
             mkdir -p \"$HOME/.musshic/playlists\" \"$HOME/.musshic/cache\" || exit 1\n\
             chmod 700 \"$HOME/.musshic\" 2>/dev/null\n\
             printf '{AGENT_VERSION}\\n' > \"$HOME/.musshic/VERSION\"\n\
             chmod 600 \"$HOME/.musshic/VERSION\" 2>/dev/null\n\
             cat > \"$HOME/.musshic/agent.sh\" <<'{marker}'\n\
             {AGENT}\n\
             {marker}\n\
             chmod 700 \"$HOME/.musshic/agent.sh\" || exit 1\n"
        );
        let out = remote_run(target, "sh -s", Some(script.as_bytes()))?;
        check(out, "installing agent")?;
        if !self.ping()? {
            bail!("agent installed but did not respond; check that $HOME is writable over SSH");
        }
        Ok(())
    }

    fn agent(&self, args: &[&str], input: Option<&[u8]>) -> Result<Output> {
        let target = match &self.kind {
            Kind::Ssh { target, .. } => target,
            _ => bail!("agent calls require an SSH transport"),
        };
        let mut script = String::from("\"$HOME/.musshic/agent.sh\"");
        for arg in args {
            script.push(' ');
            script.push_str(&shell_quote(arg));
        }
        remote_run(target, &script, input)
    }

    fn agent_checked(&self, args: &[&str]) -> Result<Vec<u8>> {
        let out = self.agent(args, None)?;
        Ok(check(out, "remote agent")?.stdout)
    }
}

fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(mode);
    fs::set_permissions(path, perms)?;
    Ok(())
}

fn atomic_write(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    fs::write(&tmp, data)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn list_dir_local(path: &str) -> Result<Vec<Entry>> {
    let dir = Path::new(path);
    if !dir.is_dir() {
        bail!("not a directory: {path}");
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("listing {path}"))? {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let meta = match fs::metadata(entry.path()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        entries.push(Entry {
            path: join_path(path, &name),
            is_dir: meta.is_dir(),
            size: meta.len(),
            mtime,
            name,
        });
    }
    Ok(entries)
}

fn tree_local(
    dir: &Path,
    out: &mut Vec<TreeEntry>,
    progress: &mut dyn FnMut(usize),
) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        let path = entry.path();
        if file_type.is_dir() {
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs_f64())
                .unwrap_or(0.0);
            out.push(TreeEntry {
                path: path.to_string_lossy().to_string(),
                is_dir: true,
                mtime,
            });
            tree_local(&path, out, progress);
        } else if file_type.is_file() && crate::playlist::is_audio(&name) {
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(_) => continue,
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs_f64())
                .unwrap_or(0.0);
            out.push(TreeEntry {
                path: path.to_string_lossy().to_string(),
                is_dir: false,
                mtime,
            });
        }
        if out.len() % 100 == 0 {
            progress(out.len());
        }
    }
}

fn parse_tree_line(line: &str) -> Option<TreeEntry> {
    if line.trim().is_empty() {
        return None;
    }
    let parts: Vec<&str> = line.splitn(5, '\t').collect();
    let (kind, mtime, path) = if parts.len() >= 5 && parts[3] == "B" {
        (parts[0], parts[1], decode_b64(parts[4]).ok()?)
    } else if parts.len() >= 4 {
        (parts[0], parts[1], parts[3..].join("\t"))
    } else {
        return None;
    };
    let mtime = mtime.parse::<f64>().unwrap_or(0.0);
    if path.is_empty() {
        return None;
    }
    Some(TreeEntry {
        path,
        is_dir: kind == "d",
        mtime,
    })
}

fn walk_local(
    dir: &Path,
    out: &mut Vec<WalkedFile>,
    progress: &mut dyn FnMut(usize),
) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        let path = entry.path();
        if file_type.is_dir() {
            walk_local(&path, out, progress)?;
        } else if file_type.is_file() && crate::playlist::is_audio(&name) {
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(_) => continue,
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs_f64())
                .unwrap_or(0.0);
            out.push(WalkedFile {
                path: path.to_string_lossy().to_string(),
                mtime,
                size: meta.len(),
            });
            if out.len() % 100 == 0 {
                progress(out.len());
            }
        }
    }
    Ok(())
}

fn parse_walk_line(line: &str) -> Option<WalkedFile> {
    if line.trim().is_empty() {
        return None;
    }
    let parts: Vec<&str> = line.splitn(4, '\t').collect();
    let (mtime, size, path) = if parts.len() >= 4 && parts[2] == "B" {
        let path = decode_b64(parts[3]).ok()?;
        (parts[0], parts[1], path)
    } else if parts.len() >= 3 {
        (parts[0], parts[1], parts[2..].join("\t"))
    } else {
        return None;
    };
    let mtime = mtime.parse::<f64>().unwrap_or(0.0);
    let size = size.parse::<u64>().unwrap_or(0);
    if path.is_empty() {
        return None;
    }
    Some(WalkedFile { path, mtime, size })
}

fn parse_listing(dir: &str, text: &str) -> Result<Vec<Entry>> {    let mut entries = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let kind = parts.next().unwrap_or("");
        let size = parts.next().unwrap_or("0").parse::<u64>().unwrap_or(0);
        let mtime = parts.next().unwrap_or("0").parse::<u64>().unwrap_or(0);
        let name_b64 = match parts.next() {
            Some(v) => v,
            None => continue,
        };
        let name = match decode_b64(name_b64) {
            Ok(n) => n,
            Err(_) => continue,
        };
        entries.push(Entry {
            path: join_path(dir, &name),
            is_dir: kind == "d",
            size,
            mtime,
            name,
        });
    }
    Ok(entries)
}

fn decode_b64(value: &str) -> Result<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .context("invalid listing from agent")?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

fn join_path(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn validate_playlist_name(name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && name.len() <= 80
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '))
        && name.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false);
    if valid {
        Ok(())
    } else {
        bail!("invalid playlist name: {name:?}")
    }
}

pub fn shell_quote(value: &str) -> String {
    let safe = !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._/:@%+,=".contains(&b));
    if safe {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// Prepended to every remote script. Non-interactive SSH sessions often get a
/// minimal PATH (`/usr/bin:/bin` on Synology, no Homebrew or Nix paths), so a
/// user-supplied `ffmpeg`/`ffprobe` in `~/.musshic/bin` takes precedence over,
/// or fills in for, whatever the system provides.
const REMOTE_PATH_PREFIX: &str = "PATH=\"$HOME/.musshic/bin:$PATH\"; export PATH; ";

/// Build an SSH command that runs `script` on `target` with
/// `~/.musshic/bin` first on PATH.
fn ssh_script(target: &str, script: &str) -> Command {
    let mut cmd = ssh_base(target);
    cmd.arg(format!("{REMOTE_PATH_PREFIX}{script}"));
    cmd
}

fn ssh_base(target: &str) -> Command {
    let mut cmd = Command::new("ssh");
    cmd.args([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=30",
    ]);
    cmd.arg(target);
    cmd
}

fn remote_run(target: &str, script: &str, input: Option<&[u8]>) -> Result<Output> {
    let mut cmd = ssh_script(target, script);
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().context("starting ssh")?;
    if let Some(data) = input {
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(data).context("sending data over ssh")?;
        }
    }
    child.wait_with_output().context("waiting for ssh")
}

fn parse_track_info(path: &str, value: &serde_json::Value) -> TrackInfo {
    let format = &value["format"];
    let mut info = TrackInfo {
        path: path.to_string(),
        format: format["format_name"]
            .as_str()
            .unwrap_or("")
            .split(',')
            .next()
            .unwrap_or("")
            .to_ascii_uppercase(),
        duration: format["duration"].as_str().and_then(|v| v.parse().ok()),
        bit_rate: format["bit_rate"].as_str().and_then(|v| v.parse().ok()),
        size: format["size"].as_str().and_then(|v| v.parse().ok()),
        ..TrackInfo::default()
    };
    let mut tags: Vec<(String, String)> = Vec::new();
    let mut push_tags = |tags_value: &serde_json::Value| {
        if let Some(map) = tags_value.as_object() {
            for (key, value) in map {
                if let Some(text) = value.as_str() {
                    if !text.is_empty() && !tags.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)) {
                        tags.push((key.to_string(), text.to_string()));
                    }
                }
            }
        }
    };
    push_tags(&format["tags"]);
    if let Some(streams) = value["streams"].as_array() {
        let audio = streams
            .iter()
            .find(|stream| stream["codec_type"].as_str() == Some("audio"));
        if let Some(stream) = audio {
            info.codec = stream["codec_name"].as_str().unwrap_or("").to_ascii_uppercase();
            info.sample_rate = stream["sample_rate"].as_str().and_then(|v| v.parse().ok());
            info.channels = stream["channels"].as_u64().map(|v| v as u32);
            info.channel_layout = stream["channel_layout"].as_str().unwrap_or("").to_string();
            info.bit_depth = stream["bits_per_raw_sample"]
                .as_str()
                .and_then(|v| v.parse().ok())
                .or_else(|| stream["bits_per_sample"].as_u64().map(|v| v as u32))
                .filter(|v| *v > 0);
            if info.bit_rate.is_none() {
                info.bit_rate = stream["bit_rate"].as_str().and_then(|v| v.parse().ok());
            }
            push_tags(&stream["tags"]);
        }
        info.has_cover = streams.iter().any(|stream| {
            stream["codec_type"].as_str() == Some("video")
                && stream["disposition"]["attached_pic"].as_u64() == Some(1)
        });
    }
    info.tags = tags;
    info
}

fn check(out: Output, what: &str) -> Result<Output> {
    if out.status.success() {
        return Ok(out);
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !stderr.is_empty() {
        bail!("{what}: {stderr}");
    }
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if stdout.is_empty() {
        bail!("{what} failed ({})", out.status);
    }
    bail!("{what} failed ({}): {stdout}", out.status)
}


#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_track_info_from_ffprobe_json() {
        let value = json!({
            "format": {
                "format_name": "flac",
                "duration": "123.45",
                "bit_rate": "900000",
                "size": "13800000",
                "tags": {"title": "Song", "ARTIST": "Band", "ALBUM": "Record", "DATE": "2005"}
            },
            "streams": [
                {
                    "codec_type": "audio",
                    "codec_name": "flac",
                    "sample_rate": "44100",
                    "channels": 2,
                    "channel_layout": "stereo",
                    "bits_per_raw_sample": "16",
                    "bit_rate": "800000",
                    "tags": {"GENRE": "Rock"}
                },
                {
                    "codec_type": "video",
                    "codec_name": "mjpeg",
                    "disposition": {"attached_pic": 1}
                }
            ]
        });
        let info = parse_track_info("/music/song.flac", &value);
        assert_eq!(info.format, "FLAC");
        assert_eq!(info.codec, "FLAC");
        assert_eq!(info.duration, Some(123.45));
        assert_eq!(info.sample_rate, Some(44100));
        assert_eq!(info.channels, Some(2));
        assert_eq!(info.bit_depth, Some(16));
        assert_eq!(info.size, Some(13_800_000));
        assert!(info.has_cover);
        assert!(info.tags.iter().any(|(k, v)| k == "title" && v == "Song"));
        assert!(info.tags.iter().any(|(k, v)| k == "GENRE" && v == "Rock"));
    }
}

//! Remote playback: a small `musshic-remote` helper is uploaded to the server
//! and speaks line-delimited JSON over the SSH channel. Audio is decoded and
//! played on the server; only state and spectrum levels travel back.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::player::PlayerEvent;
use crate::spectrum::Bands;
use crate::transport::Transport;
use crate::VERSION;

const HELPER: &str = "musshic-remote";
const PROTOCOL_VERSION: u32 = 2;
const REMOTE_BARS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatState {
    Unknown,
    Compatible,
    Incompatible,
}

#[derive(Debug, Clone)]
pub struct RemoteCompat {
    pub state: CompatState,
    pub details: Vec<String>,
    pub devices: Vec<String>,
}

impl RemoteCompat {
    pub fn unknown() -> Self {
        Self {
            state: CompatState::Unknown,
            details: Vec::new(),
            devices: Vec::new(),
        }
    }

    pub fn incompatible(details: Vec<String>) -> Self {
        Self {
            state: CompatState::Incompatible,
            details,
            devices: Vec::new(),
        }
    }

    pub fn compatible(devices: Vec<String>) -> Self {
        Self {
            state: CompatState::Compatible,
            details: Vec::new(),
            devices,
        }
    }

    pub fn is_compatible(&self) -> bool {
        self.state == CompatState::Compatible
    }

    pub fn is_incompatible(&self) -> bool {
        self.state == CompatState::Incompatible
    }
}

/// Cheap, no-upload check. Returns `Unknown` when a helper probe is still
/// needed to decide.
pub fn precheck(transport: &Transport) -> RemoteCompat {
    if !transport.is_remote() {
        return RemoteCompat::incompatible(vec![
            "the local host is already the playback machine".into(),
        ]);
    }

    let script = r#"
printf 'arch=%s\n' "$(uname -m)"
command -v ffmpeg >/dev/null 2>&1 && echo ffmpeg=yes || echo ffmpeg=no
ldconfig -p 2>/dev/null | grep -q 'libasound.so.2' && echo alsa=yes || echo alsa=no
sock=no
for p in "${XDG_RUNTIME_DIR:-/nonexistent}/pipewire-0" "${XDG_RUNTIME_DIR:-/nonexistent}/pulse/native" "/run/user/$(id -u)/pipewire-0" "/run/user/$(id -u)/pulse/native"; do
  if [ -S "$p" ]; then echo "socket=$p"; sock=yes; fi
done
acc=no
for d in /dev/snd/pcmC*D*p; do
  if [ -r "$d" ]; then acc=yes; break; fi
done
echo "snd_access=$acc"
[ -e /dev/snd ] && echo snd=yes || echo snd=no
"#;

    let output = match transport.run_remote_script(script, None) {
        Ok(output) => output,
        Err(err) => {
            return RemoteCompat::incompatible(vec![format!("probe failed: {err:#}")])
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return RemoteCompat::incompatible(vec![format!(
            "probe failed: {}",
            if stderr.is_empty() {
                output.status.to_string()
            } else {
                stderr
            }
        )]);
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut arch = String::new();
    let mut ffmpeg = false;
    let mut alsa = false;
    let mut socket = false;
    let mut snd_access = false;
    let mut snd_present = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("arch=") {
            arch = value.to_string();
        } else if line == "ffmpeg=yes" {
            ffmpeg = true;
        } else if line == "alsa=yes" {
            alsa = true;
        } else if line.starts_with("socket=") {
            socket = true;
        } else if line == "snd_access=yes" {
            snd_access = true;
        } else if line == "snd=yes" {
            snd_present = true;
        }
    }

    let local_arch = std::env::consts::ARCH;
    let remote_arch = match arch.as_str() {
        "arm64" => "aarch64",
        other => other,
    };
    let mut reasons = Vec::new();
    if !arch.is_empty() && remote_arch != local_arch {
        reasons.push(format!(
            "server is {arch}, helper is built for {local_arch}"
        ));
    }
    if !ffmpeg {
        reasons.push("ffmpeg is not installed on the server".into());
    }
    if !alsa {
        reasons.push("libasound is not available on the server".into());
    }
    if !socket && !snd_access {
        if snd_present {
            reasons.push(
                "audio devices exist but are not readable (add the SSH user to the audio group)"
                    .into(),
            );
        } else {
            reasons.push("no audio device or PipeWire/PulseAudio session found".into());
        }
    }

    if reasons.is_empty() {
        RemoteCompat::unknown()
    } else {
        RemoteCompat::incompatible(reasons)
    }
}

fn local_helper() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("MUSSHIC_REMOTE_HELPER") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        bail!(
            "MUSSHIC_REMOTE_HELPER points to {} but it is not a file",
            path.display()
        );
    }
    let exe = std::env::current_exe().context("resolving the musshic binary")?;
    let dir = exe.parent().context("musshic has no parent directory")?;
    let helper = dir.join(HELPER);
    if helper.is_file() {
        Ok(helper)
    } else {
        bail!(
            "{HELPER} was not found next to {} (build both binaries, or install them together)",
            exe.display()
        )
    }
}

/// The helper runs on the SSH host, so it must be a Linux binary even when
/// musshic itself runs on macOS.
fn helper_is_linux_binary() -> bool {
    let Ok(helper) = local_helper() else {
        return false;
    };
    let mut magic = [0u8; 4];
    File::open(helper)
        .and_then(|mut file| file.read_exact(&mut magic))
        .map(|_| magic == *b"\x7fELF")
        .unwrap_or(false)
}

fn remote_probe(transport: &Transport) -> Result<Value> {
    let output = transport.run_remote_script(
        "\"$HOME/.musshic/bin/musshic-remote\" --probe",
        None,
    )?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!(
            "helper probe failed: {}",
            if stderr.is_empty() {
                output.status.to_string()
            } else {
                stderr
            }
        );
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .context("helper probe returned nothing")?;
    serde_json::from_str(line.trim()).context("helper probe returned invalid JSON")
}

/// Upload the helper if it is missing or from a different version, then return
/// the probe result.
fn ensure_helper(transport: &Transport) -> Result<Value> {
    if let Ok(value) = remote_probe(transport) {
        if value["version"].as_str() == Some(VERSION)
            && value["protocol"].as_u64() == Some(PROTOCOL_VERSION as u64)
            && value["ok"].as_bool().unwrap_or(false)
        {
            return Ok(value);
        }
    }

    let helper = match local_helper() {
        Ok(helper) => helper,
        Err(err) if !cfg!(target_os = "linux") => bail!(
            "{err:#}. Remote playback runs {HELPER} on the SSH host, so it must be a \
             Linux binary: build one for the server and set MUSSHIC_REMOTE_HELPER"
        ),
        Err(err) => return Err(err),
    };
    if !cfg!(target_os = "linux") && !helper_is_linux_binary() {
        bail!(
            "{} is not a Linux program, but remote playback runs the helper on the SSH host. \
             Build musshic-remote for the server (or on the server) and point \
             MUSSHIC_REMOTE_HELPER at it",
            helper.display()
        );
    }
    let bytes = std::fs::read(&helper)
        .with_context(|| format!("reading {}", helper.display()))?;
    let script = "umask 077\n\
         mkdir -p \"$HOME/.musshic/bin\" || exit 1\n\
         cat > \"$HOME/.musshic/bin/musshic-remote.tmp\" || exit 1\n\
         chmod 700 \"$HOME/.musshic/bin/musshic-remote.tmp\" || exit 1\n\
         mv -f \"$HOME/.musshic/bin/musshic-remote.tmp\" \"$HOME/.musshic/bin/musshic-remote\" || exit 1\n\
         \"$HOME/.musshic/bin/musshic-remote\" --probe\n";

    let output = transport.run_remote_script(script, Some(&bytes))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!(
            "could not start the remote helper: {}",
            if stderr.is_empty() {
                output.status.to_string()
            } else {
                stderr
            }
        );
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .context("helper probe returned nothing")?;
    serde_json::from_str(line.trim()).context("helper probe returned invalid JSON")
}

pub struct RemoteSession {
    shared: Arc<RemoteShared>,
    stdin: Mutex<ChildStdin>,
    child: Mutex<Child>,
    events: Mutex<mpsc::Receiver<PlayerEvent>>,
    pub devices: Vec<String>,
}

struct RemoteShared {
    position: AtomicU64,
    paused: AtomicBool,
    active: AtomicBool,
    ready: AtomicBool,
    bars: Mutex<Bands>,
    peaks: Mutex<Bands>,
}

impl RemoteShared {
    fn new() -> Self {
        Self {
            position: AtomicU64::new(0.0f64.to_bits()),
            paused: AtomicBool::new(false),
            active: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            bars: Mutex::new(Bands::default()),
            peaks: Mutex::new(Bands::default()),
        }
    }

    fn position_secs(&self) -> f64 {
        f64::from_bits(self.position.load(Ordering::Relaxed))
    }

    fn set_position(&self, position: f64) {
        self.position
            .store(position.max(0.0).to_bits(), Ordering::Relaxed);
    }
}

pub struct Activation {
    pub session: RemoteSession,
    pub compat: RemoteCompat,
}

/// Probe, upload if necessary, and start a remote playback session.
pub fn activate(transport: &Transport) -> Result<Activation> {
    let probe = ensure_helper(transport)?;
    let devices: Vec<String> = probe["devices"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if !probe["ok"].as_bool().unwrap_or(false) {
        let error = probe["error"].as_str().unwrap_or("no usable audio device");
        bail!("{error}");
    }

    let session = RemoteSession::spawn(transport, devices.clone())?;
    Ok(Activation {
        session,
        compat: RemoteCompat::compatible(devices),
    })
}

impl RemoteSession {
    fn spawn(transport: &Transport, devices: Vec<String>) -> Result<Self> {
        let shared = Arc::new(RemoteShared::new());
        let (event_tx, event_rx) = mpsc::channel();

        let mut command = transport.ssh_process("\"$HOME/.musshic/bin/musshic-remote\"")?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().context("starting the remote helper")?;
        let stdin = child.stdin.take().context("remote helper stdin")?;
        let stdout = child.stdout.take().context("remote helper stdout")?;
        let stderr = child.stderr.take().context("remote helper stderr")?;

        let reader_shared = shared.clone();
        let reader_tx = event_tx.clone();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let line = match line {
                    Ok(line) => line,
                    Err(_) => break,
                };
                let value: Value = match serde_json::from_str(line.trim()) {
                    Ok(value) => value,
                    Err(_) => continue,
                };
                match value["ev"].as_str().unwrap_or("") {
                    "ready" => {
                        reader_shared.ready.store(true, Ordering::SeqCst);
                        let _ = reader_tx.send(PlayerEvent::Ready);
                    }
                    "pos" => {
                        if let Some(position) = value["pos"].as_f64() {
                            reader_shared.set_position(position);
                        }
                    }
                    "state" => {
                        if let Some(paused) = value["paused"].as_bool() {
                            reader_shared.paused.store(paused, Ordering::SeqCst);
                        }
                        if let Some(active) = value["active"].as_bool() {
                            reader_shared.active.store(active, Ordering::SeqCst);
                        }
                    }
                    "spectrum" => {
                        if let Ok(mut bars) = reader_shared.bars.lock() {
                            *bars = Bands {
                                left: numbers(&value["bars_l"]),
                                right: numbers(&value["bars_r"]),
                            };
                        }
                        if let Ok(mut peaks) = reader_shared.peaks.lock() {
                            *peaks = Bands {
                                left: numbers(&value["peaks_l"]),
                                right: numbers(&value["peaks_r"]),
                            };
                        }
                    }
                    "ended" => {
                        reader_shared.active.store(false, Ordering::SeqCst);
                        let _ = reader_tx.send(PlayerEvent::Ended);
                    }
                    "error" => {
                        let message = value["msg"]
                            .as_str()
                            .unwrap_or("remote playback failed")
                            .to_string();
                        let _ = reader_tx.send(PlayerEvent::Error(message));
                    }
                    _ => {}
                }
            }
            reader_shared.active.store(false, Ordering::SeqCst);
        });

        let error_shared = shared.clone();
        thread::spawn(move || {
            let reader = BufReader::new(stderr);
            let mut text = String::new();
            for line in reader.lines().map_while(Result::ok) {
                text.push_str(&line);
                text.push('\n');
                if text.len() > 4096 {
                    text.drain(..2048);
                }
            }
            if !error_shared.ready.load(Ordering::SeqCst) && !text.trim().is_empty() {
                let _ = event_tx.send(PlayerEvent::Error(format!(
                    "remote helper: {}",
                    text.trim().lines().last().unwrap_or(text.trim())
                )));
            }
        });

        let session = Self {
            shared,
            stdin: Mutex::new(stdin),
            child: Mutex::new(child),
            events: Mutex::new(event_rx),
            devices,
        };

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if session.shared.ready.load(Ordering::SeqCst) {
                return Ok(session);
            }
            thread::sleep(Duration::from_millis(20));
        }
        bail!("remote helper did not become ready")
    }

    fn send(&self, value: Value) -> Result<()> {
        let mut line = serde_json::to_string(&value)?;
        line.push('\n');
        let mut stdin = self.stdin.lock().map_err(|_| anyhow::anyhow!("helper stdin poisoned"))?;
        stdin.write_all(line.as_bytes())?;
        stdin.flush()?;
        Ok(())
    }

    pub fn load(&self, path: &str, seek: f64) -> Result<()> {
        self.shared.set_position(seek);
        self.shared.active.store(true, Ordering::SeqCst);
        self.shared.paused.store(false, Ordering::SeqCst);
        self.send(json!({"cmd":"load","path":path,"seek":seek}))
    }

    pub fn stop(&self) {
        let _ = self.send(json!({"cmd":"stop"}));
        self.shared.active.store(false, Ordering::SeqCst);
    }

    pub fn seek(&self, position: f64) {
        let _ = self.send(json!({"cmd":"seek","pos":position}));
        self.shared.set_position(position);
    }

    pub fn toggle_pause(&self) {
        let paused = !self.shared.paused.load(Ordering::SeqCst);
        let _ = self.send(json!({"cmd":"pause","paused":paused}));
        self.shared.paused.store(paused, Ordering::SeqCst);
    }

    pub fn is_paused(&self) -> bool {
        self.shared.paused.load(Ordering::SeqCst)
    }

    pub fn set_volume(&self, volume: f32) {
        let _ = self.send(json!({"cmd":"volume","v":volume}));
    }

    pub fn position_secs(&self) -> f64 {
        self.shared.position_secs()
    }

    pub fn is_active(&self) -> bool {
        self.shared.active.load(Ordering::SeqCst)
    }

    pub fn poll(&self) -> Option<PlayerEvent> {
        self.events.lock().ok()?.try_recv().ok()
    }

    pub fn bars(&self) -> Bands {
        self.shared
            .bars
            .lock()
            .map(|bars| bars.clone())
            .unwrap_or_default()
    }

    pub fn peaks(&self) -> Bands {
        self.shared
            .peaks
            .lock()
            .map(|peaks| peaks.clone())
            .unwrap_or_default()
    }
}

impl Drop for RemoteSession {
    fn drop(&mut self) {
        let _ = self.send(json!({"cmd":"quit"}));
        thread::sleep(Duration::from_millis(60));
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn numbers(value: &Value) -> Vec<f32> {
    value
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_f64().map(|number| number as f32))
                .collect()
        })
        .unwrap_or_default()
}

pub fn helper_bar_count() -> usize {
    REMOTE_BARS
}

/// Rebuild remote bar levels for the current terminal width.
pub fn resample(values: &[f32], count: usize) -> Vec<f32> {
    if values.is_empty() {
        return vec![0.0; count];
    }
    if count == 0 {
        return Vec::new();
    }
    if count == 1 {
        return vec![values[values.len() / 2]];
    }
    let last = values.len() - 1;
    (0..count)
        .map(|index| {
            let position = index as f32 * last as f32 / (count - 1) as f32;
            let low = position.floor() as usize;
            let high = (low + 1).min(last);
            let fraction = position - low as f32;
            values[low] * (1.0 - fraction) + values[high] * fraction
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helper_with_magic(magic: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "musshic-helper-{}-{}",
            std::process::id(),
            magic[0]
        ));
        let mut file = File::create(&path).unwrap();
        file.write_all(magic).unwrap();
        path
    }

    #[test]
    fn detects_a_linux_helper_by_its_elf_magic() {
        let elf = helper_with_magic(b"\x7fELF-not-really");
        let mach = helper_with_magic(b"\xcf\xfa\xed\xfe-not-really");
        std::env::set_var("MUSSHIC_REMOTE_HELPER", &elf);
        assert!(helper_is_linux_binary());
        std::env::set_var("MUSSHIC_REMOTE_HELPER", &mach);
        assert!(!helper_is_linux_binary());
        std::env::remove_var("MUSSHIC_REMOTE_HELPER");
        let _ = std::fs::remove_file(elf);
        let _ = std::fs::remove_file(mach);
    }
}

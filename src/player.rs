use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use std::collections::VecDeque;
use std::io::Read;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::spectrum::Bands;

pub const SAMPLE_RATE: u32 = 48_000;

/// ALSA writes errors straight to stderr when it cannot open a device. Hide
/// those lines while probing so musshic's boot screen can present one friendly
/// message instead. The cpal error is still available for `MUSSHIC_DEBUG=1`.
#[cfg(target_os = "linux")]
struct StderrSilencer {
    saved: Option<libc::c_int>,
}

#[cfg(target_os = "linux")]
impl StderrSilencer {
    fn new() -> Self {
        unsafe {
            let saved = libc::dup(libc::STDERR_FILENO);
            if saved < 0 {
                return Self { saved: None };
            }
            let null = libc::open(
                b"/dev/null\0".as_ptr() as *const libc::c_char,
                libc::O_WRONLY,
            );
            if null < 0 {
                libc::close(saved);
                return Self { saved: None };
            }
            libc::dup2(null, libc::STDERR_FILENO);
            libc::close(null);
            Self { saved: Some(saved) }
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for StderrSilencer {
    fn drop(&mut self) {
        if let Some(saved) = self.saved.take() {
            unsafe {
                libc::dup2(saved, libc::STDERR_FILENO);
                libc::close(saved);
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
struct StderrSilencer;

#[cfg(not(target_os = "linux"))]
impl StderrSilencer {
    fn new() -> Self {
        Self
    }
}
const RING_SECONDS: usize = 2;
const MONITOR_CAP: usize = 16384;

struct Ring {
    frames: VecDeque<(f32, f32)>,
    capacity: usize,
}

impl Ring {
    fn new(capacity: usize) -> Self {
        Self {
            frames: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    fn clear(&mut self) {
        self.frames.clear();
    }

    fn len(&self) -> usize {
        self.frames.len()
    }

    fn pop_frame(&mut self) -> Option<(f32, f32)> {
        self.frames.pop_front()
    }

    fn push_slice(&mut self, frames: &[(f32, f32)]) -> usize {
        let space = self.capacity.saturating_sub(self.frames.len());
        let take = space.min(frames.len());
        self.frames.extend(&frames[..take]);
        take
    }
}

struct Shared {
    ring: Mutex<Ring>,
    monitor: Mutex<VecDeque<(f32, f32)>>,
    volume: AtomicU32,
    paused: AtomicBool,
    position: AtomicU64,
    generation: AtomicU64,
    eof: AtomicBool,
    got_data: AtomicBool,
    active: AtomicBool,
    device_error: Mutex<Option<String>>,
}

impl Shared {
    fn new(volume: f32) -> Self {
        Self {
            ring: Mutex::new(Ring::new(SAMPLE_RATE as usize * RING_SECONDS)),
            monitor: Mutex::new(VecDeque::with_capacity(MONITOR_CAP)),
            volume: AtomicU32::new(volume.clamp(0.0, 1.5).to_bits()),
            paused: AtomicBool::new(false),
            position: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            eof: AtomicBool::new(false),
            got_data: AtomicBool::new(false),
            active: AtomicBool::new(false),
            device_error: Mutex::new(None),
        }
    }

    fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    fn set_volume(&self, volume: f32) {
        self.volume
            .store(volume.clamp(0.0, 1.5).to_bits(), Ordering::Relaxed);
    }

    fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    fn position_secs(&self) -> f64 {
        self.position.load(Ordering::Relaxed) as f64 / SAMPLE_RATE as f64
    }

    fn ring_empty(&self) -> bool {
        self.ring.lock().map(|r| r.len() == 0).unwrap_or(true)
    }

    fn reset(&self, seek: f64) {
        if let Ok(mut ring) = self.ring.lock() {
            ring.clear();
        }
        if let Ok(mut monitor) = self.monitor.lock() {
            monitor.clear();
        }
        self.position.store(
            (seek.max(0.0) * SAMPLE_RATE as f64) as u64,
            Ordering::SeqCst,
        );
        self.eof.store(false, Ordering::SeqCst);
        self.got_data.store(false, Ordering::SeqCst);
        self.active.store(true, Ordering::SeqCst);
    }

    fn monitor_snapshot(&self) -> Bands {
        let monitor = match self.monitor.lock() {
            Ok(m) => m,
            Err(_) => return Bands::default(),
        };
        let take = monitor.len().min(8192);
        let mut bands = Bands {
            left: Vec::with_capacity(take),
            right: Vec::with_capacity(take),
        };
        for &(left, right) in monitor.iter().skip(monitor.len() - take) {
            bands.left.push(left);
            bands.right.push(right);
        }
        bands
    }
}

#[derive(Debug)]
pub enum PlayerEvent {
    Ended,
    Error(String),
    Ready,
}

/// Names of the output devices this machine can see.
pub fn output_devices() -> Vec<String> {
    let host = cpal::default_host();
    let mut names = Vec::new();
    if let Ok(devices) = host.output_devices() {
        for device in devices {
            if let Ok(name) = device.name() {
                names.push(name);
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

enum Cmd {
    Load(Command, f64),
    Stop,
    Quit,
}

pub struct Player {
    shared: Arc<Shared>,
    tx: mpsc::Sender<Cmd>,
    rx: mpsc::Receiver<PlayerEvent>,
    _stream: cpal::Stream,
}

impl Player {
    pub fn new(volume: f32) -> Result<Self> {
        Self::with_device(None, volume)
    }

    /// Try an explicit device first (unused for now), then the default device,
    /// then any other output device. This covers ALSA/PipeWire/Pulse defaults.
    pub fn with_device(device_name: Option<&str>, volume: f32) -> Result<Self> {
        let _quiet = StderrSilencer::new();
        let host = cpal::default_host();
        let mut candidates: Vec<(String, cpal::Device)> = Vec::new();
        if let Some(device) = host.default_output_device() {
            candidates.push((device.name().unwrap_or_else(|_| "default".into()), device));
        }
        if let Ok(devices) = host.output_devices() {
            for device in devices {
                let name = device.name().unwrap_or_default();
                if !candidates.iter().any(|(existing, _)| existing == &name) {
                    candidates.push((name, device));
                }
            }
        }
        if let Some(wanted) = device_name {
            candidates.sort_by_key(|(name, _)| if name == wanted { 0 } else { 1 });
        }
        if candidates.is_empty() {
            anyhow::bail!("no audio output devices found");
        }

        let mut last_error = String::new();
        for (name, device) in candidates {
            match Self::build(device, volume) {
                Ok(player) => return Ok(player),
                Err(err) => last_error = format!("{name}: {err:#}"),
            }
        }
        anyhow::bail!("no usable audio output device ({last_error})")
    }

    fn build(device: cpal::Device, volume: f32) -> Result<Self> {
        let shared = Arc::new(Shared::new(volume));
        let supported = device
            .default_output_config()
            .context("no default output format")?;
        let format = supported.sample_format();
        let mut config: cpal::StreamConfig = supported.into();
        // The decoder always emits 48 kHz. Ask the device for it explicitly;
        // ALSA/PipeWire will resample when the hardware prefers another rate.
        config.sample_rate = cpal::SampleRate(SAMPLE_RATE);
        let channels = config.channels as usize;

        let stream = match format {
            SampleFormat::F32 => build_stream::<f32>(&device, &config, channels, &shared)?,
            SampleFormat::I16 => build_stream::<i16>(&device, &config, channels, &shared)?,
            SampleFormat::U16 => build_stream::<u16>(&device, &config, channels, &shared)?,
            other => anyhow::bail!("unsupported audio sample format: {other:?}"),
        };

        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        spawn_supervisor(shared.clone(), cmd_rx, ev_tx);

        Ok(Self {
            shared,
            tx: cmd_tx,
            rx: ev_rx,
            _stream: stream,
        })
    }

    pub fn load(&self, command: Command, start_secs: f64) {
        let _ = self.tx.send(Cmd::Load(command, start_secs));
    }

    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Stop);
    }

    pub fn poll(&self) -> Option<PlayerEvent> {
        self.rx.try_recv().ok()
    }

    pub fn toggle_pause(&self) {
        self.shared.set_paused(!self.shared.paused());
    }

    pub fn is_paused(&self) -> bool {
        self.shared.paused()
    }

    pub fn pause(&self, paused: bool) {
        self.shared.set_paused(paused);
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared.set_volume(volume);
    }

    pub fn position_secs(&self) -> f64 {
        self.shared.position_secs()
    }

    pub fn monitor_snapshot(&self) -> Bands {
        self.shared.monitor_snapshot()
    }

    pub fn is_active(&self) -> bool {
        self.shared.active.load(Ordering::Relaxed)
            && (!self.shared.eof.load(Ordering::Relaxed) || !self.shared.ring_empty())
    }

    pub fn device_error(&self) -> Option<String> {
        self.shared
            .device_error
            .lock()
            .ok()
            .and_then(|e| e.clone())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
        thread::sleep(Duration::from_millis(40));
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channels: usize,
    shared: &Arc<Shared>,
) -> Result<cpal::Stream>
where
    T: Sample + SizedSample + FromSample<f32>,
{
    let audio = shared.clone();
    let errors = shared.clone();
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], _| fill(data, channels, &audio),
            move |err| {
                if let Ok(mut slot) = errors.device_error.lock() {
                    *slot = Some(format!("audio device: {err}"));
                }
            },
            None,
        )
        .context("building audio output stream")?;
    stream.play().context("starting audio output")?;
    Ok(stream)
}

fn fill<T>(data: &mut [T], channels: usize, shared: &Shared)
where
    T: Sample + SizedSample + FromSample<f32>,
{
    let volume = shared.volume();
    let paused = shared.paused();
    let active = shared.active.load(Ordering::Relaxed);
    let mut played = 0u64;

    if let Ok(mut ring) = shared.ring.lock() {
        let mut monitor = if paused || !active {
            None
        } else {
            shared.monitor.lock().ok()
        };
        for frame in data.chunks_mut(channels) {
            let (left, right) = if paused || !active {
                (0.0, 0.0)
            } else {
                match ring.pop_frame() {
                    Some(sample) => {
                        played += 1;
                        if let Some(monitor) = monitor.as_mut() {
                            if monitor.len() >= MONITOR_CAP {
                                monitor.pop_front();
                            }
                            monitor.push_back(sample);
                        }
                        sample
                    }
                    None => (0.0, 0.0),
                }
            };
            if frame.len() == 1 {
                frame[0] = T::from_sample((left + right) * 0.5 * volume);
            } else {
                for (i, sample) in frame.iter_mut().enumerate() {
                    let value = if i % 2 == 0 { left } else { right };
                    *sample = T::from_sample(value * volume);
                }
            }
        }
    }

    if !paused && active && played > 0 {
        shared.position.fetch_add(played, Ordering::Relaxed);
    }
}

fn spawn_supervisor(
    shared: Arc<Shared>,
    rx: mpsc::Receiver<Cmd>,
    events: mpsc::Sender<PlayerEvent>,
) {
    thread::spawn(move || {
        let mut child: Option<Child> = None;
        let mut current_gen = 0u64;
        let mut ended_for = u64::MAX;

        loop {
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(Cmd::Load(command, seek)) => {
                    if let Some(mut old) = child.take() {
                        let _ = old.kill();
                        let _ = old.wait();
                    }
                    let gen = shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
                    shared.reset(seek);
                    current_gen = gen;
                    ended_for = u64::MAX;
                    match spawn_decoder(command, shared.clone(), gen, events.clone()) {
                        Ok(process) => child = Some(process),
                        Err(err) => {
                            let _ = events.send(PlayerEvent::Error(format!("{err:#}")));
                        }
                    }
                }
                Ok(Cmd::Stop) => {
                    if let Some(mut old) = child.take() {
                        let _ = old.kill();
                        let _ = old.wait();
                    }
                    shared.eof.store(true, Ordering::SeqCst);
                    shared.active.store(false, Ordering::SeqCst);
                    if let Ok(mut ring) = shared.ring.lock() {
                        ring.clear();
                    }
                }
                Ok(Cmd::Quit) => {
                    if let Some(mut old) = child.take() {
                        let _ = old.kill();
                        let _ = old.wait();
                    }
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }

            if child.is_some()
                && shared.generation.load(Ordering::SeqCst) == current_gen
                && shared.eof.load(Ordering::SeqCst)
                && shared.got_data.load(Ordering::SeqCst)
                && !shared.paused()
                && shared.ring_empty()
                && ended_for != current_gen
            {
                ended_for = current_gen;
                shared.active.store(false, Ordering::SeqCst);
                let _ = events.send(PlayerEvent::Ended);
            }

            if shared.eof.load(Ordering::SeqCst) {
                if let Some(process) = &mut child {
                    let _ = process.try_wait();
                }
            }
        }
    });
}

fn spawn_decoder(
    mut command: Command,
    shared: Arc<Shared>,
    generation: u64,
    events: mpsc::Sender<PlayerEvent>,
) -> Result<Child> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not start ffmpeg (is it installed and on PATH?)")?;

    let stdout = child.stdout.take().context("ffmpeg stdout unavailable")?;
    let stderr = child.stderr.take().context("ffmpeg stderr unavailable")?;

    let reader_shared = shared.clone();
    thread::spawn(move || read_pcm(stdout, reader_shared, generation));

    thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.take(4096).read_to_string(&mut text);
        let text = text.trim().to_string();
        if !text.is_empty()
            && shared.generation.load(Ordering::SeqCst) == generation
            && !shared.got_data.load(Ordering::SeqCst)
        {
            let _ = events.send(PlayerEvent::Error(format!(
                "playback failed: {}",
                text.lines().last().unwrap_or(&text)
            )));
        }
    });

    Ok(child)
}

fn read_pcm(mut stdout: ChildStdout, shared: Arc<Shared>, generation: u64) {
    let mut buffer = [0u8; 16 * 1024];

    loop {
        if shared.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        match stdout.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                let usable = read - (read % 4);
                if usable == 0 {
                    continue;
                }
                shared.got_data.store(true, Ordering::SeqCst);

                let mut frames = Vec::with_capacity(usable / 4);
                for sample in buffer[..usable].chunks_exact(4) {
                    let left = i16::from_le_bytes([sample[0], sample[1]]) as f32 / 32768.0;
                    let right = i16::from_le_bytes([sample[2], sample[3]]) as f32 / 32768.0;
                    frames.push((left, right));
                }

                let mut offset = 0;
                while offset < frames.len() {
                    if shared.generation.load(Ordering::SeqCst) != generation {
                        return;
                    }
                    let accepted = match shared.ring.lock() {
                        Ok(mut ring) => ring.push_slice(&frames[offset..]),
                        Err(_) => return,
                    };
                    offset += accepted;
                    if offset < frames.len() {
                        thread::sleep(Duration::from_millis(3));
                    }
                }

            }
            Err(_) => break,
        }
    }

    if shared.generation.load(Ordering::SeqCst) == generation {
        shared.eof.store(true, Ordering::SeqCst);
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_is_fed_by_the_audio_callback() {
        let shared = Shared::new(1.0);
        shared.active.store(true, Ordering::SeqCst);
        shared
            .ring
            .lock()
            .unwrap()
            .push_slice(&[(1.0, 1.0), (0.5, 0.5)]);

        let mut data = [0.0f32; 4];
        fill(&mut data, 2, &shared);

        let monitor = shared.monitor.lock().unwrap();
        assert_eq!(monitor.len(), 2);
        assert!((monitor[0].0 - 1.0).abs() < f32::EPSILON);
        assert!((monitor[1].1 - 0.5).abs() < f32::EPSILON);
        assert!((data[0] - 1.0).abs() < f32::EPSILON);
        assert!((data[3] - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn monitor_snapshot_keeps_channels_separate() {
        let shared = Shared::new(1.0);
        shared.active.store(true, Ordering::SeqCst);
        shared
            .ring
            .lock()
            .unwrap()
            .push_slice(&[(1.0, -0.5), (0.25, 0.75)]);

        let mut data = [0.0f32; 4];
        fill(&mut data, 2, &shared);

        let bands = shared.monitor_snapshot();
        assert_eq!(bands.left, vec![1.0, 0.25]);
        assert_eq!(bands.right, vec![-0.5, 0.75]);
    }

    #[test]
    fn paused_audio_does_not_advance_the_monitor() {
        let shared = Shared::new(1.0);
        shared.active.store(true, Ordering::SeqCst);
        shared.set_paused(true);
        shared
            .ring
            .lock()
            .unwrap()
            .push_slice(&[(1.0, 1.0), (0.5, 0.5)]);

        let mut data = [0.0f32; 4];
        fill(&mut data, 2, &shared);

        assert!(shared.monitor.lock().unwrap().is_empty());
    }
}

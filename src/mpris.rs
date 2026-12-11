//! MPRIS media controls. The TUI publishes playback state here; media keys and
//! desktop widgets (including Omarchy's shell) send commands back.
//!
//! This runs on a dedicated thread because mpris-server uses a local async
//! runtime. If no session bus is available the player keeps working without
//! media-key support.

use std::collections::hash_map::DefaultHasher;
use std::env;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use mpris_server::{LoopStatus, Metadata, PlaybackStatus, Player, Time, TrackId};

#[derive(Debug, Clone)]
pub enum MediaCommand {
    PlayPause,
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    SeekBy(f64),
    SetPosition(f64),
    SetVolume(f32),
}

#[derive(Debug, Clone, Default)]
pub struct MediaSnapshot {
    pub track_path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: Option<f64>,
    pub position_secs: f64,
    pub paused: bool,
    pub active: bool,
    pub can_next: bool,
    pub can_prev: bool,
    pub volume: f32,
}

impl MediaSnapshot {
    fn status(&self) -> PlaybackStatus {
        if self.track_path.is_empty() || !self.active {
            PlaybackStatus::Stopped
        } else if self.paused {
            PlaybackStatus::Paused
        } else {
            PlaybackStatus::Playing
        }
    }
}

pub struct MediaControls {
    snapshots: SyncSender<MediaSnapshot>,
    commands: Receiver<MediaCommand>,
    errors: Arc<Mutex<Option<String>>>,
    _thread: thread::JoinHandle<()>,
}

impl MediaControls {
    pub fn start() -> Option<Self> {
        if env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            if let Some(runtime) = env::var_os("XDG_RUNTIME_DIR") {
                let bus = PathBuf::from(runtime).join("bus");
                if bus.exists() {
                    env::set_var(
                        "DBUS_SESSION_BUS_ADDRESS",
                        format!("unix:path={}", bus.display()),
                    );
                }
            }
        }
        if env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            // macOS and Windows have no session bus by default; stay quiet there
            // instead of printing a scary line on every launch.
            if cfg!(target_os = "linux") {
                eprintln!("musshic: MPRIS disabled (no session D-Bus)");
            }
            return None;
        }

        let (snapshot_tx, snapshot_rx) = mpsc::sync_channel(1);
        let (command_tx, command_rx) = mpsc::channel();
        let errors = Arc::new(Mutex::new(None));
        let thread_errors = errors.clone();

        let handle = thread::spawn(move || {
            if let Err(err) = serve(snapshot_rx, command_tx) {
                if let Ok(mut slot) = thread_errors.lock() {
                    *slot = Some(err);
                }
            }
        });

        Some(Self {
            snapshots: snapshot_tx,
            commands: command_rx,
            errors,
            _thread: handle,
        })
    }

    pub fn update(&self, snapshot: MediaSnapshot) {
        // Keep only the newest state; a missed tick is harmless.
        let _ = self.snapshots.try_send(snapshot);
    }

    pub fn poll(&self) -> Option<MediaCommand> {
        self.commands.try_recv().ok()
    }

    pub fn take_error(&self) -> Option<String> {
        self.errors.lock().ok().and_then(|mut slot| slot.take())
    }
}

fn serve(
    snapshots: Receiver<MediaSnapshot>,
    commands: mpsc::Sender<MediaCommand>,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("MPRIS runtime: {err}"))?;
    let local = tokio::task::LocalSet::new();

    local.block_on(&runtime, async move {
        let player = match build_player("musshic").await {
            Ok(player) => player,
            Err(_) => match build_player(&format!("musshic.instance{}", std::process::id())).await
            {
                Ok(player) => player,
                Err(err) => return Err(format!("MPRIS unavailable: {err}")),
            },
        };

        {
            let tx = commands.clone();
            player.connect_play_pause(move |_| {
                let _ = tx.send(MediaCommand::PlayPause);
            });
        }
        {
            let tx = commands.clone();
            player.connect_play(move |_| {
                let _ = tx.send(MediaCommand::Play);
            });
        }
        {
            let tx = commands.clone();
            player.connect_pause(move |_| {
                let _ = tx.send(MediaCommand::Pause);
            });
        }
        {
            let tx = commands.clone();
            player.connect_stop(move |_| {
                let _ = tx.send(MediaCommand::Stop);
            });
        }
        {
            let tx = commands.clone();
            player.connect_next(move |_| {
                let _ = tx.send(MediaCommand::Next);
            });
        }
        {
            let tx = commands.clone();
            player.connect_previous(move |_| {
                let _ = tx.send(MediaCommand::Previous);
            });
        }
        {
            let tx = commands.clone();
            player.connect_seek(move |_, offset| {
                let _ = tx.send(MediaCommand::SeekBy(offset.as_micros() as f64 / 1_000_000.0));
            });
        }
        {
            let tx = commands.clone();
            player.connect_set_position(move |_, _track, position| {
                let _ = tx.send(MediaCommand::SetPosition(
                    position.as_micros() as f64 / 1_000_000.0,
                ));
            });
        }
        {
            let tx = commands.clone();
            player.connect_set_volume(move |_, volume| {
                let _ = tx.send(MediaCommand::SetVolume(volume as f32));
            });
        }

        tokio::task::spawn_local(player.run());

        let mut last: Option<(MediaSnapshot, Instant)> = None;
        loop {
            let mut disconnected = false;
            loop {
                match snapshots.try_recv() {
                    Ok(snapshot) => {
                        apply(&player, &snapshot, &mut last).await;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if disconnected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }

        let _ = player.set_playback_status(PlaybackStatus::Stopped).await;
        Ok(())
    })
}

async fn build_player(suffix: &str) -> mpris_server::zbus::Result<Player> {
    Player::builder(suffix)
        .identity("musshic")
        .desktop_entry("musshic")
        .can_play(true)
        .can_pause(true)
        .can_go_next(true)
        .can_go_previous(true)
        .can_seek(true)
        .can_control(true)
        .can_quit(false)
        .can_raise(false)
        .loop_status(LoopStatus::None)
        .shuffle(false)
        .build()
        .await
}

async fn apply(player: &Player, snapshot: &MediaSnapshot, last: &mut Option<(MediaSnapshot, Instant)>) {
    let status = snapshot.status();
    let status_changed = last
        .as_ref()
        .map(|(prev, _)| prev.status() != status)
        .unwrap_or(true);
    if status_changed {
        let _ = player.set_playback_status(status).await;
    }

    let metadata_changed = last
        .as_ref()
        .map(|(prev, _)| {
            prev.track_path != snapshot.track_path
                || prev.title != snapshot.title
                || prev.artist != snapshot.artist
                || prev.album != snapshot.album
                || prev.duration_secs != snapshot.duration_secs
        })
        .unwrap_or(true);
    if metadata_changed {
        let _ = player.set_metadata(build_metadata(snapshot)).await;
    }

    if last
        .as_ref()
        .map(|(prev, _)| prev.can_next != snapshot.can_next)
        .unwrap_or(true)
    {
        let _ = player.set_can_go_next(snapshot.can_next).await;
    }
    if last
        .as_ref()
        .map(|(prev, _)| prev.can_prev != snapshot.can_prev)
        .unwrap_or(true)
    {
        let _ = player.set_can_go_previous(snapshot.can_prev).await;
    }

    if last
        .as_ref()
        .map(|(prev, _)| (prev.volume - snapshot.volume).abs() > 0.001)
        .unwrap_or(true)
    {
        let _ = player
            .set_volume(snapshot.volume.clamp(0.0, 1.0) as f64)
            .await;
    }

    player.set_position(time(snapshot.position_secs));

    if let Some((prev, at)) = last {
        if prev.track_path == snapshot.track_path {
            let elapsed = at.elapsed().as_secs_f64();
            let expected = prev.position_secs
                + if prev.active && !prev.paused {
                    elapsed
                } else {
                    0.0
                };
            if (snapshot.position_secs - expected).abs() > 1.5 {
                let _ = player.seeked(time(snapshot.position_secs)).await;
            }
        }
    }

    *last = Some((snapshot.clone(), Instant::now()));
}

fn build_metadata(snapshot: &MediaSnapshot) -> Metadata {
    if snapshot.track_path.is_empty() {
        return Metadata::new();
    }
    let mut builder = Metadata::builder().title(snapshot.title.clone());
    if !snapshot.artist.is_empty() && !snapshot.artist.starts_with("Unknown") {
        builder = builder.artist([snapshot.artist.clone()]);
    }
    if !snapshot.album.is_empty() && !snapshot.album.starts_with("Unknown") {
        builder = builder.album(snapshot.album.clone());
    }
    if let Some(duration) = snapshot.duration_secs {
        builder = builder.length(time(duration));
    }
    if let Some(track_id) = track_id(&snapshot.track_path) {
        builder = builder.trackid(track_id);
    }
    builder.build()
}

fn track_id(path: &str) -> Option<TrackId> {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    TrackId::try_from(format!("/org/musshic/track/{:016x}", hasher.finish())).ok()
}

fn time(seconds: f64) -> Time {
    Time::from_micros((seconds.max(0.0) * 1_000_000.0) as i64)
}

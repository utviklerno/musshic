use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use musshic::player::{self, Player, PlayerEvent};
use musshic::spectrum::StereoSpectrum;
use musshic::transport::Transport;

const PROTOCOL: u32 = 2;
const BARS: usize = 128;
const TICK_MS: u64 = 100;

fn main() {
    if std::env::args().any(|arg| arg == "--probe") {
        probe();
        return;
    }
    if let Err(err) = serve() {
        eprintln!("musshic-remote: {err:#}");
        std::process::exit(1);
    }
}

fn probe() {
    let devices = player::output_devices();
    match Player::new(0.0) {
        Ok(player) => {
            drop(player);
            println!(
                "{}",
                json!({
                    "ok": true,
                    "version": musshic::VERSION,
                    "protocol": PROTOCOL,
                    "devices": devices,
                })
            );
        }
        Err(err) => {
            println!(
                "{}",
                json!({
                    "ok": false,
                    "version": musshic::VERSION,
                    "protocol": PROTOCOL,
                    "devices": devices,
                    "error": format!("{err:#}"),
                })
            );
        }
    }
}

fn emit(value: Value) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

fn serve() -> Result<()> {
    let player = Player::new(0.8).context("opening the audio output")?;
    let devices = player::output_devices();

    emit(json!({
        "ev": "ready",
        "version": musshic::VERSION,
        "protocol": PROTOCOL,
        "devices": devices,
        "bars": BARS,
    }));

    let (command_tx, command_rx) = mpsc::channel::<Value>();
    thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            let line = match line {
                Ok(line) => line,
                Err(_) => break,
            };
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(value) = serde_json::from_str::<Value>(line.trim()) {
                if command_tx.send(value).is_err() {
                    break;
                }
            }
        }
        // stdin closed: drop the sender so the main loop exits.
    });

    let mut spectrum = StereoSpectrum::new(BARS);
    let mut current_path: Option<String> = None;
    let mut quit = false;

    while !quit {
        while let Ok(command) = command_rx.try_recv() {
            match command["cmd"].as_str().unwrap_or("") {
                "load" => {
                    let path = command["path"].as_str().unwrap_or("");
                    let seek = command["seek"].as_f64().unwrap_or(0.0);
                    if path.is_empty() {
                        emit(json!({"ev":"error","msg":"empty path"}));
                        continue;
                    }
                    let decoder = Transport::local_decoder_command(path, seek);
                    player.load(decoder, seek);
                    player.pause(false);
                    current_path = Some(path.to_string());
                    spectrum = StereoSpectrum::new(BARS);
                    emit(json!({"ev":"state","paused":false,"active":true}));
                }
                "seek" => {
                    let position = command["pos"].as_f64().unwrap_or(0.0).max(0.0);
                    if let Some(path) = &current_path {
                        let decoder = Transport::local_decoder_command(path, position);
                        player.load(decoder, position);
                        player.pause(false);
                        spectrum = StereoSpectrum::new(BARS);
                        emit(json!({"ev":"state","paused":false,"active":true}));
                    }
                }
                "pause" => {
                    let paused = command["paused"].as_bool().unwrap_or(false);
                    player.pause(paused);
                    emit(json!({"ev":"state","paused":paused,"active":player.is_active()}));
                }
                "volume" => {
                    let volume = command["v"].as_f64().unwrap_or(0.8) as f32;
                    player.set_volume(volume);
                }
                "stop" => {
                    player.stop();
                    current_path = None;
                    emit(json!({"ev":"state","paused":false,"active":false}));
                }
                "quit" => {
                    quit = true;
                }
                _ => {}
            }
        }

        if quit {
            break;
        }

        while let Some(event) = player.poll() {
            match event {
                PlayerEvent::Ended => emit(json!({"ev":"ended"})),
                PlayerEvent::Error(message) => {
                    emit(json!({"ev":"error","msg":message}));
                }
                PlayerEvent::Ready => {}
            }
        }

        let active = player.is_active();
        if active {
            let samples = player.monitor_snapshot();
            spectrum.update(&samples.left, &samples.right);
        } else {
            spectrum.decay();
        }
        spectrum.decay_peaks();

        let round = |values: &[f32]| -> Vec<f32> {
            values
                .iter()
                .map(|level| (level * 1000.0).round() / 1000.0)
                .collect()
        };
        let bars = spectrum.bars();
        let peaks = spectrum.peaks();

        emit(json!({
            "ev": "pos",
            "pos": player.position_secs(),
        }));
        emit(json!({
            "ev": "spectrum",
            "bars_l": round(&bars.left),
            "bars_r": round(&bars.right),
            "peaks_l": round(&peaks.left),
            "peaks_r": round(&peaks.right),
        }));
        emit(json!({
            "ev": "state",
            "paused": player.is_paused(),
            "active": active,
        }));

        thread::sleep(Duration::from_millis(TICK_MS));
    }

    player.stop();
    Ok(())
}

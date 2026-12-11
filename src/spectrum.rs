//! Real-time FFT spectrum with log-spaced bars, smoothing and peak hold.

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const FFT_SIZE: usize = 4096;
pub const PEAK_THRESHOLD: f32 = 0.60;
const PEAK_HOLD: Duration = Duration::from_secs(1);
const MIN_HZ: f32 = 30.0;
const MAX_HZ: f32 = 18_000.0;

pub struct Spectrum {
    levels: Vec<f32>,
    peaks: Vec<f32>,
    peak_hold_until: Vec<Instant>,
    bars: usize,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    buffer: Vec<Complex<f32>>,
    ranges: Vec<(usize, usize)>,
    sample_rate: f32,
}

impl Spectrum {
    pub fn new(bars: usize) -> Self {
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let window = (0..FFT_SIZE)
            .map(|n| {
                let x = std::f32::consts::PI * n as f32 / (FFT_SIZE as f32 - 1.0);
                0.5 * (1.0 - x.cos())
            })
            .collect();
        let mut spectrum = Self {
            levels: vec![0.0; bars.max(1)],
            peaks: vec![0.0; bars.max(1)],
            peak_hold_until: vec![Instant::now(); bars.max(1)],
            bars: bars.max(1),
            fft,
            window,
            buffer: vec![Complex::new(0.0, 0.0); FFT_SIZE],
            ranges: Vec::new(),
            sample_rate: 48_000.0,
        };
        spectrum.build_ranges();
        spectrum
    }

    pub fn resize(&mut self, bars: usize) {
        let bars = bars.max(1);
        if bars == self.bars {
            return;
        }
        let old = std::mem::take(&mut self.levels);
        self.bars = bars;
        self.levels = vec![0.0; bars];
        let copy = old.len().min(bars);
        self.levels[..copy].copy_from_slice(&old[..copy]);
        self.peaks = vec![0.0; bars];
        self.peak_hold_until = vec![Instant::now(); bars];
        self.build_ranges();
    }

    #[allow(dead_code)]
    pub fn set_sample_rate(&mut self, rate: f32) {
        if (rate - self.sample_rate).abs() > 1.0 {
            self.sample_rate = rate;
            self.build_ranges();
        }
    }

    fn build_ranges(&mut self) {
        let nyquist = FFT_SIZE / 2;
        let bin_hz = self.sample_rate / FFT_SIZE as f32;
        let max_hz = MAX_HZ.min(self.sample_rate / 2.0);
        let ratio = max_hz / MIN_HZ;
        self.ranges.clear();
        for i in 0..self.bars {
            let f0 = MIN_HZ * ratio.powf(i as f32 / self.bars as f32);
            let f1 = MIN_HZ * ratio.powf((i + 1) as f32 / self.bars as f32);
            let mut b0 = (f0 / bin_hz).floor() as usize;
            let mut b1 = (f1 / bin_hz).ceil() as usize;
            b0 = b0.clamp(1, nyquist - 1);
            b1 = b1.clamp(b0 + 1, nyquist);
            self.ranges.push((b0, b1));
        }
    }

    pub fn reset(&mut self) {
        self.levels.fill(0.0);
        self.peaks.fill(0.0);
        self.peak_hold_until.fill(Instant::now());
    }

    pub fn update(&mut self, samples: &[f32]) {
        let n = FFT_SIZE;
        if samples.len() < n {
            // Avoid zero-padding transients when a track starts.
            return;
        }
        let window = &samples[samples.len() - n..];
        let mean = window.iter().sum::<f32>() / n as f32;
        for i in 0..n {
            let sample = window[i] - mean;
            self.buffer[i] = Complex::new(sample * self.window[i], 0.0);
        }

        self.fft.process(&mut self.buffer);

        let scale = FFT_SIZE as f32 / 2.0;
        for (i, (start, end)) in self.ranges.clone().into_iter().enumerate() {
            let count = (end - start).max(1) as f32;
            let mut sum = 0.0;
            for bin in start..end {
                sum += self.buffer[bin].norm();
            }
            let magnitude = sum / count / scale;
            let db = 20.0 * (magnitude + 1e-9).log10();
            let mut level = ((db + 66.0) / 60.0).clamp(0.0, 1.0);
            // Gentle high-frequency tilt so the right side is not dead.
            level = (level * (0.88 + 0.22 * i as f32 / self.bars as f32)).min(1.0);

            let current = self.levels[i];
            self.levels[i] = if level > current {
                current * 0.28 + level * 0.72
            } else {
                current * 0.84 + level * 0.16
            };
            if self.levels[i] >= self.peaks[i] {
                self.peaks[i] = self.levels[i];
                if self.levels[i] >= PEAK_THRESHOLD {
                    self.peak_hold_until[i] = Instant::now() + PEAK_HOLD;
                }
            }
        }
    }

    pub fn decay(&mut self) {
        for level in &mut self.levels {
            *level *= 0.88;
        }
    }

    pub fn decay_peaks(&mut self) {
        let now = Instant::now();
        for (index, peak) in self.peaks.iter_mut().enumerate() {
            if now < self.peak_hold_until[index] {
                continue;
            }
            if *peak > self.levels[index] {
                *peak = (*peak - 0.02).max(self.levels[index]);
            } else {
                *peak = self.levels[index];
            }
        }
    }

    pub fn bars(&self) -> &[f32] {
        &self.levels
    }

    pub fn peaks(&self) -> &[f32] {
        &self.peaks
    }
}

/// Left/right channel values, used for the stereo visualizer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bands {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

/// Two `Spectrum`s driven by the left and right channels of the same audio.
pub struct StereoSpectrum {
    left: Spectrum,
    right: Spectrum,
}

impl StereoSpectrum {
    pub fn new(bars: usize) -> Self {
        Self {
            left: Spectrum::new(bars),
            right: Spectrum::new(bars),
        }
    }

    pub fn resize(&mut self, bars: usize) {
        self.left.resize(bars);
        self.right.resize(bars);
    }

    pub fn reset(&mut self) {
        self.left.reset();
        self.right.reset();
    }

    pub fn update(&mut self, left: &[f32], right: &[f32]) {
        self.left.update(left);
        self.right.update(right);
    }

    pub fn decay(&mut self) {
        self.left.decay();
        self.right.decay();
    }

    pub fn decay_peaks(&mut self) {
        self.left.decay_peaks();
        self.right.decay_peaks();
    }

    pub fn bars(&self) -> Bands {
        Bands {
            left: self.left.bars().to_vec(),
            right: self.right.bars().to_vec(),
        }
    }

    pub fn peaks(&self) -> Bands {
        Bands {
            left: self.left.peaks().to_vec(),
            right: self.right.peaks().to_vec(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeakStyle {
    /// Unicode 16 quarter-height stems (U+1CE49–U+1CE4C): crisp, but missing
    /// from most terminal fonts, where they render as replacement boxes.
    Legacy,
    /// Upper-eighth block (U+2594) from Block Elements, the same range the
    /// bars already need.
    Blocks,
    /// No peak markers.
    Off,
}

impl PeakStyle {
    /// Resolve `auto`, `legacy`, `blocks` or `off`. `auto` keeps the stems
    /// only when the terminal font is known to contain them.
    pub fn resolve(preference: &str, legacy_available: bool) -> Self {
        let auto = || {
            if legacy_available {
                Self::Legacy
            } else {
                Self::Blocks
            }
        };
        match preference.trim().to_ascii_lowercase().as_str() {
            "legacy" | "stems" | "dots" | "unicode" => Self::Legacy,
            "blocks" | "block" | "fallback" | "safe" => Self::Blocks,
            "off" | "none" | "false" | "0" | "no" => Self::Off,
            "auto" | "" => auto(),
            _ => auto(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Legacy => "Legacy stems",
            Self::Blocks => "Block caps",
            Self::Off => "Off",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_peak_styles() {
        assert_eq!(PeakStyle::resolve("legacy", false), PeakStyle::Legacy);
        assert_eq!(PeakStyle::resolve("blocks", true), PeakStyle::Blocks);
        assert_eq!(PeakStyle::resolve("off", true), PeakStyle::Off);
        assert_eq!(PeakStyle::resolve(" AUTO ", true), PeakStyle::Legacy);
        assert_eq!(PeakStyle::resolve("auto", false), PeakStyle::Blocks);
        assert_eq!(PeakStyle::resolve("nonsense", false), PeakStyle::Blocks);
        assert_eq!(PeakStyle::resolve("", true), PeakStyle::Legacy);
    }

    #[test]
    fn stereo_channels_are_analyzed_separately() {
        let mut spectrum = StereoSpectrum::new(48);
        let mut phase = 0.0f32;
        let right = vec![0.0; FFT_SIZE];
        for _ in 0..30 {
            let left: Vec<f32> = (0..FFT_SIZE)
                .map(|_| {
                    phase += 0.04;
                    (phase.sin() * 0.9).to_owned()
                })
                .collect();
            spectrum.update(&left, &right);
            spectrum.decay_peaks();
        }

        let bars = spectrum.bars();
        let left_max = bars.left.iter().cloned().fold(0.0f32, f32::max);
        let right_max = bars.right.iter().cloned().fold(0.0f32, f32::max);
        assert!(left_max > 0.3, "left channel is silent: {left_max}");
        assert!(right_max < 0.01, "right channel leaked: {right_max}");
    }

    #[test]
    fn loud_peak_holds_after_silence() {
        let mut spectrum = Spectrum::new(96);
        let mut phase = 0.0f32;
        for _ in 0..30 {
            let samples: Vec<f32> = (0..FFT_SIZE)
                .map(|_| {
                    phase += 0.04;
                    (phase.sin() * 0.9).to_owned()
                })
                .collect();
            spectrum.update(&samples);
            spectrum.decay_peaks();
        }
        let max_level = spectrum.bars().iter().cloned().fold(0.0f32, f32::max);
        let max_peak = spectrum.peaks().iter().cloned().fold(0.0f32, f32::max);
        println!("loud level={max_level} peak={max_peak}");
        assert!(max_peak > 0.3, "no peak above noise: {max_peak}");

        for _ in 0..10 {
            spectrum.update(&vec![0.0; FFT_SIZE]);
            spectrum.decay_peaks();
        }
        let held = spectrum.peaks().iter().cloned().fold(0.0f32, f32::max);
        let level_now = spectrum.bars().iter().cloned().fold(0.0f32, f32::max);
        println!("after silence level={level_now} held_peak={held}");
        assert!(held > level_now + 0.1, "peak did not hang: {held} vs {level_now}");
    }
}

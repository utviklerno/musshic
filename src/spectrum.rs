//! Real-time FFT spectrum with log-spaced bars, smoothing and peak hold.

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

pub const FFT_SIZE: usize = 4096;
const MIN_HZ: f32 = 30.0;
const MAX_HZ: f32 = 18_000.0;

pub struct Spectrum {
    levels: Vec<f32>,
    peaks: Vec<f32>,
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

    pub fn update(&mut self, samples: &[f32]) {
        let n = FFT_SIZE;
        let available = samples.len().min(n);
        for i in 0..n {
            let sample = if available == 0 {
                0.0
            } else if available == n {
                samples[i]
            } else if i >= n - available {
                samples[i - (n - available)]
            } else {
                0.0
            };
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
            if self.levels[i] > self.peaks[i] {
                self.peaks[i] = self.levels[i];
            }
        }
    }

    pub fn decay(&mut self) {
        for level in &mut self.levels {
            *level *= 0.88;
        }
    }

    pub fn decay_peaks(&mut self) {
        for peak in &mut self.peaks {
            *peak = (*peak - 0.01).max(0.0);
        }
    }

    pub fn bars(&self) -> &[f32] {
        &self.levels
    }

    pub fn peaks(&self) -> &[f32] {
        &self.peaks
    }
}

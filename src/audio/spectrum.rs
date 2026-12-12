use std::f32::consts::TAU;

pub const FFT_SIZE: usize = 256;
pub const BAND_COUNT: usize = 24;

#[derive(Clone, Debug)]
pub struct SpectrumAnalyzer {
    window: [f32; FFT_SIZE],
    cos_tbl: [f32; FFT_SIZE / 2],
    sin_tbl: [f32; FFT_SIZE / 2],
    real: [f32; FFT_SIZE],
    imag: [f32; FFT_SIZE],
    pub bands: [f32; BAND_COUNT],
    pub waveform: [f32; 48],
    pub bass_energy: f32,
}

impl Default for SpectrumAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl SpectrumAnalyzer {
    pub fn new() -> Self {
        let mut window = [0.0f32; FFT_SIZE];
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5 * (1.0 - (TAU * i as f32 / (FFT_SIZE - 1) as f32).cos());
        }
        let mut cos_tbl = [0.0f32; FFT_SIZE / 2];
        let mut sin_tbl = [0.0f32; FFT_SIZE / 2];
        for k in 0..FFT_SIZE / 2 {
            let angle = -TAU * k as f32 / FFT_SIZE as f32;
            cos_tbl[k] = angle.cos();
            sin_tbl[k] = angle.sin();
        }
        Self {
            window,
            cos_tbl,
            sin_tbl,
            real: [0.0; FFT_SIZE],
            imag: [0.0; FFT_SIZE],
            bands: [0.0; BAND_COUNT],
            waveform: [0.0; 48],
            bass_energy: 0.0,
        }
    }

    pub fn decay(&mut self) {
        for b in &mut self.bands {
            *b *= 0.84;
            if *b < 0.005 {
                *b = 0.0;
            }
        }
        for w in &mut self.waveform {
            *w *= 0.82;
        }
        self.bass_energy *= 0.86;
    }

    pub fn analyze_interleaved_i16(&mut self, samples: &[i16]) {
        if samples.len() < FFT_SIZE * 2 {
            self.decay();
            return;
        }
        for i in 0..FFT_SIZE {
            let l = samples[i * 2] as f32;
            let r = samples[i * 2 + 1] as f32;
            let mono = (l + r) * (0.5 / 32768.0);
            self.real[i] = mono * self.window[i];
            self.imag[i] = 0.0;
        }

        // Downsampled waveform for waveform visualizer mode
        let step = FFT_SIZE / self.waveform.len();
        for (idx, out) in self.waveform.iter_mut().enumerate() {
            let si = idx * step * 2;
            let mono = (samples[si] as f32 + samples[si + 1] as f32) * (0.5 / 32768.0);
            *out = *out * 0.35 + mono * 0.65;
        }

        // Bit-reversal permutation
        let mut j = 0usize;
        for i in 1..FFT_SIZE {
            let mut bit = FFT_SIZE >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j ^= bit;
            if i < j {
                self.real.swap(i, j);
                self.imag.swap(i, j);
            }
        }

        // Radix-2 Cooley-Tukey FFT
        let mut len = 2usize;
        while len <= FFT_SIZE {
            let half = len / 2;
            let step = FFT_SIZE / len;
            for start in (0..FFT_SIZE).step_by(len) {
                for k in 0..half {
                    let tw = k * step;
                    let wr = self.cos_tbl[tw];
                    let wi = self.sin_tbl[tw];
                    let even = start + k;
                    let odd = even + half;
                    let tr = wr * self.real[odd] - wi * self.imag[odd];
                    let ti = wr * self.imag[odd] + wi * self.real[odd];
                    self.real[odd] = self.real[even] - tr;
                    self.imag[odd] = self.imag[even] - ti;
                    self.real[even] += tr;
                    self.imag[even] += ti;
                }
            }
            len <<= 1;
        }

        // Map bins 1..127 into 24 logarithmic bands
        let max_bin = FFT_SIZE / 2 - 1;
        let mut bass_acc = 0.0f32;
        for band in 0..BAND_COUNT {
            let t0 = band as f32 / BAND_COUNT as f32;
            let t1 = (band + 1) as f32 / BAND_COUNT as f32;
            let b0 = ((max_bin as f32).powf(t0)).floor() as usize;
            let b1 = ((max_bin as f32).powf(t1)).ceil() as usize;
            let lo = b0.clamp(1, max_bin);
            let hi = b1.clamp(lo + 1, max_bin + 1);
            let mut sum = 0.0f32;
            for bin in lo..hi {
                let mag = self.real[bin].hypot(self.imag[bin]) / (FFT_SIZE as f32 * 0.25);
                sum += mag;
            }
            let avg = sum / (hi - lo) as f32;
            // Perceptual log compression + gentle high-frequency tilt
            let tilt = 1.0 + (band as f32 / BAND_COUNT as f32) * 0.65;
            let val = ((1.0 + avg * 14.0 * tilt).ln() / 2.75).clamp(0.0, 1.0);
            let prev = self.bands[band];
            self.bands[band] = if val > prev {
                prev * 0.35 + val * 0.65
            } else {
                prev * 0.80 + val * 0.20
            };
            if band < 5 {
                bass_acc += self.bands[band];
            }
        }
        let bass = (bass_acc / 5.0).clamp(0.0, 1.0);
        self.bass_energy = if bass > self.bass_energy {
            self.bass_energy * 0.4 + bass * 0.6
        } else {
            self.bass_energy * 0.85 + bass * 0.15
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_wave_produces_nonzero_spectrum() {
        let mut spec = SpectrumAnalyzer::new();
        let mut pcm = Vec::with_capacity(FFT_SIZE * 2);
        for i in 0..FFT_SIZE {
            let s = ((TAU * 440.0 * i as f32 / 44100.0).sin() * 20000.0) as i16;
            pcm.push(s);
            pcm.push(s);
        }
        spec.analyze_interleaved_i16(&pcm);
        let max_band = spec.bands.iter().copied().fold(0.0f32, f32::max);
        assert!(max_band > 0.2, "expected clear spectrum peak, got {max_band}");
    }
}

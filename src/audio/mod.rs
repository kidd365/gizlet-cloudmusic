pub mod decoder;
pub mod spectrum;

use decoder::{DecoderHandle, PcmRingBuffer, OUTPUT_SAMPLE_RATE};
use rayui::ffi;
use spectrum::SpectrumAnalyzer;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const CHANNELS: usize = 2;
const RESERVE_SAMPLES: usize = 4096 * CHANNELS;
const PREROLL_SAMPLES: usize = OUTPUT_SAMPLE_RATE as usize * CHANNELS / 5;
const SPECTRUM_SAMPLES: usize = spectrum::FFT_SIZE * CHANNELS;

static OUTPUT: Mutex<Option<StreamOutput>> = Mutex::new(None);

#[derive(Default)]
struct OutputState {
    playing: AtomicBool,
    finished: AtomicBool,
    underruns: AtomicU64,
    spectrum: Mutex<Option<[i16; SPECTRUM_SAMPLES]>>,
}

struct StreamOutput {
    ring: Arc<PcmRingBuffer>,
    played_frames: Arc<AtomicU64>,
    state: Arc<OutputState>,
    pending: VecDeque<i16>,
    eof: bool,
}

impl StreamOutput {
    fn new(
        ring: Arc<PcmRingBuffer>,
        played_frames: Arc<AtomicU64>,
        state: Arc<OutputState>,
    ) -> Self {
        Self {
            ring,
            played_frames,
            state,
            pending: VecDeque::with_capacity(RESERVE_SAMPLES),
            eof: false,
        }
    }

    fn reset(&mut self) {
        self.pending.clear();
        self.eof = false;
        self.state.playing.store(false, Ordering::Relaxed);
        self.state.finished.store(false, Ordering::Relaxed);
        self.state.spectrum.lock().unwrap().take();
    }

    fn render(&mut self, samples: &mut [i16]) {
        let playing = self.state.playing.load(Ordering::Relaxed);
        let mut written = 0;
        while written < samples.len() {
            if !self.eof && self.pending.len() <= RESERVE_SAMPLES / 2 {
                let minimum = if playing || written > 0 {
                    0
                } else {
                    PREROLL_SAMPLES
                };
                self.eof = self.ring.try_refill(&mut self.pending, minimum);
                if self.pending.len() >= SPECTRUM_SAMPLES {
                    if let Ok(mut snapshot) = self.state.spectrum.try_lock() {
                        *snapshot = Some(std::array::from_fn(|index| self.pending[index]));
                    }
                }
            }
            if self.pending.is_empty() {
                break;
            }
            let count = self.pending.len().min(samples.len() - written);
            for (slot, sample) in samples[written..].iter_mut().zip(self.pending.drain(..count)) {
                *slot = sample;
            }
            written += count;
        }
        samples[written..].fill(0);
        if written > 0 {
            self.played_frames
                .fetch_add((written / CHANNELS) as u64, Ordering::Relaxed);
        }
        if self.eof && self.pending.is_empty() {
            self.state.finished.store(true, Ordering::Release);
        } else if written < samples.len() {
            if playing {
                self.state.underruns.fetch_add(1, Ordering::Relaxed);
                self.state.playing.store(false, Ordering::Relaxed);
            }
        } else {
            self.state.playing.store(true, Ordering::Relaxed);
        }
    }
}

unsafe extern "C" fn render_audio(buffer: *mut std::ffi::c_void, frames: u32) {
    if frames == 0 || buffer.is_null() {
        return;
    }
    let samples = unsafe {
        std::slice::from_raw_parts_mut(buffer.cast::<i16>(), frames as usize * CHANNELS)
    };
    if let Ok(mut output) = OUTPUT.try_lock() {
        if let Some(output) = output.as_mut() {
            output.render(samples);
            return;
        }
    }
    samples.fill(0);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackStatus {
    Stopped,
    Loading,
    Playing,
    Paused,
}

pub struct AudioEngine {
    device_ready: bool,
    stream: Option<ffi::AudioStream>,
    decoder: Option<DecoderHandle>,
    pub status: PlaybackStatus,
    pub spectrum: SpectrumAnalyzer,
    output: Arc<OutputState>,
    pub track_finished: bool,
    pub last_error: Option<String>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    pub fn new() -> Self {
        Self {
            device_ready: false,
            stream: None,
            decoder: None,
            status: PlaybackStatus::Stopped,
            spectrum: SpectrumAnalyzer::new(),
            output: Arc::default(),
            track_finished: false,
            last_error: None,
        }
    }

    /// Must be called from main thread after `InitWindow` (e.g., on first `App::tick()`).
    pub fn ensure_device(&mut self) {
        if self.device_ready {
            return;
        }
        unsafe {
            if !ffi::IsAudioDeviceReady() {
                ffi::InitAudioDevice();
            }
            if ffi::IsAudioDeviceReady() {
                let stream = ffi::LoadAudioStream(OUTPUT_SAMPLE_RATE, 16, CHANNELS as u32);
                if ffi::IsAudioStreamValid(stream) {
                    ffi::SetAudioStreamCallback(stream, Some(render_audio));
                    self.stream = Some(stream);
                }
                self.device_ready = true;
            }
        }
    }

    pub fn activate(&mut self, decoder: DecoderHandle, paused: bool) {
        self.ensure_device();
        self.stop();
        self.last_error = None;
        self.track_finished = false;
        self.status = PlaybackStatus::Loading;
        if let Some(stream) = self.stream {
            let mut output = StreamOutput::new(
                Arc::clone(&decoder.ring),
                Arc::clone(&decoder.status.played_frames),
                Arc::clone(&self.output),
            );
            output.reset();
            *OUTPUT.lock().unwrap() = Some(output);
            self.decoder = Some(decoder);
            if paused {
                self.status = PlaybackStatus::Paused;
            } else {
                unsafe { ffi::PlayAudioStream(stream) };
            }
        } else {
            self.last_error = Some("Audio device unavailable".into());
            self.stop();
        }
    }

    pub fn pause(&mut self) {
        if self.status == PlaybackStatus::Playing || self.status == PlaybackStatus::Loading {
            self.status = PlaybackStatus::Paused;
            if let Some(stream) = self.stream {
                unsafe {
                    ffi::PauseAudioStream(stream);
                }
            }
        }
    }

    pub fn has_decoder(&self) -> bool {
        self.decoder.is_some()
    }

    pub fn resume(&mut self) {
        if self.status == PlaybackStatus::Paused {
            self.status = if self.decoder.is_some() && self.output.playing.load(Ordering::Relaxed) {
                PlaybackStatus::Playing
            } else {
                PlaybackStatus::Loading
            };
            if let (Some(stream), Some(_)) = (self.stream, &self.decoder) {
                unsafe { ffi::PlayAudioStream(stream) };
            }
        }
    }

    pub fn stop(&mut self) {
        if let Some(stream) = self.stream {
            unsafe {
                ffi::StopAudioStream(stream);
            }
            OUTPUT.lock().unwrap().take();
        }
        self.decoder = None;
        self.status = PlaybackStatus::Stopped;
        self.track_finished = false;
    }

    pub fn seek(&mut self, secs: f64) {
        if let Some(dec) = &self.decoder {
            let mut output = OUTPUT.lock().unwrap();
            dec.ring.seek(secs);
            if let Some(output) = output.as_mut() {
                output.reset();
            }
        }
    }

    pub fn position(&self) -> f64 {
        self.decoder
            .as_ref()
            .map(|d| d.status.position())
            .unwrap_or(0.0)
    }

    pub fn duration(&self) -> f64 {
        self.decoder
            .as_ref()
            .map(|d| d.status.duration())
            .unwrap_or(0.0)
    }

    pub fn tick(&mut self, analyze_spectrum: bool) {
        self.ensure_device();
        let Some(dec) = &self.decoder else {
            if analyze_spectrum {
                self.spectrum.decay();
            }
            return;
        };

        let dec_err = dec.status.error.lock().unwrap().take();
        if let Some(err) = dec_err {
            self.last_error = Some(err);
            self.stop();
            return;
        }

        if self.status != PlaybackStatus::Playing && self.status != PlaybackStatus::Loading {
            if analyze_spectrum {
                self.spectrum.decay();
            }
            return;
        }

        if self.output.finished.load(Ordering::Acquire) {
            self.stop();
            self.track_finished = true;
            return;
        }
        self.status = if self.output.playing.load(Ordering::Relaxed) {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Loading
        };
        if analyze_spectrum {
            let snapshot = self.output.spectrum.lock().unwrap().take();
            if let Some(samples) = snapshot {
                self.spectrum.analyze_interleaved_i16(&samples);
            }
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop();
        if std::env::var_os("CLOUDWAVE_AUDIO_STATS").is_some() {
            eprintln!(
                "Audio refill misses: {}",
                self.output.underruns.load(Ordering::Relaxed)
            );
        }
        if let Some(stream) = self.stream.take() {
            unsafe {
                ffi::UnloadAudioStream(stream);
            }
        }
        if self.device_ready {
            unsafe {
                if ffi::IsAudioDeviceReady() {
                    ffi::CloseAudioDevice();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_output() -> StreamOutput {
        StreamOutput::new(PcmRingBuffer::new(), Arc::default(), Arc::default())
    }

    #[test]
    fn callback_preserves_samples_and_drains_tail_without_ui_ticks() {
        let mut output = test_output();
        let source: Vec<i16> = (0..PREROLL_SAMPLES + 74).map(|index| index as i16).collect();
        assert!(output.ring.push_blocking(&source, &AtomicBool::new(false)));
        output.ring.set_eof();
        let mut buffer = [0; 384];
        for chunk in source.chunks(buffer.len()) {
            assert!(!output.state.finished.load(Ordering::Acquire));
            output.render(&mut buffer);
            assert_eq!(&buffer[..chunk.len()], chunk);
            assert!(buffer[chunk.len()..].iter().all(|sample| *sample == 0));
        }
        assert!(output.state.finished.load(Ordering::Acquire));
        assert_eq!(output.played_frames.load(Ordering::Relaxed), (source.len() / CHANNELS) as u64);
        assert_eq!(output.state.underruns.load(Ordering::Relaxed), 0);
        assert!(output.state.spectrum.lock().unwrap().is_some());
    }

    #[test]
    fn starvation_rebuffers_without_finishing_or_advancing_the_clock() {
        let mut output = test_output();
        let cancel = AtomicBool::new(false);
        let mut buffer = [9; 256];
        assert!(output.ring.push_blocking(&[1; 256], &cancel));
        output.render(&mut buffer);
        assert_eq!(buffer, [0; 256]);
        assert_eq!(output.played_frames.load(Ordering::Relaxed), 0);
        assert!(output.ring.push_blocking(&vec![2; PREROLL_SAMPLES], &cancel));
        output.render(&mut buffer);
        assert_eq!(buffer, [1; 256]);
        let mut bulk = vec![0; PREROLL_SAMPLES];
        output.render(&mut bulk);
        assert!(bulk.iter().all(|sample| *sample == 2));
        let frames = output.played_frames.load(Ordering::Relaxed);
        for _ in 0..3 {
            output.render(&mut buffer);
            assert_eq!(buffer, [0; 256]);
        }
        assert_eq!(output.played_frames.load(Ordering::Relaxed), frames);
        assert_eq!(output.state.underruns.load(Ordering::Relaxed), 1);
        assert!(!output.state.finished.load(Ordering::Acquire));
        assert!(output.ring.push_blocking(&[3; 256], &cancel));
        output.ring.set_eof();
        output.render(&mut buffer);
        assert_eq!(buffer, [3; 256]);
        assert!(output.state.finished.load(Ordering::Acquire));
    }
}

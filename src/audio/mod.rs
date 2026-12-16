pub mod decoder;
pub mod spectrum;

use decoder::{DecoderHandle, OUTPUT_SAMPLE_RATE};
use rayui::ffi;
use spectrum::SpectrumAnalyzer;
use std::sync::atomic::Ordering;

const STREAM_BUFFER_FRAMES: usize = 4096;
const STREAM_BUFFER_SAMPLES: usize = STREAM_BUFFER_FRAMES * 2;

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
    scratch: Vec<i16>,
    pub track_finished: bool,
    pub last_error: Option<String>,
    pub underruns: u64,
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
            scratch: vec![0i16; STREAM_BUFFER_SAMPLES],
            track_finished: false,
            last_error: None,
            underruns: 0,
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
                ffi::SetAudioStreamBufferSizeDefault(STREAM_BUFFER_FRAMES as i32);
                let stream = ffi::LoadAudioStream(OUTPUT_SAMPLE_RATE, 16, 2);
                self.stream = Some(stream);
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
        self.decoder = Some(decoder);
        if let Some(stream) = self.stream {
            unsafe {
                ffi::PlayAudioStream(stream);
            }
            if paused {
                self.pause();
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
            self.status = if self.decoder.as_ref().is_none_or(|decoder| decoder.status.buffering.load(Ordering::Relaxed)) {
                PlaybackStatus::Loading
            } else { PlaybackStatus::Playing };
            if let Some(stream) = self.stream {
                unsafe {
                    ffi::ResumeAudioStream(stream);
                }
            }
        }
    }

    pub fn stop(&mut self) {
        if let Some(mut dec) = self.decoder.take() {
            dec.stop();
        }
        if let Some(stream) = self.stream {
            unsafe {
                ffi::StopAudioStream(stream);
            }
        }
        self.status = PlaybackStatus::Stopped;
        self.track_finished = false;
    }

    pub fn seek(&mut self, secs: f64) {
        if let Some(dec) = &self.decoder {
            dec.seek(secs);
            dec.ring.clear();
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

        if self.status == PlaybackStatus::Loading && dec.ring.len() > 0 {
            self.status = PlaybackStatus::Playing;
        }

        if self.status != PlaybackStatus::Playing && self.status != PlaybackStatus::Loading {
            if analyze_spectrum {
                self.spectrum.decay();
            }
            return;
        }

        let Some(stream) = self.stream else {
            return;
        };

        let mut pumped = 0;
        let mut finished_now = false;
        while pumped < 3 && unsafe { ffi::IsAudioStreamProcessed(stream) } {
            let (read_samples, eof) = dec.ring.pop_chunk(&mut self.scratch);
            if read_samples > 0 {
                if read_samples < self.scratch.len() {
                    self.scratch[read_samples..].fill(0);
                }
                unsafe {
                    ffi::UpdateAudioStream(
                        stream,
                        self.scratch.as_ptr().cast(),
                        STREAM_BUFFER_FRAMES as i32,
                    );
                }
                dec.status
                    .played_frames
                    .fetch_add((read_samples / 2) as u64, Ordering::Relaxed);
                if analyze_spectrum && read_samples >= spectrum::FFT_SIZE * 2 {
                    self.spectrum.analyze_interleaved_i16(&self.scratch);
                }
                pumped += 1;
                if eof {
                    finished_now = true;
                    break;
                }
            } else if eof {
                finished_now = true;
                break;
            } else {
                if dec.ring.len() == 0 {
                    if self.status == PlaybackStatus::Playing && pumped == 0 {
                        self.underruns += 1;
                        self.status = PlaybackStatus::Loading;
                    }
                    break;
                }
            }
        }

        if finished_now {
            self.track_finished = true;
            self.status = PlaybackStatus::Stopped;
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop();
        if std::env::var_os("CLOUDWAVE_AUDIO_STATS").is_some() {
            eprintln!("Audio refill misses: {}", self.underruns);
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

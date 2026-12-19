pub mod decoder;
pub mod effects;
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

#[derive(Clone, Default)]
pub(crate) struct RemoteAudio(Arc<Mutex<RemoteState>>);

#[derive(Default)]
struct RemoteState {
    playing: bool,
    volume: f32,
    reset: u64,
    buffered: u32,
    latency: u32,
}

impl RemoteAudio {
    pub(crate) fn set_latency(&self, frames: u32) {
        self.0.lock().unwrap().latency = frames;
    }

    pub(crate) fn delay_ms(&self) -> u64 {
        let state = self.0.lock().unwrap();
        u64::from(state.buffered) * 1000 / u64::from(OUTPUT_SAMPLE_RATE)
    }

    fn suspend(&self, flush: bool) {
        let mut state = self.0.lock().unwrap();
        state.playing = false;
        state.buffered = 0;
        if flush {
            state.reset = state.reset.wrapping_add(1);
        }
    }

    pub(crate) fn render(&self, samples: &mut [i16]) -> (u64, bool) {
        let mut state = self.0.lock().unwrap();
        if state.playing {
            if let Some(output) = OUTPUT.lock().unwrap().as_mut() {
                let before = output.played_frames.load(Ordering::Relaxed);
                output.render(samples);
                let frames = output
                    .played_frames
                    .load(Ordering::Relaxed)
                    .saturating_sub(before);
                state.buffered = state
                    .buffered
                    .saturating_add(frames as u32)
                    .min(state.latency);
                if state.volume < 1. {
                    for sample in samples {
                        *sample = (f32::from(*sample) * state.volume) as i16;
                    }
                }
                return (state.reset, true);
            }
        }
        (state.reset, false)
    }
}

#[derive(Default)]
struct OutputState {
    handed_off: AtomicBool,
    playing: AtomicBool,
    finished: AtomicBool,
    underruns: AtomicU64,
    spectrum: Mutex<Option<[i16; SPECTRUM_SAMPLES]>>,
}

struct StreamOutput {
    next: Option<Box<StreamOutput>>,
    fade_start: u64,
    fade_frames: u64,
    effects: effects::Processor,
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
            next: None,
            fade_start: u64::MAX,
            fade_frames: 0,
            effects: effects::Sound::default().processor(None),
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
        for block in samples.chunks_mut(1024) {
            let before = self.played_frames.load(Ordering::Relaxed);
            let written = self.read(block);
            let Some(next) = self.next.as_mut() else {
                continue;
            };
            if Arc::ptr_eq(&self.state, &next.state) {
                continue;
            }
            let ended = self.eof && self.pending.is_empty();
            let overlap = if self.fade_frames > 0 {
                self.fade_start
                    .saturating_sub(before)
                    .min((written / 2) as u64) as usize
                    * 2
            } else {
                written
            };
            if !ended && overlap >= written {
                continue;
            }
            let mut scratch = [0i16; 1024];
            let requested = if ended { block.len() } else { written };
            let got = next.read(&mut scratch[..requested - overlap]);
            for (offset, incoming) in scratch[..got].iter().copied().enumerate() {
                let index = overlap + offset;
                if index >= written {
                    block[index] = incoming;
                } else {
                    let phase = (before + index as u64 / 2).saturating_sub(self.fade_start) as f32
                        / self.fade_frames as f32;
                    let ratio = phase.min(1.);
                    block[index] =
                        (block[index] as f32 * (1. - ratio) + incoming as f32 * ratio) as i16;
                }
            }
            if ended {
                std::mem::swap(&mut self.ring, &mut next.ring);
                std::mem::swap(&mut self.pending, &mut next.pending);
                std::mem::swap(&mut self.played_frames, &mut next.played_frames);
                std::mem::swap(&mut self.effects, &mut next.effects);
                self.eof = next.eof;
                let old = std::mem::replace(&mut self.state, Arc::clone(&next.state));
                self.fade_start = u64::MAX;
                self.fade_frames = 0;
                old.handed_off.store(true, Ordering::Release);
            }
        }
    }

    fn read(&mut self, samples: &mut [i16]) -> usize {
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
        self.effects.process(&mut samples[..written]);
        if written > 0 {
            self.played_frames
                .fetch_add((written / CHANNELS) as u64, Ordering::Relaxed);
        }
        if self.eof && self.pending.is_empty() {
            if self
                .next
                .as_ref()
                .is_none_or(|next| Arc::ptr_eq(&next.state, &self.state))
            {
                self.state.finished.store(true, Ordering::Release);
            }
        } else if written < samples.len() {
            if playing {
                self.state.underruns.fetch_add(1, Ordering::Relaxed);
                self.state.playing.store(false, Ordering::Relaxed);
            }
        } else {
            self.state.playing.store(true, Ordering::Relaxed);
        }
        written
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
    next: Option<(DecoderHandle, Arc<OutputState>)>,
    pub transitioned: bool,
    device_ready: bool,
    stream: Option<ffi::AudioStream>,
    remote: Option<RemoteAudio>,
    volume: f32,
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
    pub fn source_spec(&self) -> Option<(u64, u64)> {
        let status = &self.decoder.as_ref()?.status;
        let rate = status.source_rate.load(Ordering::Relaxed);
        (rate > 0).then(|| (rate, status.source_bits.load(Ordering::Relaxed)))
    }
    pub fn effects(&mut self, processor: effects::Processor) {
        if let Some(output) = OUTPUT.lock().unwrap().as_mut() {
            output.effects = processor;
        }
    }

    pub fn volume(&mut self, ratio: f32) {
        self.volume = ratio.clamp(0., 1.);
        if let Some(remote) = &self.remote {
            remote.0.lock().unwrap().volume = self.volume;
        }
        if let Some(stream) = self.stream {
            unsafe {
                ffi::SetAudioStreamVolume(stream, self.volume);
            }
        }
    }

    pub(crate) fn route(&mut self, target: Option<RemoteAudio>) {
        let running = self.has_decoder() && self.status != PlaybackStatus::Paused;
        if let Some(old) = self.remote.take() {
            old.suspend(true);
        } else if running {
            if let Some(stream) = self.stream {
                unsafe { ffi::StopAudioStream(stream) };
            }
        }
        self.remote = target;
        if running {
            self.play_output();
        }
    }

    fn play_output(&mut self) {
        if let Some(remote) = &self.remote {
            let mut state = remote.0.lock().unwrap();
            state.volume = self.volume;
            state.playing = true;
        } else if let Some(stream) = self.stream {
            unsafe { ffi::PlayAudioStream(stream) };
        } else {
            self.last_error = Some("Audio device unavailable".into());
            self.stop();
        }
    }

    pub fn cancel_next(&mut self) {
        if self.next.is_some() {
            let mut output = OUTPUT.lock().unwrap();
            if self.output.handed_off.load(Ordering::Acquire) {
                return;
            }
            if let Some(output) = output.as_mut() {
                output.next = None;
            }
            self.next = None;
        }
    }

    pub fn prepare(
        &mut self,
        decoder: DecoderHandle,
        crossfade: u8,
        processor: effects::Processor,
    ) {
        let mut next = StreamOutput::new(
            Arc::clone(&decoder.ring),
            Arc::clone(&decoder.status.played_frames),
            Arc::default(),
        );
        next.effects = processor;
        let duration = self.duration();
        let fade = f64::from(crossfade)
            .min(duration / 2.)
            .min(decoder.status.duration() / 2.);
        let state = Arc::clone(&next.state);
        let next = Box::new(next);
        if let Some(output) = OUTPUT.lock().unwrap().as_mut() {
            output.fade_frames = (fade * f64::from(OUTPUT_SAMPLE_RATE)) as u64;
            output.fade_start = ((duration - fade) * f64::from(OUTPUT_SAMPLE_RATE)) as u64;
            output.next = Some(next);
            self.next = Some((decoder, state));
        }
    }
    pub fn new() -> Self {
        Self {
            next: None,
            transitioned: false,
            device_ready: false,
            stream: None,
            remote: None,
            volume: 1.,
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
        self.output.handed_off.store(false, Ordering::Relaxed);
        self.status = PlaybackStatus::Loading;
        if self.stream.is_some() || self.remote.is_some() {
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
                self.play_output();
            }
        } else {
            self.last_error = Some("Audio device unavailable".into());
            self.stop();
        }
    }

    pub fn pause(&mut self) {
        if self.status == PlaybackStatus::Playing || self.status == PlaybackStatus::Loading {
            self.status = PlaybackStatus::Paused;
            if let Some(remote) = &self.remote {
                remote.suspend(true);
            } else if let Some(stream) = self.stream {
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
            if self.has_decoder() {
                self.play_output();
            }
        }
    }

    pub fn stop(&mut self) {
        self.next = None;
        self.transitioned = false;
        if let Some(remote) = &self.remote {
            remote.suspend(self.has_decoder() && !self.output.finished.load(Ordering::Acquire));
        }
        if let Some(stream) = self.stream {
            unsafe {
                ffi::StopAudioStream(stream);
            }
        }
        if self.decoder.is_some() {
            OUTPUT.lock().unwrap().take();
        }
        self.decoder = None;
        self.status = PlaybackStatus::Stopped;
        self.track_finished = false;
    }

    pub fn seek(&mut self, secs: f64) {
        self.cancel_next();
        if let Some(dec) = &self.decoder {
            let mut remote = self.remote.as_ref().map(|remote| remote.0.lock().unwrap());
            if let Some(state) = &mut remote {
                state.reset = state.reset.wrapping_add(1);
                state.buffered = 0;
            }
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
        if self.output.handed_off.swap(false, Ordering::Acquire) {
            if let Some((decoder, state)) = self.next.take() {
                if let Some(output) = OUTPUT.lock().unwrap().as_mut() {
                    output.next = None;
                }
                decoder.active.store(true, Ordering::Relaxed);
                self.decoder = Some(decoder);
                state.underruns.fetch_add(
                    self.output.underruns.load(Ordering::Relaxed),
                    Ordering::Relaxed,
                );
                self.output = state;
                self.transitioned = true;
            }
        }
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
    fn remote_output_only_advances_when_enabled_and_limits_lyric_delay() {
        let output = test_output();
        let frames = output.played_frames.clone();
        assert!(output.ring.push_blocking(&[1200; 4000], &AtomicBool::new(false)));
        output.ring.set_eof();
        *OUTPUT.lock().unwrap() = Some(output);
        let remote = RemoteAudio::default();
        remote.set_latency(441);
        let mut samples = [0; 1764];
        assert_eq!(remote.render(&mut samples), (0, false));
        assert_eq!(frames.load(Ordering::Relaxed), 0);
        let mut engine = AudioEngine::new();
        engine.route(Some(remote.clone()));
        engine.volume(0.5);
        engine.play_output();
        assert_eq!(remote.render(&mut samples), (0, true));
        assert!(samples.iter().all(|sample| *sample == 600));
        assert_eq!(remote.delay_ms(), 10);
        engine.route(None);
        assert_eq!(remote.render(&mut samples), (1, false));
        assert_eq!(remote.delay_ms(), 0);
        assert_eq!(frames.load(Ordering::Relaxed), 882);
        OUTPUT.lock().unwrap().take();
    }

    #[test]
    fn same_callback_handoff_and_overlap_accounting() {
        for fade in [0usize, 250] {
            let mut output = test_output();
            let next = test_output();
            let cancel = AtomicBool::new(false);
            let old = output.state.clone();
            assert!(output.ring.push_blocking(&[20000; 2000], &cancel));
            assert!(next.ring.push_blocking(&[10000; 4000], &cancel));
            output.ring.set_eof();
            next.ring.set_eof();
            output.fade_frames = fade as u64;
            output.fade_start = 1000 - fade as u64;
            output.next = Some(Box::new(next));
            let mut result = vec![0; (3000 - fade) * 2];
            output.render(&mut result);
            assert!(old.handed_off.load(Ordering::Acquire));
            assert_eq!(output.played_frames.load(Ordering::Relaxed), 2000);
            assert!(result.iter().all(|value| (10000..=20000).contains(value)));
            assert_eq!(old.underruns.load(Ordering::Relaxed), 0);
            assert_eq!(output.state.underruns.load(Ordering::Relaxed), 0);
            assert_eq!(
                result
                    .iter()
                    .filter(|value| **value < 20000 && **value > 10000)
                    .count(),
                fade.saturating_sub(1) * 2
            );
        }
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

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

pub const OUTPUT_SAMPLE_RATE: u32 = 44_100;
static QUALITY: AtomicBool = AtomicBool::new(false);
pub fn set_quality(enabled: bool) {
    QUALITY.store(enabled, Ordering::Relaxed);
}
const RING_CAP_SAMPLES: usize = OUTPUT_SAMPLE_RATE as usize * 2 * 3; // ~3 seconds stereo

pub struct PcmRingBuffer {
    inner: Mutex<RingInner>,
    space_available: Condvar,
}

struct RingInner {
    buf: VecDeque<i16>,
    seek: Option<f64>,
    eof: bool,
    closed: bool,
}

impl PcmRingBuffer {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(RingInner {
                buf: VecDeque::with_capacity(RING_CAP_SAMPLES),
                seek: None,
                eof: false,
                closed: false,
            }),
            space_available: Condvar::new(),
        })
    }

    pub fn seek(&self, seconds: f64) {
        let mut inner = self.inner.lock().unwrap();
        inner.buf.clear();
        inner.eof = false;
        inner.seek = Some(seconds.max(0.0));
        self.space_available.notify_all();
    }

    fn take_seek(&self) -> Option<f64> {
        let mut inner = self.inner.lock().unwrap();
        while inner.eof && !inner.closed {
            inner = self.space_available.wait(inner).unwrap();
        }
        inner.seek.take()
    }

    pub fn close(&self) {
        let mut g = self.inner.lock().unwrap();
        g.closed = true;
        self.space_available.notify_all();
    }

    pub fn set_eof(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.eof = inner.seek.is_none();
    }

    pub fn push_blocking(&self, samples: &[i16], cancel: &AtomicBool) -> bool {
        let mut offset = 0;
        while offset < samples.len() {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            let mut g = self.inner.lock().unwrap();
            while g.buf.len() >= RING_CAP_SAMPLES && !g.closed && !cancel.load(Ordering::Relaxed) {
                let (ng, _) = self
                    .space_available
                    .wait_timeout(g, Duration::from_millis(50))
                    .unwrap();
                g = ng;
            }
            if g.closed || cancel.load(Ordering::Relaxed) {
                return false;
            }
            if g.seek.is_some() {
                return true;
            }
            let room = RING_CAP_SAMPLES.saturating_sub(g.buf.len());
            let take = room.min(samples.len() - offset);
            g.buf.extend(&samples[offset..offset + take]);
            offset += take;
        }
        true
    }

    pub fn try_refill(&self, pending: &mut VecDeque<i16>, minimum: usize) -> bool {
        let Ok(mut inner) = self.inner.try_lock() else {
            return false;
        };
        if !inner.eof && inner.buf.len() < minimum {
            return false;
        }
        let count = inner.buf.len().min(pending.capacity() - pending.len());
        if count > 0 {
            pending.extend(inner.buf.drain(..count));
            self.space_available.notify_one();
        }
        inner.eof && inner.buf.is_empty()
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().buf.len()
    }

    pub fn ready(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.buf.len() >= super::PREROLL_SAMPLES || (inner.eof && !inner.buf.is_empty())
    }
}

struct DownloadState {
    written: u64,
    total_len: Option<u64>,
    done: bool,
    failed: Option<String>,
}

struct ProgressiveMediaSource {
    file: File,
    pos: u64,
    state: Arc<(Mutex<DownloadState>, Condvar)>,
    cancel: Arc<AtomicBool>,
}

impl Read for ProgressiveMediaSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "cancelled",
                ));
            }
            let (lock, cvar) = &*self.state;
            let mut st = lock.lock().unwrap();
            while self.pos >= st.written && !st.done && !self.cancel.load(Ordering::Relaxed) {
                let (nst, _) = cvar.wait_timeout(st, Duration::from_millis(50)).unwrap();
                st = nst;
            }
            if self.cancel.load(Ordering::Relaxed) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "cancelled",
                ));
            }
            if let Some(err) = st.failed.as_ref() {
                if self.pos >= st.written {
                    return Err(std::io::Error::other(err.clone()));
                }
            }
            if self.pos >= st.written && st.done {
                return Ok(0);
            }
            let max_read = (st.written - self.pos) as usize;
            drop(st);
            let want = buf.len().min(max_read);
            self.file.seek(SeekFrom::Start(self.pos))?;
            let n = self.file.read(&mut buf[..want])?;
            self.pos += n as u64;
            if n > 0 {
                return Ok(n);
            }
        }
    }
}

impl Seek for ProgressiveMediaSource {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let (lock, cvar) = &*self.state;
        let target = {
            let st = lock.lock().unwrap();
            match pos {
                SeekFrom::Start(p) => p,
                SeekFrom::Current(d) => (self.pos as i64 + d).max(0) as u64,
                SeekFrom::End(d) => {
                    let end = st.total_len.unwrap_or(st.written) as i64;
                    (end + d).max(0) as u64
                }
            }
        };
        let mut st = lock.lock().unwrap();
        while target > st.written && !st.done && !self.cancel.load(Ordering::Relaxed) {
            let (nst, _) = cvar.wait_timeout(st, Duration::from_millis(50)).unwrap();
            st = nst;
        }
        let clamped = target.min(st.written);
        self.pos = clamped;
        self.file.seek(SeekFrom::Start(clamped))?;
        Ok(clamped)
    }
}

impl MediaSource for ProgressiveMediaSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        let st = self.state.0.lock().unwrap();
        st.total_len.or(if st.done { Some(st.written) } else { None })
    }
}

#[derive(Clone)]
pub struct DecoderStatus {
    pub source_rate: Arc<AtomicU64>,
    pub source_bits: Arc<AtomicU64>,
    pub duration_secs: Arc<AtomicU64>,
    pub played_frames: Arc<AtomicU64>,
    pub error: Arc<Mutex<Option<String>>>,
}

impl DecoderStatus {
    pub fn set_duration(&self, secs: f64) {
        self.duration_secs.store(secs.to_bits(), Ordering::Relaxed);
    }

    pub fn duration(&self) -> f64 {
        f64::from_bits(self.duration_secs.load(Ordering::Relaxed))
    }

    pub fn position(&self) -> f64 {
        self.played_frames.load(Ordering::Relaxed) as f64 / OUTPUT_SAMPLE_RATE as f64
    }
}

type Cached = Box<dyn FnOnce(PathBuf) + Send>;
type MediaInput = (Box<dyn MediaSource>, Option<thread::JoinHandle<()>>);

#[derive(Default)]
struct Source {
    url: String,
    path: PathBuf,
    extension: String,
    duration: f64,
    on_cached: Option<Cached>,
    section: Option<(f64, f64)>,
}

pub struct DecoderHandle {
    pub active: Arc<AtomicBool>,
    pub ring: Arc<PcmRingBuffer>,
    pub status: DecoderStatus,
    cancel: Arc<AtomicBool>,
}

impl DecoderHandle {
    pub fn prefetch(
        url: String,
        path: PathBuf,
        extension: String,
        duration: f64,
        on_cached: Option<Cached>,
    ) -> Self {
        Self::open(
            Source {
                url,
                path,
                extension,
                duration,
                on_cached,
                ..Default::default()
            },
            0.,
            false,
        )
    }
    pub fn file(path: PathBuf, file: &crate::local::FileTrack, duration: f64, resume: f64) -> Self {
        let section = file.cue.map(|_| (file.start_ms as f64 / 1000., duration));
        Self::open(
            Source {
                path,
                extension: file.format(),
                duration,
                section,
                ..Default::default()
            },
            resume,
            true,
        )
    }

    pub fn spawn(
        url: String,
        cache_path: PathBuf,
        ext_hint: String,
        initial_duration_secs: f64,
        on_cached: Option<Box<dyn FnOnce(PathBuf) + Send>>,
    ) -> Self {
        Self::open(
            Source {
                url,
                path: cache_path,
                extension: ext_hint,
                duration: initial_duration_secs,
                on_cached,
                ..Default::default()
            },
            0.,
            true,
        )
    }

    fn open(source: Source, resume: f64, playing: bool) -> Self {
        let ring = PcmRingBuffer::new();
        let active = Arc::new(AtomicBool::new(playing));
        let started = active.clone();
        if resume > 0. || source.section.is_some_and(|(start, _)| start > 0.) {
            ring.seek(resume);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let status = DecoderStatus {
            source_rate: Arc::default(),
            source_bits: Arc::default(),
            duration_secs: Arc::new(AtomicU64::new(source.duration.to_bits())),
            played_frames: Arc::new(AtomicU64::new((resume * OUTPUT_SAMPLE_RATE as f64) as u64)),
            error: Arc::new(Mutex::new(None)),
        };
        let output = Arc::clone(&ring);
        let progress = status.clone();
        let cancelled = Arc::clone(&cancel);

        if let Err(error) = thread::Builder::new()
            .name("ncm-decoder".into())
            .spawn(move || {
                decoder_main(source, output, progress, cancelled, started);
            })
        {
            *status.error.lock().unwrap() = Some(error.to_string());
        }

        Self {
            active,
            ring,
            status,
            cancel,
        }
    }

    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.ring.close();
    }
}

impl Drop for DecoderHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn open_media_source(
    url: &str,
    cache_path: &PathBuf,
    cancel: &Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    on_cached: Option<Box<dyn FnOnce(PathBuf) + Send>>,
) -> Result<MediaInput, String> {
    if url.is_empty() {
        let file = File::open(cache_path).map_err(|e| format!("Cache open failed: {e}"))?;
        return Ok((Box::new(file), None));
    }

    if let Some(parent) = cache_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    static NEXT_DOWNLOAD: AtomicU64 = AtomicU64::new(1);
    let serial = NEXT_DOWNLOAD.fetch_add(1, Ordering::Relaxed);
    let part_path = cache_path.with_extension(format!("{}-{serial}.part", std::process::id()));
    let writer = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&part_path)
        .map_err(|e| format!("Temp cache file error: {e}"))?;
    let reader = File::open(&part_path).map_err(|e| format!("Temp read error: {e}"))?;

    let state = Arc::new((
        Mutex::new(DownloadState {
            written: 0,
            total_len: None,
            done: false,
            failed: None,
        }),
        Condvar::new(),
    ));

    let dl_state = Arc::clone(&state);
    let dl_cancel = Arc::clone(cancel);
    let dl_url = url.to_string();
    let dl_thread = thread::Builder::new()
        .name("ncm-stream-dl".into())
        .spawn(move || {
            stream_download(
                dl_url, writer, part_path, dl_state, dl_cancel, active, on_cached,
            );
        })
        .map_err(|e| format!("Download thread error: {e}"))?;

    Ok((
        Box::new(ProgressiveMediaSource {
            file: reader,
            pos: 0,
            state,
            cancel: Arc::clone(cancel),
        }),
        Some(dl_thread),
    ))
}

fn stream_download(
    url: String,
    mut writer: File,
    part_path: PathBuf,
    state: Arc<(Mutex<DownloadState>, Condvar)>,
    cancel: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    on_cached: Option<Box<dyn FnOnce(PathBuf) + Send>>,
) {
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_body(Some(Duration::from_secs(30)))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let resp = match agent.get(&url).call() {
        Ok(r) => r,
        Err(e) => {
            let (lock, cvar) = &*state;
            let mut st = lock.lock().unwrap();
            st.failed = Some(format!("HTTP error: {e}"));
            st.done = true;
            cvar.notify_all();
            let _ = fs::remove_file(&part_path);
            return;
        }
    };

    let content_len = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    {
        let (lock, cvar) = &*state;
        let mut st = lock.lock().unwrap();
        st.total_len = content_len;
        cvar.notify_all();
    }

    let mut body = resp.into_body();
    let mut reader = body.as_reader();
    let mut buf = [0u8; 32 * 1024];
    let mut success = false;
    loop {
        while !active.load(Ordering::Relaxed)
            && !cancel.load(Ordering::Relaxed)
            && state.0.lock().unwrap().written >= 1024 * 1024
        {
            thread::sleep(Duration::from_millis(30));
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        match reader.read(&mut buf) {
            Ok(0) => {
                let written = state.0.lock().unwrap().written;
                success = content_len.is_none_or(|total| total == written) && written > 0;
                break;
            }
            Ok(n) => {
                if let Err(error) = writer.write_all(&buf[..n]) {
                    state.0.lock().unwrap().failed = Some(format!("Cache write error: {error}"));
                    break;
                }
                let (lock, cvar) = &*state;
                let mut st = lock.lock().unwrap();
                st.written += n as u64;
                cvar.notify_all();
            }
            Err(e) => {
                let (lock, cvar) = &*state;
                let mut st = lock.lock().unwrap();
                st.failed = Some(format!("Stream read error: {e}"));
                cvar.notify_all();
                break;
            }
        }
    }
    success &= writer.flush().is_ok();
    drop(writer);
    if success && !cancel.load(Ordering::Relaxed) {
        if let Some(callback) = on_cached {
            callback(part_path.clone());
        }
    }
    let _ = fs::remove_file(&part_path);

    let (lock, cvar) = &*state;
    let mut st = lock.lock().unwrap();
    if !success && st.failed.is_none() && !cancel.load(Ordering::Relaxed) {
        st.failed = Some("Incomplete stream".to_string());
    }
    st.done = true;
    cvar.notify_all();
}

fn decoder_main(
    source: Source,
    ring: Arc<PcmRingBuffer>,
    status: DecoderStatus,
    cancel: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
) {
    let Source {
        url,
        path: cache_path,
        extension: ext_hint,
        section,
        on_cached,
        ..
    } = source;
    let (source, dl_thread) = match open_media_source(&url, &cache_path, &cancel, active, on_cached)
    {
        Ok(pair) => pair,
        Err(e) => {
            *status.error.lock().unwrap() = Some(e);
            return;
        }
    };

    let mss = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if !ext_hint.is_empty() {
        hint.with_extension(&ext_hint.to_ascii_lowercase());
    }

    let probed = match symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions {
            enable_gapless: true,
            ..Default::default()
        },
        &crate::local::options(),
    ) {
        Ok(p) => p,
        Err(e) => {
            *status.error.lock().unwrap() = Some(format!("Audio probe error: {e}"));
            if let Some(t) = dl_thread {
                cancel.store(true, Ordering::Relaxed);
                let _ = t.join();
            }
            return;
        }
    };

    let mut format = probed.format;
    let Some(track) = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .cloned()
    else {
        *status.error.lock().unwrap() = Some("No audio track found".into());
        return;
    };

    let track_id = track.id;
    status.source_rate.store(
        u64::from(track.codec_params.sample_rate.unwrap_or(0)),
        Ordering::Relaxed,
    );
    status.source_bits.store(
        u64::from(track.codec_params.bits_per_sample.unwrap_or(0)),
        Ordering::Relaxed,
    );
    let time_base = track.codec_params.time_base;
    if let (Some(tb), Some(n_frames)) = (time_base, track.codec_params.n_frames) {
        let time = tb.calc_time(n_frames);
        let secs = time.seconds as f64 + time.frac;
        if secs > 0.5 && section.is_none() {
            status.set_duration(secs);
        }
    }

    let mut decoder = match symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
    {
        Ok(d) => d,
        Err(e) => {
            *status.error.lock().unwrap() = Some(format!("Codec error: {e}"));
            return;
        }
    };

    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut resampler = LinearStereoResampler::new();
    let mut filter = QUALITY.load(Ordering::Relaxed).then(AntiAlias::default);
    let mut pcm_out = Vec::with_capacity(8192);
    let offset = section.map_or(0., |(start, _)| start);
    let mut left =
        section.map(|(_, duration)| (duration * OUTPUT_SAMPLE_RATE as f64).round() as usize);
    let mut discard = 0usize;
    let mut decoded_any = false;

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        if let Some(seconds) = ring.take_seek() {
            let seconds = if status.duration() > 0. {
                seconds.min((status.duration() - 0.001).max(0.))
            } else {
                seconds
            };
            let target = SeekTo::Time {
                time: Time::from(offset + seconds),
                track_id: Some(track_id),
            };
            if let Ok(seeked) = format.seek(SeekMode::Accurate, target) {
                decoder.reset();
                resampler.reset();
                if let Some(filter) = filter.as_mut() {
                    *filter = AntiAlias::default();
                }
                let actual_secs = time_base
                    .map(|base| {
                        let time = base.calc_time(seeked.actual_ts);
                        time.seconds as f64 + time.frac
                    })
                    .unwrap_or(offset + seconds);
                discard = ((offset + seconds - actual_secs).max(0.) * OUTPUT_SAMPLE_RATE as f64)
                    .round() as usize;
                left = section.map(|(_, duration)| {
                    ((duration - seconds) * OUTPUT_SAMPLE_RATE as f64).round() as usize
                });
                let new_frames = (seconds * OUTPUT_SAMPLE_RATE as f64).round() as u64;
                status.played_frames.store(new_frames, Ordering::Relaxed);
            } else {
                *status.error.lock().unwrap() = Some("Seek failed".into());
                break;
            }
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                if !decoded_any {
                    *status.error.lock().unwrap() = Some("No decodable audio".into());
                    break;
                }
                ring.set_eof();
                continue;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(error) => {
                if !cancel.load(Ordering::Relaxed) {
                    *status.error.lock().unwrap() = Some(error.to_string());
                }
                break;
            }
        };

        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                let frames = decoded.frames();
                if frames == 0 {
                    continue;
                }
                let sbuf = sample_buf.get_or_insert_with(|| {
                    SampleBuffer::<f32>::new(decoded.capacity() as u64, spec)
                });
                if sbuf.capacity() < frames * spec.channels.count() {
                    *sbuf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                }
                sbuf.copy_interleaved_ref(decoded);
                let src_rate = spec.rate;
                let src_ch = spec.channels.count().max(1);
                pcm_out.clear();
                let start = (packet.trim_start() as usize).min(frames);
                let end = frames.saturating_sub(packet.trim_end() as usize).max(start);
                if let Some(filter) = filter.as_mut() {
                    filter.process(
                        &mut sbuf.samples_mut()[start * src_ch..end * src_ch],
                        src_ch,
                        src_rate,
                    );
                }
                resampler.push_and_resample(
                    &sbuf.samples()[start * src_ch..end * src_ch],
                    src_ch,
                    src_rate,
                    &mut pcm_out,
                );
                let skip = discard.min(pcm_out.len() / 2);
                discard -= skip;
                let count = left.unwrap_or(usize::MAX).min(pcm_out.len() / 2 - skip);
                decoded_any |= count > 0;
                if count > 0 && !ring.push_blocking(&pcm_out[skip * 2..(skip + count) * 2], &cancel)
                {
                    break;
                }
                if let Some(frames) = left.as_mut() {
                    *frames -= count;
                    if *frames == 0 {
                        ring.set_eof();
                    }
                }
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(error) => {
                if !cancel.load(Ordering::Relaxed) {
                    *status.error.lock().unwrap() = Some(error.to_string());
                }
                break;
            }
        }
    }

    if let Some(t) = dl_thread {
        let _ = t.join();
    }
}

#[derive(Default)]
struct AntiAlias {
    rate: u32,
    kernel: [f32; 31],
    history: [[f32; 31]; 2],
    cursor: usize,
}

impl AntiAlias {
    fn process(&mut self, samples: &mut [f32], channels: usize, rate: u32) {
        if rate <= OUTPUT_SAMPLE_RATE || channels == 0 {
            return;
        }
        if rate != self.rate {
            self.rate = rate;
            let cutoff = 0.45 * OUTPUT_SAMPLE_RATE as f32 / rate as f32;
            for (index, weight) in self.kernel.iter_mut().enumerate() {
                let phase = (index as f32 - 15.) * std::f32::consts::PI;
                let sinc = if index == 15 {
                    2. * cutoff
                } else {
                    (2. * cutoff * phase).sin() / phase
                };
                *weight = sinc * (0.54 + 0.46 * (phase / 15.).cos());
            }
            let sum = self.kernel.iter().sum::<f32>();
            for weight in &mut self.kernel {
                *weight /= sum;
            }
        }
        for frame in samples.chunks_exact_mut(channels) {
            for (sample, history) in frame.iter_mut().zip(&mut self.history) {
                history[self.cursor] = *sample;
                let (older, recent) = history.split_at(self.cursor + 1);
                *sample = recent
                    .iter()
                    .chain(older.iter())
                    .zip(&self.kernel)
                    .map(|(value, weight)| value * weight)
                    .sum();
            }
            self.cursor = (self.cursor + 1) % 31;
        }
    }
}

pub struct LinearStereoResampler {
    phase: u64,
    prev_l: f32,
    prev_r: f32,
    initialized: bool,
}

impl LinearStereoResampler {
    pub fn new() -> Self {
        Self {
            phase: 0,
            prev_l: 0.0,
            prev_r: 0.0,
            initialized: false,
        }
    }

    pub fn reset(&mut self) {
        self.phase = 0;
        self.prev_l = 0.0;
        self.prev_r = 0.0;
        self.initialized = false;
    }

    pub fn push_and_resample(
        &mut self,
        interleaved: &[f32],
        channels: usize,
        src_rate: u32,
        out: &mut Vec<i16>,
    ) {
        if channels == 0 || src_rate == 0 {
            return;
        }
        let frames = interleaved.len() / channels;
        if frames == 0 {
            return;
        }
        if src_rate == OUTPUT_SAMPLE_RATE && channels == 1 {
            out.reserve(frames * 2);
            for sample in interleaved {
                let amplitude = (sample.clamp(-1., 1.) * 32767.) as i16;
                out.extend_from_slice(&[amplitude, amplitude]);
            }
            return;
        }
        if src_rate == OUTPUT_SAMPLE_RATE && channels == 2 {
            out.reserve(frames * 2);
            for &s in &interleaved[..frames * 2] {
                out.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
            }
            return;
        }

        let sample_lr = |idx: usize| -> (f32, f32) {
            let base = idx * channels;
            let l = interleaved[base];
            let r = if channels >= 2 { interleaved[base + 1] } else { l };
            (l, r)
        };

        if !self.initialized {
            let (l0, r0) = sample_lr(0);
            self.prev_l = l0;
            self.prev_r = r0;
            self.initialized = true;
        }

        let denominator = u64::from(OUTPUT_SAMPLE_RATE);
        let span = frames as u64 * denominator;
        while self.phase < span {
            let idx = (self.phase / denominator) as usize;
            let frac = (self.phase % denominator) as f32 / OUTPUT_SAMPLE_RATE as f32;
            let (l0, r0) = if idx == 0 {
                (self.prev_l, self.prev_r)
            } else {
                sample_lr(idx - 1)
            };
            let (l1, r1) = sample_lr(idx);
            let l = l0 + (l1 - l0) * frac;
            let r = r0 + (r1 - r0) * frac;
            out.push((l.clamp(-1.0, 1.0) * 32767.0) as i16);
            out.push((r.clamp(-1.0, 1.0) * 32767.0) as i16);
            self.phase += u64::from(src_rate);
        }

        self.phase -= span;
        let (last_l, last_r) = sample_lr(frames - 1);
        self.prev_l = last_l;
        self.prev_r = last_r;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn serve_wave(seconds: usize, cut: bool) -> (String, thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/tone.wav", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            let _ = socket.read(&mut request);
            let size = seconds * 44100 * 4;
            let mut header = b"RIFF".to_vec();
            header.extend((size as u32 + 36).to_le_bytes());
            header.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
            header.extend(44100u32.to_le_bytes());
            header.extend(176400u32.to_le_bytes());
            header.extend(b"\x04\0\x10\0data");
            header.extend((size as u32).to_le_bytes());
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                size + 44
            )
            .unwrap();
            socket.write_all(&header).unwrap();
            let _ = socket.write_all(&vec![10; if cut { size / 2 } else { size }]);
        });
        (url, server)
    }

    fn drain_stream(handle: &DecoderHandle) -> Result<usize, String> {
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let mut samples = VecDeque::with_capacity(8192);
        let mut frames = 0;
        loop {
            if let Some(error) = handle.status.error.lock().unwrap().take() {
                return Err(error);
            }
            let finished = handle.ring.try_refill(&mut samples, 0);
            frames += samples.len() / 2;
            samples.clear();
            if finished {
                return Ok(frames);
            }
            assert!(std::time::Instant::now() < deadline, "stream stalled");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn interrupted_stream_reopens_at_checkpoint_and_never_caches_partial() {
        let root = std::env::temp_dir().join(format!("cw-retry-{}", getrandom::u64().unwrap()));
        let path = root.join("audio.bin");
        let (url, server) = serve_wave(2, true);
        let (sender, receiver) = mpsc::channel();
        let handle = DecoderHandle::spawn(
            url,
            path.clone(),
            "wav".into(),
            2.,
            Some(Box::new(move |_| {
                sender.send(()).unwrap();
            })),
        );
        assert!(drain_stream(&handle).is_err());
        drop(handle);
        server.join().unwrap();
        assert!(receiver.try_recv().is_err());
        let (url, server) = serve_wave(2, false);
        let handle = DecoderHandle::spawn(url, path.clone(), "wav".into(), 2., None);
        handle.ring.seek(0.5);
        assert_eq!(drain_stream(&handle).unwrap(), 66150);
        drop(handle);
        server.join().unwrap();
        fs::write(&path, b"not a folder").unwrap();
        let handle = DecoderHandle::spawn(
            "http://127.0.0.1/".into(),
            path.join("forbidden.bin"),
            "wav".into(),
            2.,
            None,
        );
        assert!(drain_stream(&handle).unwrap_err().contains("Temp cache"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cache_full_never_publishes_incomplete_data() {
        let (url, server) = serve_wave(1, false);
        let output = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let state = Arc::new((
            Mutex::new(DownloadState {
                written: 0,
                total_len: None,
                done: false,
                failed: None,
            }),
            Condvar::new(),
        ));
        let part = std::env::temp_dir().join(format!("cw-full-{}.part", getrandom::u64().unwrap()));
        stream_download(
            url,
            output,
            part,
            state.clone(),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(true)),
            Some(Box::new(|_| panic!("published incomplete stream"))),
        );
        server.join().unwrap();
        let result = state.0.lock().unwrap();
        assert!(result.done);
        assert_eq!(result.written, 0);
        assert!(result
            .failed
            .as_ref()
            .unwrap()
            .contains("Cache write error"));
    }

    #[test]
    fn prefetch_capped_then_cancelled() {
        let root = std::env::temp_dir().join(format!("cw-warm-{}", getrandom::u64().unwrap()));
        let (url, server) = serve_wave(20, false);
        let handle = DecoderHandle::prefetch(url, root.join("next.bin"), "wav".into(), 20., None);
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        loop {
            if let Ok(mut entries) = fs::read_dir(&root) {
                if let Some(Ok(entry)) = entries.next() {
                    let size = entry.metadata().unwrap().len();
                    if size >= 1024 * 1024 {
                        assert!(size <= 1024 * 1024 + 32768);
                        break;
                    }
                }
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        drop(handle);
        server.join().unwrap();
        while fs::read_dir(&root).unwrap().next().is_some() {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn conversion_limits_aliasing_without_changing_duration() {
        for rate in [48000, 96000] {
            let mut sine = (0..rate)
                .map(|index| {
                    (std::f32::consts::TAU * index as f32 * rate as f32 * 0.49 / rate as f32).sin()
                })
                .collect::<Vec<_>>();
            let mut fast = Vec::new();
            LinearStereoResampler::new().push_and_resample(&sine, 1, rate, &mut fast);
            let start = std::time::Instant::now();
            AntiAlias::default().process(&mut sine, 1, rate);
            let mut filtered = Vec::new();
            LinearStereoResampler::new().push_and_resample(&sine, 1, rate, &mut filtered);
            let level = |data: &[i16]| {
                data[200..]
                    .iter()
                    .map(|sample| i64::from(*sample).pow(2))
                    .sum::<i64>()
            };
            println!(
                "{rate} Hz · {:?} · {:.3}% residual energy",
                start.elapsed(),
                100. * level(&filtered) as f64 / level(&fast) as f64
            );
            assert!(level(&filtered) * 10 < level(&fast));
            assert_eq!(fast.len(), filtered.len());
            assert!(fast.len().abs_diff(88200) <= 2);
        }
    }

    #[test]
    fn seeking_discards_old_packets_and_stale_eof() {
        let ring = PcmRingBuffer::new();
        let cancel = AtomicBool::new(false);
        assert!(ring.push_blocking(&[1, 2], &cancel));
        ring.set_eof();
        ring.seek(2.0);
        ring.seek(3.0);
        assert!(ring.push_blocking(&[3, 4], &cancel));
        ring.set_eof();
        let mut pending = VecDeque::with_capacity(4);
        assert!(!ring.try_refill(&mut pending, 0));
        assert!(pending.is_empty());
        assert_eq!(ring.take_seek(), Some(3.0));
        assert!(ring.push_blocking(&[5, 6], &cancel));
        ring.set_eof();
        assert!(ring.try_refill(&mut pending, 0));
        assert_eq!(pending, [5, 6]);
    }

    #[test]
    fn stopping_does_not_wait_for_network() {
        use std::net::TcpListener;
        use std::time::Instant;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (ready, received) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            assert!(socket.read(&mut request).unwrap() > 0);
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12000\r\n\r\n")
                .unwrap();
            ready.send(()).unwrap();
            thread::sleep(Duration::from_millis(1200));
        });
        let path = std::env::temp_dir().join(format!("cw-stop-{}.bin", std::process::id()));
        let mut decoder =
            DecoderHandle::spawn(format!("http://{address}/"), path, "wav".into(), 2.0, None);
        received.recv_timeout(Duration::from_secs(4)).unwrap();
        thread::sleep(Duration::from_millis(40));
        let start = Instant::now();
        decoder.stop();
        let elapsed = start.elapsed();
        println!("Decoder stop with 1.2s delayed response: {elapsed:?}");
        assert!(elapsed < Duration::from_millis(50));
        server.join().unwrap();
    }

    #[test]
    fn resampler_48k_to_44k_produces_expected_length() {
        let mut resampler = LinearStereoResampler::new();
        let src = vec![0.25f32; 4800 * 2]; // 100 ms at 48kHz
        let mut out = Vec::new();
        resampler.push_and_resample(&src, 2, 48_000, &mut out);
        let frames_out = out.len() / 2;
        assert!((4400..=4420).contains(&frames_out), "got {frames_out} frames");
    }
}

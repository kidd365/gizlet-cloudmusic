use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

pub const OUTPUT_SAMPLE_RATE: u32 = 44_100;
const RING_CAP_SAMPLES: usize = OUTPUT_SAMPLE_RATE as usize * 2 * 3; // ~3 seconds stereo

pub struct PcmRingBuffer {
    inner: Mutex<RingInner>,
    space_available: Condvar,
}

struct RingInner {
    buf: VecDeque<i16>,
    eof: bool,
    closed: bool,
}

impl PcmRingBuffer {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(RingInner {
                buf: VecDeque::with_capacity(RING_CAP_SAMPLES),
                eof: false,
                closed: false,
            }),
            space_available: Condvar::new(),
        })
    }

    pub fn clear(&self) {
        let mut g = self.inner.lock().unwrap();
        g.buf.clear();
        g.eof = false;
        self.space_available.notify_all();
    }

    pub fn close(&self) {
        let mut g = self.inner.lock().unwrap();
        g.closed = true;
        self.space_available.notify_all();
    }

    pub fn set_eof(&self) {
        let mut g = self.inner.lock().unwrap();
        g.eof = true;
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
            let room = RING_CAP_SAMPLES.saturating_sub(g.buf.len());
            let take = room.min(samples.len() - offset);
            g.buf.extend(&samples[offset..offset + take]);
            offset += take;
        }
        true
    }

    pub fn pop_chunk(&self, dst: &mut [i16]) -> (usize, bool) {
        let mut g = self.inner.lock().unwrap();
        let avail = g.buf.len().min(dst.len());
        for slot in dst.iter_mut().take(avail) {
            *slot = g.buf.pop_front().unwrap_or(0);
        }
        let finished = g.eof && g.buf.is_empty();
        if avail > 0 {
            self.space_available.notify_one();
        }
        (avail, finished)
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().buf.len()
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
                    return Err(std::io::Error::new(std::io::ErrorKind::Other, err.clone()));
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

pub enum DecoderCmd {
    Seek(f64),
    Stop,
}

#[derive(Clone)]
pub struct DecoderStatus {
    pub duration_secs: Arc<AtomicU64>,
    pub played_frames: Arc<AtomicU64>,
    pub buffering: Arc<AtomicBool>,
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

pub struct DecoderHandle {
    pub ring: Arc<PcmRingBuffer>,
    pub status: DecoderStatus,
    cmd_tx: mpsc::Sender<DecoderCmd>,
    cancel: Arc<AtomicBool>,
}

impl DecoderHandle {
    pub fn spawn(
        url: String,
        cache_path: PathBuf,
        ext_hint: String,
        initial_duration_secs: f64,
        on_cached: Option<Box<dyn FnOnce(PathBuf) + Send>>,
    ) -> Self {
        let ring = PcmRingBuffer::new();
        let cancel = Arc::new(AtomicBool::new(false));
        let status = DecoderStatus {
            duration_secs: Arc::new(AtomicU64::new(initial_duration_secs.to_bits())),
            played_frames: Arc::new(AtomicU64::new(0)),
            buffering: Arc::new(AtomicBool::new(true)),
            error: Arc::new(Mutex::new(None)),
        };
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let r = Arc::clone(&ring);
        let s = status.clone();
        let c = Arc::clone(&cancel);

        if let Err(error) = thread::Builder::new()
            .name("ncm-decoder".into())
            .spawn(move || {
                decoder_main(url, cache_path, ext_hint, r, s, cmd_rx, c, on_cached);
            })
        {
            *status.error.lock().unwrap() = Some(error.to_string());
        }

        Self {
            ring,
            status,
            cmd_tx,
            cancel,
        }
    }

    pub fn seek(&self, seconds: f64) {
        let _ = self.cmd_tx.send(DecoderCmd::Seek(seconds.max(0.0)));
    }

    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.ring.close();
        let _ = self.cmd_tx.send(DecoderCmd::Stop);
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
    on_cached: Option<Box<dyn FnOnce(PathBuf) + Send>>,
) -> Result<(Box<dyn MediaSource>, Option<thread::JoinHandle<()>>), String> {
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
                dl_url,
                writer,
                part_path,
                dl_state,
                dl_cancel,
                on_cached,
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

#[allow(clippy::too_many_arguments)]
fn decoder_main(
    url: String,
    cache_path: PathBuf,
    ext_hint: String,
    ring: Arc<PcmRingBuffer>,
    status: DecoderStatus,
    cmd_rx: mpsc::Receiver<DecoderCmd>,
    cancel: Arc<AtomicBool>,
    on_cached: Option<Box<dyn FnOnce(PathBuf) + Send>>,
) {
    let (source, dl_thread) = match open_media_source(&url, &cache_path, &cancel, on_cached) {
        Ok(pair) => pair,
        Err(e) => {
            *status.error.lock().unwrap() = Some(e);
            status.buffering.store(false, Ordering::Relaxed);
            ring.set_eof();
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
        &FormatOptions::default(),
        &MetadataOptions::default(),
    ) {
        Ok(p) => p,
        Err(e) => {
            *status.error.lock().unwrap() = Some(format!("Audio probe error: {e}"));
            status.buffering.store(false, Ordering::Relaxed);
            ring.set_eof();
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
        status.buffering.store(false, Ordering::Relaxed);
        ring.set_eof();
        return;
    };

    let track_id = track.id;
    let time_base = track.codec_params.time_base;
    if let (Some(tb), Some(n_frames)) = (time_base, track.codec_params.n_frames) {
        let time = tb.calc_time(n_frames);
        let secs = time.seconds as f64 + time.frac;
        if secs > 0.5 {
            status.set_duration(secs);
        }
    }

    let mut decoder = match symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
    {
        Ok(d) => d,
        Err(e) => {
            *status.error.lock().unwrap() = Some(format!("Codec error: {e}"));
            status.buffering.store(false, Ordering::Relaxed);
            ring.set_eof();
            return;
        }
    };

    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut resampler = LinearStereoResampler::new();
    let mut pcm_out = Vec::with_capacity(8192);
    let mut first_audio = true;

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        // Process pending seek/stop commands
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                DecoderCmd::Stop => {
                    cancel.store(true, Ordering::Relaxed);
                    break;
                }
                DecoderCmd::Seek(secs) => {
                    let s = secs.max(0.0);
                    let target_time = Time::from(s);
                    if let Ok(seeked) = format.seek(
                        SeekMode::Coarse,
                        SeekTo::Time {
                            time: target_time,
                            track_id: Some(track_id),
                        },
                    ) {
                        decoder.reset();
                        resampler.reset();
                        ring.clear();
                        let actual_secs = time_base
                            .map(|tb| {
                                let t = tb.calc_time(seeked.actual_ts);
                                t.seconds as f64 + t.frac
                            })
                            .unwrap_or(s);
                        let new_frames = (actual_secs * OUTPUT_SAMPLE_RATE as f64) as u64;
                        status.played_frames.store(new_frames, Ordering::Relaxed);
                    }
                }
            }
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                ring.set_eof();
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(error) => {
                if !cancel.load(Ordering::Relaxed) {
                    *status.error.lock().unwrap() = Some(error.to_string());
                }
                ring.set_eof();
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
                resampler.push_and_resample(sbuf.samples(), src_ch, src_rate, &mut pcm_out);

                if first_audio && !pcm_out.is_empty() {
                    first_audio = false;
                    status.buffering.store(false, Ordering::Relaxed);
                }
                if !pcm_out.is_empty() && !ring.push_blocking(&pcm_out, &cancel) {
                    break;
                }
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => {
                ring.set_eof();
                break;
            }
        }
    }

    status.buffering.store(false, Ordering::Relaxed);
    if let Some(t) = dl_thread {
        let _ = t.join();
    }
}

pub struct LinearStereoResampler {
    phase: f64,
    prev_l: f32,
    prev_r: f32,
    initialized: bool,
}

impl LinearStereoResampler {
    pub fn new() -> Self {
        Self {
            phase: 0.0,
            prev_l: 0.0,
            prev_r: 0.0,
            initialized: false,
        }
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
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

        let step = src_rate as f64 / OUTPUT_SAMPLE_RATE as f64;
        while self.phase < frames as f64 {
            let idx = self.phase.floor() as usize;
            let frac = (self.phase - idx as f64) as f32;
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
            self.phase += step;
        }

        self.phase -= frames as f64;
        let (last_l, last_r) = sample_lr(frames - 1);
        self.prev_l = last_l;
        self.prev_r = last_r;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            socket.read(&mut request).unwrap();
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12000\r\n\r\n").unwrap();
            ready.send(()).unwrap();
            thread::sleep(Duration::from_millis(1200));
        });
        let path = std::env::temp_dir().join(format!("cw-stop-{}.bin", std::process::id()));
        let mut decoder = DecoderHandle::spawn(format!("http://{address}/"), path, "wav".into(), 2.0, None);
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

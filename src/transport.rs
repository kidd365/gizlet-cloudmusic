use crate::audio::decoder::DecoderHandle;
use crate::ncm::models::{AudioQuality, PlayMode, SongStreamInfo, Track};
use crate::state::{Msg, UiModel, WorkerMsg};
use crate::{CloudWaveApp, PlaybackStatus};
use rayui::prelude::*;
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
pub enum Change {
    Gain,
    Eq,
    Band(usize, i8),
    Fade,
    Timer,
    Stop,
    Loop,
    Quality,
}

#[derive(Default)]
pub struct Transition {
    pub generation: u64,
    pub index: Option<usize>,
    pub decoder: Option<DecoderHandle>,
    pub info: Option<SongStreamInfo>,
    pub armed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loop_range_and_stop_boundary() {
        let envelope = Controls::default();
        assert_eq!(envelope.fade_ratio(0.5, 30., false), 1.);
        assert_eq!(envelope.fade_ratio(0.5, 30., true), 0.1);
        assert_eq!(envelope.fade_ratio(8., 2.5, true), 0.5);
        assert_eq!(envelope.fade_ratio(4., 0., true), 0.);
        let controls = Controls {
            point: Some(1.),
            end: Some(3.),
            ..Default::default()
        };
        assert_eq!(controls.constrain(3.), 1.);
        assert_eq!(controls.constrain(0.), 1.);
        assert_eq!(controls.constrain(2.5), 2.5);
        assert!(Controls {
            stop: 1,
            ..Default::default()
        }
        .stops(&[], 0));
        assert!(Controls {
            stop: 2,
            ..Default::default()
        }
        .stops(&[], 0));
    }
}

#[derive(Default)]
pub struct Controls {
    pub album: bool,
    pub stop: u8,
    pub point: Option<f64>,
    pub end: Option<f64>,
}

impl Controls {
    pub fn stops(&self, queue: &[Track], index: usize) -> bool {
        match self.stop {
            1 => true,
            2 => queue
                .get(index)
                .zip(queue.get(index + 1))
                .is_none_or(|(song, next)| {
                    song.album != next.album || song.album_id != next.album_id
                }),
            _ => false,
        }
    }
    pub fn constrain(&self, position: f64) -> f64 {
        match (self.point, self.end) {
            (Some(start), Some(end)) if position < start || position >= end => start,
            _ => position,
        }
    }

    fn fade_ratio(&self, remaining: f64, deadline: f64, stopping: bool) -> f32 {
        let seconds = if stopping {
            remaining.min(deadline)
        } else {
            deadline
        };
        (seconds / 5.).clamp(0., 1.) as f32
    }
}

impl CloudWaveApp {
    pub(super) fn cancel_transition(&mut self) {
        self.audio.cancel_next();
        self.transition = Transition {
            generation: self.transition.generation.wrapping_add(1),
            ..Default::default()
        };
    }

    pub(super) fn set_effects(&mut self) {
        self.audio
            .effects(self.model.settings.sound.processor(self.current_file()));
    }

    pub(super) fn sound_action(&mut self, change: Change) {
        self.cancel_transition();
        self.audio.volume(1.);
        let settings = &mut self.model.settings.sound;
        let controls = &mut self.model.transport;
        match change {
            Change::Gain => settings.gain = (settings.gain + 1) % 3,
            Change::Eq => settings.eq = (settings.eq + 1) % 5,
            Change::Band(index, delta) => {
                settings.eq = 4;
                settings.bands[index] = settings.bands[index].saturating_add(delta).clamp(-9, 9);
            }
            Change::Fade => {
                settings.crossfade = match settings.crossfade {
                    0 => 1,
                    1 => 2,
                    2 => 4,
                    _ => 0,
                }
            }
            Change::Timer => settings.fade_timer = !settings.fade_timer,
            Change::Stop => {
                controls.stop = (controls.stop + 1)
                    % if controls.album && self.model.play_mode != PlayMode::Shuffle {
                        3
                    } else {
                        2
                    };
                self.model.sleep_minutes_selected = None;
                self.model.sleep_until = None;
            }
            Change::Loop => {
                let pos = self.audio.position();
                match (controls.point, controls.end) {
                    (None, _) => controls.point = Some(pos),
                    (Some(start), None) if pos > start + 0.25 => controls.end = Some(pos),
                    _ => {
                        controls.point = None;
                        controls.end = None;
                    }
                }
            }
            Change::Quality => {
                settings.high_quality = !settings.high_quality;
                crate::audio::decoder::set_quality(settings.high_quality);
            }
        }
        self.set_effects();
        self.state_dirty = true;
    }

    fn next_index(&mut self) -> Option<usize> {
        let len = self.model.queue.len();
        let index = self.model.queue_index;
        if len == 0
            || self.model.is_fm_mode
            || self.model.transport.end.is_some()
            || self.model.transport.stops(&self.model.queue, index)
        {
            return None;
        }
        match self.model.play_mode {
            PlayMode::SingleLoop => Some(index),
            PlayMode::Order if index + 1 >= len => None,
            PlayMode::Shuffle => Some(self.shuffle.peek(index, len)),
            _ => Some((index + 1) % len),
        }
    }

    pub(super) fn poll_transition(&mut self) -> bool {
        if self.audio.transitioned {
            self.audio.transitioned = false;
            self.promote();
            return true;
        }
        if self.audio.status != PlaybackStatus::Playing {
            return false;
        }
        if self
            .transition
            .info
            .as_ref()
            .is_some_and(|info| info.valid_until <= crate::cache::now_secs())
        {
            self.cancel_transition();
        }
        let position = self.audio.position();
        let duration = self.audio.duration();
        let controls = &self.model.transport;
        if let (Some(start), Some(end)) = (controls.point, controls.end) {
            if position >= end || position + 0.001 < start {
                self.audio.seek(start);
                return true;
            }
            return false;
        }
        let remaining = duration - position;
        let stopping = controls.stops(&self.model.queue, self.model.queue_index);
        if self.model.settings.sound.fade_timer {
            let seconds = self
                .model
                .sleep_until
                .map(|time| time.saturating_duration_since(Instant::now()).as_secs_f64())
                .unwrap_or(f64::INFINITY);
            self.audio
                .volume(controls.fade_ratio(remaining, seconds, stopping && duration > 0.));
        }
        if duration <= 0.
            || remaining > 10.
            || self.pending_quality.is_some()
            || self.quality_request.is_some()
            || self.transition.armed
        {
            return false;
        }
        if self.transition.index.is_none() {
            let Some(index) = self.next_index() else {
                return false;
            };
            self.transition.index = Some(index);
            let track = &self.model.queue[index];
            if let Some(file) = track.local.as_deref() {
                if file.issue.is_some() {
                    return false;
                }
                if let Some(path) = self
                    .model
                    .card
                    .as_ref()
                    .and_then(|card| card.resolve(file, &self.model.library).ok())
                {
                    self.transition.decoder =
                        Some(DecoderHandle::file(path, file, track.duration_secs(), 0.));
                }
            } else if self.network.attempts == 0 {
                let cache = self.audio_cache.clone();
                let client = self.ncm.clone();
                let id = track.id;
                let quality = self.model.preferred_quality();
                let generation = self.transition.generation;
                let sender = self.worker_tx.clone();
                std::thread::spawn(move || {
                    let info = cache
                        .lookup(id, quality, true)
                        .or_else(|| client.song_url_v1(id, quality).ok());
                    if let Some(info) = info.filter(|info| {
                        !info.is_trial && info.valid_until > crate::cache::now_secs() + 12
                    }) {
                        let _ = sender.send(WorkerMsg::Prefetch(generation, index, info));
                    }
                });
            }
        }
        if self
            .transition
            .decoder
            .as_ref()
            .is_some_and(|decoder| decoder.ring.ready())
        {
            let index = self.transition.index.unwrap();
            let next = &self.model.queue[index];
            let settings = self.model.settings.sound;
            let fade = if self.model.transport.album || index == self.model.queue_index {
                0
            } else {
                settings.crossfade
            };
            self.audio.prepare(
                self.transition.decoder.take().unwrap(),
                fade,
                settings.processor(next.local.as_deref()),
            );
            self.transition.armed = true;
        }
        false
    }

    pub(super) fn prefetch(&mut self, generation: u64, index: usize, info: SongStreamInfo) {
        if self.transition.generation != generation
            || self.transition.index != Some(index)
            || self.audio.status != PlaybackStatus::Playing
        {
            return;
        }
        let Some(track) = self
            .model
            .queue
            .get(index)
            .filter(|item| item.local.is_none())
        else {
            return;
        };
        let path = self
            .audio_cache
            .path_for(track.id, AudioQuality::from_api_level(&info.level));
        let callback = self.audio_cache.callback(track, &info);
        let decoder = DecoderHandle::prefetch(
            info.url.clone(),
            path,
            info.format.clone(),
            track.duration_secs(),
            callback,
        );
        self.transition.decoder = Some(decoder);
        self.transition.info = Some(info);
    }

    fn promote(&mut self) {
        let Some(index) = self.transition.index else {
            return;
        };
        if self.model.play_mode == PlayMode::Shuffle {
            self.shuffle
                .step(self.model.queue_index, self.model.queue.len(), false);
        }
        if let Some(previous) = self
            .model
            .queue
            .get(self.model.queue_index)
            .filter(|_| !self.model.private)
        {
            self.model.library.positions.remove(&previous.id);
        }
        let track = self.model.queue[index].clone();
        self.serial = self.serial.wrapping_add(1);
        self.content_serial = self.serial;
        self.model.queue_index = index;
        self.model.queue_page = crate::browse::turn(0, 0, self.model.queue.len(), index);
        self.model.resume_ms = 0;
        self.model.file_cover = None;
        self.active_cover_path = None;
        self.active_cover_accent = None;
        self.model.results = Default::default();
        self.model.lyrics.clear();
        self.model.comments.clear();
        self.model.comments_failed = false;
        self.model.fetching_comments = false;
        self.comments_requested = false;
        self.model.fetching_lyrics = true;
        self.model.lyrics_failed = false;
        self.model.playback_error = None;
        self.model.transport.point = None;
        self.network = Default::default();
        self.record_play(&track);
        if let Some(file) = track.local.as_deref() {
            self.model.stream_badge = format!("TF2 · {}", file.format());
            if let Some(path) = self
                .model
                .card
                .as_ref()
                .and_then(|card| card.resolve(file, &self.model.library).ok())
            {
                self.load_file_assets(track, path);
            }
        } else {
            if let Some(info) = self.transition.info.take() {
                self.model.stream_badge = format!("{} {}K", info.format, info.bitrate / 1000);
            }
            let client = self.ncm.clone();
            let sender = self.worker_tx.clone();
            let serial = self.serial;
            std::thread::spawn(move || {
                let lines = client.song_lyric(track.id).ok();
                let _ = sender.send(WorkerMsg::LyricsLoaded { serial, lines });
            });
        }
        self.cancel_transition();
        self.state_dirty = true;
        self.sync_media_session(true);
    }
}

pub fn view(model: &UiModel, english: bool) -> Element<Msg> {
    let label = |en: &'static str, zh: &'static str| if english { en } else { zh };
    let boolean = |enabled: bool| {
        if enabled {
            label("On", "开")
        } else {
            label("Off", "关")
        }
    };
    let settings = model.settings.sound;
    let control = &model.transport;
    let row = |name: &str, value: String, change: Change| {
        list_row(name)
            .trailing(Trailing::Value(value))
            .on_press(Msg::Sound(change))
    };
    let file = model
        .queue
        .get(model.queue_index)
        .and_then(|track| track.local.as_ref());
    let mut source = file.map_or_else(
        || model.stream_badge.clone(),
        |file| format!("{} · {} kbps", file.format(), file.kbps),
    );
    if let Some((rate, bits)) = model
        .source_spec
        .or_else(|| file.map(|file| (file.sample_rate.into(), file.bits.into())))
    {
        if rate != 0 {
            source.push_str(&format!(" · {rate} Hz"));
        }
        if bits != 0 {
            source.push_str(&format!(" · {bits} bit"));
        }
        if rate != 0 && rate != 44100 {
            source.push_str(label(" · resampled", " · 已重采样"));
        }
    }
    let mut rows = vec![
        text(format!("{}  {source}", label("Source", "音源"))).wrap(),
        text(format!(
            "{} · {}",
            label(
                "App 44100 Hz · 16 bit · stereo",
                "应用 44100 Hz · 16 bit · 双声道"
            ),
            model.airplay.as_ref().map(|cast| format!("AirPlay · {}", cast.name))
                .unwrap_or_else(|| model.device_output.clone()
                    .unwrap_or_else(|| label("Device unknown", "设备输出未知").into()))
        ))
        .role(Role::OnSurfaceVariant)
        .wrap()
        .fill_width(),
        row(
            label("A–B repeat", "A–B 片段循环"),
            match (control.point, control.end) {
                (None, _) => label("Mark A", "标记 A").into(),
                (Some(start), None) => format!("{start:.1}s · B?"),
                (Some(start), Some(end)) => format!("{start:.1}–{end:.1}s · ×"),
            },
            Change::Loop,
        ),
        row(
            label("Stop after", "播放结束时"),
            [
                label("Continue", "继续播放"),
                label("Track", "本曲后停止"),
                label("Album", "专辑后停止"),
            ][control.stop as usize]
                .into(),
            Change::Stop,
        ),
        row(
            label("Fade before sleep", "定时渐弱"),
            boolean(settings.fade_timer).into(),
            Change::Timer,
        ),
        row(
            label("Playlist fade", "歌单交叉淡化"),
            format!("{}s", settings.crossfade),
            Change::Fade,
        ),
        row(
            "ReplayGain",
            [
                label("Off", "关闭"),
                label("Track", "单曲"),
                label("Album", "专辑"),
            ][usize::from(settings.gain % 3)]
            .into(),
            Change::Gain,
        ),
        row(
            label("Equalizer", "均衡器"),
            [
                label("Off", "关闭"),
                label("Vocal", "人声"),
                label("Bass", "低音"),
                label("Night", "夜间"),
                label("Custom", "自定义"),
            ][usize::from(settings.eq % 5)]
            .into(),
            Change::Eq,
        ),
    ];
    for (index, band) in [
        label("Bass", "低频"),
        label("Mid", "中频"),
        label("Treble", "高频"),
    ]
    .into_iter()
    .enumerate()
    {
        rows.push(
            row(
                band,
                format!("{:+} dB", settings.bands[index]),
                Change::Band(index, 0),
            )
            .on_adjust(move |delta| Msg::Sound(Change::Band(index, delta))),
        );
    }
    rows.push(row(
        label("Anti-alias filter · next song", "抗混叠滤波 · 下首生效"),
        boolean(settings.high_quality).into(),
        Change::Quality,
    ));
    column(rows).gap(6.).scroll().fill()
}

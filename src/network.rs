use crate::state::{UiModel, WorkerMsg};
use crate::{AudioQuality, CloudWaveApp, PlayMode, PlaybackStatus};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Recovery {
    pub attempts: u8,
    pub retry: Option<Instant>,
    pub started: Option<Instant>,
    pub lowered: bool,
}

fn ssid() -> Option<String> {
    if let Ok(value) = std::env::var("CLOUDWAVE_SSID") {
        return (!value.is_empty()).then_some(value);
    }
    let device = std::fs::read_dir("/sys/class/net")
        .ok()?
        .flatten()
        .find(|entry| entry.path().join("wireless").exists())?
        .file_name();
    let output = std::process::Command::new("iw")
        .arg("dev")
        .arg(&device)
        .arg("link")
        .output();
    if let Ok(output) = output {
        if let Some(value) = String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.trim().strip_prefix("SSID: "))
        {
            return Some(value.to_owned());
        }
    }
    let output = std::process::Command::new("iwctl")
        .env("LC_ALL", "C")
        .arg("station")
        .arg(device)
        .arg("show")
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("Connected network")
                .map(|name| name.trim().to_owned())
        })
}

impl UiModel {
    pub fn retain_quality(&mut self, quality: AudioQuality) {
        if let Some(profile) = self
            .network
            .as_ref()
            .and_then(|name| self.settings.wifi.get_mut(name))
        {
            *profile = quality;
        } else {
            self.settings.quality = quality;
        }
    }

    pub fn preferred_quality(&self) -> AudioQuality {
        self.network
            .as_ref()
            .and_then(|name| self.settings.wifi.get(name))
            .copied()
            .unwrap_or(self.settings.quality)
    }
}

fn fallback_index(current: usize, mode: PlayMode, playable: &[bool]) -> Option<usize> {
    (current + 1..playable.len())
        .chain(0..if mode == PlayMode::Order { 0 } else { current })
        .find(|index| playable[*index])
}

impl CloudWaveApp {
    pub(super) fn poll_network(&mut self) -> bool {
        if self
            .network_poll
            .is_none_or(|last| last.elapsed() > Duration::from_secs(12))
        {
            self.network_poll = Some(Instant::now());
            let sender = self.worker_tx.clone();
            std::thread::spawn(move || {
                let _ = sender.send(WorkerMsg::Network(ssid()));
            });
        }
        if self.audio.status == PlaybackStatus::Playing {
            if self
                .network
                .started
                .get_or_insert_with(Instant::now)
                .elapsed()
                > Duration::from_secs(20)
            {
                self.network.attempts = 0;
                if self.network.lowered
                    && self.quality_request.is_none()
                    && self.pending_quality.is_none()
                    && self.current_file().is_none()
                {
                    self.network.lowered = false;
                    let quality = self.model.preferred_quality();
                    if quality != AudioQuality::Standard
                        && self.audio.duration() - self.audio.position() > 12.
                    {
                        self.request_stream(quality, true);
                        return true;
                    }
                }
            }
        } else {
            self.network.started = None;
        }
        if self
            .network
            .retry
            .is_some_and(|time| time <= Instant::now())
            && self.audio.status == PlaybackStatus::Stopped
        {
            let quality = if self.network.attempts >= 2 {
                AudioQuality::Standard
            } else {
                self.model.preferred_quality()
            };
            self.retry_stream(quality);
            return true;
        }
        false
    }

    pub(super) fn retry_stream(&mut self, quality: AudioQuality) {
        if self.model.queue.is_empty() || self.current_file().is_some() {
            return;
        }
        self.network.retry = None;
        if quality == AudioQuality::Standard && self.model.preferred_quality() != quality {
            self.network.attempts = 2;
            self.network.lowered = true;
        }
        self.audio.status = PlaybackStatus::Loading;
        self.request_stream(quality, false);
        self.content_serial = self.serial;
    }

    pub(super) fn fail_stream(&mut self, error: &str, playing: bool) {
        self.stop_playback();
        self.model.fetching_lyrics = false;
        let english = self.english();
        let Some(track) = self.model.queue.get(self.model.queue_index) else {
            return;
        };
        let network = [
            "HTTP error",
            "Stream read",
            "Incomplete stream",
            "timed out",
            "connection reset",
        ]
        .iter()
        .any(|word| error.contains(word));
        let permanent = !network
            && (error.contains("unavailable")
                || error.contains("Codec")
                || error.contains("probe"));
        let storage = error.contains("Cache write") || error.contains("Temp cache");
        let expired = self
            .model
            .cache_summary
            .get(&track.id)
            .is_some_and(|pair| pair.1 == 0);
        let label = |en: &'static str, zh: &'static str| if english { en } else { zh };
        let reason = if storage {
            label("Cache full or read-only", "缓存空间不足或目录不可写")
        } else if expired {
            label("Expired · reconnect to verify", "缓存已过期或需联网确认")
        } else if permanent && (error.contains("Codec") || error.contains("probe")) {
            label("Damaged or unsupported audio", "音频损坏或不支持此编码")
        } else if permanent {
            label(
                "Track unavailable for this account",
                "此账号没有该歌曲的播放权限",
            )
        } else {
            label("Connection interrupted", "网络中断")
        };
        if playing && !permanent && !storage && self.network.attempts < 2 {
            self.network.attempts += 1;
            let delay = if self.network.attempts == 1 { 2 } else { 5 };
            self.network.retry = Some(Instant::now() + Duration::from_secs(delay));
            self.model.playback_error = Some(format!(
                "{reason} · {} {delay}s",
                label("Retry", "自动重试")
            ));
        } else {
            self.model.playback_error = Some(reason.to_owned());
            if playing && self.model.queue.iter().any(|song| song.local.is_some()) {
                let playable = self
                    .model
                    .queue
                    .iter()
                    .map(|song| match song.local.as_deref() {
                        Some(file) => {
                            file.issue.is_none()
                                && self
                                    .model
                                    .card
                                    .as_ref()
                                    .is_some_and(|card| card.volume == file.volume)
                        }
                        None => false,
                    })
                    .collect::<Vec<_>>();
                if let Some(next) =
                    fallback_index(self.model.queue_index, self.model.play_mode, &playable)
                {
                    self.start_at(next, 0);
                    self.show_toast(
                        label("Skipped online track", "已跳过暂不可播的在线歌曲"),
                        self.now,
                    );
                }
            }
        }
        self.sync_media_session(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skips_within_one_pass_without_reordering() {
        assert_eq!(
            fallback_index(1, PlayMode::ListLoop, &[true, false, false, true]),
            Some(3)
        );
        assert_eq!(
            fallback_index(1, PlayMode::ListLoop, &[true, false, false]),
            Some(0)
        );
        assert_eq!(
            fallback_index(1, PlayMode::Order, &[true, false, false]),
            None
        );
        assert_eq!(fallback_index(0, PlayMode::ListLoop, &[false; 500]), None);
    }
}

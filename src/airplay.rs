mod discovery;
mod rtsp;
mod stream;

use crate::audio::RemoteAudio;
use crate::state::Overlay;
use crate::CloudWaveApp;
pub use discovery::Discovery;
use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};

pub struct Cast {
    pub name: String,
    pub address: SocketAddr,
    pub source: RemoteAudio,
    events: mpsc::Receiver<io::Result<()>>,
    stop: Arc<AtomicBool>,
}

impl Cast {
    fn connect(name: String, address: SocketAddr) -> Self {
        let (sender, events) = mpsc::channel();
        let source = RemoteAudio::default();
        let audio = source.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        std::thread::spawn(move || {
            if let Err(error) = stream::send(address, audio, &cancel, &sender) {
                let _ = sender.send(Err(error));
            }
        });
        Self {
            name,
            address,
            source,
            events,
            stop,
        }
    }

    fn poll(&self) -> Option<io::Result<()>> {
        match self.events.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(ErrorKind::ConnectionAborted.into())),
        }
    }
}

impl Drop for Cast {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl CloudWaveApp {
    pub(super) fn choose_receiver(&mut self, address: SocketAddr) {
        let Some(Overlay::AirPlay(list)) = &self.model.overlay else {
            return;
        };
        let Some(device) = list.devices().find(|device| device.address == address) else {
            return;
        };
        if !device.supported {
            return;
        }
        self.model.overlay = Some(Overlay::Connecting(Cast::connect(
            device.name.clone(),
            address,
        )));
    }

    pub(super) fn poll_airplay(&mut self) -> bool {
        let english = self.english();
        let mut changed = false;
        if let Some(Err(_)) = self.model.airplay.as_ref().and_then(Cast::poll) {
            self.pause_playback();
            self.audio.route(None);
            self.model.airplay = None;
            self.sync_media_session(false);
            self.show_toast(
                if english {
                    "AirPlay disconnected · paused"
                } else {
                    "AirPlay 已断开，播放已暂停"
                },
                self.now,
            );
            changed = true;
        }
        match self.model.overlay.as_mut() {
            Some(Overlay::AirPlay(list)) => changed | list.poll(),
            Some(Overlay::Connecting(pending)) => {
                let Some(result) = pending.poll() else {
                    return changed;
                };
                let Some(Overlay::Connecting(cast)) = self.model.overlay.take() else {
                    return changed;
                };
                match result {
                    Ok(()) => {
                        self.audio.route(Some(cast.source.clone()));
                        self.show_toast(format!("AirPlay · {}", cast.name), self.now);
                        self.model.airplay = Some(cast);
                    }
                    Err(error) => {
                        let message = match (error.kind(), english) {
                            (ErrorKind::PermissionDenied, true) => {
                                "AirPlay requires pairing or a password"
                            }
                            (ErrorKind::PermissionDenied, false) => "该设备需要 AirPlay 配对或密码",
                            (_, true) => "Can't connect. Check Wi-Fi and AirPlay audio support.",
                            (_, false) => "连接失败，请检查 Wi-Fi 和 AirPlay 音频支持",
                        };
                        self.show_toast(message, self.now);
                    }
                }
                true
            }
            _ => changed,
        }
    }
}

use super::rtsp::Control;
use crate::audio::{decoder::OUTPUT_SAMPLE_RATE, RemoteAudio};
use std::collections::VecDeque;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const FRAMES: usize = 352;
const SAMPLES: usize = FRAMES * 2;
const PACKET: usize = 12 + 4 + SAMPLES * 2;

fn ntp() -> [u8; 8] {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = time.as_secs() + 2_208_988_800;
    let fraction = (u64::from(time.subsec_nanos()) << 32) / 1_000_000_000;
    ((seconds << 32) | fraction).to_be_bytes()
}

fn answer_timing(socket: UdpSocket, peer: IpAddr, done: &AtomicBool) {
    let mut data = [0; 32];
    while !done.load(Ordering::Relaxed) {
        match socket.recv_from(&mut data) {
            Ok((32, from)) if from.ip() == peer && data[1] & 0x7f == 0x52 => {
                data[0..2].copy_from_slice(&[0x80, 0xd3]);
                data[4..8].fill(0);
                data.copy_within(24..32, 8);
                data[16..24].copy_from_slice(&ntp());
                data[24..32].copy_from_slice(&ntp());
                let _ = socket.send_to(&data, from);
            }
            Err(error)
                if !matches!(
                    error.kind(),
                    ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
                ) =>
            {
                break
            }
            _ => {}
        }
    }
}

struct Stream {
    audio: UdpSocket,
    control: UdpSocket,
    sequence: u16,
    timestamp: u32,
    source: u32,
    history: VecDeque<[u8; PACKET]>,
}

impl Stream {
    fn info(&self) -> String {
        format!(
            "RTP-Info: seq={};rtptime={}\r\n",
            self.sequence, self.timestamp
        )
    }

    fn sync(&self, first: bool, latency: u32) -> io::Result<()> {
        let mut sync = [0; 20];
        sync[..4].copy_from_slice(&[if first { 0x90 } else { 0x80 }, 0xd4, 0, 7]);
        sync[4..8].copy_from_slice(&self.timestamp.wrapping_sub(latency).to_be_bytes());
        sync[8..16].copy_from_slice(&ntp());
        sync[16..].copy_from_slice(&self.timestamp.to_be_bytes());
        self.control.send(&sync)?;
        Ok(())
    }

    fn send(&mut self, samples: &[i16; SAMPLES], first: bool) -> io::Result<()> {
        let mut packet = [0; PACKET];
        packet[0..2].copy_from_slice(&[0x80, if first { 0xe0 } else { 0x60 }]);
        packet[2..4].copy_from_slice(&self.sequence.to_be_bytes());
        packet[4..8].copy_from_slice(&self.timestamp.to_be_bytes());
        packet[8..12].copy_from_slice(&self.source.to_be_bytes());
        alac_frame(&mut packet[12..], samples);
        self.audio.send(&packet)?;
        if self.history.len() == 256 {
            self.history.pop_front();
        }
        self.history.push_back(packet);
        self.sequence = self.sequence.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(FRAMES as u32);
        Ok(())
    }

    fn retransmit(&self) {
        let mut request = [0; 8];
        for _ in 0..4 {
            let Ok(len) = self.control.recv(&mut request) else {
                break;
            };
            if len != 8 || request[1] & 0x7f != 0x55 {
                continue;
            }
            let start = u16::from_be_bytes([request[4], request[5]]);
            let count = u16::from_be_bytes([request[6], request[7]]);
            for offset in 0..count.min(32) {
                let distance = self.sequence.wrapping_sub(start.wrapping_add(offset)) as usize;
                if distance == 0 || distance > self.history.len() {
                    continue;
                }
                let packet = &self.history[self.history.len() - distance];
                let mut reply = [0; PACKET + 4];
                reply[..4].copy_from_slice(&[0x80, 0xd6, packet[2], packet[3]]);
                reply[4..].copy_from_slice(packet);
                let _ = self.control.send(&reply);
            }
        }
    }

    fn run(
        &mut self,
        control: &mut Control,
        source: RemoteAudio,
        stop: &AtomicBool,
        ready: &Sender<io::Result<()>>,
    ) -> io::Result<()> {
        let latency = control.record(&self.info())?;
        source.set_latency(latency);
        if ready.send(Ok(())).is_err() {
            return Ok(());
        }
        let mut samples = [0; SAMPLES];
        let mut serial = 0;
        let mut first = true;
        let mut deadline = Instant::now();
        let mut last_sync = deadline;
        let mut heartbeat = deadline;
        let interval = Duration::from_secs_f64(FRAMES as f64 / f64::from(OUTPUT_SAMPLE_RATE));
        while !stop.load(Ordering::Relaxed) {
            if heartbeat.elapsed() >= Duration::from_secs(5) {
                control.request("OPTIONS", "", "")?;
                heartbeat = Instant::now();
            }
            self.retransmit();
            let (reset, playing) = source.render(&mut samples);
            if reset != serial {
                control.request("FLUSH", &self.info(), "")?;
                self.history.clear();
                serial = reset;
                first = true;
            }
            if !playing {
                first = true;
                thread::sleep(Duration::from_millis(15));
                continue;
            }
            if first || deadline.elapsed() > Duration::from_millis(100) {
                deadline = Instant::now();
            }
            if first || last_sync.elapsed() >= Duration::from_secs(1) {
                self.sync(first, latency)?;
                last_sync = Instant::now();
            }
            self.send(&samples, first)?;
            first = false;
            deadline += interval;
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
        Ok(())
    }
}

fn alac_frame(frame: &mut [u8], samples: &[i16; SAMPLES]) {
    frame[..3].copy_from_slice(&[0x20, 0, 2]);
    for (index, sample) in samples.iter().enumerate() {
        let [high, low] = sample.to_be_bytes();
        let byte = 2 + 2 * index;
        frame[byte] |= high >> 7;
        frame[byte + 1] = (high << 1) | (low >> 7);
        frame[byte + 2] = low << 1;
    }
    frame[frame.len() - 2] |= 1;
    frame[frame.len() - 1] = 0xc0;
}

pub(super) fn send(
    peer: SocketAddr,
    source: RemoteAudio,
    stop: &AtomicBool,
    ready: &Sender<io::Result<()>>,
) -> io::Result<()> {
    let mut control = Control::connect(peer)?;
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let timing = UdpSocket::bind("0.0.0.0:0")?;
    timing.set_read_timeout(Some(Duration::from_millis(100)))?;
    let local_timing = timing.local_addr()?.port();
    let mut stream = Stream {
        audio: UdpSocket::bind("0.0.0.0:0")?,
        control: UdpSocket::bind("0.0.0.0:0")?,
        sequence: getrandom::u32().map_err(|_| ErrorKind::Other)? as u16,
        timestamp: getrandom::u32().map_err(|_| ErrorKind::Other)?,
        source: getrandom::u32().map_err(|_| ErrorKind::Other)?,
        history: VecDeque::with_capacity(256),
    };
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| answer_timing(timing, peer.ip(), &done));
        let result = (|| {
            let (audio_port, control_port) =
                control.setup(stream.control.local_addr()?.port(), local_timing)?;
            stream.audio.connect((peer.ip(), audio_port))?;
            stream.control.connect((peer.ip(), control_port))?;
            stream.control.set_nonblocking(true)?;
            stream.run(&mut control, source, stop, ready)
        })();
        done.store(true, Ordering::Relaxed);
        if result.is_ok() {
            let _ = control.request("TEARDOWN", "", "");
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_audio_sync_and_retransmission_survive_clock_wrap() {
        let socket = || UdpSocket::bind("127.0.0.1:0").unwrap();
        let receiver = socket();
        receiver
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut stream = Stream {
            audio: socket(),
            control: socket(),
            sequence: u16::MAX,
            timestamp: u32::MAX - 100,
            source: 41,
            history: VecDeque::new(),
        };
        let address = receiver.local_addr().unwrap();
        stream.audio.connect(address).unwrap();
        stream.control.connect(address).unwrap();
        stream
            .control
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        stream.sync(true, 88200).unwrap();
        let mut sync = [0; 20];
        assert_eq!(receiver.recv(&mut sync).unwrap(), 20);
        assert_eq!(&sync[..4], &[0x90, 0xd4, 0, 7]);
        assert_eq!(
            &sync[4..8],
            &stream.timestamp.wrapping_sub(88200).to_be_bytes()
        );
        let samples = std::array::from_fn(|index| (index as i16).wrapping_mul(-189));
        stream.send(&samples, true).unwrap();
        let mut packet = [0; PACKET];
        assert_eq!(receiver.recv(&mut packet).unwrap(), PACKET);
        assert_eq!(&packet[..4], &[0x80, 0xe0, 0xff, 0xff]);
        assert_eq!(stream.timestamp, 251);
        assert_eq!(stream.sequence, 0);
        for (index, sample) in samples.iter().enumerate() {
            let offset = 14 + 2 * index;
            let bytes = &packet[offset..offset + 3];
            let word = u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]);
            assert_eq!((word >> 1) as i16, *sample);
        }
        receiver
            .send_to(
                &[0x80, 0xd5, 0, 1, 0xff, 0xff, 0, 1],
                stream.control.local_addr().unwrap(),
            )
            .unwrap();
        stream.retransmit();
        let mut reply = [0; PACKET + 4];
        assert_eq!(receiver.recv(&mut reply).unwrap(), reply.len());
        assert_eq!(&reply[..4], &[0x80, 0xd6, 0xff, 0xff]);
        assert_eq!(&reply[4..], &packet);
    }
}

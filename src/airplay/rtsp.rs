use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(3);

pub(super) struct Control {
    reader: BufReader<TcpStream>,
    uri: String,
    sequence: u32,
    session: String,
}

fn header<'a>(response: &'a str, name: &str) -> Option<&'a str> {
    response
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

fn response(reader: &mut impl BufRead) -> io::Result<String> {
    let mut limited = reader.take(16 * 1024);
    let mut text = String::new();
    while !text.ends_with("\r\n\r\n") {
        if limited.read_line(&mut text)? == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
    }
    let mut status = text.split_whitespace();
    if status.next() != Some("RTSP/1.0") {
        return Err(ErrorKind::InvalidData.into());
    }
    match status.next() {
        Some("200") => {}
        Some("401" | "403" | "470") => return Err(ErrorKind::PermissionDenied.into()),
        _ => return Err(ErrorKind::Unsupported.into()),
    }
    if let Some(value) = header(&text, "Content-Length") {
        let length = value
            .parse::<usize>()
            .ok()
            .filter(|len| *len <= 16384)
            .ok_or(ErrorKind::InvalidData)?;
        limited.read_exact(&mut vec![0; length])?;
    }
    Ok(text)
}

fn port(transport: &str, field: &str) -> io::Result<u16> {
    transport
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .find(|(key, _)| key.eq_ignore_ascii_case(field))
        .and_then(|(_, value)| value.parse::<u16>().ok())
        .filter(|port| *port > 0)
        .ok_or_else(|| ErrorKind::InvalidData.into())
}

impl Control {
    pub(super) fn connect(peer: SocketAddr) -> io::Result<Self> {
        let socket = TcpStream::connect_timeout(&peer, TIMEOUT)?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        socket.set_nodelay(true)?;
        let local = socket.local_addr()?.ip();
        let session_id = getrandom::u32().map_err(|_| ErrorKind::Other)?;
        let mut control = Self {
            reader: BufReader::new(socket),
            uri: format!("rtsp://{local}/{session_id}"),
            sequence: 0,
            session: String::new(),
        };
        let remote = peer.ip();
        let sdp = format!(
            "v=0\r\no=iTunes {session_id} 0 IN IP4 {local}\r\ns=CloudWave\r\nc=IN IP4 {remote}\r\nt=0 0\r\n\
             m=audio 0 RTP/AVP 96\r\na=rtpmap:96 AppleLossless\r\na=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100\r\n"
        );
        control.request("ANNOUNCE", "Content-Type: application/sdp\r\n", &sdp)?;
        Ok(control)
    }

    pub(super) fn request(
        &mut self,
        method: &str,
        headers: &str,
        body: &str,
    ) -> io::Result<String> {
        self.sequence += 1;
        let uri = if method == "OPTIONS" { "*" } else { &self.uri };
        let request = format!(
            "{method} {uri} RTSP/1.0\r\nCSeq: {}\r\nUser-Agent: AirPlay/540.31\r\n{}{}Content-Length: {}\r\n\r\n{body}",
            self.sequence, self.session, headers, body.len()
        );
        self.reader.get_mut().write_all(request.as_bytes())?;
        response(&mut self.reader)
    }

    pub(super) fn setup(&mut self, control: u16, timing: u16) -> io::Result<(u16, u16)> {
        let header_line = format!(
            "Transport: RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port={control};timing_port={timing}\r\n"
        );
        let reply = self.request("SETUP", &header_line, "")?;
        let id = header(&reply, "Session")
            .and_then(|value| value.split(';').next())
            .filter(|id| {
                !id.is_empty() && id.len() <= 128 && id.bytes().all(|byte| byte.is_ascii_graphic())
            })
            .ok_or(ErrorKind::InvalidData)?;
        self.session = format!("Session: {id}\r\n");
        let transport = header(&reply, "Transport").ok_or(ErrorKind::InvalidData)?;
        Ok((
            port(transport, "server_port")?,
            port(transport, "control_port")?,
        ))
    }

    pub(super) fn record(&mut self, info: &str) -> io::Result<u32> {
        let reply = self.request("RECORD", &format!("Range: npt=0-\r\n{info}"), "")?;
        let latency = header(&reply, "Audio-Latency")
            .and_then(|text| text.parse::<u32>().ok())
            .unwrap_or(0);
        Ok(latency.clamp(88200, 176400))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_are_bounded_and_body_does_not_leak_into_next_reply() {
        let mut input =
            &b"RTSP/1.0 200 OK\r\nContent-length: 4\r\n\r\nbodyRTSP/1.0 401 Unauthorized\r\n\r\n"[..];
        response(&mut input).unwrap();
        assert_eq!(
            response(&mut input).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        assert!(response(&mut &[b'x'; 17000][..]).is_err());
        assert!(port("server_port=0", "server_port").is_err());
        assert_eq!(
            port(
                "RTP/AVP/UDP; server_port=5123;control_port=1234",
                "server_port"
            )
            .unwrap(),
            5123
        );
    }
}

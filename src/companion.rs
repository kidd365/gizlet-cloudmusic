use std::io::Read;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Response, Server};

pub enum CompanionEvent {
    SearchQuery(String),
    Expired,
}

pub struct CompanionServer {
    pub url: String,
    stop: Arc<AtomicBool>,
    pub expires: Instant,
}

impl CompanionServer {
    pub fn start(tx: mpsc::Sender<CompanionEvent>) -> Option<Self> {
        Self::listen(tx, &local_lan_ip()?, Duration::from_secs(120))
    }

    fn listen(tx: mpsc::Sender<CompanionEvent>, ip: &str, lifetime: Duration) -> Option<Self> {
        let server = Server::http(format!("{ip}:0")).ok()?;
        let port = server.server_addr().to_ip()?.port();
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).ok()?;
        let token = hex::encode(nonce);
        let url = format!("http://{ip}:{port}/#{token}");
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let expires = Instant::now() + lifetime;
        thread::Builder::new()
            .name("cloudwave-companion".into())
            .spawn(move || {
                while !cancelled.load(Ordering::Relaxed) && Instant::now() < expires {
                    match server.recv_timeout(Duration::from_millis(150)) {
                        Ok(Some(req)) => {
                            if let Some(query) = handle_request(req, &token, expires, &cancelled) {
                                let _ = tx.send(CompanionEvent::SearchQuery(query));
                                return;
                            }
                        }
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
                let _ = tx.send(CompanionEvent::Expired);
            })
            .ok()?;
        Some(Self { url, stop, expires })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for CompanionServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchPush {
    token: String,
    query: String,
}

fn decode_search(body: &str, token: &str) -> Option<String> {
    let push: SearchPush = serde_json::from_str(body).ok()?;
    let query = push.query.trim();
    (push.token == token && !query.is_empty() && query.chars().count() <= 80
        && !query.chars().any(char::is_control)).then(|| query.to_owned())
}

fn handle_request(
    mut req: tiny_http::Request,
    token: &str,
    expires: Instant,
    cancelled: &AtomicBool,
) -> Option<String> {
    if *req.method() == Method::Get && req.url() == "/" {
        let mut resp = Response::from_string(HTML_PAGE);
        for (key, value) in [
            ("Content-Type", "text/html; charset=utf-8"),
            ("Cache-Control", "no-store"),
            ("Referrer-Policy", "no-referrer"),
            ("X-Frame-Options", "DENY"),
        ] {
            resp.add_header(Header::from_bytes(key.as_bytes(), value.as_bytes()).unwrap());
        }
        let _ = req.respond(resp);
        return None;
    }
    let mut query = None;
    if *req.method() == Method::Post && req.url() == "/api/push"
        && matches!(req.body_length(), Some(1..=2048))
    {
        let mut body = String::new();
        if req.as_reader().take(2049).read_to_string(&mut body).is_ok()
            && !cancelled.load(Ordering::Relaxed) && Instant::now() < expires
        {
            query = decode_search(&body, token);
        }
    }
    let code = if query.is_some() { 200 } else { 400 };
    let _ = req.respond(Response::empty(code));
    query
}

fn local_lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() {
        None
    } else {
        Some(ip.to_string())
    }
}

const HTML_PAGE: &str = r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>云音 CloudWave · 手机助手</title>
<style>
  body { margin:0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; background:#0d0e14; color:#f4f5f8; padding:20px; }
  main { max-width:440px; margin:8vh auto; }
  h1 { font-size:26px; margin:8px 0; }
  p,label { line-height:1.6; color:#d3c9da; }
  input,button { width:100%; box-sizing:border-box; border-radius:12px; font-size:17px; padding:15px; margin-top:10px; }
  input { color:white; background:#241f2b; border:1px solid #887d95; }
  button { background:#ff99aa; color:#220f18; border:0; font-weight:700; }
  :focus-visible { outline:3px solid #ffe1e8; outline-offset:3px; }
</style>
</head>
<body>
  <main>
    <h1>云音 · 手机传词</h1>
    <p>请在两分钟内发送一次搜索词。仅在可信 Wi-Fi 下使用，请勿填写登录信息。</p>
    <form>
      <label>歌曲、歌手或歌单名<input id="query" required maxlength="80" autocomplete="off" autofocus></label>
      <button>发送到掌机搜索</button>
    </form>
    <p role="status"></p>
  </main>
<script>
const token = location.hash.slice(1);
document.querySelector('form').onsubmit = async event => {
  event.preventDefault();
  const status = document.querySelector('[role=status]');
  const button = document.querySelector('button');
  const query = document.querySelector('input').value.trim();
  if (!query) return;
  button.disabled = true;
  status.textContent = '正在发送…';
  try {
    const reply = await fetch('/api/push', {method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({query,token})});
    if (!reply.ok) throw new Error();
    status.textContent = '已发送。再次搜索请重新扫码。';
  } catch {
    status.textContent = '连接失败，请检查 Wi-Fi 并重新扫码。';
    button.disabled = false;
  }
};
</script>
</body>
</html>"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn companion_http_delivers_one_query_and_expires() {
        let (sender, receiver) = mpsc::channel();
        let server = CompanionServer::listen(sender, "127.0.0.1", Duration::from_secs(10)).unwrap();
        let (address, token) = server.url.split_once('#').unwrap();
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(3)))
                .http_status_as_error(false)
                .build(),
        );
        let mut page = agent.get(address).call().unwrap();
        assert_eq!(page.status(), 200);
        assert_eq!(page.headers()["cache-control"], "no-store");
        assert!(!page.body_mut().read_to_string().unwrap().contains(token));
        let push = |query: &str| {
            let body = serde_json::json!({"token":token,"query":query}).to_string();
            agent
                .post(format!("{address}api/push"))
                .send(body.as_bytes())
        };
        assert_eq!(push(&"歌".repeat(81)).unwrap().status(), 400);
        assert_eq!(push("  测试歌曲  ").unwrap().status(), 200);
        assert!(matches!(receiver.recv_timeout(Duration::from_secs(2)),
            Ok(CompanionEvent::SearchQuery(query)) if query=="测试歌曲"));
        assert!(matches!(
            receiver.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        assert!(push("second").is_err());
        let (sender, receiver) = mpsc::channel();
        let _expired = CompanionServer::listen(sender, "127.0.0.1", Duration::ZERO).unwrap();
        assert!(matches!(
            receiver.recv_timeout(Duration::from_secs(2)),
            Ok(CompanionEvent::Expired)
        ));
        let (sender, receiver) = mpsc::channel();
        let mut dismissed =
            CompanionServer::listen(sender, "127.0.0.1", Duration::from_secs(120)).unwrap();
        dismissed.stop();
        assert!(matches!(
            receiver.recv_timeout(Duration::from_secs(2)),
            Ok(CompanionEvent::Expired)
        ));
    }

    #[test]
    fn only_paired_search_is_accepted() {
        assert_eq!(
            decode_search(r#"{"query":" 周 ","token":"abc"}"#, "abc").as_deref(),
            Some("周")
        );
        assert!(decode_search(r#"{"query":"test","token":"wrong"}"#, "abc").is_none());
        assert!(
            decode_search(r#"{"query":"test","token":"abc","cookie":"unused"}"#, "abc").is_none()
        );
        assert!(decode_search(r#"{"query":"  ","token":"abc"}"#, "abc").is_none());
    }
}

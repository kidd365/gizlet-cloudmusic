use std::io::Read;
use std::net::{TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;
use tiny_http::{Header, Method, Response, Server};

pub enum CompanionEvent {
    SearchQuery(String),
    CookieUpdate(String),
}

pub struct CompanionServer {
    pub url: String,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl CompanionServer {
    pub fn start(tx: mpsc::Sender<CompanionEvent>) -> Option<Self> {
        let server = Server::http("0.0.0.0:0").ok()?;
        let port = server.server_addr().to_ip()?.port();
        let ip = local_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
        let url = format!("http://{ip}:{port}/");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_c = Arc::clone(&stop);

        let join = thread::Builder::new()
            .name("cloudwave-companion".into())
            .spawn(move || {
                while !stop_c.load(Ordering::Relaxed) {
                    match server.recv_timeout(Duration::from_millis(250)) {
                        Ok(Some(req)) => {
                            handle_request(req, &tx);
                        }
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
            })
            .ok();

        Some(Self { url, stop, join })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(port_str) = self
            .url
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .split(':')
            .nth(1)
        {
            if let Ok(port) = port_str.parse::<u16>() {
                let _ = TcpStream::connect_timeout(
                    &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
                    Duration::from_millis(80),
                );
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for CompanionServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn handle_request(mut req: tiny_http::Request, tx: &mpsc::Sender<CompanionEvent>) {
    let url = req.url().to_string();
    if *req.method() == Method::Get && (url == "/" || url.starts_with("/?")) {
        let mut resp = Response::from_string(HTML_PAGE);
        if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], &b"text/html; charset=utf-8"[..]) {
            resp.add_header(h);
        }
        let _ = req.respond(resp);
        return;
    }

    if *req.method() == Method::Post && url == "/api/push" {
        let mut body = String::new();
        let _ = req.as_reader().take(32 * 1024).read_to_string(&mut body);
        let mut ok = false;
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&body) {
            if let Some(q) = val.get("query").and_then(|v| v.as_str()) {
                let q = q.trim();
                if !q.is_empty() {
                    let _ = tx.send(CompanionEvent::SearchQuery(q.to_string()));
                    ok = true;
                }
            }
            if let Some(c) = val.get("cookie").and_then(|v| v.as_str()) {
                let c = c.trim();
                if !c.is_empty() {
                    let normalized = if c.contains('=') {
                        c.to_string()
                    } else {
                        format!("MUSIC_U={c}")
                    };
                    let _ = tx.send(CompanionEvent::CookieUpdate(normalized));
                    ok = true;
                }
            }
        }
        let msg = if ok {
            r#"{"ok":true}"#
        } else {
            r#"{"ok":false}"#
        };
        let mut resp = Response::from_string(msg);
        if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]) {
            resp.add_header(h);
        }
        let _ = req.respond(resp);
        return;
    }

    let _ = req.respond(Response::from_string("Not Found").with_status_code(404));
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
  .card { max-width:440px; margin:0 auto 18px; background:#181a24; border:1px solid #2b2f40; border-radius:18px; padding:18px; }
  h1 { font-size:20px; margin:0 0 6px; color:#ff4d6d; }
  h2 { font-size:16px; margin:0 0 10px; }
  p { font-size:13px; color:#9ba3b4; margin:0 0 12px; line-height:1.5; }
  input, textarea { width:100%; box-sizing:border-box; background:#0f1118; color:#fff; border:1px solid #32374a; border-radius:12px; padding:12px; font-size:15px; margin-bottom:10px; }
  button { width:100%; background:#e8284a; color:#fff; border:none; border-radius:12px; padding:12px; font-size:15px; font-weight:600; cursor:pointer; }
  button:active { opacity:0.85; }
  .ok { color:#3ddc97; font-size:13px; margin-top:8px; min-height:18px; }
</style>
</head>
<body>
  <div class="card">
    <h1>云音 · CloudWave 手机助手</h1>
    <p>与掌机同一 Wi-Fi 下，可直接推送中文搜索词，或导入网易云 Cookie (MUSIC_U)。</p>
  </div>
  <div class="card">
    <h2>发送搜索关键词 / Send Search</h2>
    <input id="q" placeholder="输入歌名、歌手或歌单名..." />
    <button onclick="sendSearch()">发送到掌机搜索</button>
    <div id="qs" class="ok"></div>
  </div>
  <div class="card">
    <h2>导入 Cookie / Import MUSIC_U</h2>
    <textarea id="c" rows="3" placeholder="粘贴 MUSIC_U=... 或完整 Cookie"></textarea>
    <button onclick="sendCookie()">登录此账号</button>
    <div id="cs" class="ok"></div>
  </div>
<script>
async function post(payload, statusId) {
  const el = document.getElementById(statusId);
  el.textContent = '发送中...';
  try {
    const r = await fetch('/api/push', { method:'POST', headers:{'Content-Type':'application/json'}, body:JSON.stringify(payload) });
    const d = await r.json();
    el.textContent = d.ok ? '已发送到掌机!' : '内容为空或无效';
  } catch (e) { el.textContent = '连接失败: ' + e; }
}
function sendSearch() { post({ query: document.getElementById('q').value }, 'qs'); }
function sendCookie() { post({ cookie: document.getElementById('c').value }, 'cs'); }
</script>
</body>
</html>"#;

pub mod crypto;
pub mod models;

use crypto::{
    cloudmusic_anon_encode_id, eapi_encrypt, generate_device_id, random_bytes, random_hex,
    weapi_encrypt,
};
use models::{
    parse_bilingual_lyrics, AlbumSummary, ArtistSummary, AudioQuality, CommentItem, HotSearchItem,
    LyricLine, PlaylistDetail, PlaylistSummary, QrPollState, SearchKind, SearchResults,
    SongStreamInfo, Track, UserProfile,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const API_DOMAIN: &str = "https://interface.music.163.com";
const WEB_DOMAIN: &str = "https://music.163.com";
const EAPI_UA: &str = "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 (KHTML, like Gecko) Safari/537.36 Chrome/91.0.4472.164 NeteaseMusicDesktop/3.0.18.203152";
const WEAPI_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36 Edg/124.0.0.0";

#[derive(Clone)]
pub struct NcmClient {
    agent: ureq::Agent,
    state: Arc<Mutex<ClientState>>,
}

struct ClientState {
    cookies: HashMap<String, String>,
    device_id: String,
    wnmcid: String,
    anonymous_ready: bool,
}

impl NcmClient {
    pub fn new(saved_cookie: Option<&str>) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(12)))
            .http_status_as_error(false)
            .build();
        let agent = ureq::Agent::new_with_config(config);

        let device_id = generate_device_id();
        let wnmcid = format!(
            "{}.{}.01.0",
            random_bytes(6)
                .into_iter()
                .map(|b| (b'a' + (b % 26)) as char)
                .collect::<String>(),
            now_millis()
        );

        let mut cookies = HashMap::new();
        if let Some(raw) = saved_cookie {
            parse_cookie_string(raw, &mut cookies);
        }

        Self {
            agent,
            state: Arc::new(Mutex::new(ClientState {
                cookies,
                device_id,
                wnmcid,
                anonymous_ready: false,
            })),
        }
    }

    pub fn is_logged_in(&self) -> bool {
        let guard = self.state.lock().unwrap();
        guard
            .cookies
            .get("MUSIC_U")
            .is_some_and(|v| !v.trim().is_empty())
    }

    pub fn export_cookie_string(&self) -> String {
        let guard = self.state.lock().unwrap();
        let mut pairs: Vec<String> = guard
            .cookies
            .iter()
            .filter(|(k, v)| {
                !v.is_empty()
                    && matches!(
                        k.as_str(),
                        "MUSIC_U" | "__csrf" | "MUSIC_A" | "NMTID" | "deviceId"
                    )
            })
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        pairs.sort();
        pairs.join("; ")
    }

    pub fn ensure_session(&self) {
        let need_anon = {
            let guard = self.state.lock().unwrap();
            !guard.cookies.contains_key("MUSIC_U")
                && !guard.cookies.contains_key("MUSIC_A")
                && !guard.anonymous_ready
        };
        if need_anon {
            let _ = self.register_anonymous();
        }
    }

    pub fn register_anonymous(&self) -> Result<(), String> {
        let device_id = {
            let guard = self.state.lock().unwrap();
            guard.device_id.clone()
        };
        let encoded = cloudmusic_anon_encode_id(&device_id);
        let res = self.post_weapi("/api/register/anonimous", json!({ "username": encoded }))?;
        let mut guard = self.state.lock().unwrap();
        guard.anonymous_ready = true;
        if let Some(token) = res.get("userId").and_then(|v| v.as_i64()) {
            let _ = token;
        }
        Ok(())
    }

    fn build_cookie_map(&self, include_nmtid: bool) -> HashMap<String, String> {
        let guard = self.state.lock().unwrap();
        let mut map = guard.cookies.clone();
        let nuid = random_hex(16);
        let now_ms = now_millis();

        map.entry("__remember_me".into())
            .or_insert_with(|| "true".into());
        map.entry("ntes_kaola_ad".into())
            .or_insert_with(|| "1".into());
        map.entry("_ntes_nnid".into())
            .or_insert_with(|| format!("{nuid},{now_ms}"));
        map.entry("_ntes_nuid".into()).or_insert(nuid);
        map.entry("WNMCID".into())
            .or_insert_with(|| guard.wnmcid.clone());
        map.entry("WEVNSM".into()).or_insert_with(|| "1.0.0".into());
        map.entry("osver".into())
            .or_insert_with(|| "Microsoft-Windows-10-Professional-build-19045-64bit".into());
        map.entry("deviceId".into())
            .or_insert_with(|| guard.device_id.clone());
        map.entry("os".into()).or_insert_with(|| "pc".into());
        map.entry("channel".into())
            .or_insert_with(|| "netease".into());
        map.entry("appver".into())
            .or_insert_with(|| "3.1.17.204416".into());

        if include_nmtid {
            map.entry("NMTID".into())
                .or_insert_with(|| random_hex(8));
        }
        map
    }

    fn merge_set_cookies(&self, headers: &ureq::http::HeaderMap) {
        let mut guard = self.state.lock().unwrap();
        for value in headers.get_all("set-cookie") {
            if let Ok(line) = value.to_str() {
                if let Some((kv, _)) = line.split_once(';') {
                    if let Some((k, v)) = kv.split_once('=') {
                        let key = k.trim();
                        let val = v.trim();
                        if !key.is_empty() && !val.is_empty() {
                            guard.cookies.insert(key.to_string(), val.to_string());
                        }
                    }
                } else if let Some((k, v)) = line.split_once('=') {
                    let key = k.trim();
                    let val = v.trim();
                    if !key.is_empty() && !val.is_empty() {
                        guard.cookies.insert(key.to_string(), val.to_string());
                    }
                }
            }
        }
    }

    pub fn post_eapi(&self, uri: &str, mut data: Value) -> Result<Value, String> {
        let cookie_map = self.build_cookie_map(!uri.contains("login"));
        let now_secs = now_secs().to_string();
        let rnd_num = u16::from_le_bytes([random_bytes(1)[0], random_bytes(1)[0]]) % 1000;
        let request_id = format!("{}_{:04}", now_millis(), rnd_num);
        let csrf = cookie_map.get("__csrf").cloned().unwrap_or_default();

        let mut header_map = serde_json::Map::new();
        for key in ["osver", "deviceId", "os", "appver", "channel"] {
            header_map.insert(
                key.into(),
                Value::String(cookie_map.get(key).cloned().unwrap_or_default()),
            );
        }
        header_map.insert("versioncode".into(), Value::String("140".into()));
        header_map.insert("mobilename".into(), Value::String(String::new()));
        header_map.insert("buildver".into(), Value::String(now_secs));
        header_map.insert("resolution".into(), Value::String("1920x1080".into()));
        header_map.insert("__csrf".into(), Value::String(csrf));
        header_map.insert("requestId".into(), Value::String(request_id));
        if let Some(u) = cookie_map.get("MUSIC_U") {
            header_map.insert("MUSIC_U".into(), Value::String(u.clone()));
        }
        if let Some(a) = cookie_map.get("MUSIC_A") {
            header_map.insert("MUSIC_A".into(), Value::String(a.clone()));
        }

        let header_cookie = header_map
            .iter()
            .filter_map(|(k, v)| {
                v.as_str()
                    .map(|s| format!("{}={}", url::form_urlencoded::byte_serialize(k.as_bytes()).collect::<String>(), url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>()))
            })
            .collect::<Vec<_>>()
            .join("; ");

        if let Some(obj) = data.as_object_mut() {
            obj.insert("header".into(), Value::Object(header_map));
            obj.insert("e_r".into(), Value::Bool(false));
        }

        let params = eapi_encrypt(uri, &data);
        let path_tail = uri.strip_prefix("/api/").unwrap_or(uri.trim_start_matches('/'));
        let url = format!("{API_DOMAIN}/eapi/{path_tail}");

        let mut resp = self
            .agent
            .post(&url)
            .header("User-Agent", EAPI_UA)
            .header("Cookie", &header_cookie)
            .send_form([("params", params.as_str())])
            .map_err(|e| format!("Network error: {e}"))?;

        self.merge_set_cookies(resp.headers());
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("Read body error: {e}"))?;
        let json: Value =
            serde_json::from_str(&text).map_err(|e| format!("JSON parse error: {e}"))?;
        check_api_code(&json)?;
        Ok(json)
    }

    pub fn post_weapi(&self, uri: &str, mut data: Value) -> Result<Value, String> {
        let cookie_map = self.build_cookie_map(!uri.contains("login"));
        let csrf = cookie_map.get("__csrf").cloned().unwrap_or_default();
        if let Some(obj) = data.as_object_mut() {
            obj.insert("csrf_token".into(), Value::String(csrf));
        }
        let cookie_str = cookie_map
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        let (params, enc_sec_key) = weapi_encrypt(&data);
        let path_tail = uri.strip_prefix("/api/").unwrap_or(uri.trim_start_matches('/'));
        let url = format!("{WEB_DOMAIN}/weapi/{path_tail}");

        let mut resp = self
            .agent
            .post(&url)
            .header("User-Agent", WEAPI_UA)
            .header("Referer", WEB_DOMAIN)
            .header("Cookie", &cookie_str)
            .send_form([("params", params.as_str()), ("encSecKey", enc_sec_key.as_str())])
            .map_err(|e| format!("Network error: {e}"))?;

        self.merge_set_cookies(resp.headers());
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("Read body error: {e}"))?;
        let json: Value =
            serde_json::from_str(&text).map_err(|e| format!("JSON parse error: {e}"))?;
        check_api_code(&json)?;
        Ok(json)
    }

    // ---- Auth & Profile ----

    pub fn login_qr_key(&self) -> Result<(String, String), String> {
        let res = self.post_eapi("/api/login/qrcode/unikey", json!({ "type": 3 }))?;
        let key = res
            .get("unikey")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing QR unikey".to_string())?
            .to_string();
        let qr_url = format!("https://music.163.com/login?codekey={key}");
        Ok((key, qr_url))
    }

    pub fn login_qr_check(&self, key: &str) -> Result<QrPollState, String> {
        let res = self.post_eapi(
            "/api/login/qrcode/client/login",
            json!({ "key": key, "type": 3 }),
        )?;
        let code = res.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
        match code {
            800 => Ok(QrPollState::Expired),
            801 => Ok(QrPollState::Waiting),
            802 => {
                let nickname = res
                    .get("nickname")
                    .and_then(|v| v.as_str())
                    .unwrap_or("NetEase User")
                    .to_string();
                Ok(QrPollState::Confirming { nickname })
            }
            803 => Ok(QrPollState::Authorized {
                cookie: self.export_cookie_string(),
            }),
            other => Err(format!("QR poll code {other}")),
        }
    }

    pub fn fetch_user_profile(&self) -> Result<UserProfile, String> {
        let account = self.post_eapi("/api/nuser/account/get", json!({}))?;
        let acc = account.get("account").cloned().unwrap_or(Value::Null);
        let prof = account.get("profile").cloned().unwrap_or(Value::Null);
        let uid = acc
            .get("id")
            .and_then(|v| v.as_u64())
            .or_else(|| prof.get("userId").and_then(|v| v.as_u64()))
            .ok_or_else(|| "Not logged in".to_string())?;
        if uid == 0 || prof.is_null() {
            return Err("Not logged in".to_string());
        }
        let mut profile = UserProfile {
            uid,
            nickname: prof
                .get("nickname")
                .and_then(|v| v.as_str())
                .unwrap_or("网易云用户")
                .to_string(),
            avatar_url: prof
                .get("avatarUrl")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            vip_type: acc.get("vipType").and_then(|v| v.as_i64()).unwrap_or(0),
            red_vip_level: 0,
            level: 0,
            listen_songs: 0,
        };

        if let Ok(detail) = self.post_weapi(&format!("/api/v1/user/detail/{uid}"), json!({})) {
            profile.level = detail.get("level").and_then(|v| v.as_u64()).unwrap_or(0);
            profile.listen_songs = detail
                .get("listenSongs")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
        }
        if let Ok(vip) = self.post_weapi("/api/music-vip-membership/front/vip/info", json!({})) {
            if let Some(data) = vip.get("data") {
                profile.red_vip_level = data
                    .get("redVipLevel")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(profile.red_vip_level);
                if let Some(assoc) = data.get("associator") {
                    if assoc.get("vipCode").and_then(|v| v.as_i64()).unwrap_or(0) > 0
                        && profile.vip_type == 0
                    {
                        profile.vip_type = 11;
                    }
                }
            }
        }
        Ok(profile)
    }

    // ---- Discover ----

    pub fn personalized_playlists(&self, limit: u32) -> Result<Vec<PlaylistSummary>, String> {
        self.ensure_session();
        let res = self.post_weapi(
            "/api/personalized/playlist",
            json!({ "limit": limit, "total": true, "n": 1000 }),
        )?;
        let list = res
            .get("result")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "Missing personalized result".to_string())?;
        Ok(list.iter().filter_map(parse_playlist_summary).collect())
    }

    pub fn daily_recommend_playlists(&self) -> Result<Vec<PlaylistSummary>, String> {
        let res = self.post_weapi("/api/v1/discovery/recommend/resource", json!({}))?;
        let list = res
            .get("recommend")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "Missing recommend playlists".to_string())?;
        Ok(list.iter().filter_map(parse_playlist_summary).collect())
    }

    pub fn daily_recommend_songs(&self) -> Result<Vec<Track>, String> {
        let res = self.post_eapi("/api/v3/discovery/recommend/songs", json!({}))?;
        let list = res
            .get("data")
            .and_then(|d| d.get("dailySongs"))
            .and_then(|v| v.as_array())
            .ok_or_else(|| "Daily recommend requires login".to_string())?;
        Ok(list.iter().filter_map(parse_track).collect())
    }

    pub fn toplists(&self) -> Result<Vec<PlaylistSummary>, String> {
        self.ensure_session();
        let res = self.post_eapi("/api/toplist/detail", json!({}))?;
        let list = res
            .get("list")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "Missing toplist".to_string())?;
        Ok(list.iter().filter_map(parse_playlist_summary).collect())
    }

    pub fn personal_fm(&self) -> Result<Vec<Track>, String> {
        self.ensure_session();
        let res = self.post_eapi("/api/v1/radio/get", json!({}))?;
        let list = res
            .get("data")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "Missing FM tracks".to_string())?;
        Ok(list.iter().filter_map(parse_track).collect())
    }

    // ---- Details & Playback ----

    pub fn playlist_detail(&self, id: u64) -> Result<PlaylistDetail, String> {
        self.ensure_session();
        let res = self.post_eapi(
            "/api/v6/playlist/detail",
            json!({ "id": id, "n": 100, "s": 8 }),
        )?;
        let pl = res
            .get("playlist")
            .ok_or_else(|| "Missing playlist detail".to_string())?;
        let summary = parse_playlist_summary(pl).unwrap_or(PlaylistSummary {
            id,
            name: pl
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Playlist")
                .to_string(),
            cover_url: pl
                .get("coverImgUrl")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            track_count: pl.get("trackCount").and_then(|v| v.as_u64()).unwrap_or(0),
            play_count: pl.get("playCount").and_then(|v| v.as_u64()).unwrap_or(0),
            creator: String::new(),
            update_freq: String::new(),
        });
        let description = pl
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let track_ids: Vec<u64> = pl
            .get("trackIds")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.get("id").and_then(|v| v.as_u64()))
                    .collect()
            })
            .unwrap_or_default();

        let tracks: Vec<Track> = pl
            .get("tracks")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(parse_track).collect())
            .unwrap_or_default();

        let (tracks, remaining) = playlist_pages(tracks, track_ids);
        let mut detail = PlaylistDetail { summary, description, tracks, remaining };
        if detail.tracks.is_empty() && !detail.remaining.is_empty() {
            let count = detail.remaining.len().min(100);
            detail.tracks = self.song_details(&detail.remaining[..count])?;
            detail.remaining.drain(..count);
        }
        Ok(detail)
    }

    pub fn song_details(&self, ids: &[u64]) -> Result<Vec<Track>, String> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut all = Vec::new();
        for chunk in ids.chunks(100) {
            let c_arr: Vec<Value> = chunk.iter().map(|id| json!({ "id": id })).collect();
            let c_str = serde_json::to_string(&c_arr).unwrap_or_else(|_| "[]".into());
            let res = self.post_eapi("/api/v3/song/detail", json!({ "c": c_str }))?;
            if let Some(songs) = res.get("songs").and_then(|v| v.as_array()) {
                all.extend(songs.iter().filter_map(parse_track));
            }
        }
        let mut by_id: HashMap<_, _> = all.into_iter().map(|track| (track.id, track)).collect();
        Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
    }

    pub fn album_detail(&self, id: u64) -> Result<(AlbumSummary, Vec<Track>), String> {
        self.ensure_session();
        let res = self.post_weapi(&format!("/api/v1/album/{id}"), json!({}))?;
        let alb = res
            .get("album")
            .ok_or_else(|| "Missing album".to_string())?;
        let summary = parse_album_summary(alb).unwrap_or(AlbumSummary {
            id,
            name: "Album".into(),
            artist: String::new(),
            cover_url: String::new(),
            size: 0,
        });
        let tracks = res
            .get("songs")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(parse_track).collect())
            .unwrap_or_default();
        Ok((summary, tracks))
    }

    pub fn artist_top_songs(&self, id: u64) -> Result<(ArtistSummary, Vec<Track>), String> {
        self.ensure_session();
        let res = self.post_weapi(&format!("/api/v1/artist/{id}"), json!({}))?;
        let artist = res
            .get("artist")
            .and_then(parse_artist_summary)
            .unwrap_or(ArtistSummary {
                id,
                name: "Artist".into(),
                cover_url: String::new(),
                music_size: 0,
                album_size: 0,
            });
        let tracks = res
            .get("hotSongs")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(parse_track).collect())
            .unwrap_or_default();
        Ok((artist, tracks))
    }

    pub fn song_url_v1(&self, id: u64, preferred: AudioQuality) -> Result<SongStreamInfo, String> {
        self.ensure_session();
        let mut last_err = String::from("No playable stream URL");
        for quality in preferred.fallback_chain() {
            let mut data = json!({
                "ids": format!("[{id}]"),
                "level": quality.api_level(),
                "encodeType": "flac",
            });
            if *quality == AudioQuality::HiRes {
                data["immerseType"] = json!("c51");
            }
            let res = match self.post_eapi("/api/song/enhance/player/url/v1", data) {
                Ok(v) => v,
                Err(e) => {
                    last_err = e;
                    continue;
                }
            };
            let item = match res
                .get("data")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
            {
                Some(i) => i,
                None => continue,
            };
            let url = item
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if url.is_empty() {
                let code = item.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
                last_err = format!("Track unavailable (code {code})");
                continue;
            }
            let is_trial = !item.get("freeTrialInfo").is_none_or(|v| v.is_null());
            let level = item
                .get("level")
                .and_then(|v| v.as_str())
                .unwrap_or(quality.api_level())
                .to_string();
            let format = item
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("mp3")
                .to_uppercase();
            let bitrate = item.get("br").and_then(|v| v.as_u64()).unwrap_or(0);
            let expires = item.get("expi").and_then(Value::as_u64).unwrap_or(0);
            let valid_until = (now_millis() as u64 / 1000).saturating_add(expires.min(86400));
            let offline = !is_trial && expires > 0
                && matches!(item.get("fee").and_then(Value::as_i64), Some(0 | 8))
                && item.get("freeTrialPrivilege").and_then(|value| value.get("resConsumable")).and_then(Value::as_bool) != Some(true);
            return Ok(SongStreamInfo {
                valid_until,
                offline,
                url: url.to_string(),
                bitrate,
                level,
                format,
                is_trial,
            });
        }
        Err(last_err)
    }

    pub fn song_lyric(&self, id: u64) -> Result<Vec<LyricLine>, String> {
        self.ensure_session();
        let res = self.post_eapi(
            "/api/song/lyric/v1",
            json!({ "id": id, "cp": false, "tv": 0, "lv": 0, "rv": 0, "kv": 0, "yv": 0, "ytv": 0, "yrv": 0 }),
        )?;
        let lrc = res
            .get("lrc")
            .and_then(|v| v.get("lyric"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let tlyric = res
            .get("tlyric")
            .and_then(|v| v.get("lyric"))
            .and_then(|v| v.as_str());
        Ok(parse_bilingual_lyrics(lrc, tlyric))
    }

    pub fn song_hot_comments(&self, id: u64, limit: u32) -> Result<Vec<CommentItem>, String> {
        self.ensure_session();
        let res = self.post_weapi(
            &format!("/api/v1/resource/comments/R_SO_4_{id}"),
            json!({ "rid": format!("R_SO_4_{id}"), "limit": limit, "offset": 0, "beforeTime": 0 }),
        )?;
        let arr = res
            .get("hotComments")
            .and_then(|v| v.as_array())
            .or_else(|| res.get("comments").and_then(|v| v.as_array()))
            .cloned()
            .unwrap_or_default();
        Ok(arr
            .into_iter()
            .filter_map(|c| {
                let content = c.get("content")?.as_str()?.trim().to_string();
                let user = c
                    .get("user")
                    .and_then(|u| u.get("nickname"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("听友")
                    .to_string();
                let liked_count = c.get("likedCount").and_then(|v| v.as_u64()).unwrap_or(0);
                let time_str = c
                    .get("timeStr")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                Some(CommentItem {
                    user,
                    content,
                    liked_count,
                    time_str,
                })
            })
            .collect())
    }

    // ---- Library & User Actions ----

    pub fn user_playlists(&self, uid: u64) -> Result<(Vec<PlaylistSummary>, Vec<PlaylistSummary>), String> {
        let res = self.post_weapi(
            "/api/user/playlist",
            json!({ "uid": uid, "limit": 100, "offset": 0, "includeVideo": false }),
        )?;
        let arr = res
            .get("playlist")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "Missing user playlists".to_string())?;
        let mut created = Vec::new();
        let mut subscribed = Vec::new();
        for item in arr {
            if let Some(summary) = parse_playlist_summary(item) {
                let creator_id = item
                    .get("userId")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                if creator_id == uid {
                    created.push(summary);
                } else {
                    subscribed.push(summary);
                }
            }
        }
        Ok((created, subscribed))
    }

    pub fn user_likelist(&self, uid: u64) -> Result<Vec<u64>, String> {
        let res = self.post_weapi("/api/song/like/get", json!({ "uid": uid }))?;
        let ids = res
            .get("ids")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_u64()).collect())
            .unwrap_or_default();
        Ok(ids)
    }

    pub fn like_song(&self, id: u64, like: bool) -> Result<(), String> {
        self.post_eapi(
            "/api/radio/like",
            json!({ "alg": "itembased", "trackId": id, "like": like, "time": "3" }),
        )?;
        Ok(())
    }

    pub fn user_cloud(&self, limit: u32, offset: u32) -> Result<Vec<Track>, String> {
        let res = self.post_weapi(
            "/api/v1/cloud/get",
            json!({ "limit": limit, "offset": offset }),
        )?;
        let list = res
            .get("data")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "Cloud drive requires login".to_string())?;
        Ok(list
            .iter()
            .filter_map(|entry| {
                let simple = entry.get("simpleSong").and_then(parse_track);
                if let Some(mut t) = simple {
                    t.is_cloud = true;
                    return Some(t);
                }
                let id = entry.get("songId").and_then(|v| v.as_u64())?;
                let name = entry.get("songName").and_then(|v| v.as_str())?.to_string();
                let artists = entry
                    .get("artist")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Cloud")
                    .to_string();
                let album = entry
                    .get("album")
                    .and_then(|v| v.as_str())
                    .unwrap_or("云盘")
                    .to_string();
                Some(Track {
                    local: None,
                    id,
                    name,
                    artists,
                    artist_id: 0,
                    album,
                    album_id: 0,
                    cover_url: String::new(),
                    duration_ms: 0,
                    fee: 0,
                    is_cloud: true,
                })
            })
            .collect())
    }

    pub fn recent_songs(&self, limit: u32) -> Result<Vec<Track>, String> {
        let res = self.post_weapi("/api/play/record/song/list", json!({ "limit": limit }))?;
        let list = res
            .get("data")
            .and_then(|d| d.get("list"))
            .and_then(|v| v.as_array())
            .ok_or_else(|| "Recent songs require login".to_string())?;
        Ok(list
            .iter()
            .filter_map(|item| item.get("data").and_then(parse_track))
            .collect())
    }

    // ---- Search ----

    pub fn search_hot_detail(&self) -> Result<Vec<HotSearchItem>, String> {
        self.ensure_session();
        let res = self.post_weapi("/api/hotsearchlist/get", json!({}))?;
        let list = res
            .get("data")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "Missing hot search".to_string())?;
        Ok(list
            .iter()
            .filter_map(|item| {
                let keyword = item.get("searchWord")?.as_str()?.trim().to_string();
                let content = item
                    .get("content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let score = item.get("score").and_then(|v| v.as_u64()).unwrap_or(0);
                Some(HotSearchItem {
                    keyword,
                    content,
                    score,
                })
            })
            .collect())
    }

    pub fn cloudsearch(
        &self,
        keywords: &str,
        kind: SearchKind,
        limit: u32,
        offset: u32,
    ) -> Result<SearchResults, String> {
        self.ensure_session();
        let res = self.post_eapi(
            "/api/cloudsearch/pc",
            json!({
                "s": keywords,
                "type": kind.api_type(),
                "limit": limit,
                "offset": offset,
                "total": true,
            }),
        )?;
        let result = res.get("result").cloned().unwrap_or(Value::Null);
        let mut out = SearchResults::default();
        match kind {
            SearchKind::Song => {
                if let Some(arr) = result.get("songs").and_then(|v| v.as_array()) {
                    out.songs = arr.iter().filter_map(parse_track).collect();
                }
            }
            SearchKind::Playlist => {
                if let Some(arr) = result.get("playlists").and_then(|v| v.as_array()) {
                    out.playlists = arr.iter().filter_map(parse_playlist_summary).collect();
                }
            }
            SearchKind::Artist => {
                if let Some(arr) = result.get("artists").and_then(|v| v.as_array()) {
                    out.artists = arr.iter().filter_map(parse_artist_summary).collect();
                }
            }
            SearchKind::Album => {
                if let Some(arr) = result.get("albums").and_then(|v| v.as_array()) {
                    out.albums = arr.iter().filter_map(parse_album_summary).collect();
                }
            }
        }
        Ok(out)
    }
}

fn playlist_pages(tracks: Vec<Track>, track_ids: Vec<u64>) -> (Vec<Track>, Vec<u64>) {
    let mut known = std::collections::HashSet::new();
    let tracks = tracks.into_iter().filter(|item| known.insert(item.id)).collect();
    let remaining = track_ids.into_iter().filter(|id| known.insert(*id)).collect();
    (tracks, remaining)
}

fn check_api_code(json: &Value) -> Result<(), String> {
    let code = json
        .get("code")
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .unwrap_or(200);
    if matches!(code, 200 | 800 | 801 | 802 | 803) {
        Ok(())
    } else {
        let msg = json
            .get("msg")
            .or_else(|| json.get("message"))
            .and_then(|v| v.as_str())
            .unwrap_or("API error");
        Err(format!("NetEase API {code}: {msg}"))
    }
}

fn parse_cookie_string(raw: &str, map: &mut HashMap<String, String>) {
    for part in raw.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key.to_string(), val.to_string());
            }
        }
    }
}

fn parse_track(v: &Value) -> Option<Track> {
    let id = v.get("id").and_then(|x| x.as_u64())?;
    let name = v.get("name").and_then(|x| x.as_str())?.trim().to_string();

    let artists_arr = v
        .get("ar")
        .or_else(|| v.get("artists"))
        .and_then(|x| x.as_array());
    let (artists, artist_id) = if let Some(arr) = artists_arr {
        let names: Vec<&str> = arr
            .iter()
            .filter_map(|a| a.get("name").and_then(|x| x.as_str()))
            .collect();
        let aid = arr
            .first()
            .and_then(|a| a.get("id").and_then(|x| x.as_u64()))
            .unwrap_or(0);
        (
            if names.is_empty() {
                "未知歌手".to_string()
            } else {
                names.join(" / ")
            },
            aid,
        )
    } else {
        ("未知歌手".to_string(), 0)
    };

    let album_obj = v.get("al").or_else(|| v.get("album"));
    let album = album_obj
        .and_then(|a| a.get("name"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let album_id = album_obj
        .and_then(|a| a.get("id"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let cover_url = album_obj
        .and_then(|a| a.get("picUrl"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();

    let duration_ms = v
        .get("dt")
        .or_else(|| v.get("duration"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let fee = v.get("fee").and_then(|x| x.as_i64()).unwrap_or(-1);

    Some(Track {
        local: None,
        id,
        name,
        artists,
        artist_id,
        album,
        album_id,
        cover_url,
        duration_ms,
        fee,
        is_cloud: false,
    })
}

fn as_u64_flex(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_f64().map(|f| f.max(0.0).round() as u64))
}

fn parse_playlist_summary(v: &Value) -> Option<PlaylistSummary> {
    let id = v.get("id").and_then(as_u64_flex)?;
    let name = v.get("name").and_then(|x| x.as_str())?.trim().to_string();
    let cover_url = v
        .get("picUrl")
        .or_else(|| v.get("coverImgUrl"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let track_count = v.get("trackCount").and_then(as_u64_flex).unwrap_or(0);
    let play_count = v
        .get("playCount")
        .or_else(|| v.get("playcount"))
        .and_then(as_u64_flex)
        .unwrap_or(0);
    let creator = v
        .get("creator")
        .and_then(|c| c.get("nickname"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let update_freq = v
        .get("updateFrequency")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();

    Some(PlaylistSummary {
        id,
        name,
        cover_url,
        track_count,
        play_count,
        creator,
        update_freq,
    })
}

fn parse_album_summary(v: &Value) -> Option<AlbumSummary> {
    let id = v.get("id").and_then(|x| x.as_u64())?;
    let name = v.get("name").and_then(|x| x.as_str())?.trim().to_string();
    let artist = v
        .get("artist")
        .and_then(|a| a.get("name"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let cover_url = v
        .get("picUrl")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let size = v.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
    Some(AlbumSummary {
        id,
        name,
        artist,
        cover_url,
        size,
    })
}

fn parse_artist_summary(v: &Value) -> Option<ArtistSummary> {
    let id = v.get("id").and_then(|x| x.as_u64())?;
    let name = v.get("name").and_then(|x| x.as_str())?.trim().to_string();
    let cover_url = v
        .get("picUrl")
        .or_else(|| v.get("img1v1Url"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let music_size = v.get("musicSize").and_then(|x| x.as_u64()).unwrap_or(0);
    let album_size = v.get("albumSize").and_then(|x| x.as_u64()).unwrap_or(0);
    Some(ArtistSummary {
        id,
        name,
        cover_url,
        music_size,
        album_size,
    })
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    fn long_playlist_includes_tail_and_skips_duplicates() {
        let track = parse_track(&json!({ "id": 1, "name": "test" })).unwrap();
        let mut ids = (1..=431).collect::<Vec<_>>();
        ids.push(205);
        let (loaded, remaining) = playlist_pages(vec![track.clone(), track], ids);
        assert_eq!(loaded.len(), 1);
        assert_eq!(remaining.len(), 430);
        assert_eq!(remaining.chunks(100).count(), 5);
        assert_eq!(remaining.last(), Some(&431));
    }

    #[test]
    #[ignore = "hits live NetEase Cloud Music API"]
    fn live_smoke_discover_search_lyric_qr() {
        let client = NcmClient::new(None);
        client.ensure_session();

        let pls = client.personalized_playlists(6).expect("personalized");
        assert!(!pls.is_empty());

        let tops = client.toplists().expect("toplists");
        assert!(!tops.is_empty());

        let search = client
            .cloudsearch("周杰伦", SearchKind::Song, 5, 0)
            .expect("cloudsearch");
        assert!(!search.songs.is_empty());

        let first_id = search.songs[0].id;
        let _ = client.song_lyric(first_id).expect("lyric");
        let _ = client.song_hot_comments(first_id, 5).expect("comments");

        let (qr_key, qr_url) = client.login_qr_key().expect("qr key");
        assert!(!qr_key.is_empty());
        assert!(qr_url.contains(&qr_key));
    }
}

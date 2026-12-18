use crate::ncm::models::{AudioQuality, PlayMode, Track, UserProfile};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeKind {
    #[default]
    CrimsonPulse,
    AcidNeon,
    VinylGold,
    MonolithLight,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 4] = [
        ThemeKind::CrimsonPulse,
        ThemeKind::AcidNeon,
        ThemeKind::VinylGold,
        ThemeKind::MonolithLight,
    ];

    pub fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (ThemeKind::CrimsonPulse, true) => "Crimson Pulse",
            (ThemeKind::CrimsonPulse, false) => "绯红脉冲",
            (ThemeKind::AcidNeon, true) => "Acid Neon",
            (ThemeKind::AcidNeon, false) => "酸性霓虹",
            (ThemeKind::VinylGold, true) => "Vinyl Gold",
            (ThemeKind::VinylGold, false) => "黑胶鎏金",
            (ThemeKind::MonolithLight, true) => "Monolith Light",
            (ThemeKind::MonolithLight, false) => "极简白昼",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum VisualizerKind {
    #[default]
    SpectrumBars,
    MirrorWave,
    VinylPulse,
}

impl VisualizerKind {
    pub fn next(self) -> Self {
        match self {
            VisualizerKind::SpectrumBars => VisualizerKind::MirrorWave,
            VisualizerKind::MirrorWave => VisualizerKind::VinylPulse,
            VisualizerKind::VinylPulse => VisualizerKind::SpectrumBars,
        }
    }

    pub fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (VisualizerKind::SpectrumBars, true) => "Neon Bars",
            (VisualizerKind::SpectrumBars, false) => "霓虹频谱",
            (VisualizerKind::MirrorWave, true) => "Wave Mirror",
            (VisualizerKind::MirrorWave, false) => "镜像波形",
            (VisualizerKind::VinylPulse, true) => "Vinyl Pulse",
            (VisualizerKind::VinylPulse, false) => "唱片脉冲",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LangPref {
    #[default]
    Auto,
    ZhCn,
    En,
}

impl LangPref {
    pub fn next(self) -> Self {
        match self {
            LangPref::Auto => LangPref::ZhCn,
            LangPref::ZhCn => LangPref::En,
            LangPref::En => LangPref::Auto,
        }
    }

    pub fn is_english(self) -> bool {
        match self {
            LangPref::Auto => std::env::var("GIZLET_LANG")
                .map(|l| !l.to_ascii_lowercase().starts_with("zh"))
                .unwrap_or(false),
            LangPref::ZhCn => false,
            LangPref::En => true,
        }
    }

    pub fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (LangPref::Auto, true) => "Auto (System)",
            (LangPref::Auto, false) => "跟随系统",
            (LangPref::ZhCn, _) => "简体中文",
            (LangPref::En, _) => "English",
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub no_stats: bool,
    pub stage: u8,
    pub power: u8,
    pub large_ui: bool,
    pub sound: crate::audio::effects::Sound,
    pub wifi: std::collections::BTreeMap<String, AudioQuality>,
    pub lyric_layout: u8,
    pub translation_first: bool,
    pub start: crate::local::StartPage,
    pub quality: AudioQuality,
    pub theme: ThemeKind,
    pub visualizer: VisualizerKind,
    pub show_translation: bool,
    pub large_lyrics: bool,
    pub dynamic_cover_accent: bool,
    #[serde(default = "default_true")]
    pub background_audio: bool,
    pub cache_limit_mb: u64,
    pub lang: LangPref,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            start: Default::default(),
            no_stats: false,
            stage: 0,
            power: 0,
            large_ui: false,
            sound: Default::default(),
            wifi: Default::default(),
            lyric_layout: 0,
            translation_first: false,
            quality: AudioQuality::ExHigh,
            theme: ThemeKind::CrimsonPulse,
            visualizer: VisualizerKind::SpectrumBars,
            show_translation: true,
            large_lyrics: false,
            dynamic_cover_accent: true,
            background_audio: true,
            cache_limit_mb: 512,
            lang: LangPref::Auto,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SessionFile {
    pub cookie: String,
    pub profile: Option<UserProfile>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppStateFile {
    pub library: crate::local::Preferences,
    pub resume_ms: u64,
    pub settings: AppSettings,
    pub play_mode: PlayMode,
    pub queue: Vec<Track>,
    pub queue_index: usize,
    pub recent_tracks: Vec<Track>,
    pub search_history: Vec<String>,
    pub liked_ids: Vec<u64>,
}

pub struct Store {
    pub save_dir: PathBuf,
    pub cache_dir: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    track_id: u64,
    queue_index: usize,
    position_ms: u64,
    week: crate::personal::Week,
}

impl Store {
    pub fn open() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let save_dir = std::env::var_os("GIZLET_SAVE_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share/cloudmusic"));
        let cache_dir = std::env::var_os("XDG_CACHE_HOME")
            .filter(|s| !s.is_empty())
            .map(|p| PathBuf::from(p).join("cloudmusic"))
            .unwrap_or_else(|| save_dir.join("cache"));

        let _ = fs::create_dir_all(&save_dir);
        let _ = fs::create_dir_all(&cache_dir);
        Self { save_dir, cache_dir }
    }

    pub fn account(&self, uid: u64) -> Self {
        Self {
            save_dir: self.save_dir.join("accounts").join(uid.to_string()),
            cache_dir: self.cache_dir.join("accounts").join(uid.to_string()),
        }
    }

    pub fn migrate(&self, uid: u64) {
        let scoped = self.account(uid);
        let _ = fs::create_dir_all(&scoped.save_dir);
        let _ = fs::create_dir_all(&scoped.cache_dir);
        for (source, target) in [
            (self.save_dir.join("state.json"), scoped.save_dir.join("state.json")),
            (self.cache_dir.join("audio"), scoped.cache_dir.join("audio")),
        ] {
            if source.exists() && !target.exists() {
                let _ = fs::rename(source, target);
            }
        }
    }

    pub fn load_session(&self) -> SessionFile {
        let path = self.save_dir.join("session.json");
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_session(&self, session: &SessionFile) {
        let path = self.save_dir.join("session.json");
        if let Ok(json) = serde_json::to_string_pretty(session) {
            write_atomic_secure(&path, json.as_bytes(), true);
        }
    }

    pub fn load_state(&self) -> AppStateFile {
        let path = self.save_dir.join("state.json");
        let mut state: AppStateFile = fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if let Some(point) = fs::read(self.save_dir.join("position.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Checkpoint>(&bytes).ok())
        {
            if let Some(song) = state
                .queue
                .get(state.queue_index)
                .filter(|song| song.id == point.track_id && state.queue_index == point.queue_index)
            {
                state.resume_ms = point.position_ms;
                if song.local.is_some() {
                    state.library.positions.insert(song.id, point.position_ms);
                }
                state.library.week = point.week;
            }
        }
        state
    }

    pub fn checkpoint(
        &self,
        track_id: u64,
        queue_index: usize,
        position_ms: u64,
        week: &crate::personal::Week,
    ) {
        let point = Checkpoint {
            track_id,
            queue_index,
            position_ms,
            week: week.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec(&point) {
            write_atomic_secure(&self.save_dir.join("position.json"), &bytes, true);
        }
    }

    pub fn save_state(&self, state: &AppStateFile) {
        let path = self.save_dir.join("state.json");
        if let Ok(json) = serde_json::to_string(state) {
            if write_atomic_secure(&path, json.as_bytes(), false) {
                let _ = fs::remove_file(self.save_dir.join("position.json"));
            }
        }
    }

    pub fn liked_set(state: &AppStateFile) -> HashSet<u64> {
        state.liked_ids.iter().copied().collect()
    }
}

pub fn write_atomic_secure(path: &Path, bytes: &[u8], mode_0600: bool) -> bool {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    use std::io::Write;
    let Ok(serial) = getrandom::u64() else {
        return false;
    };
    let tmp = path.with_extension(format!("{serial}.tmp"));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if mode_0600 { 0o600 } else { 0o644 });
    }
    if options.open(&tmp).and_then(|mut file| file.write_all(bytes)).is_ok() {
        #[cfg(unix)]
        if mode_0600 {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        #[cfg(not(unix))]
        let _ = mode_0600;
        if fs::rename(&tmp, path).is_ok() {
            return true;
        }
    }
    let _ = fs::remove_file(&tmp);
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_only_the_original_profile() {
        let path = std::env::temp_dir().join(format!("cw-user-{}", std::process::id()));
        let root = Store { save_dir: path.clone(), cache_dir: path.join("cache") };
        let saved = AppStateFile { search_history: vec!["private".into()], ..Default::default() };
        root.save_state(&saved);
        root.migrate(42);
        root.migrate(0);
        assert!(root.account(0).load_state().search_history.is_empty());
        assert_eq!(root.account(42).load_state().search_history, saved.search_history);
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn roundtrip_state_and_session() {
        let tmp = std::env::temp_dir().join(format!("cloudmusic_store_test_{}", std::process::id()));
        let store = Store {
            save_dir: tmp.clone(),
            cache_dir: tmp.join("cache"),
        };
        let sess = SessionFile {
            cookie: "MUSIC_U=abc123; __csrf=xyz".into(),
            profile: Some(UserProfile {
                uid: 42,
                nickname: "Tester".into(),
                vip_type: 11,
                ..Default::default()
            }),
        };
        store.save_session(&sess);
        let loaded = store.load_session();
        assert_eq!(loaded.cookie, sess.cookie);
        assert_eq!(loaded.profile.unwrap().uid, 42);

        let mut st = AppStateFile::default();
        assert!(st.settings.background_audio);
        st.settings.quality = AudioQuality::Lossless;
        st.settings.background_audio = false;
        st.liked_ids = vec![101, 202];
        store.save_state(&st);
        let loaded_st = store.load_state();
        assert_eq!(loaded_st.settings.quality, AudioQuality::Lossless);
        assert!(!loaded_st.settings.background_audio);
        assert_eq!(loaded_st.liked_ids, vec![101, 202]);

        let legacy: AppSettings = serde_json::from_str(r#"{"cache_limit_mb":256}"#).unwrap();
        assert!(legacy.background_audio);

        let _ = fs::remove_dir_all(&tmp);
    }
}

//! Настройки: JSON в %APPDATA%\StreamChatRS\config.json.
//! При первом запуске всё переносится из Python-версии (токены, канал, озвучка, донаты и т.д. —
//! даже то, что Rust-версия пока не умеет: пригодится на следующих этапах).

use serde_json::{json, Map, Value};
use std::path::PathBuf;

/// Приложение Twitch (тип «Public», вход по коду) — общее для всех, чтобы не создавать своё.
pub const DEFAULT_CLIENT_ID: &str = "vt4jdwsf29c3dt1c94yh4lxibmqxmm";
/// Приложение DonationAlerts (redirect на 127.0.0.1) — общее для всех.
pub const DEFAULT_DA_CLIENT_ID: &str = "23242";

pub fn app_dir() -> PathBuf {
    let base = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."));
    let p = base.join("StreamChatRS");
    let _ = std::fs::create_dir_all(&p);
    p
}

pub fn cache_dir(sub: &str) -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| app_dir());
    let p = base.join("StreamChatRS").join("cache").join(sub);
    let _ = std::fs::create_dir_all(&p);
    p
}

fn defaults() -> Value {
    json!({
        "client_id": "", "access_token": "", "refresh_token": "", "login": "", "user_id": "", "channel": "",
        "tts": {
            "enabled": true, "engine": "edge", "voice": "ru-RU-SvetlanaNeural", "rate": 0, "volume": 100,
            "read_names": true, "skip_commands": true, "skip_links": true, "skip_emotes": true, "read_events": true,
            "skip_self": true, "max_len": 250, "muted_users": ["nightbot", "streamelements", "moobot"], "user_voices": {}
        },
        "stats": {"position": "top", "viewers": true, "uptime": true, "followers": true},
        "ui": {"font_size": 13, "always_on_top": false, "show_time": false, "max_messages": 300, "geometry": null},
        "chat": {"distinct_colors": true, "first_highlight": true, "first_sound": true, "first_greet": ""},
        "da": {"client_id": "", "token": "", "show": true, "tts": true},
        "dk": {"token": ""},
        "notes": {}
    })
}

pub fn merge_into(base: &mut Value, extra: &Value) {
    merge(base, extra)
}

fn merge(base: &mut Value, extra: &Value) {
    match (base, extra) {
        (Value::Object(b), Value::Object(e)) => {
            for (k, v) in e {
                match b.get_mut(k) {
                    Some(bv) if bv.is_object() && v.is_object() => merge(bv, v),
                    _ => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, e) => *b = e.clone(),
    }
}

/// Где лежат настройки Python-версии (Python из Microsoft Store хранит их в своей «песочнице»).
pub fn python_config_path() -> Option<PathBuf> {
    let mut cands = vec![];
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if let Ok(rd) = std::fs::read_dir(PathBuf::from(&local).join("Packages")) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with("PythonSoftwareFoundation.Python") {
                    cands.push(e.path().join("LocalCache").join("Roaming").join("StreamChat").join("config.json"));
                }
            }
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        cands.push(PathBuf::from(appdata).join("StreamChat").join("config.json"));
    }
    cands.into_iter().find(|p| p.exists())
}

pub struct Config {
    pub v: Value,
    path: PathBuf,
    pub imported_from: Option<PathBuf>,
    dirty: bool,
}

impl Config {
    pub fn load() -> Self {
        let path = app_dir().join("config.json");
        let mut v = defaults();
        let mut imported_from = None;
        // файл могли сохранить с BOM (Блокнот, PowerShell) — снимаем его, иначе JSON не читается
        let user: Option<Value> = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok());
        match user {
            Some(u) => merge(&mut v, &u),
            None => {
                if let Some(p) = python_config_path() {
                    if let Some(old) = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')).ok()) {
                        merge(&mut v, &old);
                        imported_from = Some(p);
                    }
                }
            }
        }
        if v["client_id"].as_str().unwrap_or("").is_empty() {
            v["client_id"] = Value::String(DEFAULT_CLIENT_ID.into());
        }
        if v["da"]["client_id"].as_str().map(|s| s.is_empty()).unwrap_or(true) && !DEFAULT_DA_CLIENT_ID.is_empty() {
            v["da"]["client_id"] = Value::String(DEFAULT_DA_CLIENT_ID.into());
        }
        let c = Config { v, path, imported_from, dirty: false };
        c.save();
        c
    }

    pub fn save(&self) {
        let tmp = self.path.with_extension("json.tmp");
        if let Ok(s) = serde_json::to_string_pretty(&self.v) {
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }

    // ---------- удобный доступ: "tts.voice" ----------
    pub fn get(&self, key: &str) -> &Value {
        let mut cur = &self.v;
        for part in key.split('.') {
            cur = cur.get(part).unwrap_or(&Value::Null);
        }
        cur
    }
    pub fn str(&self, key: &str) -> String {
        match self.get(key) {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        }
    }
    pub fn bool(&self, key: &str) -> bool {
        self.get(key).as_bool().unwrap_or(false)
    }
    pub fn i64(&self, key: &str) -> i64 {
        self.get(key).as_i64().or_else(|| self.get(key).as_f64().map(|f| f as i64)).unwrap_or(0)
    }
    pub fn set(&mut self, key: &str, val: Value) {
        let parts: Vec<&str> = key.split('.').collect();
        let mut cur = &mut self.v;
        for p in &parts[..parts.len() - 1] {
            if !cur.get(*p).map(|x| x.is_object()).unwrap_or(false) {
                cur[*p] = Value::Object(Map::new());
            }
            cur = cur.get_mut(*p).unwrap();
        }
        cur[*parts.last().unwrap()] = val;
        // токены пишем сразу (refresh token одноразовый — терять нельзя), остальное — пачкой раз в секунду (flush)
        if key.contains("token") {
            self.save();
            self.dirty = false;
        } else {
            self.dirty = true;
        }
    }

    /// Записать на диск, если что-то менялось (вызывается раз в секунду и при выходе).
    pub fn flush(&mut self) {
        if self.dirty {
            self.dirty = false;
            self.save();
        }
    }
    pub fn logged_in(&self) -> bool {
        !self.str("access_token").is_empty() && !self.str("client_id").is_empty()
    }
}

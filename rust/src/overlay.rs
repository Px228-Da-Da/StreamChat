//! Оверлей для OBS: один источник «Браузер» (http://127.0.0.1:8766/alerts).
//! Страница та же, что у Python-версии (web/overlay.html вшит в exe), протокол тот же: SSE /events,
//! POST /layout /test /played /start, картинки и звуки — /media/<ключ>.

use crate::config::{cache_dir, Config};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const PAGE: &str = include_str!("../../web/overlay.html");
const PLAYABLE: &[&str] = &["mp3", "ogg", "wav", "webm", "mp4", "m4a", "png", "gif", "jpg", "jpeg", "webp", "apng"];

fn page_version() -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    PAGE.hash(&mut h);
    format!("rs{:x}", h.finish())
}

pub enum OverlayEvent {
    Played(String),
    Start(String),
    Test(String),
    LayoutSaved,
    /// OBS так и не сообщил о конце звука — озвучиваем по таймеру
    SpeakTimeout(String),
}

#[derive(Clone, Debug)]
pub struct AlertInfo {
    pub id: String,
    pub sound: bool,
    pub path: String,
    pub shown: bool,
    pub app_sound: bool,
}

#[derive(Clone)]
pub struct Overlay {
    cfg: Arc<Mutex<Config>>,
    clients: Arc<Mutex<Vec<Sender<String>>>>,
    media: Arc<Mutex<HashMap<String, String>>>,
    events: Sender<OverlayEvent>,
    seq: Arc<Mutex<u64>>,
    pub error: Arc<Mutex<String>>,
    pub running: Arc<Mutex<bool>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

fn media_key(path: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.to_lowercase().hash(&mut h);
    format!("{:016x}", h.finish())
}

fn mtime(p: &str) -> u64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn find_ffmpeg() -> Option<PathBuf> {
    static FF: OnceLock<Option<PathBuf>> = OnceLock::new();
    FF.get_or_init(|| {
        if let Ok(path) = std::env::var("PATH") {
            for d in path.split(';') {
                let p = Path::new(d).join("ffmpeg.exe");
                if p.exists() {
                    return Some(p);
                }
            }
        }
        let base = PathBuf::from(std::env::var("LOCALAPPDATA").ok()?).join("Microsoft").join("WinGet").join("Packages");
        fn walk(d: &Path, depth: u32) -> Option<PathBuf> {
            if depth > 5 {
                return None;
            }
            for e in std::fs::read_dir(d).ok()?.flatten() {
                let p = e.path();
                if p.is_dir() {
                    if let Some(f) = walk(&p, depth + 1) {
                        return Some(f);
                    }
                } else if p.file_name().map(|n| n.eq_ignore_ascii_case("ffmpeg.exe")).unwrap_or(false) {
                    return Some(p);
                }
            }
            None
        }
        for e in std::fs::read_dir(&base).ok()?.flatten() {
            if e.file_name().to_string_lossy().to_lowercase().contains("ffmpeg") {
                if let Some(f) = walk(&e.path(), 0) {
                    return Some(f);
                }
            }
        }
        None
    })
    .clone()
}

/// Файл, который точно проиграется (в браузере OBS и в программе): .mov и т.п. один раз переводим в mp3 через ffmpeg.
pub fn playable(path: &str) -> String {
    let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if PLAYABLE.contains(&ext.as_str()) {
        return path.to_string();
    }
    let out = cache_dir("overlay").join(format!("{}_{}.mp3", media_key(path), mtime(path)));
    if out.exists() {
        return out.to_string_lossy().into();
    }
    let Some(ff) = find_ffmpeg() else { return path.to_string() };
    static LOCK: Mutex<()> = Mutex::new(());
    let _g = LOCK.lock().unwrap();
    if out.exists() {
        return out.to_string_lossy().into();
    }
    let tmp = out.with_extension("tmp.mp3");
    let mut cmd = std::process::Command::new(ff);
    cmd.args(["-y", "-v", "error", "-i", path, "-vn", "-ac", "2", "-ar", "48000", "-b:a", "192k"]).arg(&tmp);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // без окна консоли
    }
    if cmd.status().map(|s| s.success()).unwrap_or(false) && tmp.exists() && std::fs::rename(&tmp, &out).is_ok() {
        return out.to_string_lossy().into();
    }
    path.to_string()
}

fn content_type(path: &str) -> &'static str {
    match Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("webm") => "video/webm",
        Some("mp4") | Some("m4a") => "audio/mp4",
        Some("png") | Some("apng") => "image/png",
        Some("gif") => "image/gif",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => "application/octet-stream",
    }
}

impl Overlay {
    pub fn new(cfg: Arc<Mutex<Config>>, events: Sender<OverlayEvent>, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Overlay {
            cfg,
            clients: Arc::new(Mutex::new(vec![])),
            media: Arc::new(Mutex::new(HashMap::new())),
            events,
            seq: Arc::new(Mutex::new(0)),
            error: Arc::new(Mutex::new(String::new())),
            running: Arc::new(Mutex::new(false)),
            wake: Arc::new(wake),
        }
    }

    pub fn port(&self) -> u16 {
        self.cfg.lock().unwrap().i64("overlay.port").clamp(1024, 65535) as u16
    }
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/alerts", self.port())
    }
    pub fn clients(&self) -> usize {
        self.clients.lock().unwrap().len()
    }

    pub fn start(&self) {
        if *self.running.lock().unwrap() {
            return;
        }
        let listener = match TcpListener::bind(("127.0.0.1", self.port())) {
            Ok(l) => l,
            Err(_) => {
                *self.error.lock().unwrap() = format!("Порт {} занят — закройте Python-версию StreamChat (оверлей уже работает в ней)", self.port());
                return;
            }
        };
        *self.running.lock().unwrap() = true;
        self.error.lock().unwrap().clear();
        let me = self.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let me = me.clone();
                std::thread::spawn(move || me.handle(s));
            }
        });
        // звуки конвертируем заранее, чтобы первое оповещение не ждало ffmpeg
        let rules = self.cfg.lock().unwrap().get("overlay.rules").as_array().cloned().unwrap_or_default();
        std::thread::spawn(move || {
            for r in rules {
                if let Some(s) = r["sound"].as_str().filter(|s| !s.is_empty() && Path::new(s).exists()) {
                    let _ = playable(s);
                }
            }
        });
    }

    pub fn public_cfg(&self) -> Value {
        let c = self.cfg.lock().unwrap();
        let o = c.get("overlay");
        json!({
            "volume": o["volume"], "duration": o["duration"], "scale": o["scale"], "layout": o["layout"],
            "goal": goal_public(o), "ver": page_version()
        })
    }

    pub fn broadcast(&self, v: &Value) {
        let msg = v.to_string();
        self.clients.lock().unwrap().retain(|tx| tx.send(msg.clone()).is_ok());
    }

    fn media_url(&self, path: &str) -> String {
        if path.is_empty() || !Path::new(path).exists() {
            return String::new();
        }
        let key = media_key(path);
        self.media.lock().unwrap().insert(key.clone(), path.to_string());
        format!("/media/{key}?v={}", mtime(path))
    }

    // ---------------------------------------------------------------- HTTP
    fn handle(&self, stream: TcpStream) {
        stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut first = String::new();
        if reader.read_line(&mut first).is_err() {
            return;
        }
        let mut len = 0usize;
        let mut host = String::new();
        let mut origin: Option<String> = None;
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    len = v.trim().parse().unwrap_or(0).min(65536);
                } else if k.eq_ignore_ascii_case("host") {
                    host = v.trim().to_lowercase();
                } else if k.eq_ignore_ascii_case("origin") {
                    origin = Some(v.trim().to_lowercase());
                }
            }
        }
        // Защита: страница — только по адресу 127.0.0.1/localhost (не даёт чужому сайту читать её через
        // подмену DNS), а команды (POST) — только от самой страницы оверлея, не от любого открытого сайта.
        let host_name = host.rsplit_once(':').map(|(h, _)| h.to_string()).unwrap_or(host.clone());
        let local_host = matches!(host_name.as_str(), "127.0.0.1" | "localhost" | "[::1]");
        let local_origin = origin.as_deref().map(|o| {
            let o = o.trim_start_matches("http://");
            let o = o.rsplit_once(':').map(|(h, _)| h).unwrap_or(o);
            matches!(o, "127.0.0.1" | "localhost" | "[::1]")
        }).unwrap_or(true);
        if !local_host || (first.starts_with("POST") && !local_origin) {
            let mut out = stream;
            let _ = out.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        let mut body = vec![0u8; len];
        let _ = reader.read_exact(&mut body);
        let mut parts = first.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let target = parts.next().unwrap_or("/").to_string();
        let path = target.split('?').next().unwrap_or("/").trim_end_matches('/').to_string();
        let mut out = stream;
        let send = |out: &mut TcpStream, code: &str, ctype: &str, data: &[u8]| {
            let _ = out.write_all(
                format!("HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", data.len()).as_bytes(),
            );
            let _ = out.write_all(data);
        };
        match (method.as_str(), path.as_str()) {
            ("GET", "") | ("GET", "/alerts") => {
                let page = PAGE.replace("__PAGE_VER__", &page_version());
                send(&mut out, "200 OK", "text/html; charset=utf-8", page.as_bytes());
            }
            ("GET", "/events") => self.events_stream(out),
            ("GET", p) if p.starts_with("/media/") => {
                let key = &p["/media/".len()..];
                let file = self.media.lock().unwrap().get(key).cloned();
                match file.map(|f| playable(&f)) {
                    Some(f) => match std::fs::read(&f) {
                        Ok(data) => send(&mut out, "200 OK", content_type(&f), &data),
                        Err(_) => send(&mut out, "500 Error", "text/plain", b"read error"),
                    },
                    None => send(&mut out, "404 Not Found", "text/plain", b"no media"),
                }
            }
            ("POST", p) => {
                let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                match p {
                    "/layout" => {
                        let ok = self.save_layout(&v);
                        send(&mut out, if ok { "200 OK" } else { "400 Bad Request" }, "text/plain", b"ok");
                    }
                    "/test" => {
                        let _ = self.events.send(OverlayEvent::Test(v["event"].as_str().unwrap_or("donation").into()));
                        (self.wake)();
                        send(&mut out, "200 OK", "text/plain", b"ok");
                    }
                    "/played" | "/start" => {
                        let id = v["id"].as_str().unwrap_or("").to_string();
                        let _ = self.events.send(if p == "/played" { OverlayEvent::Played(id) } else { OverlayEvent::Start(id) });
                        (self.wake)();
                        send(&mut out, "200 OK", "text/plain", b"ok");
                    }
                    _ => send(&mut out, "404 Not Found", "text/plain", b"not found"),
                }
            }
            _ => send(&mut out, "404 Not Found", "text/plain", b"not found"),
        }
    }

    fn events_stream(&self, mut out: TcpStream) {
        let (tx, rx) = channel::<String>();
        let hello = json!({"type": "hello", "cfg": self.public_cfg()}).to_string();
        if out
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\nretry: 2000\n\n")
            .is_err()
            || out.write_all(format!("data: {hello}\n\n").as_bytes()).is_err()
        {
            return;
        }
        self.clients.lock().unwrap().push(tx);
        (self.wake)();
        loop {
            let chunk = match rx.recv_timeout(Duration::from_secs(15)) {
                Ok(m) => format!("data: {m}\n\n"),
                Err(RecvTimeoutError::Timeout) => ": ping\n\n".to_string(),
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if out.write_all(chunk.as_bytes()).and_then(|_| out.flush()).is_err() {
                break;
            }
        }
        // отключившийся клиент выпадет из списка при следующей рассылке
        self.broadcast(&json!({"type": "noop"}));
        (self.wake)();
    }

    pub fn save_layout(&self, body: &Value) -> bool {
        let Some(lay) = body["layout"].as_object() else { return false };
        {
            let mut c = self.cfg.lock().unwrap();
            for k in ["donations", "follows", "events", "goal"] {
                let b = &lay.get(k).cloned().unwrap_or(Value::Null);
                if !b.is_object() {
                    continue;
                }
                let g = |n: &str| b[n].as_f64().unwrap_or(0.0) as i64;
                let (w, h) = (g("w").clamp(80, 1920), g("h").clamp(40, 1080));
                let v = json!({"x": g("x").clamp(0, 1920 - w), "y": g("y").clamp(0, 1080 - h), "w": w, "h": h});
                c.set(&format!("overlay.layout.{k}"), v);
            }
        }
        self.broadcast(&json!({"type": "cfg", "cfg": self.public_cfg()}));
        let _ = self.events.send(OverlayEvent::LayoutSaved);
        (self.wake)();
        true
    }

    // ---------------------------------------------------------------- оповещения
    fn in_uah(rates: &Value, amount: f64, cur: &str) -> Option<f64> {
        rates[cur.to_uppercase()].as_f64().map(|r| amount * r)
    }

    /// Правило: у доната — самый большой подходящий порог (в своей валюте; если у валюты своих порогов нет — по курсу).
    fn pick_rule(&self, event: &str, amount: f64, currency: &str) -> Option<Value> {
        let c = self.cfg.lock().unwrap();
        let rules = c.get("overlay.rules").as_array().cloned().unwrap_or_default();
        let rates = c.get("overlay.goal.rates").clone();
        drop(c);
        let cur = currency.to_uppercase();
        let enabled = |r: &Value| r["enabled"].as_bool().unwrap_or(true) && r["event"] == event;
        if event != "donation" {
            return rules.into_iter().find(|r| enabled(r));
        }
        let rc = |r: &Value| r["currency"].as_str().unwrap_or("").to_uppercase();
        let own = rules.iter().any(|r| enabled(r) && rc(r) == cur);
        let mut best: Option<(Value, (f64, bool, bool))> = None;
        for r in rules.iter().filter(|r| enabled(r)) {
            let (rmin, rcur) = (r["min"].as_f64().unwrap_or(0.0), rc(r));
            if own && !rcur.is_empty() && rcur != cur {
                continue;
            }
            let (ok, thr) = if rcur.is_empty() || rcur == cur {
                (amount + 1e-9 >= rmin, if rcur.is_empty() { 0.0 } else { Self::in_uah(&rates, rmin, &cur).unwrap_or(rmin) })
            } else {
                match (Self::in_uah(&rates, amount, &cur), Self::in_uah(&rates, rmin, &rcur)) {
                    (Some(a), Some(t)) => (a + 1e-6 >= t * (1.0 - 1e-6), t),
                    _ => continue,
                }
            };
            if !ok {
                continue;
            }
            let key = (thr, rcur == cur, !rcur.is_empty());
            if best.as_ref().map(|(_, k)| key > *k).unwrap_or(true) {
                best = Some((r.clone(), key));
            }
        }
        best.map(|(r, _)| r)
    }

    pub fn alert(&self, event: &str, title: &str, line: &str, message: &str, amount: f64, currency: &str, test: bool) -> Option<AlertInfo> {
        let (enabled, mode, duration, volume) = {
            let c = self.cfg.lock().unwrap();
            (
                c.get("overlay.enabled").as_bool().unwrap_or(true),
                c.str("overlay.sound_mode"),
                c.get("overlay.duration").clone(),
                c.get("overlay.volume").clone(),
            )
        };
        if !enabled || !*self.running.lock().unwrap() {
            return None;
        }
        let rule = self.pick_rule(event, amount, currency)?;
        let id = {
            let mut s = self.seq.lock().unwrap();
            *s += 1;
            format!("r{}", *s)
        };
        let sound_file = rule["sound"].as_str().unwrap_or("").to_string();
        let sound = self.media_url(&sound_file);
        let image = self.media_url(rule["image"].as_str().unwrap_or(""));
        let mode = if mode.is_empty() { "app".to_string() } else { mode };
        let zone = match event {
            "donation" => "donations",
            "follow" => "follows",
            _ => "events",
        };
        self.broadcast(&json!({
            "type": "alert", "id": id, "event": event, "zone": zone, "title": title, "line": line, "message": message,
            "image": image, "sound": sound, "sound_mode": mode, "accent": rule["accent"].as_str().unwrap_or(""),
            "duration": duration, "volume": volume, "test": test
        }));
        Some(AlertInfo {
            id,
            sound: !sound.is_empty(),
            path: if sound.is_empty() { String::new() } else { playable(&sound_file) },
            shown: self.clients() > 0,
            app_sound: mode == "app",
        })
    }

    // ---------------------------------------------------------------- сбор на цель
    pub fn add_to_goal(&self, amount: f64, currency: &str) {
        {
            let mut c = self.cfg.lock().unwrap();
            if !c.bool("overlay.goal.enabled") {
                return;
            }
            let rates = c.get("overlay.goal.rates").clone();
            let goal_cur = c.str("overlay.goal.currency").to_uppercase();
            let src = if currency.is_empty() { goal_cur.clone() } else { currency.to_uppercase() };
            let add = if src == goal_cur {
                amount
            } else {
                match (rates[&src].as_f64(), rates[&goal_cur].as_f64()) {
                    (Some(a), Some(b)) if b > 0.0 => amount * a / b,
                    _ => 0.0,
                }
            };
            if add <= 0.0 {
                return;
            }
            let cur = c.get("overlay.goal.collected").as_f64().unwrap_or(0.0);
            c.set("overlay.goal.collected", json!(((cur + add) * 100.0).round() / 100.0));
        }
        self.push_goal();
    }

    pub fn push_goal(&self) {
        let g = goal_public(self.cfg.lock().unwrap().get("overlay"));
        self.broadcast(&json!({"type": "goal", "goal": g}));
    }

    pub fn push_cfg(&self) {
        self.broadcast(&json!({"type": "cfg", "cfg": self.public_cfg()}));
    }
}

fn goal_public(o: &Value) -> Value {
    let g = &o["goal"];
    json!({"enabled": g["enabled"], "title": g["title"], "target": g["target"], "collected": g["collected"], "currency": g["currency"], "color": g["color"]})
}

/// Значения по умолчанию для оверлея (если настройки не пришли из Python-версии).
pub fn ensure_defaults(cfg: &mut Config) {
    let mut o = cfg.get("overlay").clone();
    if !o.is_object() {
        o = json!({});
    }
    let defaults = json!({
        "enabled": true, "port": 8766, "volume": 80, "sound_mode": "app", "duration": 8, "scale": 100, "rules": [], "seeded": false,
        "layout": {
            "donations": {"x": 560, "y": 40, "w": 800, "h": 520}, "follows": {"x": 40, "y": 600, "w": 520, "h": 360},
            "events": {"x": 1360, "y": 600, "w": 520, "h": 360}, "goal": {"x": 660, "y": 960, "w": 600, "h": 90}
        },
        "goal": {"enabled": false, "title": "Сбор на новый микрофон", "target": 10000, "collected": 0.0, "currency": "UAH",
                 "color": "#9146ff", "rates": {"UAH": 1, "RUB": 0.45, "USD": 41.5, "EUR": 45, "KZT": 0.08, "BYN": 12.5}}
    });
    let mut merged = defaults;
    crate::config::merge_into(&mut merged, &o);
    if merged["layout"].get("alerts").is_some() {
        let a = merged["layout"]["alerts"].clone();
        merged["layout"]["donations"] = a;
        merged["layout"].as_object_mut().unwrap().remove("alerts");
    }
    if !merged["seeded"].as_bool().unwrap_or(false) && merged["rules"].as_array().map(|a| a.is_empty()).unwrap_or(true) {
        let home = std::env::var("USERPROFILE").unwrap_or_default();
        let base = PathBuf::from(home).join("OneDrive").join("Pictures").join("[OBS]").join("music");
        let f = |p: &[&str]| {
            let mut x = base.clone();
            for s in p {
                x = x.join(s);
            }
            if x.exists() { x.to_string_lossy().to_string() } else { String::new() }
        };
        let (gif, big, small) = (f(&["donate_loot.gif"]), f(&["donat", "d-1k.mov"]), f(&["donat", "d-100.mov"]));
        let id = || uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
        // у других людей этих файлов нет — им простой набор: по одному оповещению на событие
        // (текст и анимация есть всегда, картинку и звук можно выбрать в настройках)
        let personal = !gif.is_empty() || !big.is_empty();
        merged["rules"] = if !personal { json!([
            {"id": id(), "event": "donation", "min": 0, "currency": "", "sound": "", "image": "", "enabled": true},
            {"id": id(), "event": "follow", "sound": "", "image": "", "enabled": true},
            {"id": id(), "event": "sub", "sound": "", "image": "", "enabled": true},
            {"id": id(), "event": "raid", "sound": "", "image": "", "enabled": true},
            {"id": id(), "event": "bits", "sound": "", "image": "", "enabled": true},
            {"id": id(), "event": "reward", "sound": "", "image": "", "enabled": false}
        ]) } else { json!([
            {"id": id(), "event": "donation", "min": 1000, "currency": "RUB", "sound": big, "image": gif, "enabled": true},
            {"id": id(), "event": "donation", "min": 100, "currency": "RUB", "sound": small, "image": gif, "enabled": true},
            {"id": id(), "event": "donation", "min": 500, "currency": "UAH", "sound": big, "image": gif, "enabled": true},
            {"id": id(), "event": "donation", "min": 50, "currency": "UAH", "sound": small, "image": gif, "enabled": true},
            {"id": id(), "event": "donation", "min": 0, "currency": "", "sound": "", "image": gif, "enabled": true},
            {"id": id(), "event": "follow", "sound": f(&["donat", "follow.mov"]), "image": f(&["img", "сябки.png"]), "enabled": true},
            {"id": id(), "event": "sub", "sound": small, "image": gif, "enabled": true},
            {"id": id(), "event": "raid", "sound": small, "image": "", "enabled": true},
            {"id": id(), "event": "bits", "sound": "", "image": "", "enabled": true},
            {"id": id(), "event": "reward", "sound": "", "image": "", "enabled": false}
        ]) };
        merged["seeded"] = json!(true);
    }
    cfg.set("overlay", merged);
}

// ================================================================== звук оповещений в программе
pub struct AlertAudio {
    tx: Sender<(String, String, f32)>, // id, файл, громкость
}

impl AlertAudio {
    /// Каждый звук — свой «плеер» на общем микшере: донат и фоллов могут звучать одновременно.
    pub fn new(done: Sender<String>, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = channel::<(String, String, f32)>();
        std::thread::spawn(move || {
            let Ok(sink) = rodio::DeviceSinkBuilder::open_default_sink() else { return };
            let mut active: Vec<(String, rodio::Player, std::time::Instant)> = vec![];
            loop {
                match rx.recv_timeout(Duration::from_millis(60)) {
                    Ok((id, path, vol)) => match std::fs::File::open(&path).ok().and_then(|f| rodio::Decoder::try_from(f).ok()) {
                        Some(src) => {
                            let p = rodio::Player::connect_new(&sink.mixer());
                            p.set_volume(vol);
                            p.append(src);
                            p.play();
                            active.push((id, p, std::time::Instant::now()));
                        }
                        None => {
                            let _ = done.send(id);
                            wake();
                        }
                    },
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                let mut i = 0;
                while i < active.len() {
                    if active[i].1.empty() || active[i].2.elapsed() > Duration::from_secs(30) {
                        let (id, p, _) = active.remove(i);
                        p.stop();
                        let _ = done.send(id);
                        wake();
                    } else {
                        i += 1;
                    }
                }
            }
        });
        AlertAudio { tx }
    }

    pub fn play(&self, id: &str, path: &str, volume: f32) {
        let _ = self.tx.send((id.into(), path.into(), volume));
    }
}

#[cfg(test)]
mod rule_check {
    /// STREAMCHAT_RULES_APPDATA=папка с копией StreamChatRS\config.json — какое правило сработает на какие донаты.
    #[test]
    #[ignore]
    fn which_rule() {
        unsafe { std::env::set_var("APPDATA", std::env::var("STREAMCHAT_RULES_APPDATA").unwrap()) };
        let cfg = std::sync::Arc::new(std::sync::Mutex::new(crate::config::Config::load()));
        let (tx, _rx) = std::sync::mpsc::channel();
        let ov = super::Overlay::new(cfg, tx, || {});
        for (a, c) in [(1500.0, "RUB"), (2000.0, "RUB"), (1499.0, "RUB"), (1000.0, "RUB"), (700.0, "UAH"), (100.0, "UAH")] {
            let r = ov.pick_rule("donation", a, c).unwrap_or_default();
            println!("{a} {c} -> min {} {} | {}", r["min"], r["currency"], r["sound"].as_str().unwrap_or("").rsplit(std::path::MAIN_SEPARATOR).next().unwrap_or(""));
        }
        let snd = std::env::var("STREAMCHAT_TEST_MEDIA").expect("STREAMCHAT_TEST_MEDIA=путь к mp4"); let snd = snd.as_str();
        let t = std::time::Instant::now();
        let out = super::playable(snd);
        println!("звук: {out} ({:?}, {} байт)", t.elapsed(), std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0));
    }
}

#[cfg(test)]
mod decode_check {
    #[test]
    #[ignore]
    fn mp4_decodes() {
        let p = std::env::var("STREAMCHAT_TEST_MEDIA").expect("STREAMCHAT_TEST_MEDIA=путь к mp4");
        let f = std::fs::File::open(p).unwrap();
        match rodio::Decoder::try_from(f) {
            Ok(d) => {
                let (sr, ch) = (rodio::Source::sample_rate(&d), rodio::Source::channels(&d));
                let n = d.count();
                println!("RODIO OK: {sr:?} Гц, {ch:?} кан., реально {:.2} с", n as f64 / (u32::from(sr) as f64 * u16::from(ch) as f64));
            }
            Err(e) => println!("RODIO FAIL: {e}"),
        }
    }
}

//! Twitch: вход (Device Code Flow), Helix API, чат IRC по WebSocket.

use crate::config::Config;
use serde_json::Value;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::Message;

pub const SCOPES: &[&str] = &[
    "chat:read", "chat:edit", "user:read:chat", "user:write:chat",
    "moderator:manage:banned_users", "moderator:manage:chat_messages",
    "moderator:manage:chat_settings", "moderator:manage:announcements",
    "moderator:manage:shoutouts", "moderator:manage:shield_mode",
    "moderator:manage:warnings", "moderator:read:followers", "moderator:read:chatters",
    "moderation:read", "channel:manage:raids", "channel:manage:broadcast",
    "channel:manage:polls", "channel:manage:predictions",
    "channel:manage:moderators", "channel:manage:vips", "channel:read:redemptions", "user:read:emotes",
];
const ID_URL: &str = "https://id.twitch.tv/oauth2";
const HELIX: &str = "https://api.twitch.tv/helix";

#[derive(Debug, Clone)]
pub struct TwitchError {
    pub status: u16,
    pub message: String,
}
impl std::fmt::Display for TwitchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
pub type TResult<T> = Result<T, TwitchError>;

fn neterr(e: impl std::fmt::Display) -> TwitchError {
    TwitchError { status: 0, message: format!("нет связи с Twitch ({e})") }
}

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .build()
        .into()
}

fn read_json(mut resp: ureq::http::Response<ureq::Body>) -> TResult<Value> {
    let status = resp.status().as_u16();
    let text = resp.body_mut().read_to_string().unwrap_or_default();
    let v: Value = if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::String(text)) };
    if status >= 400 {
        let msg = v.get("message").and_then(|m| m.as_str()).map(|s| s.to_string()).unwrap_or_else(|| format!("ошибка {status}"));
        return Err(TwitchError { status, message: msg });
    }
    Ok(v)
}

// ------------------------------------------------------------------ Helix
#[derive(Clone)]
pub struct Helix {
    cfg: Arc<Mutex<Config>>,
    agent: ureq::Agent,
    users: Arc<Mutex<HashMap<String, Value>>>,
    refresh_lock: Arc<Mutex<()>>,
}

/// Токены Python-версии (вход общий: обновили токен в одной версии — старый у другой перестаёт работать).
fn python_tokens() -> Option<(String, String, std::path::PathBuf)> {
    let p = crate::config::python_config_path()?;
    let v: Value = serde_json::from_str(std::fs::read_to_string(&p).ok()?.trim_start_matches('\u{feff}')).ok()?;
    Some((v["access_token"].as_str()?.to_string(), v["refresh_token"].as_str()?.to_string(), p))
}

/// Записать свежие токены и в настройки Python-версии, чтобы при переходе на неё не входить заново.
fn sync_python_tokens(access: &str, refresh: &str) {
    let Some(p) = crate::config::python_config_path() else { return };
    let Ok(text) = std::fs::read_to_string(&p) else { return };
    let Ok(mut v) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else { return };
    v["access_token"] = Value::String(access.into());
    v["refresh_token"] = Value::String(refresh.into());
    if let Ok(s) = serde_json::to_string_pretty(&v) {
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

impl Helix {
    pub fn new(cfg: Arc<Mutex<Config>>) -> Self {
        Helix { cfg, agent: agent(), users: Arc::new(Mutex::new(HashMap::new())), refresh_lock: Arc::new(Mutex::new(())) }
    }

    fn creds(&self) -> (String, String) {
        let c = self.cfg.lock().unwrap();
        (c.str("client_id"), c.str("access_token"))
    }

    fn try_refresh(&self, cid: &str, rt: &str) -> Option<(String, String)> {
        if rt.is_empty() {
            return None;
        }
        let r = self.agent.post(&format!("{ID_URL}/token")).send_form([
            ("client_id", cid), ("grant_type", "refresh_token"), ("refresh_token", rt),
        ]);
        let v = read_json(r.ok()?).ok()?;
        let at = v.get("access_token")?.as_str()?.to_string();
        let new_rt = v.get("refresh_token").and_then(|x| x.as_str()).unwrap_or(rt).to_string();
        Some((at, new_rt))
    }

    /// Обновить токен. `used` — токен, с которым пришёл отказ: если его уже обновил другой поток, просто берём новый.
    /// Обновляем по одному (refresh token одноразовый — два одновременных обновления ломают вход).
    pub fn refresh_from(&self, used: &str) -> bool {
        let _g = self.refresh_lock.lock().unwrap();
        let (cid, cur, rt) = {
            let c = self.cfg.lock().unwrap();
            (c.str("client_id"), c.str("access_token"), c.str("refresh_token"))
        };
        if cur != used && !cur.is_empty() {
            return true;
        }
        let mut got = self.try_refresh(&cid, &rt);
        if got.is_none() {
            // наш refresh token устарел — возможно, его обновила Python-версия: пробуем её токены
            if let Some((pat, prt, _)) = python_tokens() {
                if validate(&pat).is_ok() {
                    got = Some((pat, prt));
                } else if prt != rt {
                    got = self.try_refresh(&cid, &prt);
                }
            }
        }
        let Some((at, new_rt)) = got else { return false };
        {
            let mut c = self.cfg.lock().unwrap();
            c.set("access_token", Value::String(at.clone()));
            c.set("refresh_token", Value::String(new_rt.clone()));
        }
        sync_python_tokens(&at, &new_rt);
        true
    }

    /// Сохранённый токен без проверки.
    pub fn token(&self) -> String {
        self.cfg.lock().unwrap().str("access_token")
    }

    /// Проверить токен перед подключением чата; устарел — обновить. Возвращает действующий токен.
    pub fn fresh_token(&self) -> String {
        let token = self.cfg.lock().unwrap().str("access_token");
        if token.is_empty() || validate(&token).is_ok() {
            return token;
        }
        self.refresh_from(&token);
        self.cfg.lock().unwrap().str("access_token")
    }

    pub fn request(&self, method: &str, path: &str, query: &[(&str, &str)], body: Option<&Value>) -> TResult<Value> {
        for attempt in 0..2 {
            let (cid, token) = self.creds();
            if token.is_empty() || cid.is_empty() {
                return Err(TwitchError { status: 401, message: "Нужно войти в Twitch (⚙ → Аккаунт)".into() });
            }
            let mut url = format!("{HELIX}{path}");
            if !query.is_empty() {
                let q: Vec<String> = query.iter().map(|(k, v)| format!("{k}={}", urlencoding::encode(v))).collect();
                url = format!("{url}?{}", q.join("&"));
            }
            let auth = format!("Bearer {token}");
            let t0 = std::time::Instant::now();
            let resp = match (method, body) {
                ("GET", _) => self.agent.get(&url).header("Client-Id", &cid).header("Authorization", &auth).call(),
                ("DELETE", _) => self.agent.delete(&url).header("Client-Id", &cid).header("Authorization", &auth).call(),
                ("POST", Some(b)) => self.agent.post(&url).header("Client-Id", &cid).header("Authorization", &auth).send_json(b),
                ("POST", None) => self.agent.post(&url).header("Client-Id", &cid).header("Authorization", &auth).send_empty(),
                ("PATCH", b) => self.agent.patch(&url).header("Client-Id", &cid).header("Authorization", &auth)
                    .send_json(b.cloned().unwrap_or(Value::Object(Default::default()))),
                ("PUT", b) => self.agent.put(&url).header("Client-Id", &cid).header("Authorization", &auth)
                    .send_json(b.cloned().unwrap_or(Value::Object(Default::default()))),
                _ => return Err(TwitchError { status: 0, message: format!("неизвестный метод {method}") }),
            }
            .map_err(neterr)?;
            crate::tlog(&format!("helix {method} {path} {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0));
            if std::env::var("STREAMCHAT_DEBUG").is_ok() {
                eprintln!("[helix] {method} {path} -> {} token={}..{} len={}", resp.status().as_u16(),
                    token.get(..4).unwrap_or(""), token.get(token.len().saturating_sub(4)..).unwrap_or(""), token.len());
            }
            if resp.status().as_u16() == 401 && attempt == 0 && self.refresh_from(&token) {
                continue;
            }
            return read_json(resp);
        }
        Err(TwitchError { status: 401, message: "Вход устарел — войдите в Twitch заново".into() })
    }

    pub fn get(&self, path: &str, query: &[(&str, &str)]) -> TResult<Value> {
        self.request("GET", path, query, None)
    }

    pub fn user(&self, login: &str) -> TResult<Value> {
        let login = login.trim_start_matches('@').trim().to_lowercase();
        if let Some(u) = self.users.lock().unwrap().get(&login) {
            return Ok(u.clone());
        }
        let v = self.get("/users", &[("login", &login)])?;
        let u = v["data"].get(0).cloned().ok_or(TwitchError { status: 404, message: format!("Пользователь {login} не найден") })?;
        self.users.lock().unwrap().insert(login, u.clone());
        Ok(u)
    }
}

// ------------------------------------------------------------------ вход (код устройства)
pub fn device_start(client_id: &str) -> TResult<Value> {
    let scopes = SCOPES.join(" ");
    let r = agent().post(&format!("{ID_URL}/device")).send_form([("client_id", client_id), ("scopes", scopes.as_str())]).map_err(neterr)?;
    read_json(r)
}

/// Ok(Some(токены)) — вход выполнен; Ok(None) — ещё ждём; Err — ошибка.
pub fn device_poll(client_id: &str, device_code: &str) -> TResult<Option<Value>> {
    let scopes = SCOPES.join(" ");
    let r = agent()
        .post(&format!("{ID_URL}/token"))
        .send_form([
            ("client_id", client_id), ("scopes", scopes.as_str()), ("device_code", device_code),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ])
        .map_err(neterr)?;
    match read_json(r) {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.message.contains("authorization_pending") || e.message.contains("slow_down") => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn validate(token: &str) -> TResult<Value> {
    let r = agent().get(&format!("{ID_URL}/validate")).header("Authorization", &format!("OAuth {token}")).call().map_err(neterr)?;
    read_json(r)
}

// ------------------------------------------------------------------ IRC
#[derive(Debug, Clone, Default)]
pub struct IrcMsg {
    pub tags: HashMap<String, String>,
    pub nick: String,
    pub command: String,
    pub params: Vec<String>,
    pub text: String,
}

impl IrcMsg {
    pub fn tag(&self, k: &str) -> &str {
        self.tags.get(k).map(|s| s.as_str()).unwrap_or("")
    }
}

fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('s') => out.push(' '),
                Some(':') => out.push(';'),
                Some('\\') => out.push('\\'),
                Some('r') => out.push('\r'),
                Some('n') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn parse_irc(line: &str) -> Option<IrcMsg> {
    let mut rest = line.trim_end_matches(['\r', '\n']);
    let mut m = IrcMsg::default();
    if let Some(r) = rest.strip_prefix('@') {
        let (tags, r2) = r.split_once(' ')?;
        for kv in tags.split(';') {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            m.tags.insert(k.to_string(), unescape(v));
        }
        rest = r2;
    }
    if let Some(r) = rest.strip_prefix(':') {
        let (prefix, r2) = r.split_once(' ')?;
        m.nick = prefix.split('!').next().unwrap_or("").to_string();
        rest = r2;
    }
    let (head, trailing) = match rest.split_once(" :") {
        Some((h, t)) => (h, Some(t)),
        None => (rest, None),
    };
    let mut parts = head.split(' ').filter(|s| !s.is_empty());
    m.command = parts.next()?.to_string();
    m.params = parts.map(|s| s.to_string()).collect();
    if let Some(t) = trailing {
        m.text = t.to_string();
    }
    Some(m)
}

pub enum IrcEvent {
    Msg(IrcMsg),
    Status(&'static str),
}

/// Поток чата. Остановить — `stop.store(true)`.
pub fn spawn_irc(
    channel: String, login: String, token_fn: impl Fn() -> String + Send + 'static, outgoing: Receiver<String>,
    events: Sender<IrcEvent>, stop: Arc<AtomicBool>, wake: impl Fn() + Send + 'static,
) {
    std::thread::spawn(move || {
        let mut backoff = 2u64;
        let mut first = true;
        while !stop.load(Ordering::Relaxed) {
            // токен берём при каждом подключении: он мог обновиться (раз в несколько часов)
            let token = token_fn();
            let anonymous = token.is_empty() || login.is_empty();
            let _ = events.send(IrcEvent::Status("connecting"));
            wake();
            match irc_session(&channel, &login, &token, anonymous, &outgoing, &events, &stop, &wake) {
                Ok(()) => backoff = 2,
                Err(_) => {}
            }
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let _ = events.send(IrcEvent::Status("disconnected"));
            wake();
            // первая попытка шла с непроверенным токеном — повторяем сразу, уже с проверкой
            let until = Instant::now() + Duration::from_secs(if std::mem::take(&mut first) { 0 } else { backoff });
            while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
            }
            backoff = (backoff * 2).min(60);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn irc_session(
    channel: &str, login: &str, token: &str, anonymous: bool, outgoing: &Receiver<String>, events: &Sender<IrcEvent>,
    stop: &AtomicBool, wake: &impl Fn(),
) -> Result<(), String> {
    let tcp = TcpStream::connect("irc-ws.chat.twitch.tv:443").map_err(|e| e.to_string())?;
    tcp.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let handle = tcp.try_clone().map_err(|e| e.to_string())?;
    let req = "wss://irc-ws.chat.twitch.tv:443".into_client_request().map_err(|e| e.to_string())?;
    let (mut ws, _) = tungstenite::client_tls(req, tcp).map_err(|e| e.to_string())?;
    handle.set_read_timeout(Some(Duration::from_millis(150))).ok();
    let send = |ws: &mut tungstenite::WebSocket<_>, s: String| ws.send(Message::text(s)).map_err(|e| e.to_string());
    send(&mut ws, "CAP REQ :twitch.tv/tags twitch.tv/commands".into())?;
    if anonymous {
        send(&mut ws, "NICK justinfan54321".into())?;
    } else {
        send(&mut ws, format!("PASS oauth:{token}"))?;
        send(&mut ws, format!("NICK {login}"))?;
    }
    send(&mut ws, format!("JOIN #{channel}"))?;
    let mut last_rx = Instant::now();
    let mut pinged = false;
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = ws.close(None);
            return Ok(());
        }
        loop {
            match outgoing.try_recv() {
                Ok(line) => send(&mut ws, line)?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                last_rx = Instant::now();
                pinged = false;
                let mut got = false;
                for line in t.as_str().split("\r\n").filter(|l| !l.is_empty()) {
                    let Some(m) = parse_irc(line) else { continue };
                    match m.command.as_str() {
                        "PING" => send(&mut ws, format!("PONG :{}", m.text))?,
                        "RECONNECT" => return Err("reconnect".into()),
                        "001" => {
                            let _ = events.send(IrcEvent::Status(if anonymous { "joined_anon" } else { "joined" }));
                            got = true;
                        }
                        _ => {
                            let _ = events.send(IrcEvent::Msg(m));
                            got = true;
                        }
                    }
                }
                if got {
                    wake();
                }
            }
            Ok(Message::Ping(p)) => {
                ws.send(Message::Pong(p)).ok();
            }
            Ok(Message::Close(_)) => return Err("closed".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                // тишина: раз в 4 минуты проверяем, жива ли связь
                if last_rx.elapsed() > Duration::from_secs(240) && !pinged {
                    send(&mut ws, "PING :tmi.twitch.tv".into())?;
                    pinged = true;
                }
                if last_rx.elapsed() > Duration::from_secs(300) {
                    return Err("timeout".into());
                }
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

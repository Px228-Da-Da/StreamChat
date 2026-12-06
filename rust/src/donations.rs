//! Донаты: DonationAlerts (вход через браузер + Centrifugo WebSocket в реальном времени) и Donatik.ua (опрос API).

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::Message;

pub const DA_API: &str = "https://www.donationalerts.com/api/v1";
pub const DA_PORT: u16 = 8765;
pub const DA_REDIRECT: &str = "http://127.0.0.1:8765/da";
const DA_SCOPES: &str = "oauth-user-show oauth-donation-subscribe oauth-donation-index";
const DA_WS: &str = "wss://centrifugo.donationalerts.com/connection/websocket";
pub const DK_API: &str = "https://api.donatik.ua";
pub const DK_TOKEN_URL: &str = "https://admin.donatik.ua/settings/integrations?focus=api";

/// Донат в общем виде (одинаковый для DonationAlerts и Donatik).
#[derive(Clone, Debug, Default)]
pub struct Donation {
    pub id: String,
    pub username: String,
    pub amount: f64,
    pub currency: String,
    pub message: String,
    pub voice: bool,
    pub created_at: String,
    pub source: &'static str, // "da" | "dk"
}

pub enum DonEvent {
    Donation(Donation),
    Status { source: &'static str, state: &'static str, text: String },
    DaToken(Result<String, String>),
}

pub fn fmt_amount(a: f64, cur: &str) -> String {
    let sign = match cur.to_uppercase().as_str() {
        "RUB" => "₽", "USD" => "$", "EUR" => "€", "UAH" => "₴", "KZT" => "₸", "BYN" => "Br", "BRL" => "R$", "TRY" => "₺", "PLN" => "zł",
        other => return format!("{} {other}", num(a)).trim().to_string(),
    };
    format!("{} {sign}", num(a))
}

fn num(a: f64) -> String {
    let s = format!("{a:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// «100 рублей», «21 гривна» — для озвучки.
pub fn say_amount(a: f64, cur: &str) -> String {
    let words = match cur.to_uppercase().as_str() {
        "RUB" => ("рубль", "рубля", "рублей"), "UAH" => ("гривна", "гривны", "гривен"), "USD" => ("доллар", "доллара", "долларов"),
        "EUR" => ("евро", "евро", "евро"), "KZT" => ("тенге", "тенге", "тенге"), "BYN" => ("белорусский рубль", "белорусских рубля", "белорусских рублей"),
        other => return format!("{} {other}", num(a)),
    };
    let w = crate::chat::plural(a.trunc() as i64, words.0, words.1, words.2);
    format!("{} {w}", num(a))
}

fn status(tx: &Sender<DonEvent>, source: &'static str, state: &'static str, text: impl Into<String>, wake: &(impl Fn() + ?Sized)) {
    let _ = tx.send(DonEvent::Status { source, state, text: text.into() });
    wake();
}

// ================================================================== DonationAlerts: вход
const DA_PAGE: &str = r#"<!doctype html><meta charset="utf-8"><title>DonationAlerts</title>
<body style="background:#111114;color:#eee;font:16px 'Segoe UI';display:grid;place-items:center;height:90vh">
<div id="m">Подключаем…</div>
<script>
const p = new URLSearchParams(location.hash.slice(1) || location.search.slice(1));
fetch('/token?' + p.toString()).then(() => {
  document.getElementById('m').innerHTML = p.get('access_token')
    ? '✅ DonationAlerts подключён. Можно закрыть вкладку и вернуться в программу.'
    : '❌ Не удалось войти: ' + (p.get('error_description') || p.get('error') || 'нет токена');
});
</script>"#;

/// Открывает страницу входа DonationAlerts и ловит токен на 127.0.0.1:8765.
pub fn da_login(client_id: &str, tx: Sender<DonEvent>, wake: impl Fn() + Send + 'static) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", DA_PORT)).map_err(|_| format!("Порт {DA_PORT} занят другой программой (возможно, открыта Python-версия)."))?;
    let url = format!(
        "https://www.donationalerts.com/oauth/authorize?client_id={}&redirect_uri={}&response_type=token&scope={}",
        urlencoding::encode(client_id), urlencoding::encode(DA_REDIRECT), urlencoding::encode(DA_SCOPES)
    );
    crate::app::open_url(&url);
    std::thread::spawn(move || {
        listener.set_nonblocking(false).ok();
        let deadline = Instant::now() + Duration::from_secs(300);
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            s.set_read_timeout(Some(Duration::from_secs(5))).ok();
            let mut buf = [0u8; 8192];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
            if let Some(q) = path.strip_prefix("/token?") {
                let _ = s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
                let params: std::collections::HashMap<String, String> = q
                    .split('&')
                    .filter_map(|kv| kv.split_once('='))
                    .map(|(k, v)| (k.to_string(), urlencoding::decode(&v.replace('+', " ")).map(|c| c.into_owned()).unwrap_or_default()))
                    .collect();
                let r = match params.get("access_token") {
                    Some(t) if !t.is_empty() => Ok(t.clone()),
                    _ => Err(params.get("error_description").or(params.get("error")).cloned().unwrap_or_else(|| "нет токена".into())),
                };
                let _ = tx.send(DonEvent::DaToken(r));
                wake();
                return;
            }
            let body = DA_PAGE.as_bytes();
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
            let _ = s.write_all(body);
            if Instant::now() > deadline {
                return;
            }
        }
    });
    Ok(())
}

// ================================================================== DonationAlerts: донаты в реальном времени
fn da_get(token: &str, path: &str) -> Result<Value, String> {
    let mut r = crate::twitch::agent().get(&format!("{DA_API}{path}")).header("Authorization", &format!("Bearer {token}")).call().map_err(|e| e.to_string())?;
    let code = r.status().as_u16();
    if code == 401 {
        return Err("401".into());
    }
    if code >= 400 {
        return Err(format!("DonationAlerts ответил {code}"));
    }
    r.body_mut().read_json::<Value>().map_err(|e| e.to_string())
}

pub fn da_normalize(d: &Value) -> Donation {
    let text_msg = d["message_type"].as_str().unwrap_or("text") == "text";
    Donation {
        id: d["id"].to_string(),
        username: d["username"].as_str().unwrap_or("").trim().to_string(),
        amount: d["amount"].as_f64().or_else(|| d["amount"].as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0),
        currency: d["currency"].as_str().unwrap_or("").to_string(),
        message: if text_msg { d["message"].as_str().unwrap_or("").to_string() } else { String::new() },
        voice: !text_msg,
        created_at: d["created_at"].as_str().unwrap_or("").to_string(),
        source: "da",
    }
}

pub fn da_recent(token: &str) -> Result<Vec<Donation>, String> {
    let v = da_get(token, "/alerts/donations")?;
    Ok(v["data"].as_array().cloned().unwrap_or_default().iter().take(15).map(da_normalize).collect())
}

/// Поток подключения к DonationAlerts. Остановка — `stop`.
pub fn da_spawn(token: String, tx: Sender<DonEvent>, stop: Arc<AtomicBool>, wake: impl Fn() + Send + Clone + 'static) {
    std::thread::spawn(move || {
        let mut backoff = 2u64;
        while !stop.load(Ordering::Relaxed) {
            status(&tx, "da", "connecting", "Подключаемся…", &wake);
            match da_session(&token, &tx, &stop, &wake) {
                Err(e) if e == "401" => {
                    status(&tx, "da", "error", "Доступ устарел — подключите DonationAlerts заново.", &wake);
                    return;
                }
                Err(e) => status(&tx, "da", "connecting", format!("Переподключаемся… ({e})"), &wake),
                Ok(()) => {}
            }
            let until = Instant::now() + Duration::from_secs(backoff);
            while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
            }
            backoff = (backoff * 2).min(60);
        }
        status(&tx, "da", "off", "", &wake);
    });
}

fn da_session(token: &str, tx: &Sender<DonEvent>, stop: &AtomicBool, wake: &(impl Fn() + Send)) -> Result<(), String> {
    let user = da_get(token, "/user/oauth")?;
    let user = &user["data"];
    let sct = user["socket_connection_token"].as_str().ok_or("нет socket_connection_token")?.to_string();
    let uid = user["id"].to_string();
    let name = user["name"].as_str().or(user["code"].as_str()).unwrap_or("").to_string();
    let (mut ws, _) = tungstenite::connect(DA_WS).map_err(|e| e.to_string())?;
    if let tungstenite::stream::MaybeTlsStream::Rustls(s) = ws.get_mut() {
        s.sock.set_read_timeout(Some(Duration::from_millis(500))).ok();
    }
    ws.send(Message::text(json!({"params": {"token": sct}, "id": 1}).to_string())).map_err(|e| e.to_string())?;
    let channel = format!("$alerts:donation_{uid}");
    let mut last_ping = Instant::now();
    let mut msg_id = 10;
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = ws.close(None);
            return Ok(());
        }
        if last_ping.elapsed() > Duration::from_secs(25) {
            msg_id += 1;
            ws.send(Message::text(json!({"method": 7, "id": msg_id}).to_string())).map_err(|e| e.to_string())?;
            last_ping = Instant::now();
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                for line in t.as_str().lines().filter(|l| !l.trim().is_empty()) {
                    let Ok(m) = serde_json::from_str::<Value>(line) else { continue };
                    if m["id"] == 1 {
                        if let Some(client) = m["result"]["client"].as_str() {
                            let r = crate::twitch::agent()
                                .post(&format!("{DA_API}/centrifuge/subscribe"))
                                .header("Authorization", &format!("Bearer {token}"))
                                .send_json(json!({"channels": [channel], "client": client}))
                                .map_err(|e| e.to_string())?;
                            let mut r = r;
                            let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
                            let ch_token = v["channels"][0]["token"].as_str().ok_or("подписка не удалась")?.to_string();
                            ws.send(Message::text(json!({"params": {"channel": channel, "token": ch_token}, "method": 1, "id": 2}).to_string()))
                                .map_err(|e| e.to_string())?;
                        }
                    } else if m["id"] == 2 {
                        if m.get("error").is_some() {
                            return Err(format!("подписка: {}", m["error"]));
                        }
                        status(tx, "da", "on", format!("Подключено: {name}"), wake);
                    } else {
                        let data = &m["result"]["data"];
                        let payload = if data.get("data").is_some() { &data["data"] } else { data };
                        if payload.get("amount").is_some() {
                            let _ = tx.send(DonEvent::Donation(da_normalize(payload)));
                            wake();
                        }
                    }
                }
            }
            Ok(Message::Close(_)) => return Err("соединение закрыто".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
}

// ================================================================== Donatik
pub fn dk_normalize(d: &Value) -> Donation {
    let pay = &d["payment"];
    let amount = pay["amount"].as_str().and_then(|s| s.parse().ok()).or(pay["amount"].as_f64()).unwrap_or(0.0);
    Donation {
        id: d["id"].as_str().map(String::from).unwrap_or_else(|| d["id"].to_string()),
        username: d["name"].as_str().unwrap_or("").to_string(),
        amount,
        currency: pay["currency"].as_str().unwrap_or("UAH").to_string(),
        message: d["message"].as_str().unwrap_or("").to_string(),
        voice: false,
        created_at: d["createdAt"].as_str().unwrap_or("").replace('T', " "),
        source: "dk",
    }
}

pub fn dk_get(token: &str, per_page: u32) -> Result<Vec<Donation>, String> {
    let r = crate::twitch::agent()
        .get(&format!("{DK_API}/donations?page=1&perPage={per_page}"))
        .header("X-Token", token)
        .call()
        .map_err(|e| format!("Нет связи с Donatik: {e}"))?;
    let code = r.status().as_u16();
    if code == 401 || code == 403 {
        return Err("Токен не подходит — создайте новый в кабинете Donatik.".into());
    }
    if code >= 400 {
        return Err(format!("Donatik ответил {code}"));
    }
    let mut r = r;
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    Ok(v["data"].as_array().cloned().unwrap_or_default().iter().map(dk_normalize).collect())
}

/// Donatik не умеет присылать донаты сам — раз в 10 секунд спрашиваем список и показываем новые.
pub fn dk_spawn(token: String, tx: Sender<DonEvent>, stop: Arc<AtomicBool>, wake: impl Fn() + Send + Clone + 'static) {
    std::thread::spawn(move || {
        let mut seen: Option<std::collections::HashSet<String>> = None;
        let mut last_err = String::new();
        status(&tx, "dk", "connecting", "Подключаемся…", &wake);
        while !stop.load(Ordering::Relaxed) {
            match dk_get(&token, 20) {
                Ok(items) => {
                    match seen.as_mut() {
                        None => seen = Some(items.iter().map(|d| d.id.clone()).collect()), // старые не показываем
                        Some(s) => {
                            for d in items.into_iter().rev() {
                                if s.insert(d.id.clone()) {
                                    let _ = tx.send(DonEvent::Donation(d));
                                    wake();
                                }
                            }
                        }
                    }
                    if !last_err.is_empty() || seen.as_ref().map(|s| s.len()).is_some() {
                        if last_err != "ok" {
                            status(&tx, "dk", "on", "Подключено, проверяем донаты каждые 10 с", &wake);
                            last_err = "ok".into();
                        }
                    }
                }
                Err(e) => {
                    if e != last_err {
                        status(&tx, "dk", "error", e.clone(), &wake);
                        last_err = e.clone();
                    }
                    if e.starts_with("Токен") {
                        return;
                    }
                }
            }
            for _ in 0..50 {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        status(&tx, "dk", "off", "", &wake);
    });
}

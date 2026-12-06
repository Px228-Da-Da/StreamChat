//! Twitch EventSub по WebSocket: награды за баллы канала (в IRC их нет, если у награды нет текста).
//! Только для своего канала: нужен токен стримера с доступом channel:read:redemptions.

use crate::twitch::Helix;
use serde_json::{json, Value};
use std::io::ErrorKind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::Message;

const WS_URL: &str = "wss://eventsub.wss.twitch.tv/ws";
const REDEMPTION: &str = "channel.channel_points_custom_reward_redemption.add";

pub enum EsEvent {
    Redemption(Value),
    State(&'static str, String), // on | connecting | need_login | error
}

pub fn spawn(helix: Helix, broadcaster_id: String, tx: Sender<EsEvent>, stop: Arc<AtomicBool>, wake: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let mut url = WS_URL.to_string();
        let mut seen: Vec<String> = vec![];
        let mut backoff = 2u64;
        while !stop.load(Ordering::Relaxed) {
            let fresh = url == WS_URL;
            match session(&helix, &broadcaster_id, &url, fresh, &tx, &stop, &wake, &mut seen) {
                Ok(Some(next)) => {
                    url = next; // session_reconnect: подписки переносятся сами
                    continue;
                }
                Ok(None) => return,
                Err(e) if e == "need_login" => {
                    let _ = tx.send(EsEvent::State("need_login", String::new()));
                    wake();
                    return;
                }
                Err(e) => {
                    let _ = tx.send(EsEvent::State("connecting", e));
                    wake();
                }
            }
            url = WS_URL.to_string();
            let until = Instant::now() + Duration::from_secs(backoff);
            while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
            }
            backoff = (backoff * 2).min(60);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn session(
    helix: &Helix, bid: &str, url: &str, subscribe: bool, tx: &Sender<EsEvent>, stop: &AtomicBool, wake: &impl Fn(),
    seen: &mut Vec<String>,
) -> Result<Option<String>, String> {
    let (mut ws, _) = tungstenite::connect(url).map_err(|e| e.to_string())?;
    if let tungstenite::stream::MaybeTlsStream::Rustls(s) = ws.get_mut() {
        s.sock.set_read_timeout(Some(Duration::from_millis(500))).ok();
    }
    let mut keepalive = Duration::from_secs(20);
    let mut last = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = ws.close(None);
            return Ok(None);
        }
        if last.elapsed() > keepalive + Duration::from_secs(5) {
            return Err("нет keepalive от Twitch".into());
        }
        let text = match ws.read() {
            Ok(Message::Text(t)) => t.to_string(),
            Ok(Message::Ping(p)) => {
                ws.send(Message::Pong(p)).ok();
                continue;
            }
            Ok(Message::Close(_)) => return Err("Twitch закрыл соединение".into()),
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e.to_string()),
        };
        last = Instant::now();
        let Ok(m) = serde_json::from_str::<Value>(&text) else { continue };
        let kind = m["metadata"]["message_type"].as_str().unwrap_or("");
        let payload = &m["payload"];
        match kind {
            "session_welcome" => {
                keepalive = Duration::from_secs(payload["session"]["keepalive_timeout_seconds"].as_u64().unwrap_or(10));
                if subscribe {
                    let body = json!({
                        "type": REDEMPTION, "version": "1", "condition": {"broadcaster_user_id": bid},
                        "transport": {"method": "websocket", "session_id": payload["session"]["id"]}
                    });
                    match helix.request("POST", "/eventsub/subscriptions", &[], Some(&body)) {
                        Ok(_) => {}
                        Err(e) if e.status == 401 || e.status == 403 => return Err("need_login".into()),
                        Err(e) => return Err(format!("подписка на награды: {e}")),
                    }
                }
                let _ = tx.send(EsEvent::State("on", String::new()));
                wake();
            }
            "notification" => {
                let ev = &payload["event"];
                let id = ev["id"].as_str().unwrap_or("").to_string();
                if payload["subscription"]["type"] == REDEMPTION && !seen.contains(&id) {
                    seen.push(id);
                    if seen.len() > 50 {
                        seen.remove(0);
                    }
                    let _ = tx.send(EsEvent::Redemption(ev.clone()));
                    wake();
                }
            }
            "session_reconnect" => {
                if let Some(u) = payload["session"]["reconnect_url"].as_str() {
                    return Ok(Some(u.to_string()));
                }
            }
            "revocation" => return Err("need_login".into()),
            _ => {}
        }
    }
}

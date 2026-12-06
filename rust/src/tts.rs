//! Озвучка: нейроголоса Microsoft Edge (онлайн, бесплатно, без лимитов).
//! Один поток синтезирует фразы (WebSocket к Edge), второй играет готовый mp3 через rodio.

use crate::drm;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;
use tungstenite::Message;

const WSS_URL: &str = "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken=6A5AA1D4EAFF4E9FB37E23D68491D6F4";
const SEC_MS_GEC_VERSION: &str = "2-143.0.3650.75";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0";

pub const VOICES: &[(&str, &str)] = &[
    ("ru-RU-SvetlanaNeural", "Светлана (рус)"), ("ru-RU-DmitryNeural", "Дмитрий (рус)"),
    ("uk-UA-PolinaNeural", "Поліна (укр)"), ("uk-UA-OstapNeural", "Остап (укр)"),
    ("en-US-JennyNeural", "Jenny (англ)"), ("en-US-GuyNeural", "Guy (англ)"), ("en-US-AriaNeural", "Aria (англ)"),
    ("en-US-EmmaMultilingualNeural", "Emma (много языков)"), ("en-US-AndrewMultilingualNeural", "Andrew (много языков)"),
];

static CLOCK_SKEW: AtomicI64 = AtomicI64::new(0);

fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0) + CLOCK_SKEW.load(Ordering::Relaxed) as f64
}

fn js_date() -> String {
    chrono::Utc::now().format("%a %b %d %Y %H:%M:%S GMT+0000 (Coordinated Universal Time)").to_string()
}

fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '\'' => o.push_str("&apos;"),
            '"' => o.push_str("&quot;"),
            c if (c as u32) < 32 && c != '\n' && c != '\t' => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

/// «ru-RU-SvetlanaNeural» -> «Microsoft Server Speech Text to Speech Voice (ru-RU, SvetlanaNeural)» — так шлёт сам Edge.
fn long_voice_name(v: &str) -> String {
    if v.starts_with("Microsoft Server") {
        return v.to_string();
    }
    let parts: Vec<&str> = v.splitn(3, '-').collect();
    if parts.len() == 3 {
        let (lang, rest) = (format!("{}-{}", parts[0], parts[1]), parts[2]);
        // «fil-PH-AngeloNeural», «zh-CN-shaanxi-XiaoniNeural»: регион может содержать ещё дефис
        let (region_extra, name) = match rest.rsplit_once('-') {
            Some((extra, name)) => (format!("-{extra}"), name.to_string()),
            None => (String::new(), rest.to_string()),
        };
        return format!("Microsoft Server Speech Text to Speech Voice ({lang}{region_extra}, {name})");
    }
    v.to_string()
}

/// Синтез одной фразы в mp3.
pub fn edge_synth(text: &str, voice: &str, rate: i64) -> Result<Vec<u8>, String> {
    for attempt in 0..2 {
        let url = format!(
            "{WSS_URL}&ConnectionId={}&Sec-MS-GEC={}&Sec-MS-GEC-Version={SEC_MS_GEC_VERSION}",
            uuid::Uuid::new_v4().simple(),
            drm::sec_ms_gec(now_secs())
        );
        let mut req = url.into_client_request().map_err(|e| e.to_string())?;
        let h = req.headers_mut();
        h.insert("Pragma", HeaderValue::from_static("no-cache"));
        h.insert("Cache-Control", HeaderValue::from_static("no-cache"));
        h.insert("Origin", HeaderValue::from_static("chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold"));
        h.insert("User-Agent", HeaderValue::from_static(USER_AGENT));
        h.insert("Accept-Language", HeaderValue::from_static("en-US,en;q=0.9"));
        let muid = hex::encode_upper(rand::random::<[u8; 16]>());
        h.insert("Cookie", HeaderValue::from_str(&format!("muid={muid};")).unwrap());
        let (mut ws, _) = match tungstenite::connect(req) {
            Ok(x) => x,
            Err(tungstenite::Error::Http(resp)) if attempt == 0 && resp.status().as_u16() == 403 => {
                // часы компьютера спешат/отстают — подстраиваемся по времени сервера
                if let Some(d) = resp.headers().get("Date").and_then(|d| d.to_str().ok()) {
                    if let Ok(t) = chrono::DateTime::parse_from_rfc2822(d) {
                        let skew = t.timestamp() - (now_secs() as i64);
                        CLOCK_SKEW.fetch_add(skew, Ordering::Relaxed);
                        continue;
                    }
                }
                return Err("сервис Edge отказал (403)".into());
            }
            Err(e) => return Err(format!("нет связи с Edge: {e}")),
        };
        if let tungstenite::stream::MaybeTlsStream::Rustls(s) = ws.get_mut() {
            s.sock.set_read_timeout(Some(Duration::from_secs(20))).ok();
        }
        let config = format!(
            "X-Timestamp:{}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n{}\r\n",
            js_date(),
            r#"{"context":{"synthesis":{"audio":{"metadataoptions":{"sentenceBoundaryEnabled":"true","wordBoundaryEnabled":"false"},"outputFormat":"audio-24khz-48kbitrate-mono-mp3"}}}}"#
        );
        ws.send(Message::text(config)).map_err(|e| e.to_string())?;
        let voice = long_voice_name(voice);
        let ssml = format!(
            "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='en-US'><voice name='{voice}'><prosody pitch='+0Hz' rate='{rate:+}%' volume='+0%'>{}</prosody></voice></speak>",
            xml_escape(text)
        );
        let msg = format!(
            "X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{}Z\r\nPath:ssml\r\n\r\n{ssml}",
            uuid::Uuid::new_v4().simple(),
            js_date()
        );
        ws.send(Message::text(msg)).map_err(|e| e.to_string())?;
        let mut audio = Vec::new();
        loop {
            match ws.read() {
                Ok(Message::Text(t)) => {
                    if t.as_str().contains("Path:turn.end") {
                        break;
                    }
                }
                Ok(Message::Binary(b)) => {
                    if b.len() < 2 {
                        continue;
                    }
                    let hl = u16::from_be_bytes([b[0], b[1]]) as usize;
                    if b.len() < hl + 2 {
                        continue;
                    }
                    let head = String::from_utf8_lossy(&b[..hl + 2]);
                    if head.contains("Path:audio") {
                        audio.extend_from_slice(&b[hl + 2..]);
                    }
                }
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(e) => return Err(format!("Edge оборвал связь: {e}")),
            }
        }
        let _ = ws.close(None);
        if audio.is_empty() {
            return Err("Edge не прислал звук".into());
        }
        return Ok(audio);
    }
    Err("сервис Edge отказал".into())
}

/// Сервис Edge иногда без причины обрывает связь («No audio was received») — на ту же фразу
/// через полсекунды отвечает нормально. Поэтому: до 4 попыток с растущей паузой, а длинную фразу,
/// которая так и не прошла, озвучиваем по предложениям и склеиваем mp3.
pub fn synth_reliable(text: &str, voice: &str, rate: i64) -> Result<Vec<u8>, String> {
    fn attempts(text: &str, voice: &str, rate: i64) -> Result<Vec<u8>, String> {
        let mut last = String::new();
        for (i, pause) in [0u64, 400, 900, 1800].iter().enumerate() {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(*pause));
            }
            match edge_synth(text, voice, rate) {
                Ok(a) => return Ok(a),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
    match attempts(text, voice, rate) {
        Ok(a) => Ok(a),
        Err(e) => {
            let parts = split_sentences(text);
            if parts.len() < 2 {
                return Err(e);
            }
            let mut out = Vec::new();
            for p in parts {
                out.extend(attempts(&p, voice, rate)?); // mp3-кадры одного формата склеиваются как есть
            }
            Ok(out)
        }
    }
}

fn split_sentences(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        cur.push(*c);
        let end = matches!(c, '.' | '!' | '?' | '…' | ',' | ';' | ':') && chars.get(i + 1).map(|n| n.is_whitespace()).unwrap_or(true);
        if end && cur.trim().chars().count() > 2 {
            out.push(cur.trim().to_string());
            cur.clear();
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

// ------------------------------------------------------------------ движок с очередью
struct Job {
    generation: u64,
    text: String,
    voice: String,
    rate: i64,
}

pub struct Tts {
    jobs: Sender<Job>,
    generation: Arc<AtomicU64>,
    skip: Arc<AtomicBool>,
    pub speaking: Arc<AtomicBool>,
    pub volume: Arc<AtomicU64>, // 0..=100
    pub errors: Receiver<String>,
    backlog: Arc<AtomicU64>,
}

impl Tts {
    pub fn new(wake: impl Fn() + Send + Sync + Clone + 'static) -> Self {
        let (jobs_tx, jobs_rx) = channel::<Job>();
        let (audio_tx, audio_rx) = channel::<(u64, Vec<u8>)>();
        let (err_tx, err_rx) = channel::<String>();
        let generation = Arc::new(AtomicU64::new(0));
        let skip = Arc::new(AtomicBool::new(false));
        let speaking = Arc::new(AtomicBool::new(false));
        let volume = Arc::new(AtomicU64::new(100));
        let backlog = Arc::new(AtomicU64::new(0));

        // синтез
        {
            let generation = generation.clone();
            let backlog = backlog.clone();
            let wake = wake.clone();
            std::thread::spawn(move || {
                let mut last_err = std::time::Instant::now() - Duration::from_secs(120);
                for job in jobs_rx {
                    if job.generation != generation.load(Ordering::Relaxed) {
                        backlog.fetch_sub(1, Ordering::Relaxed);
                        continue;
                    }
                    let res = synth_reliable(&job.text, &job.voice, job.rate);
                    match res {
                        Ok(mp3) => {
                            let _ = audio_tx.send((job.generation, mp3));
                        }
                        Err(e) => {
                            backlog.fetch_sub(1, Ordering::Relaxed);
                            if last_err.elapsed() > Duration::from_secs(60) {
                                last_err = std::time::Instant::now();
                                let _ = err_tx.send(format!("Озвучка: {e}"));
                                wake();
                            }
                        }
                    }
                }
            });
        }
        // воспроизведение
        {
            let generation = generation.clone();
            let skip = skip.clone();
            let speaking = speaking.clone();
            let volume = volume.clone();
            let backlog = backlog.clone();
            std::thread::spawn(move || {
                let Ok(sink) = rodio::DeviceSinkBuilder::open_default_sink() else { return };
                let player = rodio::Player::connect_new(&sink.mixer());
                for (g, mp3) in audio_rx {
                    backlog.fetch_sub(1, Ordering::Relaxed);
                    if g != generation.load(Ordering::Relaxed) {
                        continue;
                    }
                    let Ok(src) = rodio::Decoder::new(Cursor::new(mp3)) else { continue };
                    skip.store(false, Ordering::Relaxed);
                    player.set_volume(volume.load(Ordering::Relaxed) as f32 / 100.0);
                    player.append(src);
                    player.play();
                    speaking.store(true, Ordering::Relaxed);
                    wake();
                    while !player.empty() {
                        if skip.load(Ordering::Relaxed) || g != generation.load(Ordering::Relaxed) {
                            player.clear();
                            break;
                        }
                        player.set_volume(volume.load(Ordering::Relaxed) as f32 / 100.0);
                        std::thread::sleep(Duration::from_millis(40));
                    }
                    speaking.store(false, Ordering::Relaxed);
                    wake();
                }
            });
        }
        Tts { jobs: jobs_tx, generation, skip, speaking, volume, errors: err_rx, backlog }
    }

    pub fn say(&self, text: &str, voice: &str, rate: i64) {
        if text.trim().is_empty() || self.backlog.load(Ordering::Relaxed) > 30 {
            return; // чат летит слишком быстро — не копим очередь на полчаса
        }
        self.backlog.fetch_add(1, Ordering::Relaxed);
        let _ = self.jobs.send(Job { generation: self.generation.load(Ordering::Relaxed), text: text.to_string(), voice: voice.into(), rate });
    }

    /// Пропустить текущую фразу.
    pub fn skip(&self) {
        self.skip.store(true, Ordering::Relaxed);
    }

    /// Остановить всё и очистить очередь.
    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.skip.store(true, Ordering::Relaxed);
    }
}

/// Текст перед озвучкой: ссылки — словом «ссылка», «ааааа» — «ааа», длина не больше max_len.
pub fn clean(text: &str, skip_links: bool, max_len: usize) -> String {
    let mut words = Vec::new();
    for w in text.split_whitespace() {
        let lw = w.to_lowercase();
        if skip_links && (lw.starts_with("http://") || lw.starts_with("https://") || lw.starts_with("www.")) {
            words.push("ссылка".to_string());
        } else {
            words.push(w.to_string());
        }
    }
    let joined = words.join(" ");
    // схлопываем повторы символа больше 3 раз
    let mut out = String::new();
    let (mut last, mut run) = ('\0', 0);
    for c in joined.chars() {
        if c == last {
            run += 1;
            if run >= 3 {
                continue;
            }
        } else {
            last = c;
            run = 0;
        }
        out.push(c);
    }
    if out.chars().count() > max_len {
        out = out.chars().take(max_len).collect::<String>() + "…";
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore] // ходит в интернет: cargo test -- --ignored edge
    fn edge_real() {
        let mp3 = super::edge_synth("Проверка озвучки", "ru-RU-SvetlanaNeural", 0).unwrap();
        assert!(mp3.len() > 3000, "{}", mp3.len());
        // фразы, на которых сервис Edge сбоил чаще всего
        for t in [
            "Тестер задонатил 100 гривен. Это тестовый донат!",
            "Ладно, я спать, удачного стрима, приду на следующий стрим",
            "Привет. Как дела!",
            "Тестер задонатил 100 гривен.",
        ] {
            for _ in 0..3 {
                let mp3 = super::synth_reliable(&super::clean(t, true, 300), "ru-RU-SvetlanaNeural", 0).unwrap_or_else(|e| panic!("{t}: {e}"));
                assert!(mp3.len() > 3000);
            }
        }
    }
}

//! Анонсы эфира: пост в Telegram (свой бот) и Discord (вебхук), когда начинается стрим.
//!  * эфир начался  -> пост (картинка + текст + кнопки);
//!  * идёт эфир     -> при смене названия/игры пост правится;
//!  * эфир кончился -> ждём «паузу при обрыве»; не вернулся — пост «после эфира» (изменить / оставить / удалить).

use crate::app::App;
use crate::post_images as pi;
use serde_json::{json, Value};
use std::time::Duration;

fn tg_base() -> String {
    std::env::var("STREAMCHAT_TG_BASE").unwrap_or_else(|_| "https://api.telegram.org".into()) // для проверки на подставном сервере
}

pub fn safe_err(text: &str, token: &str) -> String {
    let mut t = text.to_string();
    if !token.is_empty() {
        t = t.replace(token, "<токен>");
    }
    t
}

// ------------------------------------------------------------------ текст
fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
fn html_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// Подставить {переменные}; для Discord HTML превращается в Markdown.
pub fn render(template: &str, data: &Value, discord: bool) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('}') {
            Some(j) if after[..j].chars().all(|c| c.is_alphanumeric() || c == '_') && data.get(&after[..j]).is_some() => {
                let v = &data[&after[..j]];
                let s = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
                out.push_str(&html_escape(&s)); // для Discord вернём символы в конце (после разбора тегов)
                rest = &after[j + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    if discord {
        let mut t = out.replace("<b>", "**").replace("</b>", "**").replace("<i>", "*").replace("</i>", "*").replace("<s>", "~~").replace("</s>", "~~");
        // <a href="url">текст</a> -> [текст](url)
        while let Some(a) = t.find("<a href=\"") {
            let Some(q) = t[a + 9..].find('"') else { break };
            let url = t[a + 9..a + 9 + q].to_string();
            let Some(gt) = t[a..].find('>') else { break };
            let Some(end) = t[a..].find("</a>") else { break };
            let label = t[a + gt + 1..a + end].to_string();
            t.replace_range(a..a + end + 4, &format!("[{label}]({url})"));
        }
        // остальные теги убираем
        let mut clean = String::new();
        let mut in_tag = false;
        for ch in t.chars() {
            match ch {
                '<' => in_tag = true,
                '>' if in_tag => in_tag = false,
                c if !in_tag => clean.push(c),
                _ => {}
            }
        }
        return html_unescape(&clean);
    }
    out
}

pub fn fmt_duration(sec: i64) -> String {
    let sec = sec.max(0);
    let (h, m) = (sec / 3600, sec % 3600 / 60);
    if h > 0 { format!("{h} ч {m} мин") } else { format!("{m} мин") }
}

/// Данные для шаблона: из живого эфира или из информации о канале (для теста).
pub fn stream_data(user: &Value, stream: Option<&Value>, info: Option<&Value>, ended_at: Option<f64>, peak: Option<i64>) -> Value {
    let login = user["login"].as_str().unwrap_or("");
    let null = Value::Null;
    let s = stream.unwrap_or(&null);
    let i = info.unwrap_or(&null);
    let pick = |a: &str, b: &str| s[a].as_str().filter(|x| !x.is_empty()).or(i[b].as_str()).unwrap_or("").to_string();
    let dur = s["started_at"].as_str().and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok()).map(|t0| {
        let end = ended_at.unwrap_or_else(|| chrono::Utc::now().timestamp() as f64);
        fmt_duration(end as i64 - t0.timestamp())
    });
    let viewers = s["viewer_count"].as_i64().unwrap_or(0);
    json!({
        "channel": user["display_name"].as_str().filter(|x| !x.is_empty()).unwrap_or(login), "login": login,
        "url": format!("https://twitch.tv/{login}"), "title": pick("title", "title"), "game": pick("game_name", "game_name"),
        "game_id": pick("game_id", "game_id"), "viewers": viewers, "duration": dur.unwrap_or_else(|| "—".into()),
        "date": chrono::Local::now().format("%d.%m.%Y").to_string(), "peak": peak.unwrap_or(viewers),
    })
}

/// JPEG картинки поста или None. phase: live | after.
pub fn build_image(a: &Value, helix: &crate::twitch::Helix, user: &Value, stream: Option<&Value>, data: &Value, phase: &str) -> Option<Vec<u8>> {
    let mut style = a["image"].as_str().unwrap_or("combo").to_string();
    if phase == "after" && a["after_image"] == "offline" {
        style = "offline".into();
    }
    if style == "none" {
        return None;
    }
    if style == "custom" {
        return pi::custom(a["custom_image"].as_str().unwrap_or("")).map(|i| pi::to_jpeg(&i, 2560, 90));
    }
    let assets = pi::fetch_assets(helix, user, stream, data["title"].as_str().unwrap_or(""), data["game"].as_str().unwrap_or(""), data["game_id"].as_str().unwrap_or(""));
    pi::render(&style, &assets).map(|i| pi::to_jpeg(&i, 2560, 90))
}

// ------------------------------------------------------------------ HTTP: multipart
fn multipart(fields: &[(String, String)], file: Option<(&str, &[u8])>) -> (String, Vec<u8>) {
    let boundary = format!("----streamchat{}", uuid::Uuid::new_v4().simple());
    let mut body = Vec::new();
    for (k, v) in fields {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    if let Some((field, bytes)) = file {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"preview.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n").as_bytes());
        body.extend(bytes);
        body.extend(b"\r\n");
    }
    body.extend(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

// ------------------------------------------------------------------ Telegram
pub fn tg_call(token: &str, method: &str, params: &[(&str, Value)], photo: Option<&[u8]>) -> Result<Value, String> {
    let fields: Vec<(String, String)> = params
        .iter()
        .filter(|(_, v)| !v.is_null())
        .map(|(k, v)| (k.to_string(), v.as_str().map(String::from).unwrap_or_else(|| v.to_string())))
        .collect();
    let (ct, body) = multipart(&fields, photo.map(|p| ("photo", p)));
    let url = format!("{}/bot{token}/{method}", tg_base());
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(40))).http_status_as_error(false).build().into();
    let mut r = agent.post(&url).header("Content-Type", &ct).send(&body[..]).map_err(|e| {
        let s = e.to_string();
        if s.to_lowercase().contains("timed out") { "Telegram не отвечает (нет связи с api.telegram.org)".to_string() } else { "Нет связи с Telegram".to_string() }
    })?;
    let v: Value = r.body_mut().read_json().map_err(|_| format!("Telegram: HTTP {}", r.status().as_u16()))?;
    if !v["ok"].as_bool().unwrap_or(false) {
        let d = v["description"].as_str().unwrap_or("ошибка").to_string();
        if d.contains("not modified") {
            return Ok(Value::Null);
        }
        return Err(safe_err(&format!("Telegram: {d}"), token));
    }
    Ok(v["result"].clone())
}

fn buttons(a: &Value, data: &Value) -> Vec<(String, String)> {
    a["buttons"].as_array().cloned().unwrap_or_default().iter().filter_map(|b| {
        let t = html_unescape(&render(b["text"].as_str().unwrap_or(""), data, false));
        let u = html_unescape(&render(b["url"].as_str().unwrap_or(""), data, false));
        (!t.is_empty() && (u.starts_with("http://") || u.starts_with("https://"))).then_some((t, u))
    }).collect()
}

fn tg_markup(a: &Value, data: &Value) -> Value {
    let rows: Vec<Value> = buttons(a, data).into_iter().map(|(t, u)| json!([{"text": t, "url": u}])).collect();
    if rows.is_empty() { Value::Null } else { json!({"inline_keyboard": rows}) }
}

// ------------------------------------------------------------------ премиум-эмодзи
const VS16: char = '\u{FE0F}';

/// Премиум-эмодзи из сообщения (смещения entities — в UTF-16): [(обычный эмодзи, id)].
pub fn custom_emoji_of(text: &str, entities: &Value) -> Vec<(String, String)> {
    let u: Vec<u16> = text.encode_utf16().collect();
    entities.as_array().into_iter().flatten().filter(|e| e["type"] == "custom_emoji").filter_map(|e| {
        let o = e["offset"].as_u64()? as usize;
        let l = e["length"].as_u64()? as usize;
        let s = String::from_utf16(u.get(o..o + l)?).ok()?;
        Some((s, e["custom_emoji_id"].as_str()?.to_string()))
    }).collect()
}

fn emoji_key(s: &str) -> Vec<char> {
    s.chars().filter(|c| *c != VS16).collect()
}

/// Сколько байт `s` занимает эмодзи `key` в начале (U+FE0F не важен).
fn match_emoji(s: &str, key: &[char]) -> Option<usize> {
    let mut k = 0;
    for (i, c) in s.char_indices() {
        if c == VS16 {
            continue;
        }
        if k == key.len() {
            return Some(i);
        }
        if c != key[k] {
            return None;
        }
        k += 1;
    }
    (k == key.len()).then_some(s.len())
}

/// Обычные эмодзи → премиум (<tg-emoji>) по списку announce.premium_emoji. Теги и готовые <tg-emoji> не трогаем.
pub fn tg_premium(a: &Value, html: &str) -> String {
    if !a["premium_on"].as_bool().unwrap_or(true) {
        return html.to_string();
    }
    let mut keys: Vec<(Vec<char>, String, String)> = a["premium_emoji"].as_array().into_iter().flatten().filter_map(|p| {
        let e = p["emoji"].as_str()?;
        let id = p["id"].as_str()?;
        let k = emoji_key(e);
        (!k.is_empty() && !id.is_empty() && id.chars().all(|c| c.is_ascii_digit())).then(|| (k, e.to_string(), id.to_string()))
    }).collect();
    if keys.is_empty() {
        return html.to_string();
    }
    keys.sort_by_key(|k| std::cmp::Reverse(k.0.len()));
    let mut out = String::with_capacity(html.len() * 2);
    let mut rest = html;
    'outer: while let Some(c) = rest.chars().next() {
        if c == '<' {
            let end = if rest.starts_with("<tg-emoji") { rest.find("</tg-emoji>").map(|e| e + 11) } else { rest.find('>').map(|e| e + 1) };
            let end = end.unwrap_or(rest.len());
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        for (key, orig, id) in &keys {
            if let Some(n) = match_emoji(rest, key) {
                out.push_str(&format!("<tg-emoji emoji-id=\"{id}\">{orig}</tg-emoji>"));
                rest = &rest[n..];
                continue 'outer;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Сначала с премиум-эмодзи; если Telegram отказал (ошибка API, не связь) — ещё раз с обычными.
fn with_premium<T>(a: &Value, text: &str, send: impl Fn(&str) -> Result<T, String>) -> Result<T, String> {
    let prem = tg_premium(a, text);
    if prem != text {
        match send(&prem) {
            Err(e) if e.starts_with("Telegram:") => {}
            r => return r,
        }
    }
    send(text)
}

/// Текстовое сообщение (итоги и т. п.) с премиум-эмодзи.
pub fn tg_send_text(a: &Value, chat: Value, text: &str) -> Result<Value, String> {
    let token = a["tg_token"].as_str().unwrap_or("");
    with_premium(a, text, |t| tg_call(token, "sendMessage", &[
        ("chat_id", chat.clone()), ("text", json!(t.chars().take(4096).collect::<String>())), ("parse_mode", json!("HTML")),
        ("link_preview_options", json!({"is_disabled": true})),
    ], None))
}

pub fn tg_post(a: &Value, chat: &Value, caption: &str, image: Option<&[u8]>, data: &Value) -> Result<Value, String> {
    if via_user(a, chat) {
        return tgu_post(a, chat, caption, image, data);
    }
    with_premium(a, caption, |c| tg_post_raw(a, chat, c, image, data))
}

// ---------- от аккаунта (премиум-эмодзи в каналах)

fn tgu_api(a: &Value) -> i32 {
    a["tgu_api_id"].as_i64().unwrap_or(0) as i32
}

/// Публиковать от аккаунта: включено, вход выполнен, и это канал/группа (не личка).
fn via_user(a: &Value, chat: &Value) -> bool {
    a["tgu_on"].as_bool().unwrap_or(false) && !a["tgu_name"].as_str().unwrap_or("").is_empty() && chat.as_i64().map(|i| i < 0).unwrap_or(false)
}

/// Кнопки ссылками в тексте — если бот не смог прикрепить настоящие кнопки к посту аккаунта.
fn link_line(a: &Value, data: &Value) -> String {
    let b: Vec<String> = buttons(a, data).into_iter().map(|(t, u)| format!("<a href=\"{}\">▶ {}</a>", u.replace('"', "&quot;"), html_escape(&t))).collect();
    if b.is_empty() { String::new() } else { format!("\n\n{}", b.join("   ")) }
}

/// Бот прикрепляет кнопки к посту аккаунта (бот — админ канала).
fn bot_markup(a: &Value, chat: &Value, mid: i64, data: &Value) -> Result<(), String> {
    let markup = tg_markup(a, data);
    if markup.is_null() {
        return Ok(());
    }
    tg_call(a["tg_token"].as_str().unwrap_or(""), "editMessageReplyMarkup", &[("chat_id", chat.clone()), ("message_id", json!(mid)), ("reply_markup", markup)], None).map(|_| ())
}

fn tgu_post(a: &Value, chat: &Value, caption: &str, image: Option<&[u8]>, data: &Value) -> Result<Value, String> {
    let id = chat.as_i64().unwrap_or(0);
    let html = tg_premium(a, caption);
    let mid = crate::tg_user::send(tgu_api(a), id, &html, image)?;
    let mut links = false;
    if bot_markup(a, chat, mid as i64, data).is_err() {
        let extra = link_line(a, data);
        if !extra.is_empty() {
            crate::tg_user::edit(tgu_api(a), id, mid, &format!("{html}{extra}"), None)?;
            links = true;
        }
    }
    Ok(json!({"kind": "tg", "via": "user", "chat_id": chat, "message_id": mid, "photo": image.is_some(), "links": links}))
}

fn tgu_edit(a: &Value, post: &Value, caption: &str, data: &Value, image: Option<&[u8]>) -> Result<(), String> {
    let id = post["chat_id"].as_i64().unwrap_or(0);
    let mid = post["message_id"].as_i64().unwrap_or(0);
    let links = post["links"].as_bool().unwrap_or(false);
    let html = format!("{}{}", tg_premium(a, caption), if links { link_line(a, data) } else { String::new() });
    let img = if post["photo"].as_bool().unwrap_or(false) { image } else { None };
    crate::tg_user::edit(tgu_api(a), id, mid as i32, &html, img)?;
    if !links {
        let _ = bot_markup(a, &post["chat_id"], mid, data); // правка от аккаунта может снять кнопки — вешаем снова
    }
    Ok(())
}

fn tg_post_raw(a: &Value, chat: &Value, caption: &str, image: Option<&[u8]>, data: &Value) -> Result<Value, String> {
    let token = a["tg_token"].as_str().unwrap_or("");
    let markup = tg_markup(a, data);
    if let Some(img) = image {
        let cap: String = caption.chars().take(1024).collect();
        let r = tg_call(token, "sendPhoto", &[("chat_id", chat.clone()), ("caption", json!(cap)), ("parse_mode", json!("HTML")), ("reply_markup", markup)], Some(img))?;
        return Ok(json!({"kind": "tg", "chat_id": chat, "message_id": r["message_id"], "photo": true}));
    }
    let text: String = caption.chars().take(4096).collect();
    let r = tg_call(token, "sendMessage", &[
        ("chat_id", chat.clone()), ("text", json!(text)), ("parse_mode", json!("HTML")), ("reply_markup", markup),
        ("link_preview_options", json!({"is_disabled": true})),
    ], None)?;
    Ok(json!({"kind": "tg", "chat_id": chat, "message_id": r["message_id"], "photo": false}))
}

fn tg_edit(a: &Value, post: &Value, caption: &str, data: &Value, image: Option<&[u8]>) -> Result<(), String> {
    if post["via"] == "user" {
        return tgu_edit(a, post, caption, data, image);
    }
    with_premium(a, caption, |c| tg_edit_raw(a, post, c, data, image))
}

fn tg_edit_raw(a: &Value, post: &Value, caption: &str, data: &Value, image: Option<&[u8]>) -> Result<(), String> {
    let token = a["tg_token"].as_str().unwrap_or("");
    let markup = tg_markup(a, data);
    let base = [("chat_id", post["chat_id"].clone()), ("message_id", post["message_id"].clone())];
    if post["photo"].as_bool().unwrap_or(false) {
        let cap: String = caption.chars().take(1024).collect();
        if let Some(img) = image {
            tg_call(token, "editMessageMedia", &[base[0].clone(), base[1].clone(), ("reply_markup", markup),
                ("media", json!({"type": "photo", "media": "attach://photo", "caption": cap, "parse_mode": "HTML"}))], Some(img))?;
        } else {
            tg_call(token, "editMessageCaption", &[base[0].clone(), base[1].clone(), ("caption", json!(cap)), ("parse_mode", json!("HTML")), ("reply_markup", markup)], None)?;
        }
    } else {
        let text: String = caption.chars().take(4096).collect();
        tg_call(token, "editMessageText", &[base[0].clone(), base[1].clone(), ("text", json!(text)), ("parse_mode", json!("HTML")),
            ("reply_markup", markup), ("link_preview_options", json!({"is_disabled": true}))], None)?;
    }
    Ok(())
}

fn tg_delete(a: &Value, post: &Value) -> Result<(), String> {
    if post["via"] == "user" {
        return crate::tg_user::delete(tgu_api(a), post["chat_id"].as_i64().unwrap_or(0), post["message_id"].as_i64().unwrap_or(0) as i32);
    }
    tg_call(a["tg_token"].as_str().unwrap_or(""), "deleteMessage", &[("chat_id", post["chat_id"].clone()), ("message_id", post["message_id"].clone())], None).map(|_| ())
}

// ------------------------------------------------------------------ Discord (вебхук)
fn dc_payload(a: &Value, text: &str, data: &Value, color: u32, with_image: bool) -> Value {
    let links: Vec<String> = buttons(a, data).into_iter().map(|(t, u)| format!("[{t}]({u})")).collect();
    let desc = if links.is_empty() { text.to_string() } else { format!("{text}\n\n{}", links.join(" · ")) };
    let mut embed = json!({"description": desc.chars().take(4000).collect::<String>(), "color": color, "url": data["url"]});
    if with_image {
        embed["image"] = json!({"url": "attachment://preview.jpg"});
    }
    json!({"embeds": [embed], "allowed_mentions": {"parse": []}})
}

fn dc_send(method: &str, url: &str, payload: &Value, image: Option<&[u8]>) -> Result<Value, String> {
    let (ct, body) = multipart(&[("payload_json".into(), payload.to_string())], image.map(|i| ("files[0]", i)));
    let agent = crate::twitch::agent();
    let r = if method == "POST" { agent.post(url).header("Content-Type", &ct).send(&body[..]) } else { agent.patch(url).header("Content-Type", &ct).send(&body[..]) };
    let mut r = r.map_err(|e| format!("Discord: {e}"))?;
    let code = r.status().as_u16();
    let text = r.body_mut().read_to_string().unwrap_or_default();
    if code >= 400 {
        return Err(format!("Discord: {code} {}", text.chars().take(150).collect::<String>()));
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
}

pub fn dc_post(a: &Value, url: &str, text: &str, image: Option<&[u8]>, data: &Value) -> Result<Value, String> {
    let v = dc_send("POST", &format!("{url}?wait=true"), &dc_payload(a, text, data, 0x9146FF, image.is_some()), image)?;
    Ok(json!({"kind": "dc", "url": url, "message_id": v["id"], "photo": image.is_some()}))
}

fn dc_edit(a: &Value, post: &Value, text: &str, data: &Value, color: u32, image: Option<&[u8]>) -> Result<(), String> {
    let mut p = dc_payload(a, text, data, color, image.is_some() || post["photo"].as_bool().unwrap_or(false));
    if image.is_some() {
        p["attachments"] = json!([{"id": 0, "filename": "preview.jpg"}]);
    }
    dc_send("PATCH", &format!("{}/messages/{}", post["url"].as_str().unwrap_or(""), post["message_id"].as_str().unwrap_or("")), &p, image).map(|_| ())
}

fn dc_delete(post: &Value) -> Result<(), String> {
    let url = format!("{}/messages/{}", post["url"].as_str().unwrap_or(""), post["message_id"].as_str().unwrap_or(""));
    let r = crate::twitch::agent().delete(&url).call().map_err(|e| e.to_string())?;
    if r.status().as_u16() >= 400 && r.status().as_u16() != 404 {
        return Err(format!("Discord: {}", r.status().as_u16()));
    }
    Ok(())
}

// ------------------------------------------------------------------ состояние анонсов в App
#[derive(Default)]
pub struct AnnState {
    pub busy: bool,
    pub last_stream: Option<Value>,
    pub warned_for: String,
    pub tg_offset: i64,
    pub tg_busy: bool,
    pub tg_error: String,
    pub last_poll: Option<std::time::Instant>,
    pub panel_open: bool,
    pub preview: Option<(String, Vec<u8>)>, // стиль, jpeg
    pub preview_busy: bool,
    pub token_edit: String,
    pub chat_ref: String,
    pub dc_url: String,
    pub dc_name: String,
    pub tgu: crate::tg_user::LoginUi,
    /// какой шаг настройки раскрыт (0 — ни один); step_init — выбран ли уже шаг при открытии вкладки
    pub open_step: u8,
    pub step_init: bool,
}

fn now() -> f64 {
    chrono::Utc::now().timestamp_millis() as f64 / 1000.0
}

impl App {
    fn ann(&self) -> Value {
        self.cfg.lock().unwrap().get("announce").clone()
    }
    fn ann_state(&self) -> Value {
        let s = self.cfg.lock().unwrap().get("announce.state").clone();
        if s.is_object() { s } else { json!({}) }
    }
    fn set_ann_state(&self, s: Value) {
        self.cfg.lock().unwrap().set("announce.state", s);
    }

    fn targets(a: &Value) -> (Vec<Value>, Vec<Value>) {
        let tg = if a["tg_token"].as_str().unwrap_or("").is_empty() { vec![] } else {
            a["tg_chats"].as_array().cloned().unwrap_or_default().into_iter().filter(|c| c["enabled"].as_bool().unwrap_or(true)).collect()
        };
        let dc = a["dc_hooks"].as_array().cloned().unwrap_or_default().into_iter().filter(|h| h["enabled"].as_bool().unwrap_or(true)).collect();
        (tg, dc)
    }

    /// Каждый опрос /streams своего канала (stream = None — офлайн).
    pub fn ann_on_stream(&mut self, stream: Option<Value>) {
        let a = self.ann();
        if !a["enabled"].as_bool().unwrap_or(false) || self.ann_st.busy || self.channel_user.is_none() {
            self.ann_st.last_stream = stream;
            return;
        }
        let mut st = self.ann_state();
        let has_posts = st["posts"].as_array().map(|p| !p.is_empty()).unwrap_or(false);
        let pause = a["pause_min"].as_f64().unwrap_or(3.0) * 60.0;
        if let Some(s) = &stream {
            let sid = s["id"].as_str().unwrap_or("").to_string();
            if has_posts {
                let peak = st["peak"].as_i64().unwrap_or(0).max(s["viewer_count"].as_i64().unwrap_or(0));
                st["peak"] = json!(peak);
            }
            if !has_posts {
                if st["posted_for"].as_str() != Some(&sid) {
                    self.ann_publish(s.clone());
                }
            } else {
                let same = st["posted_for"].as_str() == Some(&sid);
                let ended = st["ended_at"].as_f64();
                let within = ended.map(|e| now() - e <= pause).unwrap_or(false);
                if !same && !within && ended.is_some() {
                    self.ann_finish();
                    self.ann_publish(s.clone());
                } else {
                    st["posted_for"] = json!(sid);
                    st["ended_at"] = Value::Null;
                    let changed = (s["title"].as_str(), s["game_name"].as_str()) != (st["title"].as_str(), st["game"].as_str());
                    if changed && a["update_live"].as_bool().unwrap_or(true) {
                        st["title"] = s["title"].clone();
                        st["game"] = s["game_name"].clone();
                        self.set_ann_state(st.clone());
                        let tmpl = a["live_text"].as_str().unwrap_or("").to_string();
                        self.ann_edit_all(tmpl, s.clone(), None, 0x9146FF, "live");
                    }
                    self.set_ann_state(st);
                }
            }
        } else if self.ann_st.last_stream.is_some() && has_posts && st["ended_at"].is_null() {
            st["ended_at"] = json!(now());
            st["last_stream"] = self.ann_st.last_stream.clone().unwrap_or(Value::Null);
            self.set_ann_state(st);
        }
        self.ann_st.last_stream = stream;
    }

    /// Раз в несколько секунд: пауза после конца эфира истекла — пост «после эфира».
    pub fn ann_tick(&mut self) {
        let st = self.ann_state();
        let has_posts = st["posts"].as_array().map(|p| !p.is_empty()).unwrap_or(false);
        if let (true, Some(e)) = (has_posts, st["ended_at"].as_f64()) {
            let pause = self.cfg.lock().unwrap().get("announce.pause_min").as_f64().unwrap_or(3.0) * 60.0;
            if now() - e > pause && !self.stats.live {
                self.ann_finish();
            }
        }
        // Telegram: куда добавили бота, кто нажал «Запустить» (с открытой панелью — чаще)
        let every = if self.ann_st.panel_open { 3 } else { 30 };
        if self.ann_st.last_poll.map(|t| t.elapsed() > Duration::from_secs(every)).unwrap_or(true) {
            self.ann_st.last_poll = Some(std::time::Instant::now());
            self.tg_refresh();
        }
    }

    fn ann_publish(&mut self, stream: Value) {
        let a = self.ann();
        let (tg, dc) = Self::targets(&a);
        let sid = stream["id"].as_str().unwrap_or("").to_string();
        // этот эфир уже анонсировала Python-версия — берём её пост, второй раз не публикуем
        if let Some(py) = python_announce_state() {
            if py["posted_for"].as_str() == Some(&sid) && py["posts"].as_array().map(|p| !p.is_empty()).unwrap_or(false) {
                self.set_ann_state(py);
                self.system("Анонс этого эфира уже опубликован (Python-версией) — будем обновлять его.", false);
                return;
            }
        }
        if tg.is_empty() && dc.is_empty() {
            if self.ann_st.warned_for != sid {
                self.ann_st.warned_for = sid;
                self.system("Эфир начался, но анонс некуда отправить: не добавлено ни одного канала Telegram или вебхука Discord. ⚙ → Анонсы.", true);
            }
            return;
        }
        let user = self.channel_user.clone().unwrap_or(Value::Null);
        let helix = self.helix.clone();
        self.ann_st.busy = true;
        self.spawn(
            move || {
                let data = stream_data(&user, Some(&stream), None, None, None);
                let image = build_image(&a, &helix, &user, Some(&stream), &data, "live");
                let (mut posts, mut errors) = (vec![], vec![]);
                for c in tg {
                    match tg_post(&a, &c["id"], &render(a["live_text"].as_str().unwrap_or(""), &data, false), image.as_deref(), &data) {
                        Ok(p) => posts.push(p),
                        Err(e) => errors.push(format!("{}: {e}", c["title"].as_str().unwrap_or("Telegram"))),
                    }
                }
                for h in dc {
                    match dc_post(&a, h["url"].as_str().unwrap_or(""), &render(a["live_text"].as_str().unwrap_or(""), &data, true), image.as_deref(), &data) {
                        Ok(p) => posts.push(p),
                        Err(e) => errors.push(e),
                    }
                }
                (stream, posts, errors)
            },
            |app, (stream, posts, errors)| {
                app.ann_st.busy = false;
                let n = posts.len();
                app.set_ann_state(json!({
                    "posts": posts, "posted_for": stream["id"], "title": stream["title"], "game": stream["game_name"],
                    "ended_at": null, "peak": stream["viewer_count"].as_i64().unwrap_or(0)
                }));
                if n > 0 {
                    app.system(&format!("Анонс эфира опубликован ({n})"), false);
                }
                for e in errors {
                    app.system(&format!("Анонс: {e}"), true);
                }
            },
        );
    }

    fn ann_edit_all(&mut self, template: String, stream: Value, ended_at: Option<f64>, color: u32, phase: &'static str) {
        let a = self.ann();
        let st = self.ann_state();
        let posts = st["posts"].as_array().cloned().unwrap_or_default();
        let peak = st["peak"].as_i64();
        let user = self.channel_user.clone().unwrap_or(Value::Null);
        let helix = self.helix.clone();
        self.spawn(
            move || {
                let data = stream_data(&user, Some(&stream), None, ended_at, peak);
                let image = if phase == "after" && a["after_image"] == "offline" && a["image"] != "none" {
                    build_image(&a, &helix, &user, None, &data, "after")
                } else {
                    None
                };
                let mut errors = vec![];
                for p in posts {
                    let r = if p["kind"] == "tg" {
                        tg_edit(&a, &p, &render(&template, &data, false), &data, image.as_deref())
                    } else {
                        dc_edit(&a, &p, &render(&template, &data, true), &data, color, image.as_deref())
                    };
                    if let Err(e) = r {
                        errors.push(e);
                    }
                }
                errors
            },
            |app, errors| {
                for e in errors {
                    app.system(&format!("Анонс: {e}"), true);
                }
            },
        );
    }

    fn ann_finish(&mut self) {
        let mut st = self.ann_state();
        let posts = st["posts"].as_array().cloned().unwrap_or_default();
        if posts.is_empty() {
            return;
        }
        let a = self.ann();
        match a["after_mode"].as_str().unwrap_or("edit") {
            "edit" => {
                let last = st["last_stream"].clone();
                let ended = st["ended_at"].as_f64();
                self.ann_edit_all(a["after_text"].as_str().unwrap_or("").to_string(), last, ended, 0x55555F, "after");
            }
            "delete" => {
                let a2 = a.clone();
                std::thread::spawn(move || {
                    for p in posts {
                        let _ = if p["kind"] == "tg" { tg_delete(&a2, &p) } else { dc_delete(&p) };
                    }
                });
            }
            _ => {}
        }
        st["posts_done"] = st["posts"].clone();
        st["posts"] = json!([]);
        self.set_ann_state(st);
    }

    /// Тестовый анонс: Telegram — вам в личку, Discord — во все вебхуки.
    pub fn ann_test(&mut self, target: &'static str, phase: &'static str) {
        self.ann_test_to(target, phase, None);
    }

    /// Тестовый пост прямо в выбранный канал/группу (даже выключенный для настоящих анонсов).
    pub fn ann_test_chat(&mut self, chat: Value) {
        self.ann_test_to("tg", "live", Some(chat));
    }

    fn ann_test_to(&mut self, target: &'static str, phase: &'static str, dest: Option<Value>) {
        let a = self.ann();
        if target == "tg" {
            if a["tg_token"].as_str().unwrap_or("").is_empty() {
                return self.toast("Сначала подключите бота Telegram");
            }
            if a["tg_owner"].is_null() && dest.is_none() {
                return self.toast("Откройте своего бота в Telegram и нажмите «Запустить»");
            }
        } else if Self::targets(&a).1.is_empty() {
            return self.toast("Добавьте вебхук Discord");
        }
        let Some(user) = self.channel_user.clone() else { return self.toast("Подождите, канал ещё загружается") };
        let stream = if self.stats.live { self.stream.clone() } else { None };
        let helix = self.helix.clone();
        self.toast("Отправляем тестовый анонс…");
        self.spawn(
            move || -> Result<String, String> {
                let info = if stream.is_none() {
                    helix.get("/channels", &[("broadcaster_id", user["id"].as_str().unwrap_or(""))]).ok().map(|v| v["data"][0].clone())
                } else {
                    None
                };
                let mut data = stream_data(&user, stream.as_ref(), info.as_ref(), None, None);
                if phase == "after" {
                    data["duration"] = json!("2 ч 15 мин");
                }
                let image = build_image(&a, &helix, &user, stream.as_ref(), &data, phase);
                let text = if phase == "after" { a["after_text"].as_str() } else { a["live_text"].as_str() }.unwrap_or("").to_string();
                if target == "tg" {
                    let to = dest.clone().unwrap_or_else(|| a["tg_owner"].clone());
                    tg_post(&a, &to, &format!("🧪 <i>Тестовый анонс</i>\n\n{}", render(&text, &data, false)), image.as_deref(), &data)?;
                    Ok(if dest.is_some() { "Тестовый анонс отправлен в канал".into() } else { "Тестовый анонс отправлен вам в Telegram".into() })
                } else {
                    for h in Self::targets(&a).1 {
                        dc_post(&a, h["url"].as_str().unwrap_or(""), &format!("🧪 *Тестовый анонс*\n\n{}", render(&text, &data, true)), image.as_deref(), &data)?;
                    }
                    Ok("Тестовый анонс отправлен в Discord".into())
                }
            },
            |app, r| match r {
                Ok(t) => app.toast(t),
                Err(e) => app.system(&format!("Тестовый анонс: {e}"), true),
            },
        );
    }

    /// Превью картинки поста для панели.
    pub fn ann_preview(&mut self, phase: &'static str) {
        let Some(user) = self.channel_user.clone() else { return };
        if self.ann_st.preview_busy {
            return;
        }
        self.ann_st.preview_busy = true;
        let a = self.ann();
        let stream = if self.stats.live { self.stream.clone() } else { None };
        let helix = self.helix.clone();
        self.spawn(
            move || {
                let info = helix.get("/channels", &[("broadcaster_id", user["id"].as_str().unwrap_or(""))]).ok().map(|v| v["data"][0].clone());
                let data = stream_data(&user, stream.as_ref(), info.as_ref(), None, None);
                let img = build_image(&a, &helix, &user, stream.as_ref(), &data, phase);
                let key = format!("{phase}:{}:{}", a["image"].as_str().unwrap_or(""), a["after_image"].as_str().unwrap_or(""));
                (key, img)
            },
            |app, (key, img)| {
                app.ann_st.preview_busy = false;
                app.ann_st.preview = img.map(|i| (key, i));
            },
        );
    }

    // ---------------------------------------------------------------- Telegram: бот и чаты
    pub fn tg_connect(&mut self) {
        let token = self.ann_st.token_edit.trim().to_string();
        if token.is_empty() {
            return self.toast("Вставьте токен бота");
        }
        self.spawn(
            move || tg_call(&token, "getMe", &[], None).map(|me| (token, me)),
            |app, r| match r {
                Ok((token, me)) => {
                    let mut c = app.cfg.lock().unwrap();
                    c.set("announce.tg_token", json!(token));
                    c.set("announce.tg_bot", me["username"].clone());
                    c.set("announce.tg_owner", Value::Null);
                    c.set("announce.tg_owner_name", json!(""));
                    drop(c);
                    app.ann_st.token_edit.clear();
                    app.ann_st.tg_offset = 0;
                    app.toast("Бот подключён — откройте его в Telegram и нажмите «Запустить»");
                }
                Err(e) => app.system(&format!("Telegram: {e}"), true),
            },
        );
    }

    pub fn tg_unlink(&mut self) {
        let mut c = self.cfg.lock().unwrap();
        for (k, v) in [("tg_token", json!("")), ("tg_bot", json!("")), ("tg_owner", Value::Null), ("tg_owner_name", json!("")), ("tg_chats", json!([]))] {
            c.set(&format!("announce.{k}"), v);
        }
    }

    fn tg_refresh(&mut self) {
        let token = self.cfg.lock().unwrap().str("announce.tg_token");
        if token.is_empty() || self.ann_st.tg_busy {
            return;
        }
        self.ann_st.tg_busy = true;
        let offset = self.ann_st.tg_offset;
        let t2 = token.clone();
        self.spawn(
            move || {
                let p = [("offset", json!(offset)), ("timeout", json!(0)), ("allowed_updates", json!(["message", "my_chat_member", "channel_post"]))];
                match tg_call(&t2, "getUpdates", &p, None) {
                    Err(e) if e.to_lowercase().contains("webhook") => {
                        let _ = tg_call(&t2, "deleteWebhook", &[], None);
                        tg_call(&t2, "getUpdates", &p, None)
                    }
                    r => r,
                }
            },
            move |app, r| {
                app.ann_st.tg_busy = false;
                match r {
                    Ok(updates) => {
                        app.ann_st.tg_error.clear();
                        app.tg_process(updates, &token);
                    }
                    Err(e) => app.ann_st.tg_error = e,
                }
            },
        );
    }

    fn tg_process(&mut self, updates: Value, token: &str) {
        let mut chats: Vec<Value> = self.cfg.lock().unwrap().get("announce.tg_chats").as_array().cloned().unwrap_or_default();
        let mut changed = false;
        let entry = |chat: &Value, admin: bool, enabled: bool| json!({
            "id": chat["id"], "title": chat["title"].as_str().unwrap_or(""), "type": chat["type"], "username": chat["username"].as_str().unwrap_or(""),
            "admin": admin, "enabled": enabled
        });
        for u in updates.as_array().cloned().unwrap_or_default() {
            self.ann_st.tg_offset = self.ann_st.tg_offset.max(u["update_id"].as_i64().unwrap_or(0) + 1);
            let msg = &u["message"];
            if msg["chat"]["type"] == "private" {
                let owner = msg["chat"]["id"].clone();
                if self.cfg.lock().unwrap().get("announce.tg_owner") != &owner {
                    let name = msg["from"]["username"].as_str().map(|n| format!("@{n}")).unwrap_or_else(|| msg["from"]["first_name"].as_str().unwrap_or("").to_string());
                    self.cfg.lock().unwrap().set("announce.tg_owner", owner.clone());
                    self.cfg.lock().unwrap().set("announce.tg_owner_name", json!(name));
                    let t = token.to_string();
                    std::thread::spawn(move || {
                        let _ = tg_call(&t, "sendMessage", &[("chat_id", owner), ("text", json!("✅ Готово! Бот узнал ваш аккаунт. Теперь добавьте его администратором в канал или группу."))], None);
                    });
                }
                // прислали премиум-эмодзи — запоминаем
                let mut got = custom_emoji_of(msg["text"].as_str().unwrap_or(""), &msg["entities"]);
                got.extend(custom_emoji_of(msg["caption"].as_str().unwrap_or(""), &msg["caption_entities"]));
                if !got.is_empty() {
                    self.premium_learn(got, msg["chat"]["id"].clone(), token);
                }
                // переслали пост из канала — добавляем этот канал
                let src = if msg["forward_origin"]["chat"].is_object() { &msg["forward_origin"]["chat"] } else { &msg["forward_from_chat"] };
                if src.is_object() && !chats.iter().any(|c| c["id"] == src["id"]) {
                    chats.push(entry(src, true, true));
                    changed = true;
                }
            }
            let post = &u["channel_post"];
            if post.is_object() && !chats.iter().any(|c| c["id"] == post["chat"]["id"]) {
                chats.push(entry(&post["chat"], true, true));
                changed = true;
            }
            let mcm = &u["my_chat_member"];
            if mcm.is_object() && mcm["chat"]["type"] != "private" {
                let status = mcm["new_chat_member"]["status"].as_str().unwrap_or("");
                let old_enabled = chats.iter().find(|c| c["id"] == mcm["chat"]["id"]).map(|c| c["enabled"].as_bool().unwrap_or(true)).unwrap_or(true);
                chats.retain(|c| c["id"] != mcm["chat"]["id"]);
                if matches!(status, "administrator" | "member" | "creator") {
                    chats.push(entry(&mcm["chat"], status != "member", old_enabled));
                }
                changed = true;
            }
        }
        if changed {
            self.cfg.lock().unwrap().set("announce.tg_chats", Value::Array(chats));
        }
    }

    /// Запомнить премиум-эмодзи (одна замена на каждый обычный эмодзи) и ответить в личку ими же — сразу видно, работают ли.
    fn premium_learn(&mut self, got: Vec<(String, String)>, chat: Value, token: &str) {
        let mut list: Vec<Value> = self.cfg.lock().unwrap().get("announce.premium_emoji").as_array().cloned().unwrap_or_default();
        let mut fresh: Vec<(String, String)> = vec![];
        for (e, id) in got {
            if fresh.iter().any(|(fe, _)| emoji_key(fe) == emoji_key(&e)) {
                continue;
            }
            list.retain(|p| emoji_key(p["emoji"].as_str().unwrap_or("")) != emoji_key(&e));
            list.push(json!({"emoji": e, "id": id}));
            fresh.push((e, id));
        }
        self.cfg.lock().unwrap().set("announce.premium_emoji", Value::Array(list));
        self.toast(format!("Премиум-эмодзи: запомнено {}", fresh.len()));
        let shown: Vec<String> = fresh.iter().map(|(e, id)| format!("<tg-emoji emoji-id=\"{id}\">{e}</tg-emoji>")).collect();
        let plain: Vec<String> = fresh.iter().map(|(e, _)| e.clone()).collect();
        let text = format!(
            "⭐ Запомнил премиум-эмодзи: {}\n\nТеперь обычные {} в анонсах и итогах эфира будут заменяться на них.\n\n<i>Если выше видны обычные эмодзи — Telegram не разрешил боту премиум: нужен Telegram Premium у того, кто создал бота в @BotFather.</i>",
            shown.join(" "), plain.join(" ")
        );
        let t = token.to_string();
        std::thread::spawn(move || {
            let _ = tg_call(&t, "sendMessage", &[("chat_id", chat), ("text", json!(text)), ("parse_mode", json!("HTML"))], None);
        });
    }

    /// Добавить канал по @нику / ссылке t.me/… (бот должен быть там администратором).
    pub fn tg_add_chat(&mut self) {
        let r = self.ann_st.chat_ref.trim().to_string();
        let token = self.cfg.lock().unwrap().str("announce.tg_token");
        let bot = self.cfg.lock().unwrap().str("announce.tg_bot");
        let name = r.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("t.me/").trim_start_matches("telegram.me/").trim_start_matches('@').trim_end_matches('/').to_string();
        if name.is_empty() || name.starts_with('+') || name.starts_with("joinchat") {
            return self.toast("Закрытый канал без ника — перешлите боту любой пост из канала, и он добавится сам");
        }
        self.spawn(
            move || -> Result<Value, String> {
                let chat_id = if name.chars().all(|c| c.is_ascii_digit() || c == '-') { json!(name.parse::<i64>().unwrap_or(0)) } else { json!(format!("@{name}")) };
                let chat = tg_call(&token, "getChat", &[("chat_id", chat_id)], None).map_err(|e| if e.contains("not found") { "Канал не найден. Проверьте ник".into() } else { e })?;
                let me = tg_call(&token, "getMe", &[], None)?;
                let member = tg_call(&token, "getChatMember", &[("chat_id", chat["id"].clone()), ("user_id", me["id"].clone())], None).unwrap_or(json!({"status": "left"}));
                let st = member["status"].as_str().unwrap_or("left");
                let title = chat["title"].as_str().unwrap_or("канал");
                if !matches!(st, "administrator" | "creator" | "member") {
                    return Err(format!("Бота нет в «{title}». Добавьте @{bot} администратором канала."));
                }
                if chat["type"] == "channel" && (st != "administrator" || member["can_post_messages"] == false) {
                    return Err(format!("В «{title}» у бота нет права публиковать сообщения."));
                }
                Ok(json!({"id": chat["id"], "title": title, "type": chat["type"], "username": chat["username"].as_str().unwrap_or(""), "admin": st == "administrator", "enabled": true}))
            },
            |app, r| match r {
                Ok(c) => {
                    let mut chats: Vec<Value> = app.cfg.lock().unwrap().get("announce.tg_chats").as_array().cloned().unwrap_or_default();
                    chats.retain(|x| x["id"] != c["id"]);
                    let t = c["title"].as_str().unwrap_or("").to_string();
                    chats.push(c);
                    app.cfg.lock().unwrap().set("announce.tg_chats", Value::Array(chats));
                    app.ann_st.chat_ref.clear();
                    app.toast(format!("Добавлено: {t}"));
                }
                Err(e) => app.system(&e, true),
            },
        );
    }
}

impl App {
    /// STREAMCHAT_ANNTEST=1 — имитация эфира без Twitch (только с подставным Telegram: STREAMCHAT_TG_BASE).
    /// 3 с — эфир начался, 10 с — сменилось название, 16 с — эфир кончился; дальше пауза и пост «после эфира» + итоги.
    pub fn ann_selftest(&mut self, t: f32) {
        if std::env::var("STREAMCHAT_TG_BASE").is_err() {
            return; // без подставного сервера не запускаем никогда
        }
        if t < 3.0 {
            return;
        }
        if self.channel_user.is_none() {
            self.channel_user = Some(json!({"id": "", "login": "lumi_naaa", "display_name": "Lumi", "profile_image_url": "", "offline_image_url": ""}));
        }
        let started = (chrono::Utc::now() - chrono::Duration::seconds(3725)).format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let title = if t < 10.0 { "Тестовый эфир" } else { "Новое название" };
        let s = if t < 16.0 {
            Some(json!({"id": "test-stream-1", "title": title, "game_name": "Just Chatting", "game_id": "", "viewer_count": (t as i64) % 7 + 3,
                "started_at": self.stream.as_ref().and_then(|x| x["started_at"].as_str().map(String::from)).unwrap_or(started), "thumbnail_url": ""}))
        } else {
            None
        };
        self.stats.live = s.is_some();
        self.stream = s.clone();
        self.sum_on_stream(s.as_ref());
        if s.is_some() && !self.bot.selftest_done {
            self.bot.selftest_done = true;
            for (n, f) in [("Vasya", true), ("Vasya", false), ("Haze1ppp", false), ("Haze1ppp", false), ("Haze1ppp", false), ("kitik", true)] {
                self.sum_chat(n, f);
            }
            self.sum_follow();
            self.sum_sub(false);
            self.sum_bits(100);
            self.sum_reward();
            self.sum_raid("FriendStreamer", 12);
            self.sum_donation("Оля", 250.0, "UAH");
        }
        self.ann_on_stream(s);
    }
}

/// Состояние анонсов Python-версии — чтобы не опубликовать один эфир дважды при переходе между версиями.
fn python_announce_state() -> Option<Value> {
    let p = crate::config::python_config_path()?;
    let v: Value = serde_json::from_str(std::fs::read_to_string(p).ok()?.trim_start_matches('\u{feff}')).ok()?;
    let s = v["announce"]["state"].clone();
    s.is_object().then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn render_texts() {
        let d = json!({"channel": "Lumi<3", "title": "A & B", "game": "JC", "url": "https://twitch.tv/x"});
        assert_eq!(render("🔴 <b>{channel}</b> в эфире!\n{title}\n🎮 {game}", &d, false), "🔴 <b>Lumi&lt;3</b> в эфире!\nA &amp; B\n🎮 JC");
        assert_eq!(render("🔴 <b>{channel}</b> {unknown}", &d, true), "🔴 **Lumi<3** {unknown}");
        assert_eq!(render("<a href=\"{url}\">Смотреть</a>", &d, true), "[Смотреть](https://twitch.tv/x)");
    }

    #[test]
    fn premium_emoji() {
        // "a🔥b❤️" — в UTF-16 🔥 занимает 2, ❤️ — 2 (❤ + FE0F)
        let ents = serde_json::json!([
            {"type": "custom_emoji", "offset": 1, "length": 2, "custom_emoji_id": "111"},
            {"type": "bold", "offset": 0, "length": 1},
            {"type": "custom_emoji", "offset": 4, "length": 2, "custom_emoji_id": "222"}
        ]);
        let got = custom_emoji_of("a🔥b❤️", &ents);
        assert_eq!(got, vec![("🔥".to_string(), "111".to_string()), ("❤️".to_string(), "222".to_string())]);

        let a = serde_json::json!({"premium_emoji": [{"emoji": "🔴", "id": "1"}, {"emoji": "❤️", "id": "2"}]});
        assert_eq!(tg_premium(&a, "🔴 <b>Lumi</b> ❤ и ❤️!"),
            "<tg-emoji emoji-id=\"1\">🔴</tg-emoji> <b>Lumi</b> <tg-emoji emoji-id=\"2\">❤️</tg-emoji> и <tg-emoji emoji-id=\"2\">❤️</tg-emoji>!");
        // теги и готовые tg-emoji не трогаем
        assert_eq!(tg_premium(&a, "<a href=\"x\">🔴</a><tg-emoji emoji-id=\"9\">🔴</tg-emoji>"),
            "<a href=\"x\"><tg-emoji emoji-id=\"1\">🔴</tg-emoji></a><tg-emoji emoji-id=\"9\">🔴</tg-emoji>");
        let off = serde_json::json!({"premium_on": false, "premium_emoji": [{"emoji": "🔴", "id": "1"}]});
        assert_eq!(tg_premium(&off, "🔴"), "🔴");
        // без замены — ровно тот же текст (значит, без повторной отправки)
        assert_eq!(tg_premium(&a, "🎮 игра"), "🎮 игра");
    }
}

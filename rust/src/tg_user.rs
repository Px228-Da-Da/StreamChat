//! Публикация анонсов в Telegram от аккаунта пользователя (MTProto через grammers).
//! Боты не могут ставить премиум-эмодзи в каналах, а аккаунт с Premium — может.
//! Вход хранится в %APPDATA%\StreamChatRS\tg_user_session.json (это полный доступ к аккаунту — никому не передавать).

use grammers_client::client::{LoginToken, PasswordToken};
use grammers_client::message::InputMessage;
use grammers_client::{Client, SignInError};
use grammers_mtsender::{ConnectionParams, SenderPool};
use grammers_session::types::{ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState};
use grammers_session::{BoxFuture, Session, SessionData};
use grammers_tl_types as tl;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

// ------------------------------------------------------------------ сессия в JSON-файле

fn session_path() -> PathBuf {
    crate::config::app_dir().join("tg_user_session.json")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    home_dc: i32,
    dcs: Vec<DcOption>,
    #[serde(default)]
    peers: Vec<PeerInfo>,
}

pub struct FileSession {
    data: Mutex<SessionData>,
    path: PathBuf,
}

#[derive(Debug)]
pub struct SessErr;
impl std::fmt::Display for SessErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "session lock")
    }
}
impl std::error::Error for SessErr {}

impl FileSession {
    fn open(path: PathBuf) -> Self {
        let mut data = SessionData::default();
        if let Some(s) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Saved>(&t).ok()) {
            data.home_dc = s.home_dc;
            for d in s.dcs {
                data.dc_options.insert(d.id, d);
            }
            for p in s.peers {
                data.peer_infos.insert(p.id(), p);
            }
        }
        Self { data: Mutex::new(data), path }
    }

    fn save(&self, d: &SessionData) {
        let s = Saved { home_dc: d.home_dc, dcs: d.dc_options.values().cloned().collect(), peers: d.peer_infos.values().cloned().collect() };
        if let Ok(t) = serde_json::to_string(&s) {
            let tmp = self.path.with_extension("tmp");
            if std::fs::write(&tmp, t).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }
}

impl Session for FileSession {
    type Error = SessErr;

    fn home_dc_id(&self) -> Result<i32, SessErr> {
        Ok(self.data.lock().map_err(|_| SessErr)?.home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), SessErr>> {
        Box::pin(async move {
            let mut d = self.data.lock().map_err(|_| SessErr)?;
            d.home_dc = dc_id;
            self.save(&d);
            Ok(())
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, SessErr> {
        Ok(self.data.lock().map_err(|_| SessErr)?.dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), SessErr>> {
        let dc = dc_option.clone();
        Box::pin(async move {
            let mut d = self.data.lock().map_err(|_| SessErr)?;
            d.dc_options.insert(dc.id, dc);
            self.save(&d);
            Ok(())
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, SessErr>> {
        Box::pin(async move { Ok(self.data.lock().map_err(|_| SessErr)?.peer_infos.get(&peer).cloned()) })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), SessErr>> {
        Box::pin(async move {
            let mut d = self.data.lock().map_err(|_| SessErr)?;
            // сохраняем на диск только каналы/группы (нужны для публикации), не всех встречных пользователей
            let keep = !matches!(peer, PeerInfo::User { .. });
            let changed = d.peer_infos.entry(peer.id()).or_insert_with(|| peer.clone()).extend_info(&peer);
            if keep && changed {
                self.save(&d);
            }
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, SessErr>> {
        Box::pin(async move { Ok(self.data.lock().map_err(|_| SessErr)?.updates_state.clone()) })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), SessErr>> {
        Box::pin(async move {
            let mut d = self.data.lock().map_err(|_| SessErr)?;
            match update {
                UpdateState::All(s) => d.updates_state = s,
                UpdateState::Primary { pts, date, seq } => {
                    d.updates_state.pts = pts;
                    d.updates_state.date = date;
                    d.updates_state.seq = seq;
                }
                UpdateState::Secondary { qts } => d.updates_state.qts = qts,
                UpdateState::Channel { id, pts } => {
                    d.updates_state.channels.retain(|c| c.id != id);
                    d.updates_state.channels.push(ChannelState { id, pts });
                }
            }
            Ok(())
        })
    }
}

// ------------------------------------------------------------------ соединение

struct Conn {
    rt: tokio::runtime::Runtime,
    client: Client,
    session: Arc<FileSession>,
    api_id: i32,
    _updates: tokio::sync::mpsc::Receiver<grammers_session::updates::UpdatesLike>,
}

static CONN: OnceLock<Mutex<Option<Arc<Conn>>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<Arc<Conn>>> {
    CONN.get_or_init(|| Mutex::new(None))
}

fn conn(api_id: i32) -> Result<Arc<Conn>, String> {
    if api_id <= 0 {
        return Err("Не указан api_id".into());
    }
    let mut s = slot().lock().unwrap();
    if let Some(c) = s.as_ref().filter(|c| c.api_id == api_id) {
        return Ok(c.clone());
    }
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().map_err(|e| e.to_string())?;
    let session = Arc::new(FileSession::open(session_path()));
    let params = ConnectionParams { device_model: "StreamChat".into(), app_version: env!("CARGO_PKG_VERSION").into(), ..Default::default() };
    let pool = SenderPool::with_configuration(Arc::clone(&session), api_id, params);
    let client = Client::new(pool.handle);
    rt.spawn(pool.runner.run());
    let c = Arc::new(Conn { rt, client, session, api_id, _updates: pool.updates });
    *s = Some(c.clone());
    Ok(c)
}

fn err(e: impl std::fmt::Display) -> String {
    let s = e.to_string();
    if let Some(i) = s.find("FLOOD_WAIT_") {
        let secs: String = s[i + 11..].chars().take_while(|c| c.is_ascii_digit()).collect();
        return format!("Telegram просит подождать {secs} с");
    }
    for (k, v) in [
        ("PHONE_NUMBER_INVALID", "Неверный номер телефона"),
        ("PHONE_CODE_EXPIRED", "Код устарел — запросите новый"),
        ("API_ID_INVALID", "Неверный api_id или api_hash"),
        ("CHANNEL_PRIVATE", "Нет доступа к каналу"),
        ("CHAT_ADMIN_REQUIRED", "Аккаунт не администратор канала"),
        ("CHAT_WRITE_FORBIDDEN", "Нет права публиковать в канале"),
        ("MESSAGE_ID_INVALID", "Пост не найден"),
        ("AUTH_KEY_UNREGISTERED", "Вход в аккаунт сброшен — войдите заново"),
        ("SESSION_REVOKED", "Вход в аккаунт сброшен — войдите заново"),
    ] {
        if s.contains(k) {
            return v.into();
        }
    }
    format!("Telegram: {s}")
}

// ------------------------------------------------------------------ вход

pub enum SignIn {
    Done(String),
    Password(PasswordToken, String),
}

fn user_name(u: &grammers_client::peer::User) -> String {
    match u.username() {
        Some(n) => format!("@{n}"),
        None => u.full_name(),
    }
}

/// Уже вошли? Возвращает имя аккаунта.
pub fn whoami(api_id: i32) -> Result<Option<String>, String> {
    if !session_path().exists() {
        return Ok(None);
    }
    let c = conn(api_id)?;
    c.rt.block_on(async {
        if !c.client.is_authorized().await.map_err(err)? {
            return Ok(None);
        }
        let me = c.client.get_me().await.map_err(err)?;
        Ok(Some(user_name(&me)))
    })
}

pub fn request_code(api_id: i32, api_hash: &str, phone: &str) -> Result<LoginToken, String> {
    let c = conn(api_id)?;
    let phone: String = phone.chars().filter(|ch| ch.is_ascii_digit() || *ch == '+').collect();
    c.rt.block_on(c.client.request_login_code(&phone, api_hash)).map_err(err)
}

pub fn sign_in(api_id: i32, token: &LoginToken, code: &str) -> Result<SignIn, String> {
    let c = conn(api_id)?;
    let code: String = code.chars().filter(|ch| ch.is_ascii_digit()).collect();
    match c.rt.block_on(c.client.sign_in(token, &code)) {
        Ok(u) => Ok(SignIn::Done(user_name(&u))),
        Err(SignInError::PasswordRequired(t)) => {
            let hint = t.hint().unwrap_or("").to_string();
            Ok(SignIn::Password(t, hint))
        }
        Err(SignInError::InvalidCode) => Err("Неверный код".into()),
        Err(SignInError::SignUpRequired) => Err("Этот номер не зарегистрирован в Telegram".into()),
        Err(e) => Err(err(e)),
    }
}

pub fn check_password(api_id: i32, token: PasswordToken, password: &str) -> Result<String, (String, Option<PasswordToken>)> {
    let c = conn(api_id).map_err(|e| (e, None))?;
    match c.rt.block_on(c.client.check_password(token, password.as_bytes())) {
        Ok(u) => Ok(user_name(&u)),
        Err(SignInError::InvalidPassword(t)) => Err(("Неверный пароль".into(), Some(t))),
        Err(e) => Err((err(e), None)),
    }
}

pub fn logout(api_id: i32) {
    if let Ok(c) = conn(api_id) {
        let _ = c.rt.block_on(c.client.sign_out());
    }
    *slot().lock().unwrap() = None;
    let _ = std::fs::remove_file(session_path());
}

// ------------------------------------------------------------------ вход из интерфейса

#[derive(Default)]
pub struct LoginUi {
    pub api_id: String,
    pub api_hash: String,
    pub phone: String,
    pub code: String,
    pub password: String,
    pub stage: u8, // 0 — номер, 1 — код, 2 — пароль 2FA
    pub hint: String,
    pub busy: bool,
    pub error: String,
    login: Option<LoginToken>,
    pw: Option<PasswordToken>,
}

impl crate::app::App {
    fn tgu_cfg_id(&self) -> i32 {
        self.cfg.lock().unwrap().get("announce.tgu_api_id").as_i64().unwrap_or(0) as i32
    }

    fn tgu_done(&mut self, name: String) {
        let l = &mut self.ann_st.tgu;
        l.busy = false;
        l.stage = 0;
        l.code.clear();
        l.password.clear();
        l.error.clear();
        l.login = None;
        l.pw = None;
        let mut c = self.cfg.lock().unwrap();
        c.set("announce.tgu_name", serde_json::json!(name));
        c.set("announce.tgu_on", serde_json::json!(true));
        drop(c);
        self.toast(format!("Вход выполнен: {name}"));
    }

    pub fn tgu_send_code(&mut self) {
        let l = &mut self.ann_st.tgu;
        let Ok(id) = l.api_id.trim().parse::<i32>() else {
            l.error = "api_id — это число с сайта my.telegram.org".into();
            return;
        };
        let hash = l.api_hash.trim().to_string();
        if hash.len() != 32 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            l.error = "api_hash — 32 символа с сайта my.telegram.org".into();
            return;
        }
        let phone = l.phone.trim().to_string();
        if phone.chars().filter(|c| c.is_ascii_digit()).count() < 7 {
            l.error = "Введите номер телефона аккаунта, например +380…".into();
            return;
        }
        l.busy = true;
        l.error.clear();
        {
            let mut c = self.cfg.lock().unwrap();
            c.set("announce.tgu_api_id", serde_json::json!(id));
            c.set("announce.tgu_api_hash", serde_json::json!(hash));
        }
        // новый вход — старую сессию сбрасываем
        *slot().lock().unwrap() = None;
        let _ = std::fs::remove_file(session_path());
        self.spawn(
            move || request_code(id, &hash, &phone),
            |app, r| {
                let l = &mut app.ann_st.tgu;
                l.busy = false;
                match r {
                    Ok(t) => {
                        l.login = Some(t);
                        l.stage = 1;
                    }
                    Err(e) => l.error = e,
                }
            },
        );
    }

    pub fn tgu_sign_in(&mut self) {
        let id = self.tgu_cfg_id();
        let l = &mut self.ann_st.tgu;
        let Some(token) = l.login.take() else { l.stage = 0; return };
        let code = l.code.clone();
        l.busy = true;
        l.error.clear();
        self.spawn(
            move || {
                let r = sign_in(id, &token, &code);
                (token, r)
            },
            |app, (token, r)| match r {
                Ok(SignIn::Done(name)) => app.tgu_done(name),
                Ok(SignIn::Password(t, hint)) => {
                    let l = &mut app.ann_st.tgu;
                    l.busy = false;
                    l.pw = Some(t);
                    l.hint = hint;
                    l.stage = 2;
                }
                Err(e) => {
                    let l = &mut app.ann_st.tgu;
                    l.busy = false;
                    l.login = Some(token);
                    l.error = e;
                }
            },
        );
    }

    pub fn tgu_password(&mut self) {
        let id = self.tgu_cfg_id();
        let l = &mut self.ann_st.tgu;
        let Some(t) = l.pw.take() else { l.stage = 0; return };
        let pass = std::mem::take(&mut l.password);
        l.busy = true;
        l.error.clear();
        self.spawn(
            move || check_password(id, t, &pass),
            |app, r| match r {
                Ok(name) => app.tgu_done(name),
                Err((e, t)) => {
                    let l = &mut app.ann_st.tgu;
                    l.busy = false;
                    l.error = e;
                    if t.is_some() {
                        l.pw = t;
                    } else {
                        l.stage = 0;
                    }
                }
            },
        );
    }

    pub fn tgu_cancel(&mut self) {
        self.ann_st.tgu = LoginUi { api_id: self.ann_st.tgu.api_id.clone(), api_hash: self.ann_st.tgu.api_hash.clone(), phone: self.ann_st.tgu.phone.clone(), ..Default::default() };
    }

    pub fn tgu_logout(&mut self) {
        let id = self.tgu_cfg_id();
        {
            let mut c = self.cfg.lock().unwrap();
            c.set("announce.tgu_name", serde_json::json!(""));
            c.set("announce.tgu_on", serde_json::json!(false));
        }
        self.ann_st.tgu = LoginUi::default();
        self.spawn(move || logout(id), |app, _| app.toast("Вы вышли из аккаунта Telegram"));
    }

    /// Проверить, что вход ещё действует (кнопка «Проверить»).
    pub fn tgu_check(&mut self) {
        let id = self.tgu_cfg_id();
        self.ann_st.tgu.busy = true;
        self.spawn(
            move || whoami(id),
            |app, r| {
                app.ann_st.tgu.busy = false;
                match r {
                    Ok(Some(n)) => {
                        app.cfg.lock().unwrap().set("announce.tgu_name", serde_json::json!(n));
                        app.toast(format!("Вход действует: {n}"));
                    }
                    Ok(None) => {
                        app.cfg.lock().unwrap().set("announce.tgu_name", serde_json::json!(""));
                        app.ann_st.tgu.error = "Вход сброшен — войдите заново".into();
                    }
                    Err(e) => app.ann_st.tgu.error = e,
                }
            },
        );
    }
}

// ------------------------------------------------------------------ публикация

/// Канал по id из Bot API (-100…): ищем в кэше, иначе пролистываем диалоги аккаунта.
async fn peer_ref(c: &Conn, chat_id: i64) -> Result<grammers_session::types::PeerRef, String> {
    let id = PeerId::from_bot_api_dialog_id(chat_id).ok_or("Неверный id канала")?;
    if let Ok(Some(r)) = c.session.peer_ref(id).await {
        return Ok(r);
    }
    let mut it = c.client.iter_dialogs();
    while let Some(_d) = it.next().await.map_err(err)? {
        if let Ok(Some(r)) = c.session.peer_ref(id).await {
            return Ok(r);
        }
    }
    Err("Аккаунт не видит этот канал — вы в нём администратор?".into())
}

fn input(html: &str) -> InputMessage {
    let (text, ents) = html_entities(html);
    InputMessage::new().text(text).fmt_entities(ents).link_preview(false)
}

async fn with_photo(c: &Conn, m: InputMessage, image: Option<&[u8]>) -> Result<InputMessage, String> {
    let Some(img) = image else { return Ok(m) };
    let mut cur = std::io::Cursor::new(img.to_vec());
    let up = c.client.upload_stream(&mut cur, img.len(), "stream.jpg".into()).await.map_err(err)?;
    Ok(m.photo(up))
}

/// Опубликовать, вернуть id сообщения.
pub fn send(api_id: i32, chat_id: i64, html: &str, image: Option<&[u8]>) -> Result<i32, String> {
    let c = conn(api_id)?;
    c.rt.block_on(async {
        let peer = peer_ref(&c, chat_id).await?;
        let m = with_photo(&c, input(html), image).await?;
        let msg = c.client.send_message(peer, m).await.map_err(err)?;
        Ok(msg.id())
    })
}

/// Изменить текст (и картинку, если дана).
pub fn edit(api_id: i32, chat_id: i64, msg_id: i32, html: &str, image: Option<&[u8]>) -> Result<(), String> {
    let c = conn(api_id)?;
    c.rt.block_on(async {
        let peer = peer_ref(&c, chat_id).await?;
        let m = with_photo(&c, input(html), image).await?;
        match c.client.edit_message(peer, msg_id, m).await {
            Err(e) if e.to_string().contains("MESSAGE_NOT_MODIFIED") => Ok(()),
            r => r.map_err(err),
        }
    })
}

pub fn delete(api_id: i32, chat_id: i64, msg_id: i32) -> Result<(), String> {
    let c = conn(api_id)?;
    c.rt.block_on(async {
        let peer = peer_ref(&c, chat_id).await?;
        c.client.delete_messages(peer, &[msg_id]).await.map(|_| ()).map_err(err)
    })
}

// ------------------------------------------------------------------ HTML (как у Bot API) → текст + entities

fn utf16_len(s: &str) -> i32 {
    s.encode_utf16().count() as i32
}

fn unescape_into(out: &mut String, s: &str) {
    out.push_str(&s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&"));
}

fn attr(tag: &str, name: &str) -> String {
    let Some(i) = tag.find(&format!("{name}=")) else { return String::new() };
    let rest = &tag[i + name.len() + 1..];
    let (q, rest) = match rest.chars().next() {
        Some(q @ ('"' | '\'')) => (Some(q), &rest[1..]),
        _ => (None, rest),
    };
    let end = match q {
        Some(q) => rest.find(q).unwrap_or(rest.len()),
        None => rest.find([' ', '>']).unwrap_or(rest.len()),
    };
    let mut v = String::new();
    unescape_into(&mut v, &rest[..end]);
    v
}

/// Поддерживаются b/strong, i/em, u/ins, s/strike/del, code, pre, a href, tg-emoji, tg-spoiler, blockquote.
pub fn html_entities(html: &str) -> (String, Vec<tl::enums::MessageEntity>) {
    let mut text = String::new();
    let mut ents = vec![];
    let mut stack: Vec<(String, i32, String)> = vec![]; // тег, начало (UTF-16), атрибут
    let mut rest = html;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            unescape_into(&mut text, rest);
            break;
        };
        unescape_into(&mut text, &rest[..lt]);
        rest = &rest[lt..];
        let Some(gt) = rest.find('>') else {
            unescape_into(&mut text, rest);
            break;
        };
        let tag = &rest[1..gt];
        rest = &rest[gt + 1..];
        let pos = utf16_len(&text);
        if let Some(name) = tag.strip_prefix('/') {
            let name = name.trim().to_lowercase();
            if let Some(k) = stack.iter().rposition(|(n, _, _)| *n == name) {
                let (n, start, a) = stack.remove(k);
                let (offset, length) = (start, pos - start);
                if length <= 0 {
                    continue;
                }
                use tl::types as t;
                let e: Option<tl::enums::MessageEntity> = match n.as_str() {
                    "b" | "strong" => Some(t::MessageEntityBold { offset, length }.into()),
                    "i" | "em" => Some(t::MessageEntityItalic { offset, length }.into()),
                    "u" | "ins" => Some(t::MessageEntityUnderline { offset, length }.into()),
                    "s" | "strike" | "del" => Some(t::MessageEntityStrike { offset, length }.into()),
                    "code" => Some(t::MessageEntityCode { offset, length }.into()),
                    "pre" => Some(t::MessageEntityPre { offset, length, language: String::new() }.into()),
                    "tg-spoiler" => Some(t::MessageEntitySpoiler { offset, length }.into()),
                    "blockquote" => Some(t::MessageEntityBlockquote { collapsed: false, offset, length }.into()),
                    "a" if !a.is_empty() => Some(t::MessageEntityTextUrl { offset, length, url: a }.into()),
                    "tg-emoji" => a.parse::<i64>().ok().map(|document_id| t::MessageEntityCustomEmoji { offset, length, document_id }.into()),
                    _ => None,
                };
                ents.extend(e);
            }
        } else {
            let name: String = tag.split([' ', '\t', '\n']).next().unwrap_or("").to_lowercase();
            let a = match name.as_str() {
                "a" => attr(tag, "href"),
                "tg-emoji" => attr(tag, "emoji-id"),
                _ => String::new(),
            };
            if name == "br" {
                text.push('\n');
            } else {
                stack.push((name, pos, a));
            }
        }
    }
    (text, ents)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_to_entities() {
        let (t, e) = html_entities("<tg-emoji emoji-id=\"42\">🔴</tg-emoji> <b>Lumi&amp;Co</b> в эфире!\n<a href=\"https://t.v/x?a=1&amp;b=2\">Смотреть</a>");
        assert_eq!(t, "🔴 Lumi&Co в эфире!\nСмотреть");
        let dbg = format!("{e:?}");
        assert!(dbg.contains("MessageEntityCustomEmoji { offset: 0, length: 2, document_id: 42 }"), "{dbg}");
        assert!(dbg.contains("MessageEntityBold { offset: 3, length: 7 }"), "{dbg}");
        assert!(dbg.contains("url: \"https://t.v/x?a=1&b=2\""), "{dbg}");
    }
}

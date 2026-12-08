//! Состояние программы и логика: чат, события, озвучка, статистика, фолловеры, вход в Twitch.

use crate::chat::*;
use crate::config::Config;
use crate::tts::{self, Tts};
use crate::twitch::{self, Helix, IrcEvent, IrcMsg};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type Task = Box<dyn FnOnce(&mut App) + Send>;

#[derive(Clone, Default)]
pub struct Stats {
    pub live: bool,
    pub viewers: i64,
    pub started: Option<chrono::DateTime<chrono::Utc>>,
    pub followers: Option<i64>,
}

#[derive(Clone, PartialEq)]
pub enum Panel {
    None,
    Settings(Tab),
    Chatters,
    Info,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Menu,
    Account,
    Tts,
    Donations,
    Overlay,
    Bot,
    Announce,
    Category,
    Filter,
    Window,
}

/// Состояние донатов и оверлея (вынесено, чтобы App не разрастался).
pub struct Alerts {
    pub don_tx: Sender<crate::donations::DonEvent>,
    pub don_rx: Receiver<crate::donations::DonEvent>,
    pub da_stop: Arc<AtomicBool>,
    pub dk_stop: Arc<AtomicBool>,
    pub da_state: (String, String),
    pub dk_state: (String, String),
    pub recent: Option<(String, Result<Vec<crate::donations::Donation>, String>)>,
    pub overlay: crate::overlay::Overlay,
    pub ov_rx: Receiver<crate::overlay::OverlayEvent>,
    pub ov_tx: Sender<crate::overlay::OverlayEvent>,
    pub audio: crate::overlay::AlertAudio,
    pub audio_done: Receiver<String>,
    pub after_alert: std::collections::HashMap<String, String>, // id -> фраза для озвучки после звука
    pub pending_sound: std::collections::HashMap<String, (String, Instant)>, // id -> файл, ждёт показа в OBS
    pub next_alert: Option<crate::overlay::AlertInfo>,
    // формы настроек
    pub test_name: String,
    pub test_amount: String,
    pub test_cur: String,
    pub test_msg: String,
    pub test_src: String,
    pub dk_token_edit: String,
    pub da_client_edit: String,
    pub rule_edit: Option<Value>,
}

#[derive(Clone, Default)]
pub struct CardUser {
    pub login: String,
    pub display: String,
    pub color: egui::Color32,
    pub badges: Vec<Badge>,
    pub text: String,
    pub parts: Vec<Part>,
    pub msg_id: String,
    pub avatar: String,
    pub created: String,
    pub followed: String,
    pub loaded: bool,
    pub voice_menu: bool,
    pub note: String,
    pub pos: egui::Pos2,
}

pub struct Login {
    pub code: String,
    pub url: String,
    pub cancel: Arc<AtomicBool>,
}

pub struct App {
    pub cfg: Arc<Mutex<Config>>,
    pub helix: Helix,
    pub tts: Tts,
    pub ctx: egui::Context,
    tasks_tx: Sender<Task>,
    tasks_rx: Receiver<Task>,
    irc_tx: Option<Sender<String>>,
    irc_rx: Receiver<IrcEvent>,
    irc_events_tx: Sender<IrcEvent>,
    irc_stop: Arc<AtomicBool>,
    pub irc_anon: bool,
    pub feed: VecDeque<Item>,
    /// высота каждого элемента ленты (0 — ещё не измерена): рисуем только видимые
    pub heights: VecDeque<f32>,
    pub badges: BadgeMap,
    pub broadcaster_id: String,
    pub me_color: egui::Color32,
    pub me_display: String,
    pub me_badges: String,
    pub stats: Stats,
    pub input: String,
    pub reply: Option<(String, String, String)>, // id, ник, текст
    pub panel: Panel,
    pub card: Option<CardUser>,
    pub login: Option<Login>,
    pub toast: Option<(String, Instant)>,
    seen_follows: Option<HashSet<String>>,
    last_stats: Instant,
    pub disc_shown: bool,
    pub history: Vec<String>,
    pub hist_i: usize,
    pub scroll_to_bottom: bool,
    pub client_id_edit: String,
    pub channel_edit: String,
    flood_t0: Instant,
    flood_n: u64,
    pub al: Alerts,
    pub bot: crate::bot::BotState,
    pub es_tx: Sender<crate::eventsub::EsEvent>,
    pub es_rx: Receiver<crate::eventsub::EsEvent>,
    pub ann_st: crate::announce::AnnState,
    pub ac: crate::autocat::AutoCat,
    pub filter: crate::chatfilter::Filter,
    pub filter_err_shown: HashSet<String>,
    pub chatters: crate::chatters::Chatters,
    pub info: crate::streaminfo::StreamInfo,
    /// свой канал (Helix /users) и текущий эфир (/streams) — для анонсов
    pub channel_user: Option<Value>,
    pub stream: Option<Value>,
    pub sum_data: Value,
    pub sum_dirty: bool,
    pub sum_saved: Instant,
    slow_tick: Instant,
    pub onb_step: u8,
    pub tour: Option<u8>,
    /// где на экране кнопки (для тура)
    pub ui_rects: std::collections::HashMap<&'static str, egui::Rect>,
    pub emo: crate::emotes::EmoteState,
}

impl App {
    pub fn new(mut cfg: Config, ctx: egui::Context) -> Self {
        let imported = cfg.imported_from.clone();
        crate::overlay::ensure_defaults(&mut cfg);
        let da_client = cfg.str("da.client_id");
        let cfg = Arc::new(Mutex::new(cfg));
        let al = {
            let (don_tx, don_rx) = channel();
            let (ov_tx, ov_rx) = channel();
            let (done_tx, audio_done) = channel();
            let (c1, c2) = (ctx.clone(), ctx.clone());
            Alerts {
                don_tx, don_rx,
                da_stop: Arc::new(AtomicBool::new(false)),
                dk_stop: Arc::new(AtomicBool::new(false)),
                da_state: ("off".into(), String::new()),
                dk_state: ("off".into(), String::new()),
                recent: None,
                overlay: crate::overlay::Overlay::new(cfg.clone(), ov_tx.clone(), move || c1.request_repaint()),
                ov_rx,
                ov_tx,
                audio: crate::overlay::AlertAudio::new(done_tx, move || c2.request_repaint()),
                audio_done,
                after_alert: Default::default(),
                pending_sound: Default::default(),
                next_alert: None,
                test_name: "Тестер".into(),
                test_amount: "100".into(),
                test_cur: "UAH".into(),
                test_msg: "Привет! Это тестовый донат.".into(),
                test_src: "dk".into(),
                dk_token_edit: String::new(),
                da_client_edit: da_client,
                rule_edit: None,
            }
        };
        let wake_ctx = ctx.clone();
        let tts = Tts::new(move || wake_ctx.request_repaint());
        let (tasks_tx, tasks_rx) = channel();
        let (irc_events_tx, irc_rx) = channel();
        let (es_tx, es_rx) = channel();
        let (client_id, channel) = {
            let c = cfg.lock().unwrap();
            (c.str("client_id"), c.str("channel"))
        };
        let mut app = App {
            helix: Helix::new(cfg.clone()),
            cfg,
            tts,
            ctx,
            tasks_tx,
            tasks_rx,
            irc_tx: None,
            irc_rx,
            irc_events_tx,
            irc_stop: Arc::new(AtomicBool::new(false)),
            irc_anon: true,
            feed: VecDeque::new(),
            heights: VecDeque::new(),
            badges: BadgeMap::new(),
            broadcaster_id: String::new(),
            me_color: egui::Color32::from_rgb(0xB7, 0x84, 0xFF),
            me_display: String::new(),
            me_badges: String::new(),
            stats: Stats::default(),
            input: String::new(),
            reply: None,
            panel: Panel::None,
            card: None,
            login: None,
            toast: None,
            seen_follows: None,
            last_stats: Instant::now() - Duration::from_secs(60),
            disc_shown: false,
            history: vec![],
            hist_i: 0,
            scroll_to_bottom: true,
            client_id_edit: client_id,
            channel_edit: channel,
            flood_t0: Instant::now(),
            flood_n: 0,
            al,
            bot: crate::bot::BotState { tab: "commands".into(), ..Default::default() },
            es_tx,
            es_rx,
            ann_st: Default::default(),
            ac: Default::default(),
            filter: Default::default(),
            filter_err_shown: HashSet::new(),
            chatters: Default::default(),
            info: Default::default(),
            channel_user: None,
            stream: None,
            sum_data: Value::Null,
            sum_dirty: false,
            sum_saved: Instant::now(),
            slow_tick: Instant::now(),
            onb_step: 0,
            tour: None,
            ui_rects: Default::default(),
            emo: Default::default(),
        };
        // у тех, кто уже пользовался программой (есть вход), знакомство не показываем
        if app.cfg.lock().unwrap().get("onboarding_done").is_null() {
            let done = app.cfg.lock().unwrap().logged_in();
            app.cfg.lock().unwrap().set("onboarding_done", json!(done));
        }
        app.sum_data = app.cfg.lock().unwrap().get("summary.current").clone();
        app.apply_tts_volume();
        match std::env::var("STREAMCHAT_DEMO").as_deref() {
            Ok("announce") => app.panel = Panel::Settings(Tab::Announce),
            Ok(d) if d.len() == 4 && d.starts_with("ann") => {
                app.panel = Panel::Settings(Tab::Announce);
                app.ann_st.step_init = true;
                app.ann_st.open_step = d[3..].parse().unwrap_or(0);
            }
            Ok("menu") => app.panel = Panel::Settings(Tab::Menu),
            Ok("emotes") => app.emotes_toggle(),
            Ok(d) if d.starts_with("onb") => {
                app.cfg.lock().unwrap().set("onboarding_done", json!(false));
                app.onb_step = d[3..].parse().unwrap_or(0);
            }
            Ok(d) if d.starts_with("tour") => {
                app.cfg.lock().unwrap().set("onboarding_done", json!(true));
                app.tour = Some(d[4..].parse().unwrap_or(0));
            }
            Ok("category") => app.panel = Panel::Settings(Tab::Category),
            Ok("filter") => app.panel = Panel::Settings(Tab::Filter),
            Ok("chatters") => app.panel = Panel::Chatters,
            Ok("info") => {
                app.panel = Panel::Info;
                app.info_open();
                if !app.info.error.is_empty() {
                    // без входа — образец, чтобы посмотреть вид панели
                    app.info.error.clear();
                    app.info.loaded = true;
                    app.info.title = "АМ АМ АМ — общаемся и играем в Dead by Daylight с чатом".into();
                    app.info.game = ("491487".into(), "Dead by Daylight".into(), "https://static-cdn.jtvnw.net/ttv-boxart/491487-52x72.jpg".into());
                    app.info.tags = vec!["Русский".into(), "Украинский".into(), "DBD".into()];
                }
            }
            Ok("filtered") => {
                for t in ["привет всем", "ты п.и.д.о.р", "заходи на casino-bonus.com", "норм стрим"] {
                    let line = format!("@badges=;color=#1E90FF;display-name=Tester;user-id=1;id=x :tester!t@x PRIVMSG #c :{t}");
                    if let Some(m) = twitch::parse_irc(&line) {
                        app.on_irc(m);
                    }
                }
            }
            _ => {}
        }
        if let Some(p) = imported {
            app.system(&format!("Настройки перенесены из Python-версии ({})", p.display()), false);
        }
        app.al.overlay.start();
        let err = app.al.overlay.error.lock().unwrap().clone();
        if !err.is_empty() {
            app.system(&format!("Оверлей OBS: {err}"), true);
        }
        app.start_donations();
        app.start();
        app
    }

    // ---------------------------------------------------------------- фоновые задачи
    /// Выполнить `job` в отдельном потоке, результат применить в GUI-потоке через `done`.
    pub fn spawn<T: Send + 'static>(&self, job: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&mut App, T) + Send + 'static) {
        let tx = self.tasks_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let r = job();
            let _ = tx.send(Box::new(move |app: &mut App| done(app, r)));
            ctx.request_repaint();
        });
    }

    /// Вызывается каждый кадр: применяем результаты фоновых задач и события чата.
    pub fn pump(&mut self) {
        while let Ok(t) = self.tasks_rx.try_recv() {
            t(self);
        }
        while let Ok(ev) = self.irc_rx.try_recv() {
            match ev {
                IrcEvent::Status(s) => {
                    crate::tlog(&format!("irc {s}"));
                    self.on_irc_status(s)
                }
                IrcEvent::Msg(m) => self.on_irc(m),
            }
        }
        while let Ok(e) = self.tts.errors.try_recv() {
            self.system(&e, true);
        }
        self.pump_alerts();
        self.pump_eventsub();
        self.bot_tick();
        // фоновые проверки (статистика эфира, анонсы, итоги) идут и при тихом чате: кадр хотя бы раз в 5 с
        self.ctx.request_repaint_after(Duration::from_secs(if std::env::var("STREAMCHAT_ANNTEST").is_ok() { 1 } else { 5 }));
        if self.slow_tick.elapsed() > Duration::from_secs(1) {
            self.slow_tick = Instant::now();
            self.cfg.lock().unwrap().flush();
            let distinct = self.cfg.lock().unwrap().bool("chat.distinct_colors");
            crate::chat::DISTINCT_COLORS.store(distinct, std::sync::atomic::Ordering::Relaxed);
            self.ann_st.panel_open = matches!(self.panel, Panel::Settings(Tab::Announce));
            if !self.ann_st.panel_open {
                self.ann_st.step_init = false; // в следующий раз снова откроется первый недоделанный шаг
            }
            if std::env::var("STREAMCHAT_ANNTEST").is_ok() {
                let t = self.flood_t0.elapsed().as_secs_f32();
                self.ann_selftest(t);
            }
            self.ann_tick();
            self.autocat_tick();
            self.sum_tick();
        }
        // STREAMCHAT_FLOOD=N — N тестовых сообщений в секунду (замер нагрузки)
        if let Some(n) = std::env::var("STREAMCHAT_FLOOD").ok().and_then(|v| v.parse::<u32>().ok()) {
            let due = (self.flood_t0.elapsed().as_secs_f32() * n as f32) as u64;
            let words = ["привет", "как", "дела", "ахаха", "хорошая", "игра", "давай", "ещё", "раз", "норм", "катка", "вау", "круто", "Kappa"];
            while self.flood_n < due {
                self.flood_n += 1;
                let k = self.flood_n as usize;
                let text: Vec<&str> = (0..(3 + k % 12)).map(|i| words[(k * 7 + i * 3) % words.len()]).collect();
                let text = text.join(" ");
                let em = text.find("Kappa").map(|i| format!("25:{}-{}", text[..i].chars().count(), text[..i].chars().count() + 4)).unwrap_or_default();
                let nick = ["haze1ppp", "kitik1203", "snowyhill6699", "modguy", "vasya"][k % 5];
                let line = format!("@badges=subscriber/3;color=#1E90FF;display-name={nick};emotes={em};id=f{k} :{nick}!x@x PRIVMSG #c :{text}");
                if let Some(m) = twitch::parse_irc(&line) {
                    self.on_irc(m);
                }
            }
            self.ctx.request_repaint_after(Duration::from_secs_f32(1.0 / n.max(1) as f32));
            // STREAMCHAT_PANELFLIP=1 — с 6-й по 9-ю секунду открыты длинные настройки озвучки (проверка, что лента остаётся внизу)
            if std::env::var("STREAMCHAT_PANELFLIP").is_ok() {
                let t = self.flood_t0.elapsed().as_secs_f32();
                let want = if (6.0..9.0).contains(&t) { Panel::Settings(Tab::Tts) } else { Panel::None };
                if self.panel != want {
                    self.panel = want;
                }
            }
        }
        // STREAMCHAT_DEMO=1 — образцы сообщений для проверки отрисовки (когда в чате тихо)
        if !self.badges.is_empty() && std::env::var("STREAMCHAT_DEMO").is_ok() && !self.feed.iter().any(|i| matches!(i, Item::Event(_))) {
            for line in [
                "@badges=broadcaster/1,subscriber/0;color=#B044FF;display-name=lumi_naaa;emotes=;id=d1;first-msg=0 :lumi_naaa!lumi_naaa@x PRIVMSG #lumi_naaa :Всем привет! Как дела? https://t.me/Lumi_HA",
                "@badges=subscriber/3,premium/1;color=#FF4500;display-name=Haze1ppp;emotes=25:24-28;id=d2;first-msg=0 :haze1ppp!h@x PRIVMSG #lumi_naaa :никогда не любил балики Kappa",
                "@badges=;color=;display-name=Snowyhill6699;emotes=;id=d3;first-msg=1 :snowyhill6699!s@x PRIVMSG #lumi_naaa :Привет, я тут впервые!",
                "@badges=moderator/1;color=#1E90FF;display-name=kitik1203;emotes=;id=d4;reply-parent-display-name=Haze1ppp;reply-parent-msg-body=никогда\\sне\\sлюбил;reply-parent-user-login=haze1ppp :kitik1203!k@x PRIVMSG #lumi_naaa :@Haze1ppp а я люблю @lumi_naaa",
                "@badges=subscriber/0;color=#20C25A;display-name=Vasya;login=vasya;msg-id=resub;msg-param-cumulative-months=3;msg-param-sub-plan=1000;emotes= :tmi.twitch.tv USERNOTICE #lumi_naaa :Спасибо за стримы!",
                "@badges=;color=;display-name=FriendStreamer;login=friendstreamer;msg-id=raid;msg-param-viewerCount=12;msg-param-displayName=FriendStreamer :tmi.twitch.tv USERNOTICE #lumi_naaa",
                "@badges=broadcaster/1;color=#B044FF;display-name=lumi_naaa;login=lumi_naaa;msg-id=announcement;msg-param-color=PRIMARY;emotes= :tmi.twitch.tv USERNOTICE #lumi_naaa :Подписывайся на мой ТГ! https://t.me/Lumi_HA",
                "@badges=;bits=100;color=#FF7F50;display-name=Bitsy;emotes=;id=d5 :bitsy!b@x PRIVMSG #lumi_naaa :Cheer100 держи битсы",
            ] {
                if let Some(m) = twitch::parse_irc(line) {
                    self.on_irc(m);
                }
            }
            match std::env::var("STREAMCHAT_DEMO").as_deref() {
                Ok("card") => {
                    if let Some(Item::Chat(l)) = self.feed.iter().find(|i| matches!(i, Item::Chat(c) if c.login == "haze1ppp")).cloned() {
                        self.open_card(CardUser {
                            login: l.login, display: l.display, color: l.color, badges: l.badges, text: l.text, parts: l.parts,
                            msg_id: l.id, pos: egui::pos2(10.0, 150.0), ..Default::default()
                        });
                    }
                }
                Ok("tts") => self.panel = Panel::Settings(Tab::Tts),
                Ok("donations") => self.panel = Panel::Settings(Tab::Donations),
                Ok("overlay") => self.panel = Panel::Settings(Tab::Overlay),
                Ok("bot") => self.panel = Panel::Settings(Tab::Bot),
                Ok("botedit") => {
                    self.panel = Panel::Settings(Tab::Bot);
                    let ahk = r"C:\Program Files\AutoHotkey\v2\AutoHotkey64.exe";
                    self.bot.edit = Some(("timers".into(), json!({"name": "Таймер", "reply": "", "interval": 30, "min_msgs": 5, "live_only": true,
                        "run": [{"exe": ahk, "args": ""}, {"exe": ahk, "args": ""}, {"exe": ahk, "args": ""}]})));
                }
                Ok("announce") => self.panel = Panel::Settings(Tab::Announce),
                Ok("account") => self.panel = Panel::Settings(Tab::Account),
                _ => {}
            }
        }
        if self.broadcaster_id.len() > 0 && self.last_stats.elapsed() > Duration::from_secs(10) {
            self.last_stats = Instant::now();
            self.refresh_stats();
        }
    }

    pub fn panel_name(&self) -> String {
        match &self.panel {
            Panel::Settings(t) => format!("settings/{}", *t as u8),
            Panel::None => "chat".into(),
            Panel::Chatters => "chatters".into(),
            Panel::Info => "info".into(),
            #[allow(unreachable_patterns)]
            _ => "other".into(),
        }
    }

    /// Обновить статистику эфира на следующем кадре (например, после смены категории).
    pub fn last_stats_now(&mut self) {
        self.last_stats = Instant::now() - Duration::from_secs(60);
    }

    pub fn toast(&mut self, t: impl Into<String>) {
        self.toast = Some((t.into(), Instant::now()));
    }

    pub fn system(&mut self, text: &str, error: bool) {
        // STREAMCHAT_SHOWCASE — чистые скриншоты для сайта: без служебных строк
        if std::env::var("STREAMCHAT_SHOWCASE").is_ok() {
            return;
        }
        // токены в ленту не выводим никогда (окно чата видно на стриме)
        let mut t = text.to_string();
        for k in ["access_token", "refresh_token"] {
            let s = self.cfg.lock().unwrap().str(k);
            if s.len() > 6 {
                t = t.replace(&s, "<токен>");
            }
        }
        self.push(Item::System { text: t, error });
    }

    pub fn push(&mut self, item: Item) {
        self.feed.push_back(item);
        self.heights.push_back(0.0);
        let max = self.cfg.lock().unwrap().i64("ui.max_messages").max(50) as usize;
        while self.feed.len() > max {
            self.feed.pop_front();
            self.heights.pop_front();
        }
    }

    pub fn clear_feed(&mut self) {
        self.feed.clear();
        self.heights.clear();
    }

    // ---------------------------------------------------------------- подключение
    pub fn start(&mut self) {
        let (chan, login, token, logged) = {
            let c = self.cfg.lock().unwrap();
            (c.str("channel"), c.str("login"), c.str("access_token"), c.logged_in())
        };
        if chan.is_empty() {
            self.system("Откройте ⚙ Настройки → Аккаунт: укажите канал и войдите в Twitch.", false);
            return;
        }
        self.irc_stop.store(true, Ordering::Relaxed);
        self.irc_stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel::<String>();
        self.irc_tx = Some(tx);
        self.irc_anon = !logged;
        let ctx = self.ctx.clone();
        twitch::spawn_irc(
            chan.clone(), login, {
                let h = self.helix.clone();
                let tries = std::sync::atomic::AtomicUsize::new(0);
                // первый раз — сохранённый токен сразу (без проверки ~0,2 с); при переподключении — с проверкой/обновлением
                move || {
                    if !logged {
                        String::new()
                    } else if tries.fetch_add(1, Ordering::Relaxed) == 0 {
                        h.token()
                    } else {
                        h.fresh_token()
                    }
                }
            }, rx, self.irc_events_tx.clone(),
            self.irc_stop.clone(), move || ctx.request_repaint(),
        );
        if logged {
            self.load_channel(chan);
        }
    }

    pub fn reconnect(&mut self) {
        self.irc_stop.store(true, Ordering::Relaxed);
        if let Some(s) = self.bot.es_stop.take() {
            s.store(true, Ordering::Relaxed);
        }
        self.broadcaster_id.clear();
        self.badges.clear();
        self.stats = Stats::default();
        self.seen_follows = None;
        self.start();
    }

    /// Значки и канал из прошлого запуска — чтобы чат сразу был со значками, не дожидаясь Twitch.
    fn channel_cache_path(channel: &str) -> std::path::PathBuf {
        crate::config::cache_dir("").join(format!("channel_{}.json", channel.to_lowercase()))
    }

    fn channel_ready(&mut self, u: Value, map: BadgeMap) {
        let first = self.broadcaster_id.is_empty();
        self.broadcaster_id = u["id"].as_str().unwrap_or("").into();
        let own = self.cfg.lock().unwrap().str("user_id");
        self.channel_user = if own.is_empty() || own == self.broadcaster_id { Some(u) } else { None };
        if !map.is_empty() {
            self.badges = map;
        }
        if first && !self.broadcaster_id.is_empty() {
            self.start_eventsub();
            let bid = self.broadcaster_id.clone();
            self.autocat_start(&bid);
            // список смайлов — заранее, чтобы смайлы в своих сообщениях сразу рисовались картинками
            if self.cfg.lock().unwrap().logged_in() {
                self.emotes_load();
            }
            self.last_stats = Instant::now() - Duration::from_secs(60);
        }
    }

    fn load_channel(&mut self, channel: String) {
        let cache = Self::channel_cache_path(&channel);
        if let Some(v) = std::fs::read_to_string(&cache).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            let map: BadgeMap = v["badges"].as_object().map(|o| o.iter().map(|(k, b)| (k.clone(), Badge {
                url: b[0].as_str().unwrap_or("").into(),
                title: b[1].as_str().unwrap_or("").into(),
            })).collect()).unwrap_or_default();
            if v["user"]["id"].is_string() {
                crate::tlog("channel from cache");
                self.channel_ready(v["user"].clone(), map);
            }
        }
        let h = self.helix.clone();
        self.spawn(
            move || -> twitch::TResult<(Value, BadgeMap)> {
                let u = h.user(&channel)?;
                let bid = u["id"].as_str().unwrap_or("").to_string();
                // глобальные значки и значки канала — одновременно
                let (g, c) = std::thread::scope(|s| {
                    let g = s.spawn(|| h.get("/chat/badges/global", &[]));
                    let c = s.spawn(|| h.get("/chat/badges", &[("broadcaster_id", &bid)]));
                    (g.join().ok().and_then(|r| r.ok()), c.join().ok().and_then(|r| r.ok()))
                });
                let mut map = BadgeMap::new();
                for v in [g, c].into_iter().flatten() {
                    for set in v["data"].as_array().cloned().unwrap_or_default() {
                        for ver in set["versions"].as_array().cloned().unwrap_or_default() {
                            map.insert(
                                format!("{}/{}", set["set_id"].as_str().unwrap_or(""), ver["id"].as_str().unwrap_or("")),
                                Badge { url: ver["image_url_2x"].as_str().unwrap_or("").into(), title: ver["title"].as_str().unwrap_or("").into() },
                            );
                        }
                    }
                }
                if !map.is_empty() {
                    let b: serde_json::Map<String, Value> = map.iter().map(|(k, b)| (k.clone(), json!([b.url, b.title]))).collect();
                    let _ = std::fs::write(&cache, json!({"user": u, "badges": b}).to_string());
                }
                Ok((u, map))
            },
            |app, r| match r {
                Ok((u, map)) => app.channel_ready(u, map),
                Err(e) => app.system(&format!("Канал: {e}"), true),
            },
        );
    }

    fn refresh_stats(&mut self) {
        let h = self.helix.clone();
        let bid = self.broadcaster_id.clone();
        self.spawn(
            move || {
                let s = h.get("/streams", &[("user_id", &bid)]).ok().and_then(|v| v["data"].get(0).cloned());
                let f = h.get("/channels/followers", &[("broadcaster_id", &bid), ("first", "20")]).ok();
                (bid, s, f)
            },
            |app, (bid, s, f)| {
                if bid != app.broadcaster_id {
                    return;
                }
                app.stats.live = s.is_some();
                app.stream = s.clone();
                if app.channel_user.is_some() {
                    // анонсы и итоги — только для своего канала
                    app.sum_on_stream(s.as_ref());
                    app.ann_on_stream(s.clone());
                }
                app.stats.viewers = s.as_ref().and_then(|s| s["viewer_count"].as_i64()).unwrap_or(0);
                app.stats.started = s.as_ref().and_then(|s| s["started_at"].as_str()).and_then(|t| t.parse().ok());
                if let Some(f) = f {
                    app.stats.followers = f["total"].as_i64();
                    app.check_follows(&f);
                }
            },
        );
    }

    fn check_follows(&mut self, f: &Value) {
        let list = f["data"].as_array().cloned().unwrap_or_default();
        let ids: HashSet<String> = list.iter().filter_map(|x| x["user_id"].as_str().map(String::from)).collect();
        let Some(seen) = self.seen_follows.as_mut() else {
            self.seen_follows = Some(ids);
            return;
        };
        let mut new = vec![];
        for x in list.iter().rev() {
            let id = x["user_id"].as_str().unwrap_or("").to_string();
            if !seen.contains(&id) {
                seen.insert(id);
                new.push(x.clone());
            }
        }
        for x in new {
            let name = x["user_name"].as_str().unwrap_or("").to_string();
            let login = x["user_login"].as_str().unwrap_or("").to_string();
            self.sum_follow();
            self.al.next_alert = self.al.overlay.alert("follow", &name, "— новый фолловер!", "", 0.0, "", false);
            self.add_event("Новый фолловер", '\u{EB51}', hex_color("#e8336d").unwrap(), &name, &login, "", "отслеживает канал", "", vec![], false, None);
        }
    }

    fn on_irc_status(&mut self, s: &str) {
        let ch = self.cfg.lock().unwrap().str("channel");
        match s {
            "joined" | "joined_anon" => {
                self.disc_shown = false;
                let mode = if s == "joined_anon" { " (только чтение — войдите в Twitch, чтобы писать)" } else { "" };
                self.system(&format!("Подключено к чату {ch}{mode}"), false);
            }
            "disconnected" if !self.disc_shown => {
                self.disc_shown = true;
                self.system("Соединение с чатом потеряно, переподключаюсь…", true);
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------------- события чата
    pub fn on_irc_pub(&mut self, m: IrcMsg) {
        self.on_irc(m)
    }

    fn on_irc(&mut self, m: IrcMsg) {
        match m.command.as_str() {
            "PRIVMSG" => self.on_message(m),
            "USERNOTICE" => self.on_usernotice(m),
            "NOTICE" => self.system(&m.text, false),
            "USERSTATE" | "GLOBALUSERSTATE" => {
                if !m.tag("display-name").is_empty() {
                    self.me_display = m.tag("display-name").into();
                }
                let login = self.cfg.lock().unwrap().str("login");
                self.me_color = name_color(&login, m.tag("color"));
                if m.command == "USERSTATE" {
                    self.me_badges = m.tag("badges").into();
                }
            }
            "CLEARMSG" => {
                let id = m.tag("target-msg-id").to_string();
                for it in self.feed.iter_mut() {
                    if let Item::Chat(c) = it {
                        if c.id == id {
                            c.deleted = true;
                        }
                    }
                }
            }
            "CLEARCHAT" => {
                if m.text.is_empty() {
                    self.system("Чат очищен модератором", false);
                } else {
                    let who = m.text.to_lowercase();
                    for it in self.feed.iter_mut() {
                        if let Item::Chat(c) = it {
                            if c.login == who {
                                c.deleted = true;
                            }
                        }
                    }
                    let dur = m.tag("ban-duration");
                    self.system(&if dur.is_empty() { format!("{} забанен", m.text) } else { format!("{} в таймауте на {dur} сек.", m.text) }, false);
                }
            }
            _ => {}
        }
    }

    fn on_message(&mut self, m: IrcMsg) {
        let (me, read_names) = {
            let c = self.cfg.lock().unwrap();
            (c.str("login").to_lowercase(), c.bool("tts.read_names"))
        };
        let mut text = m.text.clone();
        let mut action = false;
        if let Some(t) = text.strip_prefix("\u{1}ACTION ").and_then(|t| t.strip_suffix('\u{1}')) {
            text = t.to_string();
            action = true;
        }
        let display = if m.tag("display-name").is_empty() { m.nick.clone() } else { m.tag("display-name").to_string() };
        let color = name_color(&m.nick, m.tag("color"));
        if !m.tag("bits").is_empty() {
            let n: i64 = m.tag("bits").parse().unwrap_or(0);
            // «Cheer100», «BibleThump50» и т.п. — убираем, сумма уже на плашке
            let is_cheer = |w: &str| {
                let d = w.trim_start_matches(|c: char| c.is_ascii_alphabetic());
                d.len() < w.len() && !d.is_empty() && d.chars().all(|c| c.is_ascii_digit())
            };
            let clean: String = text.split_whitespace().filter(|w| !is_cheer(w)).collect::<Vec<_>>().join(" ");
            let parts = if clean != text { vec![Part::Text(clean)] } else { split_emotes(&text, m.tag("emotes")) };
            let spoken = format!("{display} отправляет {n} {}", plural(n, "бит", "бита", "битов"));
            let line = format!("— {n} {}!", plural(n, "бит", "бита", "битов"));
            self.sum_bits(n);
            self.al.next_alert = self.al.overlay.alert("bits", &display, &line, &text_without_emotes(&parts), 0.0, "", false);
            self.add_event("Битсы", '\u{E945}', hex_color("#f0923a").unwrap(), &display, &m.nick, m.tag("color"), "",
                &format!("{n} {}", plural(n, "бит", "бита", "битов")), parts, true, Some(spoken));
            return;
        }
        // ответ: Twitch дописывает "@ник " в начало — убираем
        let reply_to = if m.tag("reply-parent-display-name").is_empty() { None } else {
            Some((m.tag("reply-parent-display-name").to_string(), m.tag("reply-parent-msg-body").to_string()))
        };
        let mut emotes = m.tag("emotes").to_string();
        if reply_to.is_some() && text.starts_with('@') {
            if let Some((first, rest)) = text.split_once(' ') {
                if first[1..].eq_ignore_ascii_case(m.tag("reply-parent-user-login")) {
                    let shift = first.chars().count() + 1;
                    emotes = shift_emotes(&emotes, shift);
                    text = rest.to_string();
                }
            }
        }
        if !m.tag("custom-reward-id").is_empty() && self.eventsub_on() {
            return; // награда с текстом — карточкой из EventSub
        }
        if m.nick != me {
            if let Some((kind, what)) = self.filter_check(&text, m.tag("badges")) {
                let (uid, mid, ctag) = (m.tag("user-id").to_string(), m.tag("id").to_string(), m.tag("color").to_string());
                return self.on_filtered(&m.nick, &display, &ctag, &uid, &mid, &text, kind, &what);
            }
        }
        let parts = split_emotes(&text, &emotes);
        let mention = !me.is_empty() && m.nick != me
            && (text.to_lowercase().contains(&format!("@{me}")) || m.tag("reply-parent-user-login") == me);
        let note = self.cfg.lock().unwrap().str(&format!("notes.{}", m.nick));
        let line = ChatLine {
            id: m.tag("id").into(),
            login: m.nick.clone(),
            display: display.clone(),
            color,
            badges: badges_from_tag(m.tag("badges"), &self.badges),
            text: text.clone(),
            parts: parts.clone(),
            action,
            first: m.tag("first-msg") == "1",
            mention,
            highlight: m.tag("msg-id") == "highlighted-message",
            reply_to,
            deleted: false,
            time: chrono::Local::now().format("%H:%M").to_string(),
            note,
        };
        let first = line.first;
        self.push(Item::Chat(line));
        if m.nick != me {
            self.sum_chat(&display, first);
        }
        if !(m.nick == me && self.cfg.lock().unwrap().bool("tts.skip_self")) {
            self.say_chat(&m.nick, &display, &text, &parts, read_names, false);
        }
        let badges = m.tag("badges").to_string();
        self.bot_on_chat(&m.nick, &display, &text, &badges, m.nick == me);
    }

    pub fn say_chat(&mut self, login: &str, display: &str, text: &str, parts: &[Part], read_names: bool, force: bool) {
        let c = self.cfg.lock().unwrap();
        if !force {
            if !c.bool("tts.enabled") {
                return;
            }
            let muted = c.get("tts.muted_users").as_array().cloned().unwrap_or_default();
            if muted.iter().any(|u| u.as_str().map(|s| s.eq_ignore_ascii_case(login)).unwrap_or(false)) {
                return;
            }
            if c.bool("tts.skip_commands") && text.trim_start().starts_with('!') {
                return;
            }
        }
        let body = if c.bool("tts.skip_emotes") { text_without_emotes(parts) } else { text.to_string() };
        let body = tts::clean(&body, c.bool("tts.skip_links"), c.i64("tts.max_len").max(20) as usize);
        if body.trim().is_empty() {
            return;
        }
        let user_voice = c.str(&format!("tts.user_voices.{}", login.to_lowercase()));
        let voice = if !user_voice.is_empty() && !user_voice.starts_with("HKEY") { user_voice } else { c.str("tts.voice") };
        let rate = c.i64("tts.rate");
        drop(c);
        let phrase = if read_names { format!("{display}: {body}") } else { body };
        self.tts.say(&phrase, &voice, rate);
    }

    pub fn say_event(&mut self, phrase: &str) {
        let alert = self.al.next_alert.take();
        let c = self.cfg.lock().unwrap();
        if !c.bool("tts.enabled") || !c.bool("tts.read_events") {
            return;
        }
        drop(c);
        self.speak_after(alert, &tts::clean(phrase, true, 300), false);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_event(&mut self, label: &str, glyph: char, accent: egui::Color32, display: &str, login: &str, color_tag: &str,
                     action: &str, pill: &str, parts: Vec<Part>, block: bool, spoken: Option<String>) {
        let text = text_without_emotes(&parts);
        let card = EventCard {
            label: label.into(), glyph, accent, display: display.into(), login: login.into(),
            color: name_color(login, color_tag), action: action.into(), pill: pill.into(), parts, block, logo: String::new(),
        };
        self.push(Item::Event(card));
        let mut phrase = spoken.unwrap_or_else(|| format!("{display} {action}"));
        if !text.is_empty() {
            phrase = format!("{phrase}. {text}");
        }
        self.say_event(&phrase);
    }

    fn on_usernotice(&mut self, m: IrcMsg) {
        let kind = m.tag("msg-id").to_string();
        let p = |k: &str| m.tag(&format!("msg-param-{k}")).to_string();
        let display = if m.tag("display-name").is_empty() { m.tag("login").to_string() } else { m.tag("display-name").to_string() };
        let login = m.tag("login").to_string();
        let ctag = m.tag("color").to_string();
        let parts = split_emotes(&m.text, m.tag("emotes"));
        let tier = match p("sub-plan").as_str() { "Prime" => "Prime", "1000" => "Тир 1", "2000" => "Тир 2", "3000" => "Тир 3", _ => "" }.to_string();
        let purple = hex_color("#9146ff").unwrap();
        let pink = hex_color("#e8336d").unwrap();
        self.al.next_alert = match kind.as_str() {
            "sub" => self.al.overlay.alert("sub", &display, "— подписка!", &m.text, 0.0, "", false),
            "resub" => self.al.overlay.alert("sub", &display, "— продлевает подписку!", &m.text, 0.0, "", false),
            "subgift" => self.al.overlay.alert("sub", &display, &format!("— дарит подписку {}!", p("recipient-display-name")), "", 0.0, "", false),
            "raid" => {
                let who = if p("displayName").is_empty() { display.clone() } else { p("displayName") };
                self.al.overlay.alert("raid", &who, &format!("— рейд, {} зрителей!", p("viewerCount")), "", 0.0, "", false)
            }
            _ => None,
        };
        match kind.as_str() {
            "sub" | "resub" => self.sum_sub(false),
            "subgift" => self.sum_sub(true),
            "raid" => {
                let who = if p("displayName").is_empty() { display.clone() } else { p("displayName") };
                self.sum_raid(&who, p("viewerCount").parse().unwrap_or(0));
            }
            _ => {}
        }
        match kind.as_str() {
            "sub" => self.add_event("Новая подписка", '\u{E734}', purple, &display, &login, &ctag, "оформляет подписку", &tier, parts, false, None),
            "resub" => {
                let n: i64 = p("cumulative-months").parse().unwrap_or(0);
                let pill = if n > 0 { format!("{n} {}", plural(n, "месяц", "месяца", "месяцев")) } else { tier };
                self.add_event("Продление", '\u{E734}', purple, &display, &login, &ctag, "продлевает подписку", &pill, parts, false, None)
            }
            "subgift" => {
                let to = p("recipient-display-name");
                self.add_event("Подарок", '\u{E88C}', pink, &display, &login, &ctag, &format!("дарит подписку {to}"), &tier, parts, false, None)
            }
            "submysterygift" => {
                let n: i64 = p("mass-gift-count").parse().unwrap_or(1);
                self.add_event("Подарки", '\u{E88C}', pink, &display, &login, &ctag, "дарит подписки чату",
                    &format!("{n} {}", plural(n, "подписка", "подписки", "подписок")), parts, false, None)
            }
            "raid" => {
                let n: i64 = p("viewerCount").parse().unwrap_or(0);
                let who = if p("displayName").is_empty() { display.clone() } else { p("displayName") };
                self.add_event("Рейд", '\u{E7C3}', hex_color("#26b5c9").unwrap(), &who, &login, &ctag, "заходит с рейдом",
                    &format!("{n} {}", plural(n, "зритель", "зрителя", "зрителей")), parts, false, None)
            }
            "announcement" => {
                let accent = match p("color").as_str() {
                    "BLUE" => "#2f9bf0", "GREEN" => "#3fb950", "ORANGE" => "#f59a14", "PURPLE" => "#8b5cf6", _ => "#9146ff",
                };
                let mine = login.eq_ignore_ascii_case(&self.cfg.lock().unwrap().str("login")) && self.cfg.lock().unwrap().bool("tts.skip_self");
                let card = EventCard {
                    label: "Объявление".into(), glyph: '\u{E789}', accent: hex_color(accent).unwrap(), display: display.clone(),
                    login: login.clone(), color: name_color(&login, &ctag), action: String::new(), pill: String::new(),
                    parts, block: true, logo: String::new(),
                };
                self.push(Item::Event(card));
                if !mine {
                    self.say_event(&format!("Объявление от {display}. {}", m.text));
                }
            }
            _ => {
                let title = if m.tag("system-msg").is_empty() { kind.clone() } else { m.tag("system-msg").to_string() };
                self.add_event("Событие", '\u{E7E7}', purple, &title, "", "", "", "", parts, false, Some(title.clone()));
            }
        }
    }

    // ---------------------------------------------------------------- отправка
    pub fn send(&mut self) {
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.history.push(text.clone());
        self.hist_i = self.history.len();
        self.input.clear();
        let reply = self.reply.take();
        if let Some(cmd) = text.strip_prefix('/') {
            self.command(cmd);
            return;
        }
        if self.irc_anon {
            self.system("Чтобы писать в чат, войдите в Twitch (⚙ → Аккаунт).", true);
            return;
        }
        let ch = self.cfg.lock().unwrap().str("channel");
        let line = match &reply {
            Some((id, _, _)) => format!("@reply-parent-msg-id={id} PRIVMSG #{ch} :{text}"),
            None => format!("PRIVMSG #{ch} :{text}"),
        };
        if let Some(tx) = &self.irc_tx {
            let _ = tx.send(line);
        }
        // Twitch не присылает своё сообщение обратно — рисуем сами
        let login = self.cfg.lock().unwrap().str("login");
        let display = if self.me_display.is_empty() { login.clone() } else { self.me_display.clone() };
        self.push(Item::Chat(ChatLine {
            id: String::new(), login: login.clone(), display, color: self.me_color,
            badges: badges_from_tag(&self.me_badges, &self.badges), parts: split_emotes(&text, &self.local_emote_tag(&text)), text,
            action: false, first: false, mention: false, highlight: false,
            reply_to: reply.map(|(_, n, t)| (n, t)), deleted: false, time: chrono::Local::now().format("%H:%M").to_string(),
            note: String::new(),
        }));
        self.scroll_to_bottom = true;
        // свои команды тоже срабатывают (ответ бота уйдёт после вашего сообщения)
        let (me, disp, t) = (self.cfg.lock().unwrap().str("login"), self.me_display.clone(), self.history.last().cloned().unwrap_or_default());
        let disp = if disp.is_empty() { me.clone() } else { disp };
        self.bot_on_chat(&me, &disp, &t, "broadcaster/1", true);
    }

    /// Сообщение от бота (ответ команды, таймер, действие на награду).
    pub fn bot_say(&mut self, text: &str) {
        if self.irc_anon {
            return self.system("Бот не может писать в чат: войдите в Twitch.", true);
        }
        let ch = self.cfg.lock().unwrap().str("channel");
        if let Some(tx) = &self.irc_tx {
            let _ = tx.send(format!("PRIVMSG #{ch} :{text}"));
        }
        let login = self.cfg.lock().unwrap().str("login");
        let display = if self.me_display.is_empty() { login.clone() } else { self.me_display.clone() };
        self.push(Item::Chat(ChatLine {
            id: String::new(), login, display, color: self.me_color, badges: badges_from_tag(&self.me_badges, &self.badges),
            parts: split_emotes(text, &self.local_emote_tag(text)), text: text.to_string(), action: false, first: false, mention: false,
            highlight: false, reply_to: None, deleted: false, time: chrono::Local::now().format("%H:%M").to_string(), note: String::new(),
        }));
    }

    fn command(&mut self, cmd: &str) {
        let (name, args) = cmd.split_once(' ').unwrap_or((cmd, ""));
        let args = args.trim().to_string();
        let name = name.to_lowercase();
        let ch = self.cfg.lock().unwrap().str("channel");
        match name.as_str() {
            "me" if !args.is_empty() => {
                if let Some(tx) = &self.irc_tx {
                    let _ = tx.send(format!("PRIVMSG #{ch} :\u{1}ACTION {args}\u{1}"));
                }
            }
            "ban" | "timeout" | "unban" | "untimeout" => {
                let mut it = args.splitn(3, ' ');
                let nick = it.next().unwrap_or("").to_string();
                if nick.is_empty() {
                    return self.system("Укажите ник", true);
                }
                let secs: Option<i64> = if name == "timeout" { Some(it.next().and_then(|s| s.parse().ok()).unwrap_or(600)) } else { None };
                self.moderate(&name, &nick, secs);
            }
            "clear" => {
                let (h, bid, me) = (self.helix.clone(), self.broadcaster_id.clone(), self.cfg.lock().unwrap().str("user_id"));
                self.spawn(move || h.request("DELETE", "/moderation/chat", &[("broadcaster_id", &bid), ("moderator_id", &me)], None),
                    |app, r| if let Err(e) = r { app.system(&format!("/clear: {e}"), true) });
            }
            "help" | "commands" | "?" => self.system(
                "Команды: /me текст · /ban ник · /timeout ник [сек] · /unban ник · /clear · /announce текст · /shoutout ник · \
                 /raid ник · /unraid · /vip ник · /unvip ник · /mod ник · /unmod ник · /slow [сек] · /slowoff · /followers [мин] · \
                 /followersoff · /subscribers · /subscribersoff · /emoteonly · /emoteonlyoff",
                false,
            ),
            _ => self.helix_command(&name, &args),
        }
    }

    /// Команды модерации/канала через Twitch API (старые IRC-команды Twitch отключил).
    fn helix_command(&mut self, name: &str, args: &str) {
        let (h, bid, me) = (self.helix.clone(), self.broadcaster_id.clone(), self.cfg.lock().unwrap().str("user_id"));
        if bid.is_empty() || me.is_empty() {
            return self.system("Войдите в Twitch (⚙ → Аккаунт), чтобы пользоваться командами.", true);
        }
        let nick = args.split_whitespace().next().unwrap_or("").trim_start_matches('@').to_string();
        let needs_nick = matches!(name, "shoutout" | "so" | "raid" | "vip" | "unvip" | "mod" | "unmod");
        if needs_nick && nick.is_empty() {
            return self.system(&format!("/{name}: укажите ник"), true);
        }
        let num = args.split_whitespace().next().and_then(|s| s.parse::<i64>().ok());
        let settings = |v: Value| -> Option<Value> { Some(v) };
        let chat_settings = match name {
            "slow" => settings(json!({"slow_mode": true, "slow_mode_wait_time": num.unwrap_or(30).clamp(3, 120)})),
            "slowoff" => settings(json!({"slow_mode": false})),
            "followers" => settings(json!({"follower_mode": true, "follower_mode_duration": num.unwrap_or(0).clamp(0, 129600)})),
            "followersoff" => settings(json!({"follower_mode": false})),
            "subscribers" => settings(json!({"subscriber_mode": true})),
            "subscribersoff" => settings(json!({"subscriber_mode": false})),
            "emoteonly" => settings(json!({"emote_mode": true})),
            "emoteonlyoff" => settings(json!({"emote_mode": false})),
            "uniquechat" => settings(json!({"unique_chat_mode": true})),
            "uniquechatoff" => settings(json!({"unique_chat_mode": false})),
            _ => None,
        };
        let name = name.to_string();
        let args = args.to_string();
        let known = chat_settings.is_some()
            || matches!(name.as_str(), "announce" | "shoutout" | "so" | "raid" | "unraid" | "vip" | "unvip" | "mod" | "unmod");
        if !known {
            return self.system(&format!("Неизвестная команда /{name}. Список: /help"), true);
        }
        if name == "announce" && args.is_empty() {
            return self.system("/announce: напишите текст объявления", true);
        }
        self.spawn(
            move || -> twitch::TResult<String> {
                let uid = || -> twitch::TResult<String> { Ok(h.user(&nick)?["id"].as_str().unwrap_or("").to_string()) };
                let b = bid.as_str();
                let m = me.as_str();
                if let Some(body) = chat_settings {
                    h.request("PATCH", "/chat/settings", &[("broadcaster_id", b), ("moderator_id", m)], Some(&body))?;
                    return Ok("Настройки чата изменены".into());
                }
                match name.as_str() {
                    "announce" => {
                        h.request("POST", "/chat/announcements", &[("broadcaster_id", b), ("moderator_id", m)], Some(&json!({"message": args})))?;
                        Ok(String::new())
                    }
                    "shoutout" | "so" => {
                        let to = uid()?;
                        h.request("POST", "/chat/shoutouts", &[("from_broadcaster_id", b), ("to_broadcaster_id", &to), ("moderator_id", m)], None)?;
                        Ok(format!("Шаутаут для {nick} отправлен"))
                    }
                    "raid" => {
                        let to = uid()?;
                        h.request("POST", "/raids", &[("from_broadcaster_id", b), ("to_broadcaster_id", &to)], None)?;
                        Ok(format!("Рейд на {nick} начинается — подтвердите на Twitch или подождите ~90 с"))
                    }
                    "unraid" => {
                        h.request("DELETE", "/raids", &[("broadcaster_id", b)], None)?;
                        Ok("Рейд отменён".into())
                    }
                    "vip" | "unvip" => {
                        let u = uid()?;
                        h.request(if name == "vip" { "POST" } else { "DELETE" }, "/channels/vips", &[("broadcaster_id", b), ("user_id", &u)], None)?;
                        Ok(format!("{nick}: {}", if name == "vip" { "теперь VIP" } else { "VIP снят" }))
                    }
                    _ => {
                        let u = uid()?;
                        h.request(if name == "mod" { "POST" } else { "DELETE" }, "/moderation/moderators", &[("broadcaster_id", b), ("user_id", &u)], None)?;
                        Ok(format!("{nick}: {}", if name == "mod" { "теперь модератор" } else { "больше не модератор" }))
                    }
                }
            },
            |app, r| match r {
                Ok(t) if !t.is_empty() => app.system(&t, false),
                Ok(_) => {}
                Err(e) => app.system(&format!("Команда: {e}"), true),
            },
        );
    }

    pub fn moderate(&mut self, action: &str, nick: &str, secs: Option<i64>) {
        let h = self.helix.clone();
        let bid = self.broadcaster_id.clone();
        let me = self.cfg.lock().unwrap().str("user_id");
        let nick = nick.trim_start_matches('@').to_string();
        let action = action.to_string();
        self.spawn(
            move || -> twitch::TResult<String> {
                let uid = h.user(&nick)?["id"].as_str().unwrap_or("").to_string();
                let q = [("broadcaster_id", bid.as_str()), ("moderator_id", me.as_str())];
                match action.as_str() {
                    "unban" | "untimeout" => {
                        h.request("DELETE", "/moderation/bans", &[q[0], q[1], ("user_id", uid.as_str())], None)?;
                        Ok(format!("С {nick} снят бан/таймаут"))
                    }
                    _ => {
                        let mut data = json!({"user_id": uid});
                        if let Some(s) = secs {
                            data["duration"] = json!(s.clamp(1, 1_209_600));
                        }
                        h.request("POST", "/moderation/bans", &q, Some(&json!({"data": data})))?;
                        Ok(match secs { Some(s) => format!("{nick} в таймауте на {s} сек."), None => format!("{nick} забанен") })
                    }
                }
            },
            |app, r| match r {
                Ok(t) => app.toast(t),
                Err(e) => app.system(&e.to_string(), true),
            },
        );
    }

    pub fn delete_message(&mut self, id: String) {
        let (h, bid, me) = (self.helix.clone(), self.broadcaster_id.clone(), self.cfg.lock().unwrap().str("user_id"));
        self.spawn(move || h.request("DELETE", "/moderation/chat", &[("broadcaster_id", &bid), ("moderator_id", &me), ("message_id", &id)], None),
            |app, r| if let Err(e) = r { app.system(&format!("Удалить: {e}"), true) });
    }

    // ---------------------------------------------------------------- карточка зрителя
    pub fn open_card(&mut self, mut card: CardUser) {
        card.note = self.cfg.lock().unwrap().str(&format!("notes.{}", card.login.to_lowercase()));
        let login = card.login.clone();
        self.card = Some(card);
        let h = self.helix.clone();
        let bid = self.broadcaster_id.clone();
        let own = self.cfg.lock().unwrap().str("user_id");
        self.spawn(
            move || {
                let u = h.user(&login).ok();
                let mut followed = String::new();
                if let (Some(u), false) = (&u, bid.is_empty()) {
                    let uid = u["id"].as_str().unwrap_or("");
                    if uid == bid {
                        followed = "свой канал".into();
                    } else if let Ok(f) = h.get("/channels/followers", &[("broadcaster_id", &bid), ("user_id", uid)]) {
                        followed = f["data"].get(0).and_then(|x| x["followed_at"].as_str()).map(age_text).unwrap_or_else(|| "нет".into());
                    }
                }
                let _ = own;
                (login, u, followed)
            },
            |app, (login, u, followed)| {
                if let Some(c) = app.card.as_mut() {
                    if c.login != login {
                        return;
                    }
                    // витрина для скриншотов сайта: образцовые данные, если Twitch не ответил
                    if u.is_none() && std::env::var("STREAMCHAT_SHOWCASE").is_ok() {
                        c.created = "2 года 8 мес.".into();
                        c.followed = "3 мес.".into();
                        c.loaded = true;
                    }
                    if let Some(u) = u {
                        c.avatar = u["profile_image_url"].as_str().unwrap_or("").into();
                        c.created = u["created_at"].as_str().map(age_text).unwrap_or_default();
                        if c.display.is_empty() {
                            c.display = u["display_name"].as_str().unwrap_or("").into();
                        }
                    }
                    if !(followed.is_empty() && std::env::var("STREAMCHAT_SHOWCASE").is_ok()) {
                        c.followed = followed;
                    }
                    c.loaded = true;
                }
            },
        );
    }

    pub fn toggle_mute(&mut self, login: &str) {
        let mut c = self.cfg.lock().unwrap();
        let mut list: Vec<Value> = c.get("tts.muted_users").as_array().cloned().unwrap_or_default();
        let l = login.to_lowercase();
        if list.iter().any(|x| x.as_str() == Some(&l)) {
            list.retain(|x| x.as_str() != Some(&l));
        } else {
            list.push(Value::String(l));
        }
        c.set("tts.muted_users", Value::Array(list));
    }

    pub fn is_muted(&self, login: &str) -> bool {
        let c = self.cfg.lock().unwrap();
        c.get("tts.muted_users").as_array().map(|a| a.iter().any(|x| x.as_str().map(|s| s.eq_ignore_ascii_case(login)).unwrap_or(false))).unwrap_or(false)
    }

    pub fn apply_tts_volume(&self) {
        let v = self.cfg.lock().unwrap().i64("tts.volume").clamp(0, 100) as u64;
        self.tts.volume.store(v, Ordering::Relaxed);
    }

    // ---------------------------------------------------------------- вход в Twitch
    pub fn login_start(&mut self) {
        let mut cid = self.client_id_edit.trim().to_string();
        if cid.is_empty() {
            cid = crate::config::DEFAULT_CLIENT_ID.to_string();
            self.client_id_edit = cid.clone();
        }
        self.cfg.lock().unwrap().set("client_id", json!(cid));
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel2 = cancel.clone();
        self.spawn(move || twitch::device_start(&cid).map(|v| (cid, v)), move |app, r| match r {
            Ok((cid, v)) => {
                let code = v["user_code"].as_str().unwrap_or("").to_string();
                let url = v["verification_uri"].as_str().unwrap_or("https://www.twitch.tv/activate").to_string();
                open_url(&url);
                app.login = Some(Login { code, url, cancel: cancel2.clone() });
                let device = v["device_code"].as_str().unwrap_or("").to_string();
                let interval = v["interval"].as_u64().unwrap_or(5).max(2);
                app.spawn(
                    move || loop {
                        std::thread::sleep(Duration::from_secs(interval));
                        if cancel2.load(Ordering::Relaxed) {
                            return Err(twitch::TwitchError { status: 0, message: "отменено".into() });
                        }
                        match twitch::device_poll(&cid, &device) {
                            Ok(Some(tok)) => {
                                let at = tok["access_token"].as_str().unwrap_or("").to_string();
                                let val = twitch::validate(&at)?;
                                return Ok((tok, val));
                            }
                            Ok(None) => continue,
                            Err(e) => return Err(e),
                        }
                    },
                    |app, r| {
                        app.login = None;
                        match r {
                            Ok((tok, val)) => {
                                {
                                    let mut c = app.cfg.lock().unwrap();
                                    c.set("access_token", tok["access_token"].clone());
                                    c.set("refresh_token", tok["refresh_token"].clone());
                                    c.set("login", val["login"].clone());
                                    c.set("user_id", val["user_id"].clone());
                                    if c.str("channel").is_empty() {
                                        let l = c.str("login");
                                        c.set("channel", json!(l));
                                        app.channel_edit = l;
                                    }
                                }
                                app.toast("Вход выполнен");
                                app.reconnect();
                            }
                            Err(e) if e.message == "отменено" => {}
                            Err(e) => app.system(&format!("Вход: {e}"), true),
                        }
                    },
                );
            }
            Err(e) => app.system(&format!("Вход: {e}"), true),
        });
        let _ = cancel;
    }

    pub fn logout(&mut self) {
        {
            let mut c = self.cfg.lock().unwrap();
            for k in ["access_token", "refresh_token", "login", "user_id"] {
                c.set(k, json!(""));
            }
        }
        self.reconnect();
    }
}

fn shift_emotes(emotes: &str, shift: usize) -> String {
    let mut out = vec![];
    for chunk in emotes.split('/').filter(|s| !s.is_empty()) {
        let Some((id, pos)) = chunk.split_once(':') else { continue };
        let rr: Vec<String> = pos
            .split(',')
            .filter_map(|r| {
                let (a, b) = r.split_once('-')?;
                let (a, b): (usize, usize) = (a.parse().ok()?, b.parse().ok()?);
                (a >= shift).then(|| format!("{}-{}", a - shift, b - shift))
            })
            .collect();
        if !rr.is_empty() {
            out.push(format!("{id}:{}", rr.join(",")));
        }
    }
    out.join("/")
}

/// «3 года 2 мес.» / «5 дней» с момента даты ISO.
pub fn age_text(iso: &str) -> String {
    let Ok(t) = iso.parse::<chrono::DateTime<chrono::Utc>>() else { return String::new() };
    let days = (chrono::Utc::now() - t).num_days().max(0);
    let (y, mo) = (days / 365, (days % 365) / 30);
    if y > 0 {
        format!("{y} {}{}", plural(y, "год", "года", "лет"), if mo > 0 { format!(" {mo} мес.") } else { String::new() })
    } else if mo > 0 {
        format!("{mo} мес.")
    } else {
        format!("{days} {}", plural(days, "день", "дня", "дней"))
    }
}

pub fn open_url(url: &str) {
    let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
}

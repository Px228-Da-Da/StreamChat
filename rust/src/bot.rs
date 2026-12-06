//! Чат-бот: свои команды, таймеры, действия на награды за баллы и на донаты (ответ в чат + запуск программ).
//! В тексте ответа: {user} — @ник, {display} — имя, {args} — текст после команды, {amount} — сумма доната, {reward} — награда.

use crate::app::App;
use crate::chat::*;
use crate::eventsub::EsEvent;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct BotState {
    pub(crate) gcd: HashMap<String, Instant>,
    pub(crate) ucd: HashMap<(String, String), Instant>,
    pub(crate) timer_lines: HashMap<String, i64>,
    pub(crate) last_tick: Option<Instant>,
    pub es_state: (String, String),
    pub es_stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub tab: String,
    pub edit: Option<(String, Value)>, // вид («commands»…), правило
    pub(crate) selftest_done: bool,
}

fn render(t: &str, vars: &[(&str, &str)]) -> String {
    let mut s = t.to_string();
    for (k, v) in vars {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s.trim().to_string()
}

fn now_secs() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

impl App {
    // ---------------------------------------------------------------- действие: ответ + программы
    pub fn bot_action(&mut self, item: &Value, vars: &[(&str, &str)]) {
        let reply = render(item["reply"].as_str().unwrap_or(""), vars);
        if !reply.is_empty() {
            self.bot_say(&reply);
        }
        for r in item["run"].as_array().cloned().unwrap_or_default() {
            self.bot_run(r["exe"].as_str().unwrap_or(""), r["args"].as_str().unwrap_or(""));
        }
    }

    fn bot_run(&mut self, exe: &str, args: &str) {
        let exe = exe.trim().trim_matches('"');
        if exe.is_empty() {
            return;
        }
        if !std::path::Path::new(exe).exists() {
            self.system(&format!("Бот: программа не найдена — {exe}"), true);
            return;
        }
        let mut args = args.trim().to_string();
        if !args.is_empty() && !args.starts_with('"') && args.contains(' ') && std::path::Path::new(&args).exists() {
            args = format!("\"{args}\""); // путь к скрипту с пробелами
        }
        let mut cmd = std::process::Command::new(exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            if !args.is_empty() {
                cmd.raw_arg(&args);
            }
        }
        if let Some(dir) = std::path::Path::new(exe).parent() {
            cmd.current_dir(dir);
        }
        if let Err(e) = cmd.spawn() {
            self.system(&format!("Бот: не удалось запустить {exe}: {e}"), true);
        }
    }

    // ---------------------------------------------------------------- команды
    /// Каждое сообщение чата (и ваши). true — сработала команда.
    pub fn bot_on_chat(&mut self, login: &str, display: &str, text: &str, badges: &str, is_me: bool) -> bool {
        for v in self.bot.timer_lines.values_mut() {
            *v += 1;
        }
        let (word, rest) = text.trim().split_once(' ').unwrap_or((text.trim(), ""));
        if !word.starts_with('!') {
            return false;
        }
        let w = word.to_lowercase();
        let cmds = self.cfg.lock().unwrap().get("bot.commands").as_array().cloned().unwrap_or_default();
        for c in cmds {
            if !c["enabled"].as_bool().unwrap_or(true) {
                continue;
            }
            let hit = c["triggers"].as_array().map(|t| t.iter().any(|x| x.as_str().map(|s| s.trim().to_lowercase() == w).unwrap_or(false))).unwrap_or(false);
            if !hit {
                continue;
            }
            if c["mod_only"].as_bool().unwrap_or(false) && !(is_me || badges.contains("broadcaster/") || badges.contains("moderator/")) {
                return false;
            }
            let id = c["id"].as_str().unwrap_or("").to_string();
            let gcd = Duration::from_secs(c["gcd"].as_u64().unwrap_or(0));
            let ucd = Duration::from_secs(c["ucd"].as_u64().unwrap_or(0));
            if self.bot.gcd.get(&id).map(|t| t.elapsed() < gcd).unwrap_or(false) {
                return false;
            }
            let key = (id.clone(), login.to_lowercase());
            if self.bot.ucd.get(&key).map(|t| t.elapsed() < ucd).unwrap_or(false) {
                return false;
            }
            self.bot.gcd.insert(id, Instant::now());
            self.bot.ucd.insert(key, Instant::now());
            let user = format!("@{display}");
            self.bot_action(&c, &[("user", &user), ("display", display), ("args", rest.trim())]);
            return true;
        }
        false
    }

    // ---------------------------------------------------------------- награды и донаты
    pub fn bot_on_reward(&mut self, ev: &Value) {
        let rid = ev["reward"]["id"].as_str().unwrap_or("");
        let title = ev["reward"]["title"].as_str().unwrap_or("").trim().to_lowercase();
        let name = ev["user_name"].as_str().or(ev["user_login"].as_str()).unwrap_or("").to_string();
        let input = ev["user_input"].as_str().unwrap_or("").to_string();
        let rules = self.cfg.lock().unwrap().get("bot.rewards").as_array().cloned().unwrap_or_default();
        for r in rules {
            let enabled = r["enabled"].as_bool().unwrap_or(true);
            let same = r["reward_id"].as_str() == Some(rid) && !rid.is_empty()
                || r["title"].as_str().map(|t| t.trim().to_lowercase() == title).unwrap_or(false);
            if enabled && same {
                let user = format!("@{name}");
                let reward = ev["reward"]["title"].as_str().unwrap_or("").to_string();
                self.bot_action(&r, &[("user", &user), ("display", &name), ("reward", &reward), ("args", &input)]);
            }
        }
    }

    pub fn bot_on_donation(&mut self, name: &str, amount: f64, currency: &str, message: &str) {
        let msg = message.to_lowercase().replace('ё', "е");
        let rules = self.cfg.lock().unwrap().get("bot.donations").as_array().cloned().unwrap_or_default();
        for r in rules {
            if !r["enabled"].as_bool().unwrap_or(true) {
                continue;
            }
            let rc = r["currency"].as_str().unwrap_or("");
            if !rc.is_empty() && !rc.eq_ignore_ascii_case(currency) {
                continue;
            }
            let target = r["amount"].as_f64().unwrap_or(0.0);
            let ok = if r["mode"] == "min" { amount + 1e-9 >= target } else { (amount - target).abs() < 0.001 };
            let words: Vec<String> = r["contains"].as_str().unwrap_or("").split(',').map(|w| w.trim().to_lowercase().replace('ё', "е")).filter(|w| !w.is_empty()).collect();
            if ok && (words.is_empty() || words.iter().any(|w| msg.contains(w.as_str()))) {
                let a = format!("{amount}");
                self.bot_action(&r, &[("user", name), ("display", name), ("amount", &a)]);
                return; // как в Streamer.bot: срабатывает первое подходящее правило
            }
        }
    }

    /// STREAMCHAT_BOTTEST=1 — прогон бота на подставных событиях (для проверки; в обычной работе не используется).
    pub fn bot_selftest(&mut self) {
        if std::env::var("STREAMCHAT_BOTTEST").is_err() || self.bot.selftest_done {
            return;
        }
        self.bot.selftest_done = true;
        let cmds = [
            "@badges=subscriber/3;display-name=Haze1ppp;id=b1 :haze1ppp!h@x PRIVMSG #c :!ТГ",
            "@badges=;display-name=Kitik1203;id=b2 :kitik1203!k@x PRIVMSG #c :!telegram",
        ];
        for l in cmds {
            if let Some(m) = crate::twitch::parse_irc(l) {
                self.on_irc_pub(m);
            }
        }
        self.on_redemption(json!({"id": "t1", "user_name": "Haze1ppp", "user_login": "haze1ppp", "user_input": "",
            "reward": {"id": "663e4869-7cf8-4196-bb59-971b9b117ce8", "title": "Не трогать клаву 2 минуты", "cost": 2000}}));
        self.on_redemption(json!({"id": "t2", "user_name": "Snowyhill6699", "user_login": "snowyhill6699", "user_input": "спой песню",
            "reward": {"id": "x", "title": "Попить воды", "cost": 100}}));
        for (amt, cur, msg) in [(200.0, "UAH", "держи клаву"), (200.0, "RUB", "МЫШКА!"), (400.0, "UAH", "всё сразу"), (150.0, "UAH", "клава")] {
            self.on_donation(crate::donations::Donation { username: "Оля".into(), amount: amt, currency: cur.into(), message: msg.into(), source: "dk", ..Default::default() }, true);
        }
        let t = self.cfg.lock().unwrap().get("bot.timers").as_array().and_then(|a| a.first().cloned());
        if let Some(t) = t {
            self.bot_fire_timer(&t);
        }
    }

    // ---------------------------------------------------------------- таймеры (раз в 15 с)
    pub fn bot_tick(&mut self) {
        self.bot_selftest();
        if self.bot.last_tick.map(|t| t.elapsed() < Duration::from_secs(15)).unwrap_or(false) {
            return;
        }
        self.bot.last_tick = Some(Instant::now());
        let timers = self.cfg.lock().unwrap().get("bot.timers").as_array().cloned().unwrap_or_default();
        let now = now_secs();
        for t in timers {
            let id = t["id"].as_str().unwrap_or("").to_string();
            let period = (t["interval"].as_f64().unwrap_or(30.0).max(1.0)) * 60.0;
            let min_lines = t["min_lines"].as_i64().unwrap_or(0);
            let key = format!("bot.timer_last.{id}");
            let last = self.cfg.lock().unwrap().get(&key).as_f64();
            let last = match last {
                Some(l) => l,
                None => {
                    // новый таймер — первое сообщение через 2 минуты; время хранится в настройках,
                    // поэтому перезапуск программы отсчёт не сбрасывает
                    let l = now - period + 120.0;
                    self.cfg.lock().unwrap().set(&key, json!(l));
                    l
                }
            };
            self.bot.timer_lines.entry(id.clone()).or_insert(min_lines);
            if !t["enabled"].as_bool().unwrap_or(true) || (t["only_live"].as_bool().unwrap_or(true) && !self.stats.live) {
                continue;
            }
            if now - last < period || self.bot.timer_lines[&id] < min_lines {
                continue;
            }
            self.cfg.lock().unwrap().set(&key, json!(now));
            self.bot.timer_lines.insert(id, 0);
            self.bot_action(&t, &[]);
        }
        self.ctx.request_repaint_after(Duration::from_secs(15));
    }

    pub fn bot_fire_timer(&mut self, t: &Value) {
        let id = t["id"].as_str().unwrap_or("");
        self.cfg.lock().unwrap().set(&format!("bot.timer_last.{id}"), json!(now_secs()));
        self.bot_action(t, &[]);
    }

    // ---------------------------------------------------------------- награды за баллы (EventSub)
    pub fn start_eventsub(&mut self) {
        if let Some(s) = self.bot.es_stop.take() {
            s.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let own = self.cfg.lock().unwrap().str("user_id");
        if self.broadcaster_id.is_empty() || self.broadcaster_id != own {
            self.bot.es_state = ("off".into(), "только на своём канале".into());
            return;
        }
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.bot.es_stop = Some(stop.clone());
        let ctx = self.ctx.clone();
        crate::eventsub::spawn(self.helix.clone(), own, self.es_tx.clone(), stop, move || ctx.request_repaint());
        self.bot.es_state = ("connecting".into(), String::new());
    }

    pub fn pump_eventsub(&mut self) {
        while let Ok(ev) = self.es_rx.try_recv() {
            match ev {
                EsEvent::State(s, t) => {
                    if s == "need_login" && self.bot.es_state.0 != "need_login" {
                        self.system("Чтобы видеть награды за баллы канала, нужен доступ «Просмотр наград за баллы канала». Нажмите ⚙ → Аккаунт → «Выйти», затем снова «Войти через Twitch» и разрешите этот доступ.", true);
                    }
                    self.bot.es_state = (s.to_string(), t);
                }
                EsEvent::Redemption(ev) => self.on_redemption(ev),
            }
        }
    }

    pub fn eventsub_on(&self) -> bool {
        self.bot.es_state.0 == "on"
    }

    pub fn on_redemption(&mut self, ev: Value) {
        let title = ev["reward"]["title"].as_str().unwrap_or("награда").to_string();
        let cost = ev["reward"]["cost"].as_i64().unwrap_or(0);
        let name = ev["user_name"].as_str().or(ev["user_login"].as_str()).unwrap_or("").to_string();
        let login = ev["user_login"].as_str().unwrap_or("").to_string();
        let input = ev["user_input"].as_str().unwrap_or("").to_string();
        self.bot_on_reward(&ev);
        self.sum_reward();
        self.al.next_alert = self.al.overlay.alert("reward", &name, &format!("— {title}"), &input, 0.0, "", false);
        let read = self.cfg.lock().unwrap().bool("tts.read_rewards");
        let pill = {
            let s = cost.to_string();
            let mut out = String::new();
            for (i, ch) in s.chars().enumerate() {
                if i > 0 && (s.len() - i) % 3 == 0 {
                    out.push(' ');
                }
                out.push(ch);
            }
            out
        };
        let card = EventCard {
            label: "Награда".into(), glyph: '\u{E734}', accent: hex_color("#00c8af").unwrap(), display: name.clone(), login: login.clone(),
            color: name_color(&login, ""), action: format!("получает награду: {title}"), pill, parts: if input.is_empty() { vec![] } else { vec![Part::Text(input.clone())] },
            block: false, logo: "points".into(),
        };
        self.push(Item::Event(card));
        let alert = self.al.next_alert.take();
        if read && self.cfg.lock().unwrap().bool("tts.enabled") {
            let mut phrase = format!("{name} получает награду {title}");
            if !input.is_empty() {
                phrase = format!("{phrase}. {input}");
            }
            self.speak_after(alert, &crate::tts::clean(&phrase, true, 300), false);
        }
    }
}

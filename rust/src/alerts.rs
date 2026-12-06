//! Донаты и оверлей: подключение, обработка доната (карточка, оповещение в OBS, сбор, озвучка после звука).

use crate::app::App;
use crate::chat::*;
use crate::donations::{self, DonEvent, Donation};
use crate::overlay::{AlertInfo, OverlayEvent};
use crate::tts;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

impl App {
    fn wake_fn(&self) -> impl Fn() + Send + Clone + 'static {
        let ctx = self.ctx.clone();
        move || ctx.request_repaint()
    }

    pub fn start_donations(&mut self) {
        let (da, dk) = {
            let c = self.cfg.lock().unwrap();
            (c.str("da.token"), c.str("dk.token"))
        };
        if !da.is_empty() {
            self.al.da_stop.store(true, Ordering::Relaxed);
            self.al.da_stop = Arc::new(AtomicBool::new(false));
            donations::da_spawn(da, self.al.don_tx.clone(), self.al.da_stop.clone(), self.wake_fn());
        }
        if !dk.is_empty() {
            self.al.dk_stop.store(true, Ordering::Relaxed);
            self.al.dk_stop = Arc::new(AtomicBool::new(false));
            donations::dk_spawn(dk, self.al.don_tx.clone(), self.al.dk_stop.clone(), self.wake_fn());
        }
    }

    pub fn pump_alerts(&mut self) {
        while let Ok(ev) = self.al.don_rx.try_recv() {
            match ev {
                DonEvent::Donation(d) => self.on_donation(d, false),
                DonEvent::Status { source, state, text } => {
                    let st = (state.to_string(), text);
                    if source == "da" { self.al.da_state = st } else { self.al.dk_state = st }
                }
                DonEvent::DaToken(Ok(t)) => {
                    self.cfg.lock().unwrap().set("da.token", json!(t));
                    self.toast("DonationAlerts подключён");
                    self.start_donations();
                }
                DonEvent::DaToken(Err(e)) => {
                    self.al.da_state = ("error".into(), format!("Вход не выполнен: {e}"));
                }
            }
        }
        while let Ok(ev) = self.al.ov_rx.try_recv() {
            match ev {
                OverlayEvent::Start(id) => self.start_alert_sound(&id),
                OverlayEvent::Played(id) => {
                    // в режиме «звук в программе» конец звука знает сама программа
                    if self.cfg.lock().unwrap().str("overlay.sound_mode") == "obs" {
                        self.on_alert_played(&id);
                    }
                }
                OverlayEvent::Test(event) => self.test_alert(&event),
                OverlayEvent::LayoutSaved => {}
                OverlayEvent::SpeakTimeout(id) => self.on_alert_played(&id),
            }
        }
        while let Ok(id) = self.al.audio_done.try_recv() {
            self.on_alert_played(&id);
        }
        // OBS завис и не сообщил о показе — всё равно играем звук через 45 с
        let late: Vec<String> = self.al.pending_sound.iter().filter(|(_, (_, t))| t.elapsed() > Duration::from_secs(45)).map(|(k, _)| k.clone()).collect();
        for id in late {
            self.start_alert_sound(&id);
        }
        if !self.al.pending_sound.is_empty() || !self.al.after_alert.is_empty() {
            self.ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    // ---------------------------------------------------------------- звук оповещения и озвучка после него
    fn register_alert(&mut self, info: &Option<AlertInfo>) {
        let Some(info) = info else { return };
        if !info.app_sound || !info.sound || info.path.is_empty() {
            return;
        }
        if info.shown {
            self.al.pending_sound.insert(info.id.clone(), (info.path.clone(), Instant::now()));
        } else {
            self.play_alert(&info.id, &info.path);
        }
    }

    fn start_alert_sound(&mut self, id: &str) {
        if let Some((path, _)) = self.al.pending_sound.remove(id) {
            self.play_alert(id, &path);
        }
    }

    fn play_alert(&mut self, id: &str, path: &str) {
        let vol = self.cfg.lock().unwrap().i64("overlay.volume").clamp(0, 100) as f32 / 100.0;
        self.al.audio.play(id, path, vol);
    }

    /// Озвучить фразу; если играет звук оповещения — после его конца.
    pub fn speak_after(&mut self, alert: Option<AlertInfo>, text: &str, force: bool) {
        let (voice, rate) = {
            let c = self.cfg.lock().unwrap();
            (c.str("tts.voice"), c.i64("tts.rate"))
        };
        let waits = alert.as_ref().map(|a| a.sound && (a.shown || a.app_sound)).unwrap_or(false);
        if waits {
            let id = alert.unwrap().id;
            self.al.after_alert.insert(id.clone(), text.to_string());
            // OBS не ответил — всё равно прочитаем через минуту
            let tx = self.al.ov_tx_for_timeout();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(60));
                let _ = tx.send(OverlayEvent::SpeakTimeout(id));
            });
        } else if force || self.cfg.lock().unwrap().bool("tts.enabled") {
            let _ = force;
            self.tts.say(text, &voice, rate);
        }
    }

    fn on_alert_played(&mut self, id: &str) {
        if let Some(text) = self.al.after_alert.remove(id) {
            let (voice, rate) = {
                let c = self.cfg.lock().unwrap();
                (c.str("tts.voice"), c.i64("tts.rate"))
            };
            self.tts.say(&text, &voice, rate);
        }
    }

    // ---------------------------------------------------------------- донат
    pub fn on_donation(&mut self, d: Donation, test: bool) {
        let (show, tts_on, tts_enabled) = {
            let c = self.cfg.lock().unwrap();
            (c.bool("da.show"), c.bool("da.tts"), c.bool("tts.enabled"))
        };
        if !test {
            self.al.overlay.add_to_goal(d.amount, &d.currency);
            self.sum_donation(d.username.trim(), d.amount, &d.currency);
        }
        let name = if d.username.trim().is_empty() { "Аноним".to_string() } else { d.username.trim().to_string() };
        self.bot_on_donation(&name, d.amount, &d.currency, &d.message);
        let hidden = !d.voice && self.filter_donation(&d.message);
        let msg = if d.voice { "🎵 голосовое сообщение".to_string() } else if hidden { "🛡 сообщение скрыто фильтром".to_string() } else { d.message.clone() };
        let amount = donations::fmt_amount(d.amount, &d.currency);
        let info = self.al.overlay.alert("donation", &name, &format!("— {amount}"), &msg, d.amount, &d.currency, test);
        self.register_alert(&info);
        if show || test {
            let dk = d.source == "dk";
            let card = EventCard {
                label: format!("{}{}", if dk { "Donatik" } else { "Донат" }, if test { " · тест" } else { "" }),
                glyph: ' ',
                accent: hex_color(if dk { "#ffc400" } else { "#f57d07" }).unwrap(),
                display: name.clone(),
                login: String::new(),
                color: egui::Color32::WHITE,
                action: String::new(),
                pill: amount,
                parts: if msg.is_empty() { vec![] } else { vec![Part::Text(msg.clone())] },
                block: true,
                logo: d.source.to_string(),
            };
            self.push(Item::Event(card));
        }
        if tts_on && (tts_enabled || test) {
            let mut phrase = format!("{name} задонатил {}", donations::say_amount(d.amount, &d.currency));
            if !d.voice && !hidden && !d.message.trim().is_empty() {
                phrase = format!("{phrase}. {}", d.message);
            }
            let phrase = tts::clean(&phrase, true, 300);
            self.speak_after(info, &phrase, test);
        }
    }

    /// Кнопки «Тест» в редакторе оверлея и в настройках.
    pub fn test_alert(&mut self, event: &str) {
        match event {
            "donation" => self.on_donation(
                Donation { username: "Тестер".into(), amount: 100.0, currency: "UAH".into(), message: "Это тестовый донат!".into(), source: "dk", ..Default::default() },
                true,
            ),
            other => {
                let (line, msg) = match other {
                    "follow" => ("— новый фолловер!", ""),
                    "sub" => ("— подписка!", ""),
                    "raid" => ("— рейд, 12 зрителей!", ""),
                    "bits" => ("— 100 битов!", ""),
                    _ => ("— Попить воды", ""),
                };
                let info = self.al.overlay.alert(other, "Тестер", line, msg, 0.0, "", true);
                if info.is_none() {
                    self.toast("Нет включённого оповещения для этого события");
                }
                self.register_alert(&info);
            }
        }
    }

    // ---------------------------------------------------------------- подключение сервисов
    pub fn da_connect(&mut self) {
        let mut cid = self.al.da_client_edit.trim().to_string();
        if cid.is_empty() {
            cid = crate::config::DEFAULT_DA_CLIENT_ID.to_string();
        }
        if !cid.chars().all(|c| c.is_ascii_digit()) || cid.is_empty() {
            self.al.da_state = ("error".into(), "Укажите ID приложения DonationAlerts (это число).".into());
            return;
        }
        self.cfg.lock().unwrap().set("da.client_id", json!(cid));
        match donations::da_login(&cid, self.al.don_tx.clone(), self.wake_fn()) {
            Ok(()) => self.al.da_state = ("connecting".into(), "Подтвердите доступ в браузере…".into()),
            Err(e) => self.al.da_state = ("error".into(), e),
        }
    }

    pub fn da_logout(&mut self) {
        self.al.da_stop.store(true, Ordering::Relaxed);
        self.cfg.lock().unwrap().set("da.token", json!(""));
        self.al.da_state = ("off".into(), String::new());
    }

    pub fn dk_connect(&mut self) {
        let token = self.al.dk_token_edit.trim().to_string();
        if token.is_empty() {
            self.al.dk_state = ("error".into(), "Вставьте API-токен.".into());
            return;
        }
        self.al.dk_state = ("connecting".into(), "Проверяем токен…".into());
        self.spawn(
            move || donations::dk_get(&token, 1).map(|_| token),
            |app, r| match r {
                Ok(token) => {
                    app.cfg.lock().unwrap().set("dk.token", json!(token));
                    app.al.dk_token_edit.clear();
                    app.start_donations();
                }
                Err(e) => app.al.dk_state = ("error".into(), e),
            },
        );
    }

    pub fn dk_logout(&mut self) {
        self.al.dk_stop.store(true, Ordering::Relaxed);
        self.cfg.lock().unwrap().set("dk.token", json!(""));
        self.al.dk_state = ("off".into(), String::new());
    }

    pub fn load_recent(&mut self, source: &str) {
        let token = self.cfg.lock().unwrap().str(&format!("{source}.token"));
        let src = source.to_string();
        self.al.recent = Some((src.clone(), Ok(vec![])));
        self.spawn(
            move || if src == "da" { donations::da_recent(&token) } else { donations::dk_get(&token, 15) },
            {
                let s = source.to_string();
                move |app, r| app.al.recent = Some((s, r))
            },
        );
    }
}

impl crate::app::Alerts {
    /// Канал, по которому таймер «OBS не ответил» досылает событие в общий поток.
    pub fn ov_tx_for_timeout(&self) -> std::sync::mpsc::Sender<OverlayEvent> {
        self.ov_tx.clone()
    }
}

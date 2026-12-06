//! Итоги эфира: копим статистику во время стрима, после окончания (и паузы) — в личку Telegram-бота.
//! То, что было до запуска программы, досчитываем: фолловеры — у Twitch, донаты — у Donatik/DonationAlerts.

use crate::app::App;
use crate::chat::plural;
use crate::donations::fmt_amount;
use serde_json::{json, Value};
use std::collections::HashMap;

fn now() -> f64 {
    chrono::Utc::now().timestamp_millis() as f64 / 1000.0
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

impl App {
    fn sum_cur(&self) -> Value {
        self.sum_data.clone()
    }
    // статистика копится в памяти, на диск — раз в 30 с (не писать конфиг на каждое сообщение)
    fn sum_set(&mut self, v: Value) {
        self.sum_data = v;
        self.sum_dirty = true;
    }
    pub fn sum_save(&mut self) {
        if self.sum_dirty {
            self.sum_dirty = false;
            self.cfg.lock().unwrap().set("summary.current", self.sum_data.clone());
        }
    }
    fn sum_active(&self) -> bool {
        self.sum_data.is_object() && self.sum_data["ended_at"].is_null()
    }
    fn sum_add(&mut self, key: &str, n: i64) {
        if self.sum_active() {
            let mut s = self.sum_cur();
            s[key] = json!(s[key].as_i64().unwrap_or(0) + n);
            self.sum_set(s);
        }
    }

    pub fn sum_on_stream(&mut self, stream: Option<&Value>) {
        let mut s = self.sum_cur();
        let pause = self.cfg.lock().unwrap().get("announce.pause_min").as_f64().unwrap_or(3.0) * 60.0;
        if let Some(st) = stream {
            let sid = st["id"].as_str().unwrap_or("");
            if s.is_object() && s["stream_id"].as_str() != Some(sid) && (s["ended_at"].is_null() || now() - s["ended_at"].as_f64().unwrap_or(0.0) > pause) {
                self.sum_finish(); // прошлый эфир не закрыт (программа была выключена) — сначала его итоги
                s = Value::Null;
            }
            if s.is_object() {
                s["ended_at"] = Value::Null;
                s["stream_id"] = json!(sid);
            } else {
                s = json!({
                    "stream_id": sid, "started_at": st["started_at"], "t0": now(), "title": st["title"], "games": [],
                    "peak": 0, "follows": 0, "subs": 0, "gifts": 0, "bits": 0, "raids": [], "rewards": 0,
                    "messages": 0, "chatters": {}, "first": 0, "donations": [], "ended_at": null
                });
            }
            s["peak"] = json!(s["peak"].as_i64().unwrap_or(0).max(st["viewer_count"].as_i64().unwrap_or(0)));
            if let Some(g) = st["game_name"].as_str().filter(|g| !g.is_empty()) {
                let mut games = s["games"].as_array().cloned().unwrap_or_default();
                if !games.iter().any(|x| x == g) {
                    games.push(json!(g));
                }
                s["games"] = Value::Array(games);
            }
            if st["title"].as_str().map(|t| !t.is_empty()).unwrap_or(false) {
                s["title"] = st["title"].clone();
            }
            self.sum_set(s);
        } else if s.is_object() && s["ended_at"].is_null() {
            s["ended_at"] = json!(now());
            self.sum_set(s);
        }
    }

    /// Раз в несколько секунд: пауза после конца эфира прошла — подводим итоги.
    pub fn sum_tick(&mut self) {
        let s = self.sum_cur();
        if let Some(e) = s["ended_at"].as_f64() {
            let pause = self.cfg.lock().unwrap().get("announce.pause_min").as_f64().unwrap_or(3.0) * 60.0;
            if now() - e > pause && !self.stats.live {
                self.sum_finish();
            }
        }
        if self.sum_saved.elapsed() > std::time::Duration::from_secs(30) {
            self.sum_saved = std::time::Instant::now();
            self.sum_save();
        }
    }

    // ---- события
    pub fn sum_chat(&mut self, display: &str, first: bool) {
        if !self.sum_active() {
            return;
        }
        let s = &mut self.sum_data; // без копирования: чат может быть быстрым
        s["messages"] = json!(s["messages"].as_i64().unwrap_or(0) + 1);
        if !s["chatters"].is_object() {
            s["chatters"] = json!({});
        }
        let n = s["chatters"][display].as_i64().unwrap_or(0) + 1;
        s["chatters"][display] = json!(n);
        if first {
            s["first"] = json!(s["first"].as_i64().unwrap_or(0) + 1);
        }
        self.sum_dirty = true;
    }
    pub fn sum_follow(&mut self) {
        self.sum_add("follows", 1)
    }
    pub fn sum_sub(&mut self, gift: bool) {
        self.sum_add(if gift { "gifts" } else { "subs" }, 1)
    }
    pub fn sum_bits(&mut self, n: i64) {
        self.sum_add("bits", n)
    }
    pub fn sum_reward(&mut self) {
        self.sum_add("rewards", 1)
    }
    pub fn sum_raid(&mut self, who: &str, n: i64) {
        if self.sum_active() {
            let mut s = self.sum_cur();
            let mut r = s["raids"].as_array().cloned().unwrap_or_default();
            r.push(json!([who, n]));
            s["raids"] = Value::Array(r);
            self.sum_set(s);
        }
    }
    pub fn sum_donation(&mut self, name: &str, amount: f64, cur: &str) {
        if self.sum_active() {
            let mut s = self.sum_cur();
            let mut d = s["donations"].as_array().cloned().unwrap_or_default();
            d.push(json!([name, amount, cur]));
            s["donations"] = Value::Array(d);
            self.sum_set(s);
        }
    }

    // ---- итог
    fn sum_finish(&mut self) {
        let s = self.sum_cur();
        if !s.is_object() {
            return;
        }
        self.sum_data = Value::Null;
        self.sum_dirty = false;
        self.cfg.lock().unwrap().set("summary.current", Value::Null);
        self.cfg.lock().unwrap().set("summary.last", s.clone());
        self.sum_send(s, false, String::new());
    }

    /// Досчитать (фолловеры и донаты за весь эфир) и отправить в личку бота.
    pub fn sum_send(&mut self, st: Value, test: bool, prefix: String) {
        let (bid, dk, da, channel) = {
            let c = self.cfg.lock().unwrap();
            (c.str("user_id"), c.str("dk.token"), c.str("da.token"), c.str("channel"))
        };
        let helix = self.helix.clone();
        self.spawn(
            move || {
                let mut st = st;
                if st["started_at"].as_str().is_some() && !bid.is_empty() {
                    backfill(&mut st, &helix, &bid, &dk, &da);
                }
                format!("{prefix}{}", summary_text(&st, &channel))
            },
            move |app, text| {
                let plain: String = text.replace(['<', '>'], " ");
                app.system(&format!("Итоги эфира: {}", plain.replace('\n', " · ").chars().take(400).collect::<String>()), false);
                let (on, token, owner, ann) = {
                    let c = app.cfg.lock().unwrap();
                    (c.get("summary.enabled").as_bool().unwrap_or(true), c.str("announce.tg_token"), c.get("announce.tg_owner").clone(), c.get("announce").clone())
                };
                if !on && !test {
                    return;
                }
                if token.is_empty() || owner.is_null() {
                    return app.system("Итоги не отправлены: подключите Telegram-бота в «Анонсах» и нажмите в нём «Запустить».", true);
                }
                app.spawn(
                    move || crate::announce::tg_send_text(&ann, owner, &text),
                    |app, r| match r {
                        Ok(_) => app.toast("Итоги эфира отправлены в Telegram"),
                        Err(e) => app.system(&format!("Итоги эфира не отправлены: {e}"), true),
                    },
                );
            },
        );
    }

    pub fn sum_test(&mut self) {
        let cur = self.sum_cur();
        let last = self.cfg.lock().unwrap().get("summary.last").clone();
        let (st, label) = if cur.is_object() { (cur, "текущий эфир") } else if last.is_object() { (last, "прошлый эфир") } else {
            let t = now();
            (json!({
                "title": "Пример эфира", "t0": t - 3.0 * 3600.0 - 1500.0, "ended_at": t, "games": ["Just Chatting", "Counter-Strike"],
                "peak": 12, "messages": 830, "chatters": {"Haze1ppp": 310, "kitik1203": 120, "ModGuy": 44}, "first": 3, "follows": 5,
                "subs": 2, "gifts": 1, "bits": 300, "rewards": 9, "raids": [["FriendStreamer", 7]],
                "donations": [["Оля", 250.5, "UAH"], ["Петро", 100, "UAH"]]
            }), "пример")
        };
        self.sum_send(st, true, format!("🧪 <i>Тест ({label})</i>\n\n"));
    }
}

fn parse_t(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Ok(t) = s.parse::<chrono::DateTime<chrono::Utc>>() {
        return Some(t.timestamp() as f64);
    }
    chrono::NaiveDateTime::parse_from_str(s.trim_end_matches('Z').split('.').next().unwrap_or(s), "%Y-%m-%d %H:%M:%S").ok().map(|t| t.and_utc().timestamp() as f64)
}

/// Фолловеры и донаты за весь эфир (программу могли открыть посреди стрима).
fn backfill(st: &mut Value, helix: &crate::twitch::Helix, bid: &str, dk: &str, da: &str) {
    let Some(start) = st["started_at"].as_str().and_then(parse_t) else { return };
    let end = st["ended_at"].as_f64().unwrap_or_else(now);
    let mut n = 0;
    let mut after = String::new();
    for _ in 0..10 {
        let mut q = vec![("broadcaster_id", bid), ("first", "100")];
        if !after.is_empty() {
            q.push(("after", after.as_str()));
        }
        let Ok(j) = helix.get("/channels/followers", &q) else { break };
        let mut older = false;
        for f in j["data"].as_array().cloned().unwrap_or_default() {
            match f["followed_at"].as_str().and_then(parse_t) {
                Some(t) if t >= start && t <= end => n += 1,
                Some(t) if t < start => older = true,
                _ => {}
            }
        }
        after = j["pagination"]["cursor"].as_str().unwrap_or("").to_string();
        if older || after.is_empty() {
            break;
        }
    }
    st["follows"] = json!(st["follows"].as_i64().unwrap_or(0).max(n));
    st["follows_full"] = json!(true);
    let mut found: Vec<Value> = vec![];
    let mut ok = true;
    if !dk.is_empty() {
        match crate::donations::dk_get(dk, 200) {
            Ok(list) => found.extend(list.into_iter().filter(|d| parse_t(&d.created_at).map(|t| t >= start && t <= end).unwrap_or(false)).map(|d| json!([d.username, d.amount, d.currency]))),
            Err(_) => ok = false,
        }
    }
    if !da.is_empty() {
        match crate::donations::da_recent(da) {
            Ok(list) => found.extend(list.into_iter().filter(|d| parse_t(&d.created_at).map(|t| t >= start && t <= end).unwrap_or(false)).map(|d| json!([d.username, d.amount, d.currency]))),
            Err(_) => ok = false,
        }
    }
    if ok && (!dk.is_empty() || !da.is_empty()) && found.len() >= st["donations"].as_array().map(|a| a.len()).unwrap_or(0) {
        st["donations"] = Value::Array(found);
        st["donations_full"] = json!(true);
    }
}

pub fn summary_text(s: &Value, channel: &str) -> String {
    let end = s["ended_at"].as_f64().unwrap_or_else(now);
    let t0 = s["t0"].as_f64().unwrap_or(end);
    let start = s["started_at"].as_str().and_then(parse_t).unwrap_or(t0);
    let i = |k: &str| s[k].as_i64().unwrap_or(0);
    let mut l = vec![
        format!("📊 <b>Итоги эфира</b>{}", if channel.is_empty() { String::new() } else { format!(" {}", esc(channel)) }),
        format!("<i>{}</i>", esc(s["title"].as_str().unwrap_or(""))),
        String::new(),
        format!("⏱ Длительность: <b>{}</b>", crate::announce::fmt_duration((end - start) as i64)),
    ];
    let games: Vec<String> = s["games"].as_array().cloned().unwrap_or_default().iter().filter_map(|g| g.as_str().map(esc)).take(5).collect();
    if !games.is_empty() {
        l.push(format!("🎮 {}", games.join(", ")));
    }
    if i("peak") > 0 {
        l.push(format!("👀 Пик зрителей: <b>{}</b>", i("peak")));
    }
    let chatters: Vec<(String, i64)> = s["chatters"].as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_i64().unwrap_or(0))).collect()).unwrap_or_default();
    if i("messages") > 0 {
        let n = chatters.len() as i64;
        l.push(format!("💬 Сообщений: <b>{}</b> от {n} {}", i("messages"), plural(n, "зрителя", "зрителей", "зрителей")));
    }
    if i("first") > 0 {
        l.push(format!("👋 Новых в чате: <b>{}</b>", i("first")));
    }
    if i("follows") > 0 {
        l.push(format!("💜 Новых фолловеров: <b>{}</b>", i("follows")));
    }
    if i("subs") > 0 || i("gifts") > 0 {
        l.push(format!("⭐ Подписок: <b>{}</b>{}", i("subs"), if i("gifts") > 0 { format!(", подарено: <b>{}</b>", i("gifts")) } else { String::new() }));
    }
    if i("bits") > 0 {
        l.push(format!("💎 Битсов: <b>{}</b>", i("bits")));
    }
    if i("rewards") > 0 {
        l.push(format!("🎁 Наград за баллы: <b>{}</b>", i("rewards")));
    }
    for r in s["raids"].as_array().cloned().unwrap_or_default().iter().take(5) {
        let n = r[1].as_i64().unwrap_or(0);
        l.push(format!("🚀 Рейд от <b>{}</b> ({n} {})", esc(r[0].as_str().unwrap_or("")), plural(n, "зритель", "зрителя", "зрителей")));
    }
    let dons = s["donations"].as_array().cloned().unwrap_or_default();
    if !dons.is_empty() {
        let mut by_cur: Vec<(String, f64)> = vec![];
        let mut per_user: HashMap<(String, String), f64> = HashMap::new();
        for d in &dons {
            let (name, a, c) = (d[0].as_str().unwrap_or("").to_string(), d[1].as_f64().unwrap_or(0.0), d[2].as_str().unwrap_or("").to_string());
            match by_cur.iter_mut().find(|(k, _)| *k == c) {
                Some(x) => x.1 += a,
                None => by_cur.push((c.clone(), a)),
            }
            *per_user.entry((name, c)).or_default() += a;
        }
        let total: Vec<String> = by_cur.iter().map(|(c, v)| fmt_amount(*v, c)).collect();
        l.push(format!("💰 Донатов: <b>{}</b> на <b>{}</b>", dons.len(), esc(&total.join(", "))));
        let mut top: Vec<_> = per_user.into_iter().collect();
        top.sort_by(|a, b| b.1.total_cmp(&a.1));
        l.push(format!("   Топ: {}", top.iter().take(3).map(|((n, c), v)| format!("{} — {}", esc(n), esc(&fmt_amount(*v, c)))).collect::<Vec<_>>().join(", ")));
    }
    let mut top_chat = chatters.clone();
    top_chat.sort_by(|a, b| b.1.cmp(&a.1));
    if !top_chat.is_empty() {
        l.push(format!("🗣 Самые активные: {}", top_chat.iter().take(3).map(|(n, c)| format!("{} ({c})", esc(n))).collect::<Vec<_>>().join(", ")));
    }
    if t0 - start > 300.0 {
        let since = chrono::DateTime::from_timestamp(t0 as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default();
        let full: Vec<&str> = [("фолловеры", s["follows_full"].as_bool().unwrap_or(false)), ("донаты", s["donations_full"].as_bool().unwrap_or(false))]
            .iter().filter(|x| x.1).map(|x| x.0).collect();
        l.push(String::new());
        l.push(format!("ℹ️ Программа была запущена во время эфира: чат, пик зрителей, награды и подписки посчитаны с {since}{}",
            if full.is_empty() { ".".to_string() } else { format!("; {} — за весь эфир.", full.join(" и ")) }));
    }
    l.join("\n")
}

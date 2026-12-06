//! Фильтр чата: запрещённые слова и ссылки (как в Python-версии).
//!
//! Правила для слов (по одному в строке):
//!   слово     — только целое слово
//!   слово*    — слово и всё, что с него начинается (слово, словами, словечко)
//!   *слово*   — где угодно, даже внутри других слов и если написано через точки/пробелы: с.л.о.в.о
//! Регистр, «ё/е» и похожие латинские буквы (a, e, o, p, c, x, 0, 3…) не важны.

use crate::app::App;
use crate::chat::{name_color, Item};
use serde_json::{json, Value};

pub use crate::filter_preset::TWITCH_PRESET;

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// латиница и цифры, похожие на кириллицу, -> кириллица
fn lookalike(c: char) -> char {
    match c {
        'a' => 'а', 'b' => 'в', 'c' => 'с', 'e' => 'е', 'h' => 'н', 'k' => 'к', 'm' => 'м', 'o' => 'о', 'p' => 'р',
        't' => 'т', 'x' => 'х', 'y' => 'у', '0' => 'о', '3' => 'з', '4' => 'ч', '6' => 'б', '@' => 'а', 'ё' => 'е',
        'u' => 'и', 'i' => 'и', '1' => 'и', 'і' => 'и', 'ї' => 'и',
        c => c,
    }
}

pub fn norm(text: &str, look: bool) -> String {
    let t = text.to_lowercase().replace('ё', "е");
    if look { t.chars().map(lookalike).collect() } else { t }
}

/// Только буквы и цифры: «с.л-о в о» -> «слово».
fn squash(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// «п и д о р», «n.i.g.g.e.r» — 3+ одиночных буквы через пробелы/точки склеиваем в слово.
fn join_spaced(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let n = c.len();
    let sep = |ch: char| ch.is_whitespace() || matches!(ch, '.' | '-' | '_' | '*' | ',');
    let single = |k: usize| is_word(c[k]) && (k == 0 || !is_word(c[k - 1])) && (k + 1 == n || !is_word(c[k + 1]));
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < n {
        if is_word(c[i]) && (i == 0 || !is_word(c[i - 1])) && i + 1 < n && sep(c[i + 1]) {
            let mut letters = vec![c[i]];
            let mut j = i + 1;
            loop {
                let mut k = j;
                while k < n && sep(c[k]) {
                    k += 1;
                }
                if k > j && k < n && single(k) {
                    letters.push(c[k]);
                    j = k + 1;
                } else {
                    break;
                }
            }
            if letters.len() >= 3 {
                out.extend(letters);
                i = j;
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// Есть ли needle в hay как отдельное слово (prefix — может продолжаться: слово*).
fn bounded(hay: &str, needle: &str, prefix: bool) -> bool {
    if needle.is_empty() {
        return false;
    }
    for (i, _) in hay.match_indices(needle) {
        let before_ok = hay[..i].chars().next_back().map(|ch| !is_word(ch)).unwrap_or(true);
        let after_ok = prefix || hay[i + needle.len()..].chars().next().map(|ch| !is_word(ch)).unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
    }
    false
}

pub struct Rule {
    pub raw: String,
    anywhere: bool,
    prefix: bool,
    plain: String,
    look: String,
    squashed: String,
}

impl Rule {
    pub fn new(raw: &str) -> Rule {
        let raw = raw.trim().to_string();
        let p = raw.to_lowercase();
        let anywhere = p.starts_with('*') && p.ends_with('*') && p.chars().count() > 2;
        let prefix = !anywhere && p.ends_with('*');
        let word = p.trim_matches('*').trim();
        let look = norm(word, true);
        Rule { anywhere, prefix, plain: norm(word, false), squashed: if anywhere { squash(&look) } else { String::new() }, look, raw }
    }
    fn matches(&self, plain: &str, look: &str, squashed: &str) -> bool {
        if self.plain.is_empty() {
            return false;
        }
        if self.anywhere {
            return plain.contains(&self.plain) || look.contains(&self.look) || (!self.squashed.is_empty() && squashed.contains(&self.squashed));
        }
        bounded(plain, &self.plain, self.prefix) || bounded(look, &self.look, self.prefix)
    }
}

const TLDS: &[&str] = &["com", "net", "org", "ru", "ua", "by", "kz", "su", "рф", "укр", "io", "gg", "tv", "me", "ly", "co", "xyz", "info",
    "biz", "site", "online", "shop", "store", "link", "click", "top", "pro", "app", "dev", "cc", "to", "pw", "live", "fun", "us", "uk",
    "de", "pl", "eu", "ws", "in", "art", "vip", "club", "space", "website"];

fn host_of(link: &str) -> String {
    let mut h = link.to_lowercase();
    for p in ["https://", "http://"] {
        if let Some(r) = h.strip_prefix(p) {
            h = r.to_string();
        }
    }
    if let Some(r) = h.strip_prefix("www.") {
        h = r.to_string();
    }
    let h = h.split(['/', '?', '#', ':']).next().unwrap_or("").to_string();
    h.trim_end_matches(['.', ',', '!', ')']).to_string()
}

/// Хосты всех ссылок в тексте: http(s)://…, www.…, а также «site.com» без протокола.
pub fn find_link_hosts(text: &str) -> Vec<String> {
    let mut hosts = vec![];
    for tok in text.split_whitespace() {
        let low = tok.to_lowercase();
        // ссылка может стоять внутри слова: «(http://…)»
        if let Some(i) = ["https://", "http://", "www."].iter().filter_map(|p| low.find(p)).min() {
            let before = low[..i].chars().next_back();
            if i == 0 || before.map(|c| !is_word(c)).unwrap_or(true) {
                hosts.push(host_of(&low[i..]));
                continue;
            }
        }
        let c: Vec<char> = low.chars().collect();
        let n = c.len();
        let label = |ch: char| ch.is_ascii_alphanumeric() || ch == '-' || ('а'..='я').contains(&ch);
        let mut s = 0;
        while s < n {
            let ok_start = label(c[s]) && (s == 0 || !(is_word(c[s - 1]) || c[s - 1] == '@' || c[s - 1] == '.' || label(c[s - 1])));
            if !ok_start {
                s += 1;
                continue;
            }
            // метки через точку: L0.L1….Lk
            let mut labels: Vec<(usize, usize)> = vec![];
            let mut k = s;
            loop {
                let st = k;
                while k < n && label(c[k]) {
                    k += 1;
                }
                if k == st {
                    break;
                }
                labels.push((st, k));
                if k < n && c[k] == '.' && k + 1 < n && label(c[k + 1]) {
                    k += 1;
                } else {
                    break;
                }
            }
            let mut found = None;
            for idx in (1..labels.len()).rev() {
                let (a, b) = labels[idx];
                let tld: String = c[a..b].iter().collect();
                let next_ok = b >= n || !(is_word(c[b]) || c[b] == '-');
                if next_ok && TLDS.contains(&tld.as_str()) {
                    found = Some(c[labels[0].0..b].iter().collect::<String>());
                    break;
                }
            }
            if let Some(h) = found {
                hosts.push(host_of(&h));
            }
            s = labels.last().map(|l| l.1).unwrap_or(s + 1).max(s + 1);
        }
    }
    hosts
}

#[derive(Default)]
pub struct Filter {
    key: Vec<String>,
    rules: Vec<Rule>,
}

impl Filter {
    fn compile(&mut self, words: &[String]) {
        if self.key != words {
            self.key = words.to_vec();
            self.rules = words.iter().filter(|w| !w.trim().trim_matches('*').is_empty()).map(|w| Rule::new(w)).collect();
        }
    }

    /// Запрещённое слово (как записано в списке) или None.
    pub fn check_words(&mut self, words: &[String], text: &str) -> Option<String> {
        if text.is_empty() {
            return None;
        }
        self.compile(words);
        let (plain, look) = (norm(text, false), norm(text, true));
        let squashed = squash(&look);
        let joined = join_spaced(&look);
        self.rules.iter().find(|r| r.matches(&plain, &look, &squashed) || (joined != look && r.matches(&joined, &joined, &squashed))).map(|r| r.raw.clone())
    }
}

pub fn check_links(allow: &[String], text: &str) -> Option<String> {
    let allow: Vec<String> = allow.iter().map(|a| {
        let a = a.trim().to_lowercase();
        let a = a.trim_start_matches(['*', '.']);
        a.strip_prefix("www.").unwrap_or(a).to_string()
    }).filter(|a| !a.is_empty()).collect();
    find_link_hosts(text).into_iter().find(|h| !allow.iter().any(|a| h == a || h.ends_with(&format!(".{a}"))))
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn mask(word: &str) -> String {
    let w = word.trim_matches('*');
    let first: String = w.chars().take(1).collect();
    format!("{first}{}", "•".repeat(w.chars().count().saturating_sub(1).max(2)))
}

impl App {
    /// (причина, что нашли) или None. badges — тег badges из IRC.
    pub fn filter_check(&mut self, text: &str, badges: &str) -> Option<(&'static str, String)> {
        let f = self.cfg.lock().unwrap().get("filter").clone();
        if !f["enabled"].as_bool().unwrap_or(false) || badges.contains("broadcaster/") || badges.contains("moderator/") {
            return None;
        }
        if let Some(w) = self.filter.check_words(&strings(&f["words"]), text) {
            return Some(("word", w));
        }
        let subs_ok = f["links_subs"].as_bool().unwrap_or(false) && (badges.contains("subscriber/") || badges.contains("founder/"));
        if !f["links"].as_bool().unwrap_or(true) || badges.contains("vip/") || subs_ok {
            return None;
        }
        check_links(&strings(&f["links_allow"]), text).map(|h| ("link", h))
    }

    /// Текст доната с запрещённым словом — прячем (если включено «и в донатах»).
    pub fn filter_donation(&mut self, msg: &str) -> bool {
        let f = self.cfg.lock().unwrap().get("filter").clone();
        f["enabled"].as_bool().unwrap_or(false) && f["donations"].as_bool().unwrap_or(true) && self.filter.check_words(&strings(&f["words"]), msg).is_some()
    }

    /// Сообщение попало под фильтр: прячем, не озвучиваем и (если можно) удаляем/таймаутим на Twitch.
    pub fn on_filtered(&mut self, login: &str, display: &str, color_tag: &str, user_id: &str, msg_id: &str, text: &str, kind: &str, what: &str) {
        let f = self.cfg.lock().unwrap().get("filter").clone();
        let action = f[if kind == "word" { "words_action" } else { "links_action" }].as_str().unwrap_or("delete").to_string();
        let timeout = f["timeout"].as_i64().unwrap_or(600);
        let reason = if kind == "word" { format!("запрещённое слово «{}»", mask(what)) } else { format!("ссылка на {what}") };
        let did = match action.as_str() {
            "delete" => "удалено".to_string(),
            "timeout" => format!("удалено, таймаут {} мин", (timeout / 60).max(1)),
            "ban" => "удалено, бан".to_string(),
            _ => "скрыто".to_string(),
        };
        self.push(Item::Filtered {
            display: display.to_string(), login: login.to_string(), color: name_color(login, color_tag),
            reason, did, text: text.to_string(), shown: false,
        });
        if action == "hide" || self.broadcaster_id.is_empty() || self.irc_anon {
            return;
        }
        let (h, bid, me) = (self.helix.clone(), self.broadcaster_id.clone(), self.cfg.lock().unwrap().str("user_id"));
        let (uid, mid) = (user_id.to_string(), msg_id.to_string());
        let why = format!("Автофильтр: {}", if kind == "word" { "запрещённое слово" } else { "ссылка" });
        self.spawn(
            move || {
                let q = [("broadcaster_id", bid.as_str()), ("moderator_id", me.as_str())];
                if action == "delete" || uid.is_empty() {
                    if mid.is_empty() {
                        return Ok(Value::Null);
                    }
                    let mut q2 = q.to_vec();
                    q2.push(("message_id", mid.as_str()));
                    return h.request("DELETE", "/moderation/chat", &q2, None);
                }
                let mut data = json!({"user_id": uid, "reason": why});
                if action == "timeout" {
                    data["duration"] = json!(timeout.clamp(1, 1_209_600));
                }
                h.request("POST", "/moderation/bans", &q, Some(&json!({"data": data})))
            },
            |app, r| {
                if let Err(e) = r {
                    let key: String = e.to_string().chars().take(80).collect();
                    if app.filter_err_shown.insert(key) {
                        app.system(&format!("Фильтр не смог удалить сообщение на Twitch: {e}. Удалять и давать таймаут можно только на своём канале или если вы модератор."), true);
                    }
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }
    #[test]
    fn words() {
        let mut f = Filter::default();
        let rules = w(&["пидор*", "*faggot*", "негр", "kys", "зиг хайль", "хохол"]);
        assert_eq!(f.check_words(&rules, "ты пидорас"), Some("пидор*".into()));
        assert_eq!(f.check_words(&rules, "п и д о р"), Some("пидор*".into()));
        assert_eq!(f.check_words(&rules, "pidor"), None); // транслит — не наш случай
        assert_eq!(f.check_words(&rules, "пuдор"), Some("пидор*".into())); // латинская u
        assert_eq!(f.check_words(&rules, "you f.a.g.g.o.t"), Some("*faggot*".into()));
        assert_eq!(f.check_words(&rules, "xxfaggotxx"), Some("*faggot*".into()));
        assert_eq!(f.check_words(&rules, "негритянка"), None); // только целое слово «негр»
        assert_eq!(f.check_words(&rules, "НЕГР!"), Some("негр".into()));
        assert_eq!(f.check_words(&rules, "KYS"), Some("kys".into()));
        assert_eq!(f.check_words(&rules, "кричит зиг хайль"), Some("зиг хайль".into()));
        assert_eq!(f.check_words(&rules, "хохолок на голове"), None);
        assert_eq!(f.check_words(&rules, "привет всем"), None);
        let preset: Vec<String> = TWITCH_PRESET.iter().map(|s| s.to_string()).collect();
        for ok in ["жидкость", "хачапури", "педикюр", "хохолок", "Привет, как дела?", "это игра Dead by Daylight"] {
            assert_eq!(f.check_words(&preset, ok), None, "{ok}");
        }
    }
    #[test]
    fn links() {
        let allow = w(&["twitch.tv", "youtube.com", "youtu.be"]);
        assert_eq!(check_links(&allow, "смотри https://www.twitch.tv/lumi"), None);
        assert_eq!(check_links(&allow, "https://m.youtube.com/watch?v=1"), None);
        assert_eq!(check_links(&allow, "зайди на casino.com"), Some("casino.com".into()));
        assert_eq!(check_links(&allow, "(http://bad.ru/x)"), Some("bad.ru".into()));
        assert_eq!(check_links(&allow, "www.bit.ly/abc"), Some("bit.ly".into()));
        assert_eq!(check_links(&allow, "steam.community.ru"), Some("steam.community.ru".into()));
        assert_eq!(check_links(&allow, "почта me@mail.ru"), None); // почта — не ссылка
        assert_eq!(check_links(&allow, "ну.и что"), None);
        assert_eq!(check_links(&allow, "версия 1.20.4"), None);
        assert_eq!(check_links(&allow, "сайт.рф"), Some("сайт.рф".into()));
    }
}

#[cfg(test)]
mod compare {
    /// STREAMCHAT_CMP=файл.json {"words":[...],"allow":[...],"texts":[...]} — печатает результат для сравнения с Python.
    #[test]
    #[ignore]
    fn compare_with_python() {
        let p = std::env::var("STREAMCHAT_CMP").unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        let s = |k: &str| v[k].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect::<Vec<_>>();
        let (words, allow) = (s("words"), s("allow"));
        let mut f = super::Filter::default();
        let out: Vec<serde_json::Value> = s("texts").iter().map(|t| serde_json::json!([f.check_words(&words, t), super::check_links(&allow, t)])).collect();
        std::fs::write(std::env::var("STREAMCHAT_CMP_OUT").unwrap(), serde_json::to_string(&out).unwrap()).unwrap();
    }
}

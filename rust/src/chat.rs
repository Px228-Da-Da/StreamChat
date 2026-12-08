//! Модель ленты чата: сообщения, события, разбор эмоутов, цвета ников.

use egui::Color32;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub enum Part {
    Text(String),
    Emote(String), // URL картинки
}

#[derive(Clone, Debug)]
pub struct Badge {
    pub url: String,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct ChatLine {
    pub id: String,
    pub login: String,
    pub display: String,
    pub color: Color32,
    pub badges: Vec<Badge>,
    pub parts: Vec<Part>,
    pub text: String,
    pub action: bool,
    pub first: bool,
    pub mention: bool,
    pub highlight: bool,
    pub reply_to: Option<(String, String)>,
    pub deleted: bool,
    pub time: String,
    pub note: String,
}

#[derive(Clone, Debug)]
pub struct EventCard {
    pub label: String,
    pub glyph: char,
    pub accent: Color32,
    pub display: String,
    pub login: String,
    pub color: Color32,
    pub action: String,
    pub pill: String,
    pub parts: Vec<Part>,
    pub block: bool,
    /// «da» / «dk» — логотип сервиса донатов вместо значка
    pub logo: String,
}

#[derive(Clone, Debug)]
pub enum Item {
    Chat(ChatLine),
    System { text: String, error: bool },
    Event(EventCard),
    /// сообщение спрятано фильтром (текст — по клику)
    Filtered { display: String, login: String, color: egui::Color32, reason: String, did: String, text: String, shown: bool },
}

pub fn emote_url(id: &str) -> String {
    format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/default/dark/2.0")
}

/// Текст + тег emotes ("25:0-4,12-16/1902:6-10") -> части. Позиции — в символах (code points).
pub fn split_emotes(text: &str, emotes: &str) -> Vec<Part> {
    let chars: Vec<char> = text.chars().collect();
    let mut ranges: Vec<(usize, usize, String)> = vec![];
    for chunk in emotes.split('/').filter(|s| !s.is_empty()) {
        let Some((id, pos)) = chunk.split_once(':') else { continue };
        for r in pos.split(',') {
            if let Some((a, b)) = r.split_once('-') {
                if let (Ok(a), Ok(b)) = (a.parse::<usize>(), b.parse::<usize>()) {
                    if a <= b && b < chars.len() {
                        ranges.push((a, b, id.to_string()));
                    }
                }
            }
        }
    }
    ranges.sort_by_key(|r| r.0);
    let mut out = vec![];
    let mut cur = 0;
    for (a, b, id) in ranges {
        if a < cur {
            continue;
        }
        if a > cur {
            out.push(Part::Text(chars[cur..a].iter().collect()));
        }
        out.push(Part::Emote(emote_url(&id)));
        cur = b + 1;
    }
    if cur < chars.len() {
        out.push(Part::Text(chars[cur..].iter().collect()));
    }
    out
}

pub fn text_without_emotes(parts: &[Part]) -> String {
    parts
        .iter()
        .filter_map(|p| if let Part::Text(t) = p { Some(t.as_str()) } else { None })
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

const PALETTE: [&str; 15] = [
    "#FF4A4A", "#3E8BFF", "#20C25A", "#C88A2A", "#FF7F50", "#9ACD32", "#FF6347", "#2E8B57", "#DAA520", "#D2691E",
    "#5F9EA0", "#1E90FF", "#FF69B4", "#B784FF", "#00C8AF",
];

pub fn hex_color(s: &str) -> Option<Color32> {
    let s = s.trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// Цвет ника: из Twitch или по хешу ника; тёмные цвета осветляем, чтобы читались на тёмном фоне.
/// «Разные цвета похожим никам» (настройка chat.distinct_colors, по умолчанию включена).
pub static DISTINCT_COLORS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Яркие, хорошо читаемые на тёмном фоне цвета, разнесённые по кругу оттенков — из них берём замену.
const DISTINCT: [&str; 18] = [
    "#FF5C5C", "#FF8A3D", "#FFC23D", "#E6E65C", "#9BE05C", "#3DDC84", "#2EC4B6", "#3DD6F5", "#4DA3FF",
    "#7C8CFF", "#B784FF", "#E07CFF", "#FF6FC8", "#FF7F9E", "#C9A27C", "#8FD3B6", "#A0B4FF", "#FFB0A0",
];

/// Кто недавно писал и какой цвет ему выдан (на время работы программы).
#[derive(Default)]
struct ColorBook {
    given: HashMap<String, Color32>,
    recent: std::collections::VecDeque<String>,
}

static BOOK: std::sync::LazyLock<std::sync::Mutex<ColorBook>> = std::sync::LazyLock::new(Default::default);

/// Насколько цвета различимы глазом («redmean» — дешёвое приближение восприятия).
fn color_dist(a: Color32, b: Color32) -> f32 {
    let rm = (a.r() as f32 + b.r() as f32) / 2.0;
    let (dr, dg, db) = (a.r() as f32 - b.r() as f32, a.g() as f32 - b.g() as f32, a.b() as f32 - b.b() as f32);
    ((2.0 + rm / 256.0) * dr * dr + 4.0 * dg * dg + (2.0 + (255.0 - rm) / 256.0) * db * db).sqrt()
}

const TOO_CLOSE: f32 = 100.0;
const RECENT: usize = 16;

/// Цвет ника в чате. Свой цвет из Twitch остаётся, но если он почти такой же, как у кого-то
/// из недавно писавших, — выдаём заметно другой (и он сохраняется за зрителем до перезапуска).
pub fn name_color(login: &str, tag: &str) -> Color32 {
    let base = base_color(login, tag);
    if login.is_empty() || !DISTINCT_COLORS.load(std::sync::atomic::Ordering::Relaxed) {
        return base;
    }
    let key = login.to_lowercase();
    let mut b = BOOK.lock().unwrap();
    b.recent.retain(|l| *l != key);
    let c = match b.given.get(&key).copied() {
        Some(c) => c,
        None => {
            let others: Vec<Color32> = b.recent.iter().filter_map(|l| b.given.get(l).copied()).collect();
            let clash = |c: Color32| others.iter().any(|o| color_dist(c, *o) < TOO_CLOSE);
            let c = if !clash(base) {
                base
            } else {
                // из запасных — самый непохожий на всех недавних; при равенстве — по нику, чтобы было стабильно
                let h = key.bytes().fold(0u32, |a, x| a.wrapping_mul(31).wrapping_add(x as u32)) as usize;
                (0..DISTINCT.len())
                    .map(|i| hex_color(DISTINCT[(i + h) % DISTINCT.len()]).unwrap())
                    .max_by(|x, y| {
                        let m = |c: &Color32| others.iter().map(|o| color_dist(*c, *o)).fold(f32::MAX, f32::min);
                        m(x).partial_cmp(&m(y)).unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .unwrap_or(base)
            };
            if b.given.len() > 5000 {
                b.given.clear();
            }
            b.given.insert(key.clone(), c);
            c
        }
    };
    b.recent.push_front(key);
    b.recent.truncate(RECENT);
    c
}

/// Цвет для списков (зрители в чате): выданный ранее, если есть, иначе обычный — ничего не запоминает.
pub fn name_color_peek(login: &str, tag: &str) -> Color32 {
    if DISTINCT_COLORS.load(std::sync::atomic::Ordering::Relaxed) {
        if let Some(c) = BOOK.lock().unwrap().given.get(&login.to_lowercase()) {
            return *c;
        }
    }
    base_color(login, tag)
}

fn base_color(login: &str, tag: &str) -> Color32 {
    let c = hex_color(tag).unwrap_or_else(|| {
        let h = login.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
        hex_color(PALETTE[(h as usize) % PALETTE.len()]).unwrap()
    });
    let (r, g, b) = (c.r() as f32, c.g() as f32, c.b() as f32);
    let lum = 0.299 * r + 0.587 * g + 0.114 * b;
    if lum < 90.0 {
        let k = 0.55;
        return Color32::from_rgb((r + (255.0 - r) * k) as u8, (g + (255.0 - g) * k) as u8, (b + (255.0 - b) * k) as u8);
    }
    c
}

pub fn plural<'a>(n: i64, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let (a, b) = (n.abs() % 100, n.abs() % 10);
    if (11..=19).contains(&a) {
        many
    } else if b == 1 {
        one
    } else if (2..=4).contains(&b) {
        few
    } else {
        many
    }
}

pub type BadgeMap = HashMap<String, Badge>;

pub fn badges_from_tag(tag: &str, map: &BadgeMap) -> Vec<Badge> {
    tag.split(',').filter_map(|b| map.get(b).cloned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn emotes_split() {
        let p = split_emotes("Kappa привет Kappa", "25:0-4,13-17");
        assert_eq!(p.len(), 3);
        assert!(matches!(&p[1], Part::Text(t) if t == " привет "));
    }
}

#[cfg(test)]
mod color_tests {
    use super::*;

    #[test]
    fn similar_colors_get_separated() {
        let a = name_color("ctest_pohjoinen", "#FF7F50");
        let b = name_color("ctest_yapiiii", "#FF7F50");
        assert_eq!(a, hex_color("#FF7F50").unwrap(), "первый оставляет свой цвет");
        assert!(color_dist(a, b) >= TOO_CLOSE, "второму выдан заметно другой цвет");
        assert_eq!(name_color("ctest_yapiiii", "#FF7F50"), b, "цвет стабилен");
        let c = name_color("ctest_blue", "#1E90FF");
        assert_eq!(c, hex_color("#1E90FF").unwrap(), "непохожий цвет не трогаем");
    }
}

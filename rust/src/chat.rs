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
pub fn name_color(login: &str, tag: &str) -> Color32 {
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

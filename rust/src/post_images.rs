//! Картинки для анонсов (1280×720): стили как в Python-версии — кадр, аватар, ник, кадр+игра, карточка, офлайн.

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use image::{imageops, Rgba, RgbaImage};
use serde_json::Value;
use std::sync::OnceLock;

pub const W: u32 = 1280;
pub const H: u32 = 720;

pub const LIVE_STYLES: &[(&str, &str)] = &[
    ("stream", "Кадр с эфира"), ("avatar", "Аватар на кадре"), ("nick", "Ник на фоне"),
    ("combo", "Кадр и игра"), ("card", "Карточка"), ("none", "Без картинки"),
];

#[derive(Clone, Default)]
pub struct Assets {
    pub shot: Option<RgbaImage>,
    pub offline: Option<RgbaImage>,
    pub avatar: Option<RgbaImage>,
    pub boxart: Option<RgbaImage>,
    pub nick: String,
    pub title: String,
    pub game: String,
}

fn font_bold() -> &'static FontArc {
    static F: OnceLock<FontArc> = OnceLock::new();
    F.get_or_init(|| {
        for f in ["segoeuib.ttf", "seguisb.ttf", "segoeui.ttf", "arial.ttf"] {
            if let Ok(b) = std::fs::read(format!("C:\\Windows\\Fonts\\{f}")) {
                if let Ok(font) = FontArc::try_from_vec(b) {
                    return font;
                }
            }
        }
        panic!("нет шрифта Segoe UI")
    })
}
fn font_regular() -> &'static FontArc {
    static F: OnceLock<FontArc> = OnceLock::new();
    F.get_or_init(|| {
        for f in ["segoeui.ttf", "arial.ttf"] {
            if let Ok(b) = std::fs::read(format!("C:\\Windows\\Fonts\\{f}")) {
                if let Ok(font) = FontArc::try_from_vec(b) {
                    return font;
                }
            }
        }
        font_bold().clone()
    })
}

// ------------------------------------------------------------------ загрузка
pub fn download(url: &str) -> Option<RgbaImage> {
    if url.is_empty() {
        return None;
    }
    let mut r = crate::twitch::agent().get(url).call().ok()?;
    if r.status().as_u16() >= 400 {
        return None;
    }
    let bytes = r.body_mut().with_config().limit(20 * 1024 * 1024).read_to_vec().ok()?;
    image::load_from_memory(&bytes).ok().map(|i| i.to_rgba8())
}

/// Всё, что нужно для картинок: кадр эфира, офлайн-баннер, аватар, обложка игры.
pub fn fetch_assets(helix: &crate::twitch::Helix, user: &Value, stream: Option<&Value>, title: &str, game: &str, game_id: &str) -> Assets {
    let shot = stream
        .and_then(|s| s["thumbnail_url"].as_str())
        .map(|u| format!("{}?t={}", u.replace("{width}", "1280").replace("{height}", "720"), chrono::Utc::now().timestamp() / 60))
        .and_then(|u| download(&u));
    let boxart = if game_id.is_empty() {
        None
    } else {
        helix.get("/games", &[("id", game_id)]).ok()
            .and_then(|g| g["data"][0]["box_art_url"].as_str().map(|u| u.replace("{width}", "540").replace("{height}", "720")))
            .and_then(|u| download(&u))
    };
    Assets {
        shot,
        offline: download(user["offline_image_url"].as_str().unwrap_or("")),
        avatar: download(user["profile_image_url"].as_str().unwrap_or("")),
        boxart,
        nick: user["display_name"].as_str().or(user["login"].as_str()).unwrap_or("").to_string(),
        title: title.to_string(),
        game: game.to_string(),
    }
}

// ------------------------------------------------------------------ рисование
fn blend(dst: &mut Rgba<u8>, c: [u8; 3], a: f32) {
    let a = a.clamp(0.0, 1.0);
    for i in 0..3 {
        dst[i] = (dst[i] as f32 * (1.0 - a) + c[i] as f32 * a) as u8;
    }
    dst[3] = 255;
}

/// Вписать картинку в прямоугольник с обрезкой (как CSS cover).
fn cover(dst: &mut RgbaImage, src: &RgbaImage, x: i64, y: i64, w: u32, h: u32) {
    let s = (w as f32 / src.width() as f32).max(h as f32 / src.height() as f32);
    let (sw, sh) = ((w as f32 / s) as u32, (h as f32 / s) as u32);
    let (sx, sy) = ((src.width() - sw.min(src.width())) / 2, (src.height() - sh.min(src.height())) / 2);
    let crop = imageops::crop_imm(src, sx, sy, sw.max(1), sh.max(1)).to_image();
    let resized = imageops::resize(&crop, w, h, imageops::FilterType::Triangle);
    imageops::overlay(dst, &resized, x, y);
}

fn blurred(src: &RgbaImage) -> RgbaImage {
    let small = imageops::resize(src, 48, 27, imageops::FilterType::Triangle);
    imageops::resize(&small, W, H, imageops::FilterType::Triangle)
}

fn purple_bg(img: &mut RgbaImage) {
    let (w, h) = (img.width() as f32, img.height() as f32);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let t = ((x as f32 / w) + (y as f32 / h)) / 2.0;
        let a = [0x2a, 0x12, 0x59];
        let b = [0x6b, 0x34, 0xd6];
        *p = Rgba([
            (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t) as u8,
            (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t) as u8,
            (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t) as u8,
            255,
        ]);
    }
}

fn darken(img: &mut RgbaImage, alpha: f32) {
    for p in img.pixels_mut() {
        blend(p, [0, 0, 0], alpha);
    }
}

fn rounded_rect(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, r: f32, c: [u8; 3], alpha: f32) {
    let (x0, y0, x1, y1) = (x.max(0.0) as u32, y.max(0.0) as u32, ((x + w).ceil() as u32).min(img.width()), ((y + h).ceil() as u32).min(img.height()));
    for py in y0..y1 {
        for px in x0..x1 {
            let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
            let cx = fx.clamp(x + r, x + w - r);
            let cy = fy.clamp(y + r, y + h - r);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let cov = (r - d + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend(img.get_pixel_mut(px, py), c, alpha * cov);
            }
        }
    }
}

fn circle_image(img: &mut RgbaImage, src: Option<&RgbaImage>, cx: f32, cy: f32, r: f32, ring: Option<([u8; 3], f32)>) {
    let size = (r * 2.0) as u32;
    let face = match src {
        Some(s) => {
            let mut tmp = RgbaImage::new(size, size);
            cover(&mut tmp, s, 0, 0, size, size);
            Some(tmp)
        }
        None => None,
    };
    let rr = r + ring.map(|x| x.1).unwrap_or(0.0);
    let (x0, y0) = ((cx - rr).max(0.0) as u32, (cy - rr).max(0.0) as u32);
    let (x1, y1) = (((cx + rr).ceil() as u32).min(img.width()), ((cy + rr).ceil() as u32).min(img.height()));
    for py in y0..y1 {
        for px in x0..x1 {
            let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let inside = (r - d + 0.5).clamp(0.0, 1.0);
            if inside > 0.0 {
                let c = match &face {
                    Some(f) => {
                        let (ix, iy) = ((fx - (cx - r)) as i64, (fy - (cy - r)) as i64);
                        if ix >= 0 && iy >= 0 && (ix as u32) < f.width() && (iy as u32) < f.height() {
                            let q = f.get_pixel(ix as u32, iy as u32);
                            [q[0], q[1], q[2]]
                        } else {
                            [0x3a, 0x2a, 0x6a]
                        }
                    }
                    None => [0x3a, 0x2a, 0x6a],
                };
                blend(img.get_pixel_mut(px, py), c, inside);
            }
            if let Some((rc, rw)) = ring {
                let ring_cov = ((rw / 2.0) - (d - r - rw / 2.0).abs() + 0.5).clamp(0.0, 1.0);
                if ring_cov > 0.0 {
                    blend(img.get_pixel_mut(px, py), rc, ring_cov);
                }
            }
        }
    }
}

pub fn text_width(font: &FontArc, px: f32, text: &str) -> f32 {
    let sf = font.as_scaled(PxScale::from(px));
    let mut w = 0.0;
    let mut prev = None;
    for ch in text.chars() {
        let id = sf.glyph_id(ch);
        if let Some(p) = prev {
            w += sf.kern(p, id);
        }
        w += sf.h_advance(id);
        prev = Some(id);
    }
    w
}

/// Текст: (x, y) — левый край и базовая линия.
fn draw_text(img: &mut RgbaImage, font: &FontArc, px: f32, x: f32, y: f32, text: &str, c: [u8; 3], alpha: f32) {
    let scale = PxScale::from(px);
    let sf = font.as_scaled(scale);
    let mut pen = x;
    let mut prev = None;
    for ch in text.chars() {
        let id = sf.glyph_id(ch);
        if let Some(p) = prev {
            pen += sf.kern(p, id);
        }
        let g = id.with_scale_and_position(scale, ab_glyph::point(pen, y));
        if let Some(og) = font.outline_glyph(g) {
            let b = og.px_bounds();
            og.draw(|gx, gy, cov| {
                let (ix, iy) = (b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64);
                if ix >= 0 && iy >= 0 && (ix as u32) < img.width() && (iy as u32) < img.height() {
                    blend(img.get_pixel_mut(ix as u32, iy as u32), c, cov * alpha);
                }
            });
        }
        pen += sf.h_advance(id);
        prev = Some(id);
    }
}

fn elide(font: &FontArc, px: f32, text: &str, max_w: f32) -> String {
    if text_width(font, px, text) <= max_w {
        return text.to_string();
    }
    let mut s: String = text.to_string();
    while !s.is_empty() && text_width(font, px, &format!("{s}…")) > max_w {
        s.pop();
    }
    format!("{}…", s.trim_end())
}

fn wrap_lines(font: &FontArc, px: f32, text: &str, max_w: f32, lines: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut i = 0;
    while i < words.len() {
        let t = if cur.is_empty() { words[i].to_string() } else { format!("{cur} {}", words[i]) };
        if text_width(font, px, &t) <= max_w || cur.is_empty() {
            cur = t;
            i += 1;
        } else {
            out.push(std::mem::take(&mut cur));
            if out.len() == lines {
                break;
            }
        }
    }
    if out.len() < lines && !cur.is_empty() {
        out.push(cur);
    }
    if i < words.len() || out.len() > lines {
        out.truncate(lines);
        if let Some(last) = out.last_mut() {
            *last = elide(font, px, &format!("{last} {}", words[i.min(words.len() - 1)..].join(" ")), max_w);
        }
    }
    out
}

fn pill(img: &mut RgbaImage, text: &str, cx: f32, cy: f32, px: f32) {
    let f = font_bold();
    let tw = text_width(f, px, text).min(W as f32 - 200.0);
    let (w, h) = (tw + px * 1.4, px * 1.75);
    rounded_rect(img, cx - w / 2.0, cy - h / 2.0, w, h, h / 2.0, [14, 14, 16], 225.0 / 255.0);
    let t = elide(f, px, text, tw);
    let real = text_width(f, px, &t);
    draw_text(img, f, px, cx - real / 2.0, cy + px * 0.36, &t, [255, 255, 255], 1.0);
}

fn base(a: &Assets) -> Option<RgbaImage> {
    a.shot.clone().or_else(|| a.offline.clone()).or_else(|| a.avatar.as_ref().map(blurred))
}

/// Картинка стиля или None (без картинки).
pub fn render(style: &str, a: &Assets) -> Option<RgbaImage> {
    if style == "none" {
        return None;
    }
    let mut img = RgbaImage::from_pixel(W, H, Rgba([0x0e, 0x0e, 0x10, 255]));
    let (w, h) = (W as f32, H as f32);
    match style {
        "combo" => {
            let cw = W + if a.boxart.is_some() { 540 } else { 0 };
            img = RgbaImage::from_pixel(cw, H, Rgba([0x0e, 0x0e, 0x10, 255]));
            match base(a) {
                Some(b) => cover(&mut img, &b, 0, 0, W, H),
                None => {
                    let mut bg = RgbaImage::new(W, H);
                    purple_bg(&mut bg);
                    imageops::overlay(&mut img, &bg, 0, 0);
                }
            }
            if let Some(bx) = &a.boxart {
                cover(&mut img, bx, W as i64, 0, 540, H);
            }
        }
        "stream" => match base(a) {
            Some(b) => cover(&mut img, &b, 0, 0, W, H),
            None => purple_bg(&mut img),
        },
        "avatar" => {
            match base(a) {
                Some(b) => cover(&mut img, &blurred(&b), 0, 0, W, H),
                None => purple_bg(&mut img),
            }
            darken(&mut img, 90.0 / 255.0);
            circle_image(&mut img, a.avatar.as_ref(), w / 2.0, h / 2.0 - 40.0, 150.0, Some(([255, 255, 255], 6.0)));
            pill(&mut img, &a.nick, w / 2.0, h / 2.0 + 170.0, 40.0);
        }
        "nick" => {
            purple_bg(&mut img);
            let f = font_bold();
            let step = text_width(f, 54.0, &format!("{}   ", a.nick)).max(300.0);
            let mut row = 0;
            let mut y = 60.0;
            while y < h + 80.0 {
                let mut x = -(row % 2) as f32 * step / 2.0;
                while x < w {
                    draw_text(&mut img, f, 54.0, x, y, &a.nick, [255, 255, 255], 34.0 / 255.0);
                    x += step;
                }
                y += 78.0;
                row += 1;
            }
            circle_image(&mut img, a.avatar.as_ref(), w / 2.0, h / 2.0 - 40.0, 150.0, Some(([255, 255, 255], 6.0)));
            pill(&mut img, &a.nick, w / 2.0, h / 2.0 + 170.0, 40.0);
        }
        "card" => {
            purple_bg(&mut img);
            rounded_rect(&mut img, 60.0, 60.0, w - 120.0, h - 120.0, 48.0, [255, 255, 255], 18.0 / 255.0);
            circle_image(&mut img, a.avatar.as_ref(), 270.0, h / 2.0, 150.0, Some(([255, 255, 255], 8.0)));
            let x = 470.0;
            rounded_rect(&mut img, x + 1.0, 237.0, 26.0, 26.0, 13.0, [0xff, 0x3b, 0x3b], 1.0);
            let fb = font_bold();
            let nick = elide(fb, 70.0, &a.nick, w - x - 140.0);
            draw_text(&mut img, fb, 70.0, x + 44.0, 274.0, &nick, [255, 255, 255], 1.0);
            let fr = font_regular();
            let title = if a.title.is_empty() { "Без названия".to_string() } else { a.title.clone() };
            for (i, line) in wrap_lines(fr, 40.0, &title, w - x - 110.0, 2).iter().enumerate() {
                draw_text(&mut img, fr, 40.0, x, 350.0 + i as f32 * 52.0, line, [255, 255, 255], 220.0 / 255.0);
            }
            let gy = 470.0;
            let gx = if let Some(bx) = &a.boxart {
                cover(&mut img, bx, x as i64, gy as i64, 66, 88);
                x + 86.0
            } else {
                x
            };
            let game = elide(fb, 36.0, &a.game, w - gx - 110.0);
            draw_text(&mut img, fb, 36.0, gx, gy + 56.0, &game, [255, 255, 255], 200.0 / 255.0);
        }
        "offline" => {
            match a.offline.clone().or_else(|| a.avatar.as_ref().map(blurred)) {
                Some(b) => cover(&mut img, &b, 0, 0, W, H),
                None => purple_bg(&mut img),
            }
            for (_, y, p) in img.enumerate_pixels_mut() {
                let t = ((y as f32 / h) - 0.45).max(0.0) / 0.55;
                if t > 0.0 {
                    blend(p, [0, 0, 0], t * 160.0 / 255.0);
                }
            }
            circle_image(&mut img, a.avatar.as_ref(), 150.0, h - 150.0, 100.0, Some(([255, 255, 255], 6.0)));
        }
        _ => return None,
    }
    Some(img)
}

pub fn to_jpeg(img: &RgbaImage, max_w: u32, quality: u8) -> Vec<u8> {
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let rgb = if rgb.width() > max_w {
        let h = (rgb.height() as f32 * max_w as f32 / rgb.width() as f32) as u32;
        imageops::resize(&rgb, max_w, h, imageops::FilterType::Triangle)
    } else {
        rgb
    };
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    let _ = enc.encode_image(&rgb);
    out
}

/// Своя картинка из файла (стиль «custom»).
pub fn custom(path: &str) -> Option<RgbaImage> {
    image::open(path).ok().map(|i| i.to_rgba8())
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore] // cargo test -- --ignored render_styles  (картинки в папку из STREAMCHAT_OUT)
    fn render_styles() {
        let out = std::env::var("STREAMCHAT_OUT").unwrap();
        let av = image::open(std::env::var("STREAMCHAT_AVATAR").unwrap()).unwrap().to_rgba8();
        let mut shot = image::RgbaImage::new(1280, 720);
        for (x, y, p) in shot.enumerate_pixels_mut() {
            *p = image::Rgba([(x / 5) as u8, (y / 3) as u8, 120, 255]);
        }
        let a = super::Assets {
            shot: Some(shot), offline: None, avatar: Some(av.clone()), boxart: Some(av),
            nick: "lumi_naaa".into(), title: "АМ АМ АМ — общаемся и играем в Dead by Daylight с чатом".into(), game: "Dead by Daylight".into(),
        };
        for s in ["stream", "avatar", "nick", "combo", "card", "offline"] {
            let img = super::render(s, &a).unwrap();
            std::fs::write(format!("{out}\\style_{s}.jpg"), super::to_jpeg(&img, 1280, 85)).unwrap();
        }
    }
}
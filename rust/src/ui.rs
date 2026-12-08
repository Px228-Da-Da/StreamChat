//! Отрисовка: заголовок окна, статистика, лента чата, карточка зрителя, настройки.

use crate::app::{age_text, open_url, App, CardUser, Panel, Tab};
use crate::chat::*;
use crate::tts::VOICES;
use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Frame, Id, Key, Layout, Margin, Pos2,
    Rect, ResizeDirection, RichText, Sense, Shape, Stroke, StrokeKind, Ui, ViewportCommand,
};
use serde_json::json;
use std::sync::atomic::Ordering;

pub const BG: Color32 = Color32::from_rgb(0x12, 0x12, 0x16);
pub const SURFACE: Color32 = Color32::from_rgb(0x1b, 0x1b, 0x21);
pub const SURFACE2: Color32 = Color32::from_rgb(0x26, 0x26, 0x2e);
pub const BORDER: Color32 = Color32::from_rgb(0x2c, 0x2c, 0x34);
pub const TEXT: Color32 = Color32::from_rgb(0xef, 0xef, 0xf1);
pub const DIM: Color32 = Color32::from_rgb(0x8b, 0x8b, 0x95);
pub const ACCENT: Color32 = Color32::from_rgb(0x91, 0x46, 0xff);
pub const RED: Color32 = Color32::from_rgb(0xeb, 0x04, 0x00);

pub fn icons(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}
pub fn icon_text(glyph: char, size: f32, color: Color32) -> RichText {
    RichText::new(glyph.to_string()).font(icons(size)).color(color)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Логотип Twitch: фиолетовый квадрат с «глазами».
pub fn twitch_logo(ui: &mut Ui, size: f32, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, size * 0.22, color);
    let w = size * 0.11;
    let h = size * 0.30;
    for dx in [-0.14, 0.14] {
        let c = rect.center() + vec2(size * dx, -size * 0.04);
        p.rect_filled(Rect::from_center_size(c, vec2(w, h)), 1.0, Color32::WHITE);
    }
    resp
}

fn icon_button(ui: &mut Ui, glyph: char, tip: &str, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 32.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, SURFACE2);
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, icons(15.0), color);
    resp.on_hover_text(tip)
}

/// Переключатель в стиле iOS/Twitch.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let size = vec2(38.0, 22.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let fill = mix(Color32::from_rgb(0x3a, 0x3a, 0x42), ACCENT, t);
    ui.painter().rect_filled(rect, 11.0, fill);
    let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), t);
    ui.painter().circle_filled(pos2(x, rect.center().y), 8.0, Color32::WHITE);
    resp
}

// ===================================================================== окно целиком
pub fn draw(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    resize_edges(&ctx);
    let fs = app.cfg.lock().unwrap().i64("ui.font_size").clamp(9, 24) as f32 * 1.3;

    egui::Panel::top("titlebar").exact_size(38.0).frame(Frame::new().fill(BG).inner_margin(Margin::symmetric(6, 2)))
        .show_separator_line(false).show_inside(ui, |ui| title_bar(app, ui));

    let stats_pos = app.cfg.lock().unwrap().str("stats.position");
    if stats_pos == "top" && !app.broadcaster_id.is_empty() {
        egui::Panel::top("stats").frame(Frame::new().fill(BG).inner_margin(Margin { left: 8, right: 8, top: 0, bottom: 6 }))
            .show_separator_line(false).show_inside(ui, |ui| stats_bar(app, ui));
    }

    if app.onboarding_active() {
        egui::CentralPanel::default().frame(Frame::new().fill(BG).inner_margin(Margin { left: 10, right: 4, top: 0, bottom: 0 }))
            .show_inside(ui, |ui| crate::onboarding::onboarding(app, ui));
        toast(app, &ctx);
        return;
    }

    if app.panel == Panel::None {
        egui::Panel::bottom("composer").frame(Frame::new().fill(BG).inner_margin(Margin::symmetric(10, 8)))
            .show_separator_line(false).show_inside(ui, |ui| {
                let r = ui.max_rect();
                app.ui_rects.insert("composer", r);
                composer(app, ui)
            });
    }

    egui::CentralPanel::default().frame(Frame::new().fill(BG).inner_margin(Margin { left: 6, right: 2, top: 0, bottom: 0 }))
        .show_inside(ui, |ui| match app.panel.clone() {
            Panel::None => {
                app.ui_rects.insert("feed", ui.max_rect());
                feed(app, ui, fs)
            }
            Panel::Settings(tab) => settings(app, ui, tab),
            Panel::Chatters => crate::chatters::chatters_panel(app, ui),
            Panel::Info => crate::streaminfo::info_panel(app, ui),
        });

    if app.panel == Panel::None {
        if let (Some(a), Some(b)) = (app.ui_rects.get("composer").copied(), app.ui_rects.get("emote_btn").copied()) {
            crate::emotes::picker(app, &ctx, a, b);
        }
    } else {
        app.emo.open = false;
    }
    card(app, &ctx, fs);
    toast(app, &ctx);
    crate::onboarding::tour(app, &ctx);
}

fn resize_edges(ctx: &egui::Context) {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let screen = ctx.content_rect();
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let m = 5.0;
    let (l, r, t, b) = (p.x < screen.left() + m, p.x > screen.right() - m, p.y < screen.top() + m, p.y > screen.bottom() - m);
    let dir = match (l, r, t, b) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
        (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
        (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
        (true, ..) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
        (_, true, ..) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
        (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
        (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
        _ => None,
    };
    if let Some((d, c)) = dir {
        ctx.set_cursor_icon(c);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
        }
    }
}

// ===================================================================== заголовок
fn title_bar(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.spacing_mut().button_padding = vec2(7.0, 4.0);
        let r = twitch_logo(ui, 22.0, if app.stats.live { Color32::from_rgb(0x3c, 0x3c, 0x44) } else { ACCENT });
        if app.stats.live {
            ui.painter().circle_filled(r.rect.right_top() + vec2(-2.0, 3.0), 4.0, RED);
        }
        ui.add_space(4.0);
        let open = app.panel == Panel::Chatters;
        let b = icon_button(ui, '\u{E716}', "Зрители в чате", if open { ACCENT } else { TEXT });
        app.ui_rects.insert("chatters", b.rect);
        if b.clicked() {
            app.panel = if open { Panel::None } else { app.chatters.loaded_at = None; app.chatters.error.clear(); Panel::Chatters };
        }
        let open = app.panel == Panel::Info;
        let b = icon_button(ui, '\u{E70F}', "Название и категория стрима", if open { ACCENT } else { TEXT });
        app.ui_rects.insert("info", b.rect);
        if b.clicked() {
            if open {
                app.panel = Panel::None;
            } else {
                app.panel = Panel::Info;
                app.info_open();
            }
        }
        // свободное место — за него таскаем окно
        let right_w = 36.0 * 6.0;
        let drag_w = (ui.available_width() - right_w).max(10.0);
        let (drag_rect, drag) = ui.allocate_exact_size(vec2(drag_w, 32.0), Sense::click_and_drag());
        let _ = drag_rect;
        if drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
        }
        if app.tts.speaking.load(Ordering::Relaxed) {
            if icon_button(ui, '\u{E893}', "Пропустить фразу", TEXT).clicked() {
                app.tts.skip();
            }
        } else {
            ui.add_space(36.0);
        }
        let on = app.cfg.lock().unwrap().bool("tts.enabled");
        let b = icon_button(ui, if on { '\u{E767}' } else { '\u{E74F}' }, "Озвучка", if on { TEXT } else { Color32::from_rgb(0xff, 0x5c, 0x5c) });
        app.ui_rects.insert("tts", b.rect);
        if b.clicked() {
            app.cfg.lock().unwrap().set("tts.enabled", json!(!on));
            if on {
                app.tts.stop();
            }
        }
        let settings_open = matches!(app.panel, Panel::Settings(_));
        let b = icon_button(ui, '\u{E713}', "Настройки", if settings_open { ACCENT } else { TEXT });
        app.ui_rects.insert("settings", b.rect);
        if b.clicked() {
            app.panel = if settings_open { Panel::None } else { Panel::Settings(Tab::Menu) };
        }
        if icon_button(ui, '\u{E921}', "Свернуть", TEXT).clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if icon_button(ui, if max { '\u{E923}' } else { '\u{E922}' }, "Развернуть", TEXT).clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
        }
        // крестик как в Windows: глиф чуть меньше (он визуально крупнее остальных), при наведении — красный
        let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 32.0), Sense::click());
        let hot = resp.hovered();
        if hot {
            // та же форма, что у подсветки соседних кнопок, только мягкий красный — без «кирпича» в углу окна
            ui.painter().rect_filled(rect.shrink2(vec2(2.0, 3.0)), 6.0, Color32::from_rgb(0xd9, 0x3a, 0x3a));
        }
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, '\u{E8BB}', icons(12.0), if hot { Color32::WHITE } else { TEXT });
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            app.cfg.lock().unwrap().flush();
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    });
}

// ===================================================================== статистика
fn stats_bar(app: &mut App, ui: &mut Ui) {
    Frame::new().fill(SURFACE).corner_radius(10.0).stroke(Stroke::new(1.0, BORDER)).inner_margin(Margin::symmetric(12, 7)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.5, if app.stats.live { RED } else { DIM });
            ui.add_space(6.0);
            let s = &app.stats;
            if s.live {
                ui.label(icon_text('\u{E7B3}', 13.0, DIM));
                ui.label(RichText::new(s.viewers.to_string()).font(bold(14.0)).color(TEXT));
                ui.add_space(10.0);
                if let Some(st) = s.started {
                    let secs = (chrono::Utc::now() - st).num_seconds().max(0);
                    ui.label(icon_text('\u{E916}', 13.0, DIM));
                    ui.label(RichText::new(format!("{}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)).font(bold(14.0)).color(TEXT));
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(1000));
                    ui.add_space(10.0);
                }
            } else {
                ui.label(RichText::new("не в эфире").color(DIM).size(14.0));
                ui.add_space(10.0);
            }
            if let Some(f) = s.followers {
                ui.label(icon_text('\u{EB51}', 13.0, DIM));
                ui.label(RichText::new(f.to_string()).font(bold(14.0)).color(TEXT));
            }
        });
    });
}

// ===================================================================== лента
fn feed(app: &mut App, ui: &mut Ui, fs: f32) {
    let show_time = app.cfg.lock().unwrap().bool("ui.show_time");
    let mut open: Option<CardUser> = None;
    let mut toggle_filtered: Option<usize> = None;
    let stick = std::mem::replace(&mut app.scroll_to_bottom, false);
    // своё id: иначе панели «Зрители»/«Название»/настройки, открытые на этом же месте, делят с лентой
    // положение прокрутки — после их закрытия чат оказывался в самом верху
    let area = egui::ScrollArea::vertical().id_salt("feed_scroll").auto_shrink([false, false]).stick_to_bottom(true).animated(false);
    // ширина изменилась — высоты сообщений пересчитаются по мере показа
    let width_id = Id::new("feed_width");
    let w_now = ui.available_width();
    let w_old: f32 = ui.data(|d| d.get_temp(width_id)).unwrap_or(w_now);
    if (w_old - w_now).abs() > 1.0 {
        app.heights.iter_mut().for_each(|h| *h = 0.0);
    }
    ui.data_mut(|d| d.insert_temp(width_id, w_now));
    let estimate = fs * 1.5 + 8.0;
    area.show_viewport(ui, |ui, viewport| {
        ui.set_width(ui.available_width() - 6.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        let full_w = ui.available_width();
        let top0 = ui.cursor().top();
        for (i, item) in app.feed.iter().enumerate() {
            // вне экрана (с запасом) — не раскладываем текст, просто занимаем место
            let y = ui.cursor().top() - top0;
            let known = app.heights[i];
            let h = if known > 0.0 { known } else { estimate };
            if known > 0.0 && (y + h < viewport.min.y - 300.0 || y > viewport.max.y + 300.0) {
                ui.allocate_space(vec2(full_w, h));
                continue;
            }
            let start = ui.cursor().top();
            match item {
                Item::Chat(line) => {
                    let resp = chat_line(ui, line, fs, show_time, i);
                    if resp.clicked() {
                        open = Some(CardUser {
                            login: line.login.clone(), display: line.display.clone(), color: line.color, badges: line.badges.clone(),
                            text: line.text.clone(), parts: line.parts.clone(), msg_id: line.id.clone(),
                            pos: resp.rect.left_bottom() + vec2(0.0, 4.0), ..Default::default()
                        });
                    }
                }
                Item::System { text, error } => {
                    ui.add(egui::Label::new(RichText::new(text).size(fs * 0.85).color(if *error { Color32::from_rgb(0xff, 0x6b, 0x6b) } else { DIM })).wrap());
                }
                Item::Filtered { display, color, reason, did, text, shown, .. } => {
                    let resp = ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(icon_text('\u{E83D}', fs * 0.8, DIM));
                        ui.label(RichText::new(display).font(bold(fs * 0.85)).color(*color));
                        ui.label(RichText::new(format!("— {did}: {reason}")).size(fs * 0.8).color(DIM));
                        if *shown {
                            ui.label(RichText::new(text).size(fs * 0.85).color(DIM).strikethrough());
                        }
                    }).response.interact(Sense::click());
                    if resp.on_hover_text(if *shown { "Скрыть текст" } else { "Показать текст" }).clicked() {
                        toggle_filtered = Some(i);
                    }
                }
                Item::Event(ev) => {
                    let resp = event_card(ui, ev, fs, i);
                    if resp.clicked() && !ev.login.is_empty() {
                        open = Some(CardUser {
                            login: ev.login.clone(), display: ev.display.clone(), color: ev.color, text: text_without_emotes(&ev.parts),
                            parts: ev.parts.clone(), pos: resp.rect.left_bottom() + vec2(0.0, 4.0), ..Default::default()
                        });
                    }
                }
            }
            app.heights[i] = (ui.cursor().top() - start - ui.spacing().item_spacing.y).max(1.0);
        }
        if stick {
            ui.scroll_to_cursor(Some(Align::BOTTOM));
        }
    });
    if let Some(i) = toggle_filtered {
        if let Some(Item::Filtered { shown, .. }) = app.feed.get_mut(i) {
            *shown = !*shown;
            app.heights[i] = 0.0;
        }
    }
    if let Some(c) = open {
        app.open_card(c);
    }
}

fn parts_ui(ui: &mut Ui, parts: &[Part], fs: f32, color: Color32, strike: bool) {
    for p in parts {
        match p {
            Part::Text(t) => {
                // ссылки — кликабельные, остальной текст одним куском (переносится по словам)
                let mut buf = String::new();
                for (i, w) in t.split(' ').enumerate() {
                    let lw = w.to_lowercase();
                    if lw.starts_with("http://") || lw.starts_with("https://") {
                        if i > 0 {
                            buf.push(' ');
                        }
                        if !buf.is_empty() {
                            text_label(ui, &buf, fs, color, strike);
                            buf.clear();
                        }
                        if ui.add(egui::Label::new(RichText::new(w).size(fs).color(Color32::from_rgb(0xbf, 0x94, 0xff))).sense(Sense::click()))
                            .on_hover_cursor(CursorIcon::PointingHand).clicked()
                        {
                            open_url(w);
                        }
                    } else {
                        if i > 0 {
                            buf.push(' ');
                        }
                        buf.push_str(w);
                    }
                }
                if !buf.is_empty() {
                    text_label(ui, &buf, fs, color, strike);
                }
            }
            Part::Emote(url) => {
                ui.add(egui::Image::from_uri(url.as_str()).max_height(fs * 1.75).max_width(fs * 6.0));
            }
        }
    }
}

fn text_label(ui: &mut Ui, s: &str, fs: f32, color: Color32, strike: bool) {
    let mut rt = RichText::new(s).size(fs).color(color);
    if strike {
        rt = rt.strikethrough();
    }
    ui.add(egui::Label::new(rt).wrap());
}

fn chat_line(ui: &mut Ui, l: &ChatLine, fs: f32, show_time: bool, idx: usize) -> egui::Response {
    let bg = ui.painter().add(Shape::Noop);
    let inner = Frame::new().inner_margin(Margin::symmetric(8, 3)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if l.first {
            let green = Color32::from_rgb(0x3f, 0xb9, 0x50);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(icon_text('\u{E8FA}', fs * 0.75, green));
                ui.label(RichText::new("ВПЕРВЫЕ В ЧАТЕ").font(bold(fs * 0.7)).color(green));
            });
        }
        if let Some((who, txt)) = &l.reply_to {
            ui.horizontal(|ui| {
                ui.label(icon_text('\u{E97A}', fs * 0.7, DIM));
                ui.add(egui::Label::new(RichText::new(format!("@{who}: {txt}")).size(fs * 0.8).color(DIM)).truncate());
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
            if show_time {
                ui.label(RichText::new(format!("{} ", l.time)).size(fs * 0.8).color(DIM));
            }
            for b in &l.badges {
                ui.add(egui::Image::from_uri(b.url.as_str()).fit_to_exact_size(vec2(fs * 1.05, fs * 1.05))).on_hover_text(&b.title);
                ui.add_space(3.0);
            }
            ui.label(RichText::new(&l.display).font(bold(fs)).color(l.color));
            if !l.note.is_empty() {
                ui.label(icon_text('\u{E70B}', fs * 0.75, Color32::from_rgb(0xf0, 0xb2, 0x32))).on_hover_text(&l.note);
            }
            let color = if l.deleted { DIM } else if l.action { l.color } else { TEXT };
            ui.label(RichText::new(if l.action { " " } else { ": " }).size(fs).color(DIM));
            parts_ui(ui, &l.parts, fs, color, l.deleted);
        });
    });
    let rect = inner.response.rect;
    let resp = ui.interact(rect, Id::new(("line", idx)), Sense::click());
    let (fill, bar) = if l.highlight {
        (Color32::from_rgba_unmultiplied(145, 70, 255, 40), Some(ACCENT))
    } else if l.mention {
        (Color32::from_rgba_unmultiplied(145, 70, 255, 34), Some(ACCENT))
    } else if l.first {
        (Color32::from_rgba_unmultiplied(63, 185, 80, 18), Some(Color32::from_rgb(0x3f, 0xb9, 0x50)))
    } else {
        (Color32::TRANSPARENT, None)
    };
    let fill = if resp.hovered() { mix(SURFACE, fill.to_opaque(), 0.3) } else { fill };
    if fill != Color32::TRANSPARENT {
        ui.painter().set(bg, Shape::rect_filled(rect, 8.0, fill));
    }
    if let Some(c) = bar {
        ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(3.0, rect.height())), CornerRadius { nw: 3, sw: 3, ne: 0, se: 0 }, c);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn event_card(ui: &mut Ui, e: &EventCard, fs: f32, idx: usize) -> egui::Response {
    let fill = mix(BG, e.accent, 0.15);
    let inner = Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius { nw: 4, sw: 4, ne: 10, se: 10 })
        .inner_margin(Margin { left: 13, right: 12, top: 7, bottom: 8 })
        .outer_margin(Margin::symmetric(0, 3))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if e.logo.is_empty() {
                    ui.label(icon_text(e.glyph, fs * 0.85, e.accent));
                } else {
                    crate::ui_alerts::service_logo(ui, &e.logo, fs * 1.0);
                }
                ui.label(RichText::new(e.label.to_uppercase()).font(bold(fs * 0.78)).color(e.accent));
                if !e.pill.is_empty() {
                    Frame::new().fill(mix(BG, e.accent, 0.45)).corner_radius(10.0).inner_margin(Margin::symmetric(8, 1)).show(ui, |ui| {
                        ui.label(RichText::new(&e.pill).font(bold(fs * 0.78)).color(Color32::WHITE));
                    });
                }
            });
            if e.block {
                ui.label(RichText::new(&e.display).font(bold(fs)).color(TEXT));
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    twitch_logo(ui, fs * 1.05, ACCENT);
                    ui.add_space(5.0);
                    ui.label(RichText::new(&e.display).font(bold(fs)).color(if e.login.is_empty() { TEXT } else { e.color }));
                    if !e.action.is_empty() {
                        ui.label(RichText::new(format!(" {}", e.action)).size(fs).color(TEXT));
                    }
                });
            }
            if !e.parts.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
                    parts_ui(ui, &e.parts, fs, TEXT, false);
                });
            }
        });
    let rect = inner.response.rect;
    ui.painter().rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 3.0), vec2(3.0, rect.height() - 6.0)), 2.0, e.accent);
    ui.interact(rect, Id::new(("event", idx)), Sense::click())
}

// ===================================================================== ввод
fn composer(app: &mut App, ui: &mut Ui) {
    if let Some((_, who, txt)) = app.reply.clone() {
        ui.horizontal(|ui| {
            ui.label(icon_text('\u{E97A}', 13.0, ACCENT));
            ui.add(egui::Label::new(RichText::new(format!("Ответ @{who}: {txt}")).color(DIM).size(13.0)).truncate());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(egui::Button::new(icon_text('\u{E711}', 11.0, DIM)).frame(false)).clicked() {
                    app.reply = None;
                }
            });
        });
        ui.add_space(4.0);
    }
    // высота строки = высота поля ввода, чтобы логотип стоял ровно по его центру
    let field_h = ui.fonts_mut(|f| f.row_height(&FontId::proportional(15.0))) + 18.0;
    ui.allocate_ui_with_layout(vec2(ui.available_width(), field_h), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_height(field_h);
        let b = crate::emotes::button(app, ui, 30.0);
        app.ui_rects.insert("emote_btn", b.rect);
        if b.clicked() {
            app.emotes_toggle();
        }
        ui.add_space(6.0);
        let ch = app.cfg.lock().unwrap().str("channel");
        let hint = if ch.is_empty() { "Сообщение".to_string() } else { format!("Сообщение в {ch}") };
        let te = egui::TextEdit::singleline(&mut app.input)
            .id(Id::new("composer_input"))
            .hint_text(hint)
            .desired_width(ui.available_width())
            .margin(Margin::symmetric(12, 9))
            .font(FontId::proportional(15.0))
            .background_color(SURFACE2);
        let resp = ui.add(te);
        if resp.has_focus() {
            ui.input(|i| {
                if i.key_pressed(Key::ArrowUp) && app.hist_i > 0 {
                    app.hist_i -= 1;
                    app.input = app.history[app.hist_i].clone();
                }
                if i.key_pressed(Key::ArrowDown) && app.hist_i < app.history.len() {
                    app.hist_i += 1;
                    app.input = app.history.get(app.hist_i).cloned().unwrap_or_default();
                }
            });
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            app.send();
            resp.request_focus();
        }
    });
}

// ===================================================================== карточка зрителя
fn card(app: &mut App, ctx: &egui::Context, fs: f32) {
    let Some(mut c) = app.card.take() else { return };
    let screen = ctx.content_rect();
    let width = 330.0f32.min(screen.width() - 16.0);
    let mut pos = c.pos;
    pos.x = pos.x.clamp(8.0, (screen.right() - width - 8.0).max(8.0));
    pos.y = pos.y.min(screen.bottom() - 420.0).max(40.0);
    let mut close = false;
    let mut actions: Vec<CardAction> = vec![];
    let area = egui::Area::new(Id::new("viewer_card")).fixed_pos(pos).order(egui::Order::Foreground).show(ctx, |ui| {
        Frame::new().fill(Color32::from_rgb(0x1f, 0x1f, 0x25)).stroke(Stroke::new(1.0, BORDER)).corner_radius(14.0)
            .inner_margin(Margin::same(12)).shadow(egui::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(150) })
            .show(ui, |ui| {
                ui.set_width(width - 24.0);
                ui.horizontal(|ui| {
                    if c.avatar.is_empty() {
                        let (r, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 26.0, SURFACE2);
                    } else {
                        ui.add(egui::Image::from_uri(c.avatar.as_str()).fit_to_exact_size(vec2(52.0, 52.0)).corner_radius(26.0));
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&c.display).font(bold(18.0)).color(c.color));
                        ui.horizontal(|ui| {
                            for b in &c.badges {
                                ui.add(egui::Image::from_uri(b.url.as_str()).fit_to_exact_size(vec2(18.0, 18.0))).on_hover_text(&b.title);
                            }
                        });
                    });
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if ui.add(egui::Button::new(icon_text('\u{E8BB}', 11.0, TEXT)).corner_radius(14.0).min_size(vec2(28.0, 28.0))).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(8.0);
                ui.columns(2, |cols| {
                    tile(&mut cols[0], '\u{E787}', if c.loaded { &c.created } else { "…" }, "Аккаунт");
                    tile(&mut cols[1], '\u{EB51}', if c.loaded { &c.followed } else { "…" }, "Фолловит");
                });
                if !c.text.is_empty() {
                    ui.add_space(6.0);
                    Frame::new().stroke(Stroke::new(1.0, BORDER)).corner_radius(8.0).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
                            parts_ui(ui, &c.parts, fs * 0.85, DIM, false);
                        });
                    });
                }
                ui.add_space(6.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(0.0);
                    ui.vertical(|ui| {
                        ui.add_space(5.0);
                        ui.label(icon_text('\u{E70B}', 14.0, Color32::from_rgb(0xf0, 0xb2, 0x32)));
                    });
                    // многострочная: длинная заметка переносится и поле растёт вниз (Enter — новая строка)
                    let r = ui.add(egui::TextEdit::multiline(&mut c.note).hint_text("Заметка о зрителе — видна только вам")
                        .desired_width(f32::INFINITY).desired_rows(1));
                    if r.lost_focus() {
                        actions.push(CardAction::Note);
                    }
                });
                ui.add_space(4.0);
                let muted = app.is_muted(&c.login);
                if !c.msg_id.is_empty() && menu_item(ui, '\u{E97A}', "Ответить", TEXT) {
                    actions.push(CardAction::Reply);
                }
                if menu_item(ui, '\u{F61F}', if c.voice_menu { "Голос ▴" } else { "Назначить голос ▾" }, TEXT) {
                    c.voice_menu = !c.voice_menu;
                }
                if c.voice_menu {
                    let cur = app.cfg.lock().unwrap().str(&format!("tts.user_voices.{}", c.login.to_lowercase()));
                    ui.indent("voices", |ui| {
                        if ui.selectable_label(cur.is_empty(), "По умолчанию").clicked() {
                            actions.push(CardAction::Voice(String::new()));
                        }
                        for (id, name) in VOICES {
                            if ui.selectable_label(cur == *id, *name).clicked() {
                                actions.push(CardAction::Voice(id.to_string()));
                            }
                        }
                    });
                }
                if menu_item(ui, if muted { '\u{E767}' } else { '\u{E74F}' }, if muted { "Включить озвучку" } else { "Заглушить озвучку" }, TEXT) {
                    actions.push(CardAction::Mute);
                }
                if !c.text.is_empty() && menu_item(ui, '\u{E768}', "Озвучить сообщение", TEXT) {
                    actions.push(CardAction::Speak);
                }
                if !c.text.is_empty() && menu_item(ui, '\u{E8C8}', "Копировать текст", TEXT) {
                    ui.ctx().copy_text(c.text.clone());
                    actions.push(CardAction::Toast("Скопировано".into()));
                }
                if menu_item(ui, '\u{E8A7}', "Открыть канал на Twitch", TEXT) {
                    open_url(&format!("https://twitch.tv/{}", c.login));
                }
                let me = app.cfg.lock().unwrap().str("login");
                if !c.login.eq_ignore_ascii_case(&me) || !c.msg_id.is_empty() {
                    ui.separator();
                }
                if !c.msg_id.is_empty() && menu_item(ui, '\u{E74D}', "Удалить сообщение", Color32::from_rgb(0xff, 0x6b, 0x6b)) {
                    actions.push(CardAction::Delete);
                }
                if !c.login.eq_ignore_ascii_case(&me) {
                    if menu_item(ui, '\u{E916}', "Таймаут 10 минут", Color32::from_rgb(0xf5, 0xa6, 0x23)) {
                        actions.push(CardAction::Timeout);
                    }
                    if menu_item(ui, '\u{E733}', "Забанить", Color32::from_rgb(0xff, 0x6b, 0x6b)) {
                        actions.push(CardAction::Ban);
                    }
                }
            });
    });
    // клик мимо карточки или Esc — закрыть
    let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
        && ctx.input(|i| i.pointer.interact_pos()).map(|p| !area.response.rect.contains(p)).unwrap_or(false)
        && c.pos != Pos2::ZERO
        && area.response.rect.width() > 1.0;
    let just_opened = ctx.input(|i| i.pointer.any_released()) && !c.loaded && c.avatar.is_empty() && false;
    if ctx.input(|i| i.key_pressed(Key::Escape)) || (clicked_outside && !just_opened) {
        close = true;
    }
    for a in actions {
        match a {
            CardAction::Reply => {
                app.reply = Some((c.msg_id.clone(), c.display.clone(), c.text.clone()));
                close = true;
            }
            CardAction::Voice(v) => {
                let key = format!("tts.user_voices.{}", c.login.to_lowercase());
                app.cfg.lock().unwrap().set(&key, if v.is_empty() { serde_json::Value::Null } else { json!(v) });
                c.voice_menu = false;
            }
            CardAction::Mute => app.toggle_mute(&c.login),
            CardAction::Speak => {
                let (l, d, t, p) = (c.login.clone(), c.display.clone(), c.text.clone(), c.parts.clone());
                let rn = app.cfg.lock().unwrap().bool("tts.read_names");
                app.say_chat(&l, &d, &t, &p, rn, true);
            }
            CardAction::Delete => {
                app.delete_message(c.msg_id.clone());
                close = true;
            }
            CardAction::Timeout => {
                app.moderate("timeout", &c.login, Some(600));
                close = true;
            }
            CardAction::Ban => {
                app.moderate("ban", &c.login, None);
                close = true;
            }
            CardAction::Note => {
                let key = format!("notes.{}", c.login.to_lowercase());
                let v = c.note.trim().to_string();
                app.cfg.lock().unwrap().set(&key, if v.is_empty() { serde_json::Value::Null } else { json!(v) });
                for it in app.feed.iter_mut() {
                    if let Item::Chat(l) = it {
                        if l.login.eq_ignore_ascii_case(&c.login) {
                            l.note = v.clone();
                        }
                    }
                }
            }
            CardAction::Toast(t) => app.toast(t),
        }
    }
    if !close {
        app.card = Some(c);
    }
}

enum CardAction {
    Reply,
    Voice(String),
    Mute,
    Speak,
    Delete,
    Timeout,
    Ban,
    Note,
    Toast(String),
}

fn tile(ui: &mut Ui, glyph: char, value: &str, label: &str) {
    Frame::new().fill(SURFACE2).corner_radius(10.0).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(icon_text(glyph, 16.0, DIM));
            ui.vertical(|ui| {
                ui.label(RichText::new(if value.is_empty() { "—" } else { value }).font(bold(14.0)).color(TEXT));
                ui.label(RichText::new(label).size(12.0).color(DIM));
            });
        });
    });
}

fn menu_item(ui: &mut Ui, glyph: char, text: &str, color: Color32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, SURFACE2);
    }
    ui.painter().text(rect.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, glyph, icons(15.0), color);
    ui.painter().text(rect.left_center() + vec2(40.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(14.5), color);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn toast(app: &mut App, ctx: &egui::Context) {
    let Some((text, t)) = app.toast.clone() else { return };
    if t.elapsed().as_secs_f32() > 2.5 {
        app.toast = None;
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(300));
    let screen = ctx.content_rect();
    egui::Area::new(Id::new("toast")).order(egui::Order::Tooltip).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -70.0)).show(ctx, |ui| {
        let _ = screen;
        Frame::new().fill(Color32::from_rgb(0x2a, 0x2a, 0x33)).corner_radius(10.0).inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
            ui.label(RichText::new(text).color(TEXT).size(14.0));
        });
    });
}

// ===================================================================== настройки
pub fn section(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(10.0);
    if !title.is_empty() {
        ui.label(RichText::new(title.to_uppercase()).font(bold(12.0)).color(DIM));
        ui.add_space(4.0);
    }
    Frame::new().fill(SURFACE).stroke(Stroke::new(1.0, BORDER)).corner_radius(12.0).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        add(ui);
    });
}

pub fn row(ui: &mut Ui, label: &str, sub: &str, control: impl FnOnce(&mut Ui)) {
    // сначала элемент справа, подписи — в оставшееся место с переносом (не распирают окно)
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            control(ui);
            ui.add_space(8.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 0.0), Layout::top_down(Align::Min), |ui| {
                ui.add(egui::Label::new(RichText::new(label).size(14.5).color(TEXT)).wrap());
                if !sub.is_empty() {
                    ui.add(egui::Label::new(RichText::new(sub).size(12.0).color(DIM)).wrap());
                }
            });
        });
    });
}

pub fn toggle_row(app: &mut App, ui: &mut Ui, key: &str, label: &str, sub: &str) {
    let mut v = app.cfg.lock().unwrap().bool(key);
    row(ui, label, sub, |ui| {
        if toggle(ui, &mut v).changed() {
            app.cfg.lock().unwrap().set(key, json!(v));
        }
    });
}

/// Разделы настроек: значок, название, короткое состояние.
fn tab_list(app: &App) -> Vec<(Tab, char, &'static str, String)> {
    let c = app.cfg.lock().unwrap();
    let on = |k: &str| c.get(k).as_bool().unwrap_or(false);
    let n = |k: &str| c.get(k).as_array().map(|a| a.len()).unwrap_or(0);
    let login = c.str("login");
    let don = [("DonationAlerts", &app.al.da_state.0), ("Donatik", &app.al.dk_state.0)]
        .iter().filter(|(_, s)| s.as_str() == "on").map(|(n, _)| *n).collect::<Vec<_>>();
    let tg = c.get("announce.tg_chats").as_array().map(|a| a.iter().filter(|x| x["enabled"].as_bool().unwrap_or(true)).count()).unwrap_or(0) + n("announce.dc_hooks");
    vec![
        (Tab::Account, '\u{E77B}', "Аккаунт и канал", if login.is_empty() { "вход не выполнен".into() } else { format!("{login} · #{}", c.str("channel")) }),
        (Tab::Tts, '\u{E767}', "Озвучка", if on("tts.enabled") { "включена".into() } else { "выключена".into() }),
        (Tab::Donations, '\u{E8C7}', "Донаты", if don.is_empty() { "не подключены".into() } else { don.join(", ") }),
        (Tab::Overlay, '\u{E714}', "Оверлей OBS", "алерты и цель доната".into()),
        (Tab::Bot, '\u{E99A}', "Бот", format!("команд: {}, таймеров: {}", n("bot.commands"), n("bot.timers"))),
        (Tab::Announce, '\u{E789}', "Анонсы", if on("announce.enabled") { format!("включены · куда: {tg}") } else { "выключены".into() }),
        (Tab::Category, '\u{E7FC}', "Автокатегория", if on("autocat.enabled") { "включена".into() } else { "выключена".into() }),
        (Tab::Filter, '\u{EA18}', "Фильтр чата", if on("filter.enabled") { format!("включён · слов: {}", n("filter.words")) } else { "выключен".into() }),
        (Tab::Window, '\u{E737}', "Окно и чат", "шрифт, время, поверх окон".into()),
    ]
}

fn settings(app: &mut App, ui: &mut Ui, tab: Tab) {
    let list = tab_list(app);
    let title = list.iter().find(|t| t.0 == tab).map(|t| t.2).unwrap_or("Настройки");
    ui.horizontal(|ui| {
        if ui.add(egui::Button::new(icon_text('\u{E72B}', 14.0, TEXT)).frame(false)).on_hover_text("Назад").clicked() {
            app.panel = if tab == Tab::Menu { Panel::None } else { Panel::Settings(Tab::Menu) };
        }
        ui.label(RichText::new(title).font(bold(18.0)).color(TEXT));
    });
    // Esc — на шаг назад
    if ui.input(|i| i.key_pressed(Key::Escape)) && !ui.ctx().egui_wants_keyboard_input() {
        app.panel = if tab == Tab::Menu { Panel::None } else { Panel::Settings(Tab::Menu) };
    }
    ui.add_space(4.0);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(ui.available_width() - 8.0);
        match tab {
            Tab::Menu => settings_menu(app, ui, list),
            Tab::Account => settings_account(app, ui),
            Tab::Tts => settings_tts(app, ui),
            Tab::Donations => crate::ui_alerts::settings_donations(app, ui),
            Tab::Overlay => crate::ui_alerts::settings_overlay(app, ui),
            Tab::Bot => crate::ui_bot::settings_bot(app, ui),
            Tab::Announce => crate::ui_ann::settings_announce(app, ui),
            Tab::Category => crate::ui_autocat::settings_autocat(app, ui),
            Tab::Filter => crate::ui_filter::settings_filter(app, ui),
            Tab::Window => settings_window(app, ui),
        }
        ui.add_space(20.0);
    });
}

fn settings_menu(app: &mut App, ui: &mut Ui, list: Vec<(Tab, char, &'static str, String)>) {
    ui.add_space(6.0);
    let groups: [&[Tab]; 3] = [&[Tab::Account, Tab::Tts, Tab::Window], &[Tab::Donations, Tab::Overlay, Tab::Bot], &[Tab::Announce, Tab::Category, Tab::Filter]];
    for (gi, g) in groups.iter().enumerate() {
        if gi > 0 {
            ui.add_space(10.0);
        }
        Frame::new().fill(SURFACE).stroke(Stroke::new(1.0, BORDER)).corner_radius(12.0).inner_margin(Margin::symmetric(4, 4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, tab) in g.iter().enumerate() {
                let Some((t, glyph, name, status)) = list.iter().find(|x| x.0 == *tab).cloned() else { continue };
                if i > 0 {
                    let r = ui.available_rect_before_wrap();
                    ui.painter().hline(r.left() + 48.0..=r.right() - 8.0, r.top(), Stroke::new(1.0, BORDER));
                }
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                if resp.hovered() {
                    ui.painter().rect_filled(rect.shrink(2.0), 9.0, SURFACE2);
                }
                let p = ui.painter();
                let ic = egui::Rect::from_center_size(rect.left_center() + vec2(26.0, 0.0), vec2(32.0, 32.0));
                p.rect_filled(ic, 9.0, mix(ACCENT, SURFACE, 0.78));
                p.text(ic.center(), egui::Align2::CENTER_CENTER, glyph.to_string(), icons(16.0), Color32::from_rgb(0xd4, 0xbb, 0xff));
                let x = rect.left() + 52.0;
                p.text(egui::pos2(x, rect.center().y - 9.0), egui::Align2::LEFT_CENTER, name, FontId::proportional(14.5), TEXT);
                let st: String = if status.chars().count() > 42 { status.chars().take(40).chain("…".chars()).collect() } else { status };
                p.text(egui::pos2(x, rect.center().y + 10.0), egui::Align2::LEFT_CENTER, st, FontId::proportional(12.0), DIM);
                p.text(rect.right_center() - vec2(14.0, 0.0), egui::Align2::CENTER_CENTER, '\u{E76C}'.to_string(), icons(11.0), DIM);
                if resp.clicked() {
                    app.panel = Panel::Settings(t);
                }
            }
        });
    }
    ui.add_space(14.0);
    ui.vertical_centered(|ui| {
        if ui.add(egui::Button::new(RichText::new("Показать знакомство с программой").size(12.5).color(DIM)).frame(false)).clicked() {
            app.cfg.lock().unwrap().set("onboarding_done", json!(false));
            app.onb_step = 0;
            app.panel = Panel::None;
        }
        ui.label(RichText::new(format!("StreamChat {}", env!("CARGO_PKG_VERSION"))).size(11.5).color(DIM));
    });
}

fn settings_account(app: &mut App, ui: &mut Ui) {
    section(ui, "Канал", |ui| {
        ui.label(RichText::new("Чат какого канала читать").color(TEXT));
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut app.channel_edit).hint_text("ник канала").desired_width(ui.available_width() - 120.0));
            let go = ui.add(egui::Button::new("Подключиться").fill(ACCENT).min_size(vec2(110.0, 30.0))).clicked();
            if go || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) {
                let ch = app.channel_edit.trim().trim_start_matches('#').to_lowercase();
                if !ch.is_empty() {
                    app.cfg.lock().unwrap().set("channel", json!(ch));
                    app.clear_feed();
                    app.reconnect();
                    app.panel = Panel::None;
                }
            }
        });
    });
    let (logged, login) = {
        let c = app.cfg.lock().unwrap();
        (c.logged_in(), c.str("login"))
    };
    section(ui, "Twitch", |ui| {
        if logged {
            ui.horizontal(|ui| {
                twitch_logo(ui, 30.0, ACCENT);
                ui.vertical(|ui| {
                    ui.label(RichText::new(&login).font(bold(16.0)).color(TEXT));
                    ui.label(RichText::new("вход выполнен").size(12.0).color(DIM));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Выйти").clicked() {
                        app.logout();
                    }
                });
            });
        } else if let Some(l) = &app.login {
            ui.label(RichText::new("Откройте страницу и введите код:").color(TEXT));
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(&l.code).font(bold(30.0)).color(Color32::from_rgb(0xbf, 0x94, 0xff)));
            });
            let (url, cancel) = (l.url.clone(), l.cancel.clone());
            ui.horizontal(|ui| {
                if ui.button("Открыть страницу").clicked() {
                    open_url(&url);
                }
                if ui.button("Отмена").clicked() {
                    cancel.store(true, Ordering::Relaxed);
                    app.login = None;
                }
            });
            ui.label(RichText::new("Ждём подтверждения…").size(12.0).color(DIM));
        } else {
            if ui.add(egui::Button::new(RichText::new("Войти через Twitch").color(Color32::WHITE)).fill(ACCENT).min_size(vec2(ui.available_width(), 36.0))).clicked() {
                app.login_start();
            }
            egui::CollapsingHeader::new(RichText::new("Своё приложение Twitch (необязательно)").size(12.5).color(DIM)).id_salt("own_cid").show(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut app.client_id_edit).hint_text("Client ID из dev.twitch.tv/console/apps").desired_width(f32::INFINITY));
            });
        }
    });
}

fn settings_tts(app: &mut App, ui: &mut Ui) {
    section(ui, "Озвучка", |ui| {
        toggle_row(app, ui, "tts.enabled", "Озвучивать чат", "без лимита сообщений");
        let cur = app.cfg.lock().unwrap().str("tts.voice");
        row(ui, "Голос", "нейроголоса Edge, нужен интернет", |ui| {
            let name = VOICES.iter().find(|v| v.0 == cur).map(|v| v.1).unwrap_or(cur.as_str()).to_string();
            egui::ComboBox::from_id_salt("voice").selected_text(name).width(190.0).show_ui(ui, |ui| {
                for (id, n) in VOICES {
                    if ui.selectable_label(cur == *id, *n).clicked() {
                        app.cfg.lock().unwrap().set("tts.voice", json!(id));
                    }
                }
            });
        });
        let mut rate = app.cfg.lock().unwrap().i64("tts.rate");
        row(ui, "Скорость", "", |ui| {
            if ui.add(egui::Slider::new(&mut rate, -50..=100).suffix("%")).changed() {
                app.cfg.lock().unwrap().set("tts.rate", json!(rate));
            }
        });
        let mut vol = app.cfg.lock().unwrap().i64("tts.volume");
        row(ui, "Громкость", "", |ui| {
            if ui.add(egui::Slider::new(&mut vol, 0..=100).suffix("%")).changed() {
                app.cfg.lock().unwrap().set("tts.volume", json!(vol));
                app.apply_tts_volume();
            }
        });
        if ui.add(egui::Button::new(RichText::new("▶  Проверить голос").color(TEXT)).fill(SURFACE2).min_size(vec2(ui.available_width(), 34.0))).clicked() {
            let (v, r) = {
                let c = app.cfg.lock().unwrap();
                (c.str("tts.voice"), c.i64("tts.rate"))
            };
            app.tts.say("Привет! Так звучит озвучка чата.", &v, r);
        }
    });
    section(ui, "Что читать", |ui| {
        toggle_row(app, ui, "tts.read_names", "Читать ник автора", "");
        toggle_row(app, ui, "tts.skip_commands", "Пропускать команды", "сообщения, начинающиеся с «!»");
        toggle_row(app, ui, "tts.skip_links", "Ссылки — словом «ссылка»", "");
        toggle_row(app, ui, "tts.skip_emotes", "Не читать эмоуты", "");
        toggle_row(app, ui, "tts.read_events", "Подписки, рейды, фолловы", "");
        toggle_row(app, ui, "tts.skip_self", "Не читать мои сообщения", "ваши сообщения и объявления");
        let mut ml = app.cfg.lock().unwrap().i64("tts.max_len");
        row(ui, "Максимум символов", "", |ui| {
            if ui.add(egui::Slider::new(&mut ml, 20..=500)).changed() {
                app.cfg.lock().unwrap().set("tts.max_len", json!(ml));
            }
        });
    });
    section(ui, "Не озвучивать", |ui| {
        let list: Vec<String> = app.cfg.lock().unwrap().get("tts.muted_users").as_array().cloned().unwrap_or_default()
            .iter().filter_map(|x| x.as_str().map(String::from)).collect();
        let id = Id::new("muted_edit");
        let mut text = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(|| list.join("\n"));
        ui.label(RichText::new("Ники зрителей и ботов — по одному в строке").color(DIM).size(12.0));
        let r = ui.add(egui::TextEdit::multiline(&mut text).desired_rows(5).desired_width(f32::INFINITY));
        if r.changed() {
            let v: Vec<serde_json::Value> = text.lines().map(|l| l.trim().trim_start_matches('@').to_lowercase()).filter(|l| !l.is_empty()).map(|l| json!(l)).collect();
            app.cfg.lock().unwrap().set("tts.muted_users", serde_json::Value::Array(v));
        }
        ui.data_mut(|d| d.insert_temp(id, text));
    });
}

fn settings_window(app: &mut App, ui: &mut Ui) {
    section(ui, "Окно", |ui| {
        let mut fsz = app.cfg.lock().unwrap().i64("ui.font_size");
        row(ui, "Размер шрифта", "", |ui| {
            if ui.add(egui::Slider::new(&mut fsz, 9..=20)).changed() {
                app.cfg.lock().unwrap().set("ui.font_size", json!(fsz));
            }
        });
        let mut top = app.cfg.lock().unwrap().bool("ui.always_on_top");
        row(ui, "Поверх всех окон", "", |ui| {
            if toggle(ui, &mut top).changed() {
                app.cfg.lock().unwrap().set("ui.always_on_top", json!(top));
                ui.ctx().send_viewport_cmd(ViewportCommand::WindowLevel(if top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal }));
            }
        });
        toggle_row(app, ui, "ui.show_time", "Показывать время сообщений", "");
        toggle_row(app, ui, "chat.distinct_colors", "Разные цвета похожим никам", "если у собеседников почти одинаковый цвет в Twitch, одному дадим другой");
        let mut stats_on = app.cfg.lock().unwrap().str("stats.position") == "top";
        row(ui, "Панель статистики", "зрители, время эфира, фолловеры", |ui| {
            if toggle(ui, &mut stats_on).changed() {
                app.cfg.lock().unwrap().set("stats.position", json!(if stats_on { "top" } else { "hidden" }));
            }
        });
        let mut mm = app.cfg.lock().unwrap().i64("ui.max_messages");
        row(ui, "Сообщений в ленте", "старые удаляются", |ui| {
            if ui.add(egui::Slider::new(&mut mm, 50..=1000)).changed() {
                app.cfg.lock().unwrap().set("ui.max_messages", json!(mm));
            }
        });
    });
    section(ui, "", |ui| {
        ui.label(RichText::new(r"Настройки, вход в Twitch и ключи хранятся только на этом компьютере (папка %APPDATA%\StreamChatRS). Программа ничего не отправляет разработчику — только Twitch, сервисам донатов, Telegram/Discord и озвучке, которые вы сами подключили.").color(DIM).size(12.5));
        if ui.add(egui::Button::new(RichText::new("Открыть папку настроек").size(12.5).color(ACCENT)).frame(false)).clicked() {
            let _ = std::process::Command::new("explorer").arg(crate::config::app_dir()).spawn();
        }
    });
    let _ = age_text;
}

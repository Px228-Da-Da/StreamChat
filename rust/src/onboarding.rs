//! Знакомство с программой: мастер первого запуска (вход, канал, OBS, донаты) и тур по окну.

use crate::app::{open_url, App, Panel};
use crate::ui::*;
use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Frame, Margin, Rect, RichText, Sense, Stroke, Ui};
use serde_json::json;
use std::sync::atomic::Ordering;

const STEPS: usize = 5; // приветствие, Twitch, канал, OBS, донаты (+ финал)

fn big_btn(ui: &mut Ui, text: &str) -> bool {
    ui.add(egui::Button::new(RichText::new(text).size(15.0).color(Color32::WHITE)).fill(ACCENT).corner_radius(10.0).min_size(vec2(ui.available_width(), 40.0)))
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}

fn link_btn(ui: &mut Ui, text: &str) -> bool {
    ui.vertical_centered(|ui| ui.add(egui::Button::new(RichText::new(text).size(13.0).color(DIM)).frame(false)).on_hover_cursor(CursorIcon::PointingHand).clicked()).inner
}

fn dots(ui: &mut Ui, step: usize) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
    let w = STEPS as f32 * 18.0;
    for i in 0..STEPS {
        let c = pos2(r.center().x - w / 2.0 + 9.0 + i as f32 * 18.0, r.center().y);
        let on = i <= step;
        ui.painter().rect_filled(Rect::from_center_size(c, vec2(if i == step { 14.0 } else { 6.0 }, 6.0)), 3.0, if on { ACCENT } else { SURFACE2 });
    }
}

fn heading(ui: &mut Ui, glyph: char, title: &str, sub: &str) {
    ui.add_space(14.0);
    ui.vertical_centered(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
        ui.painter().rect_filled(r, 16.0, Color32::from_rgb(0x2a, 0x1f, 0x45));
        ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph.to_string(), icons(26.0), Color32::from_rgb(0xd4, 0xbb, 0xff));
        ui.add_space(8.0);
        ui.label(RichText::new(title).font(bold(20.0)).color(TEXT));
        if !sub.is_empty() {
            ui.add(egui::Label::new(RichText::new(sub).size(13.5).color(DIM)).wrap());
        }
    });
    ui.add_space(12.0);
}

fn feature(ui: &mut Ui, glyph: char, title: &str, sub: &str) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
        ui.painter().rect_filled(r, 8.0, SURFACE2);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph.to_string(), icons(15.0), Color32::from_rgb(0xd4, 0xbb, 0xff));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(title).size(14.0).color(TEXT));
            ui.add(egui::Label::new(RichText::new(sub).size(12.0).color(DIM)).wrap());
        });
    });
}

impl App {
    pub fn onboarding_active(&self) -> bool {
        !self.cfg.lock().unwrap().bool("onboarding_done")
    }

    fn onb_finish(&mut self, tour: bool) {
        self.cfg.lock().unwrap().set("onboarding_done", json!(true));
        self.onb_step = 0;
        self.panel = Panel::None;
        self.tour = if tour { Some(0) } else { None };
    }
}

/// Мастер первого запуска — вместо чата, пока не пройден.
pub fn onboarding(app: &mut App, ui: &mut Ui) {
    let step = app.onb_step as usize;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(ui.available_width() - 8.0);
        let w = ui.available_width().min(420.0);
        ui.vertical_centered(|ui| {
            ui.set_max_width(w);
            ui.add_space(6.0);
            if step < STEPS {
                dots(ui, step);
            }
            match step {
                0 => step_welcome(app, ui),
                1 => step_twitch(app, ui),
                2 => step_channel(app, ui),
                3 => step_obs(app, ui),
                4 => step_donations(app, ui),
                _ => step_done(app, ui),
            }
            ui.add_space(16.0);
        });
    });
}

fn step_welcome(app: &mut App, ui: &mut Ui) {
    heading(ui, '\u{E8BD}', "Добро пожаловать в StreamChat", "Чат Twitch и всё для стрима в одном окне. Настроим за пару минут.");
    Frame::new().fill(SURFACE).stroke(Stroke::new(1.0, BORDER)).corner_radius(12.0).inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 9.0;
        feature(ui, '\u{E767}', "Озвучка чата", "сообщения, донаты и события голосом");
        feature(ui, '\u{E714}', "Оверлей для OBS", "алерты донатов, фолловов, подписок и цель — одной ссылкой");
        feature(ui, '\u{E8C7}', "Донаты", "DonationAlerts и Donatik без лишних виджетов");
        feature(ui, '\u{E99A}', "Бот и награды", "команды, таймеры, реакции на баллы канала");
        feature(ui, '\u{E789}', "Анонсы", "пост в Telegram и Discord, когда начинается стрим");
        feature(ui, '\u{EA18}', "Фильтр и модерация", "запрещённые слова, ссылки, бан в два клика");
    });
    ui.add_space(14.0);
    if big_btn(ui, "Начать") {
        app.onb_step = 1;
    }
    if link_btn(ui, "Пропустить знакомство") {
        app.onb_finish(false);
    }
}

fn step_twitch(app: &mut App, ui: &mut Ui) {
    let (logged, login) = {
        let c = app.cfg.lock().unwrap();
        (c.logged_in(), c.str("login"))
    };
    heading(ui, '\u{E77B}', "Вход в Twitch", "Нужен, чтобы писать в чат, видеть статистику, фолловы и награды, банить и менять название стрима.");
    if logged {
        Frame::new().fill(SURFACE).stroke(Stroke::new(1.0, BORDER)).corner_radius(12.0).inner_margin(Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                twitch_logo(ui, 28.0, ACCENT);
                ui.vertical(|ui| {
                    ui.label(RichText::new(&login).font(bold(16.0)).color(TEXT));
                    ui.label(RichText::new("вход выполнен ✓").size(12.5).color(Color32::from_rgb(0x3f, 0xb9, 0x50)));
                });
            });
        });
        ui.add_space(14.0);
        if big_btn(ui, "Дальше") {
            app.onb_step = 2;
        }
    } else if let Some(l) = &app.login {
        let (code, url, cancel) = (l.code.clone(), l.url.clone(), l.cancel.clone());
        Frame::new().fill(SURFACE).stroke(Stroke::new(1.0, BORDER)).corner_radius(12.0).inner_margin(Margin::same(14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("В браузере откроется Twitch — введите там код:").size(13.5).color(TEXT));
                ui.add_space(4.0);
                ui.label(RichText::new(&code).font(bold(32.0)).color(Color32::from_rgb(0xbf, 0x94, 0xff)));
                if ui.small_button("Скопировать код").clicked() {
                    ui.ctx().copy_text(code.clone());
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Ждём подтверждения…").size(12.5).color(DIM));
                });
            });
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("Открыть страницу ещё раз").clicked() {
                open_url(&url);
            }
            if ui.button("Отмена").clicked() {
                cancel.store(true, Ordering::Relaxed);
                app.login = None;
            }
        });
    } else {
        if big_btn(ui, "Войти через Twitch") {
            app.login_start();
        }
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new("Вход по коду на сайте Twitch — пароль программа не видит.").size(12.0).color(DIM)).wrap());
        ui.add_space(8.0);
        if link_btn(ui, "Пропустить — только читать чужой чат") {
            app.onb_step = 2;
        }
    }
}

fn step_channel(app: &mut App, ui: &mut Ui) {
    let (login, channel) = {
        let c = app.cfg.lock().unwrap();
        (c.str("login"), c.str("channel"))
    };
    heading(ui, '\u{E8F2}', "Чей чат показывать?", "Обычно — свой. Поменять можно в любой момент: ⚙ → Аккаунт и канал.");
    if app.channel_edit.is_empty() {
        app.channel_edit = if channel.is_empty() { login.clone() } else { channel.clone() };
    }
    Frame::new().fill(SURFACE).stroke(Stroke::new(1.0, BORDER)).corner_radius(12.0).inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("Ник канала на Twitch").size(13.0).color(DIM));
        ui.add(egui::TextEdit::singleline(&mut app.channel_edit).hint_text("например, ninja").desired_width(f32::INFINITY).font(FontId::proportional(16.0)));
        if !login.is_empty() && app.channel_edit.trim().to_lowercase() != login {
            if ui.small_button(format!("Мой канал: {login}")).clicked() {
                app.channel_edit = login.clone();
            }
        }
    });
    ui.add_space(14.0);
    let ch = app.channel_edit.trim().trim_start_matches('#').trim_start_matches("https://www.twitch.tv/").trim_start_matches("twitch.tv/").to_lowercase();
    if big_btn(ui, "Дальше") {
        if ch.is_empty() {
            app.toast("Введите ник канала");
        } else {
            if ch != channel {
                app.cfg.lock().unwrap().set("channel", json!(ch));
                app.clear_feed();
                app.reconnect();
            }
            app.onb_step = 3;
        }
    }
    if link_btn(ui, "← Назад") {
        app.onb_step = 1;
    }
}

fn step_obs(app: &mut App, ui: &mut Ui) {
    heading(ui, '\u{E714}', "Оверлей для OBS", "Одна ссылка показывает на стриме алерты донатов, фолловов, подписок, рейдов и цель сбора.");
    crate::ui_alerts::overlay_link(app, ui);
    ui.add_space(8.0);
    Frame::new().fill(SURFACE).stroke(Stroke::new(1.0, BORDER)).corner_radius(12.0).inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        for (n, t) in [
            ("1", "Скопируйте ссылку выше"),
            ("2", "В OBS: «Источники» → «+» → «Браузер»"),
            ("3", "Вставьте ссылку в поле URL, ширина 1920, высота 1080"),
            ("4", "Нажмите «Тестовый алерт» — он появится в OBS"),
        ] {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 11.0, SURFACE2);
                ui.painter().text(r.center(), Align2::CENTER_CENTER, n, bold(12.0), TEXT);
                ui.add(egui::Label::new(RichText::new(t).size(13.5).color(TEXT)).wrap());
            });
        }
        if ui.add(egui::Button::new(RichText::new("Тестовый алерт").size(13.5).color(TEXT)).fill(SURFACE2).corner_radius(8.0)).clicked() {
            app.test_alert("follow");
        }
    });
    ui.add_space(14.0);
    if big_btn(ui, "Дальше") {
        app.onb_step = 4;
    }
    if link_btn(ui, "Пропустить — настрою позже") {
        app.onb_step = 4;
    }
}

fn step_donations(app: &mut App, ui: &mut Ui) {
    heading(ui, '\u{E8C7}', "Донаты", "Подключите сервис, через который вам донатят — донаты появятся в чате, в OBS и будут озвучены.");
    crate::ui_alerts::settings_donations(app, ui);
    ui.add_space(14.0);
    if big_btn(ui, "Дальше") {
        app.onb_step = 5;
    }
    if link_btn(ui, "Пропустить — у меня нет донатов") {
        app.onb_step = 5;
    }
}

fn step_done(app: &mut App, ui: &mut Ui) {
    heading(ui, '\u{E930}', "Всё готово!", "Остальное — озвучка, бот, анонсы, фильтр — в ⚙ Настройках. Показать, где что в окне?");
    if big_btn(ui, "Показать, где что") {
        app.onb_finish(true);
    }
    if link_btn(ui, "Нет, сразу в чат") {
        app.onb_finish(false);
    }
}

// ===================================================================== тур по окну

const TOUR: &[(&str, &str, &str)] = &[
    ("chatters", "Зрители", "Кто сейчас в чате: поиск, роли, заметки о зрителях."),
    ("info", "Название и категория", "Поменять название стрима, категорию и теги, не открывая Twitch."),
    ("tts", "Озвучка", "Включить или выключить голос. Пока читается фраза, рядом появляется кнопка «пропустить»."),
    ("settings", "Настройки", "Донаты, оверлей OBS, бот, анонсы, автокатегория, фильтр — всё здесь."),
    ("feed", "Чат", "Нажмите на ник — откроется карточка зрителя: ответить, удалить сообщение, таймаут, бан, заметка."),
    ("composer", "Сообщение", "Пишите в чат. «/» — команды модерации, стрелка ↑ — прошлое сообщение."),
];

/// Подсветка элемента и подсказка поверх окна.
pub fn tour(app: &mut App, ctx: &egui::Context) {
    let Some(i) = app.tour else { return };
    let Some(&(key, title, text)) = TOUR.get(i as usize) else {
        app.tour = None;
        return;
    };
    let screen = ctx.content_rect();
    let Some(target) = app.ui_rects.get(key).copied() else {
        app.tour = Some(i + 1); // элемента нет на экране — следующий шаг
        return;
    };
    let hi = target.expand(4.0).intersect(screen.shrink(2.0));
    let mut next = false;
    let mut close = false;
    egui::Area::new(egui::Id::new("tour_dim")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        // перехватываем клики по всему окну
        let _ = ui.allocate_rect(screen, Sense::click());
        let p = ui.painter();
        let dim = Color32::from_black_alpha(170);
        p.rect_filled(Rect::from_min_max(screen.min, pos2(screen.max.x, hi.min.y)), 0.0, dim);
        p.rect_filled(Rect::from_min_max(pos2(screen.min.x, hi.max.y), screen.max), 0.0, dim);
        p.rect_filled(Rect::from_min_max(pos2(screen.min.x, hi.min.y), pos2(hi.min.x, hi.max.y)), 0.0, dim);
        p.rect_filled(Rect::from_min_max(pos2(hi.max.x, hi.min.y), pos2(screen.max.x, hi.max.y)), 0.0, dim);
        p.rect_stroke(hi, 8.0, Stroke::new(2.0, ACCENT), egui::StrokeKind::Outside);
    });
    // пузырь с текстом: под элементом, а если не влезает — над ним
    let bw = (screen.width() - 24.0).min(320.0);
    let below = hi.max.y + 170.0 < screen.max.y;
    let x = (hi.center().x - bw / 2.0).clamp(screen.min.x + 12.0, screen.max.x - bw - 12.0);
    let pos = if below { pos2(x, hi.max.y + 10.0) } else { pos2(x, hi.min.y - 10.0) };
    let pivot = if below { Align2::LEFT_TOP } else { Align2::LEFT_BOTTOM };
    egui::Area::new(egui::Id::new("tour_tip")).order(egui::Order::Tooltip).fixed_pos(pos).pivot(pivot).show(ctx, |ui| {
        Frame::new().fill(SURFACE).stroke(Stroke::new(1.0, ACCENT)).corner_radius(12.0).inner_margin(Margin::same(14)).show(ui, |ui| {
            ui.set_width(bw - 28.0);
            ui.label(RichText::new(title).font(bold(15.5)).color(TEXT));
            ui.add(egui::Label::new(RichText::new(text).size(13.5).color(TEXT)).wrap());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} из {}", i + 1, TOUR.len())).size(12.0).color(DIM));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let last = i as usize + 1 == TOUR.len();
                    if ui.add(egui::Button::new(RichText::new(if last { "Готово" } else { "Дальше" }).color(Color32::WHITE)).fill(ACCENT).corner_radius(8.0)).clicked() {
                        next = true;
                    }
                    if !last && ui.add(egui::Button::new(RichText::new("Пропустить").color(DIM)).frame(false)).clicked() {
                        close = true;
                    }
                });
            });
        });
    });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::ArrowRight)) {
        next = true;
    }
    if close {
        app.tour = None;
    } else if next {
        app.tour = Some(i + 1);
    }
}

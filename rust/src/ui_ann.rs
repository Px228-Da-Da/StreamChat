//! Настройки «Анонсы»: Telegram-бот и каналы, вебхуки Discord, вид поста, «после эфира», итоги эфира.

use crate::app::App;
use crate::ui::*;
use egui::{vec2, Align, Color32, Layout, RichText, TextEdit, Ui};
use serde_json::{json, Value};

fn a_get(app: &App, k: &str) -> Value {
    app.cfg.lock().unwrap().get(&format!("announce.{k}")).clone()
}
fn a_set(app: &App, k: &str, v: Value) {
    app.cfg.lock().unwrap().set(&format!("announce.{k}"), v);
}
fn a_str(app: &App, k: &str) -> String {
    a_get(app, k).as_str().unwrap_or("").to_string()
}

fn hint(ui: &mut Ui, t: &str) {
    ui.label(RichText::new(t).size(12.0).color(DIM));
}

fn bool_row(app: &App, ui: &mut Ui, key: &str, default: bool, label: &str, sub: &str) {
    let mut v = app.cfg.lock().unwrap().get(key).as_bool().unwrap_or(default);
    row(ui, label, sub, |ui| {
        if toggle(ui, &mut v).changed() {
            app.cfg.lock().unwrap().set(key, json!(v));
        }
    });
}

fn choice(app: &App, ui: &mut Ui, id: &str, key: &str, default: &str, opts: &[(&str, &str)]) {
    let cur = { let v = a_str(app, key); if v.is_empty() { default.to_string() } else { v } };
    let shown = opts.iter().find(|o| o.0 == cur).map(|o| o.1).unwrap_or(&cur).to_string();
    egui::ComboBox::from_id_salt(id).selected_text(shown).width(190.0).show_ui(ui, |ui| {
        for (k, name) in opts {
            if ui.selectable_label(cur == *k, *name).clicked() {
                a_set(app, key, json!(k));
            }
        }
    });
}

fn text_area(app: &App, ui: &mut Ui, key: &str) {
    let mut t = a_str(app, key);
    let r = ui.add(TextEdit::multiline(&mut t).desired_rows(4).desired_width(f32::INFINITY));
    if r.changed() {
        a_set(app, key, json!(t));
    }
}

fn small_btn(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).size(13.0).color(TEXT)).fill(SURFACE2).corner_radius(7.0))
}
fn main_btn(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).size(13.5).color(Color32::WHITE)).fill(ACCENT).corner_radius(7.0).min_size(vec2(0.0, 28.0)))
}

fn premium_block(app: &mut App, ui: &mut Ui) {
    ui.label(RichText::new("Премиум-эмодзи").font(bold(13.5)).color(TEXT));
    bool_row(app, ui, "announce.premium_on", true, "Заменять эмодзи на премиум", "Нужен Telegram Premium у создателя бота");
    let mut list: Vec<Value> = a_get(app, "premium_emoji").as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        hint(ui, "Отправьте боту в личку сообщение с премиум-эмодзи — он их запомнит и ответит ими же. Потом такой же обычный эмодзи в тексте поста (например 🔴) уйдёт в Telegram премиумным.");
        return;
    }
    hint(ui, "Обычный эмодзи в тексте поста и итогов заменяется на премиум. Новые — пришлите боту ещё. В каналы от бота Telegram пускает только обычные — для премиума в канале включите публикацию от аккаунта ниже.");
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        for (i, p) in list.iter().enumerate() {
            let e = p["emoji"].as_str().unwrap_or("?");
            let b = egui::Button::new(RichText::new(format!("{e}  ✕")).size(14.0).color(TEXT)).fill(SURFACE2).corner_radius(12.0);
            if ui.add(b).on_hover_text(format!("id {} — нажмите, чтобы убрать", p["id"].as_str().unwrap_or(""))).clicked() {
                remove = Some(i);
            }
        }
    });
    if let Some(i) = remove {
        list.remove(i);
        a_set(app, "premium_emoji", Value::Array(list));
    }
}

fn account_block(app: &mut App, ui: &mut Ui) {
    ui.label(RichText::new("Публикация от вашего аккаунта").font(bold(13.5)).color(TEXT));
    let name = a_str(app, "tgu_name");
    let err = app.ann_st.tgu.error.clone();
    if !name.is_empty() {
        bool_row(app, ui, "announce.tgu_on", false, &format!("Публиковать в каналы от {name}"), "Премиум-эмодзи в каналах. Кнопки поста вешает бот");
        ui.horizontal(|ui| {
            if small_btn(ui, if app.ann_st.tgu.busy { "Проверяем…" } else { "Проверить вход" }).clicked() && !app.ann_st.tgu.busy {
                app.tgu_check();
            }
            if small_btn(ui, "Выйти из аккаунта").clicked() {
                app.tgu_logout();
            }
        });
        hint(ui, "Аккаунт должен быть администратором канала с правом публиковать. Вход хранится в папке %APPDATA%\\StreamChatRS — это полный доступ к аккаунту, никому её не передавайте.");
        if !err.is_empty() {
            ui.label(RichText::new(err).size(12.0).color(RED));
        }
        return;
    }
    let busy = app.ann_st.tgu.busy;
    let w = ui.available_width();
    match app.ann_st.tgu.stage {
        0 => {
            ui.add(egui::Label::new(RichText::new("Бот не может ставить премиум-эмодзи в каналах, а ваш аккаунт с Premium — может. Пост выглядит как обычный пост канала.").size(12.0).color(DIM)).wrap());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("1. Откройте").size(12.5).color(TEXT));
                ui.hyperlink_to("my.telegram.org", "https://my.telegram.org/apps");
                ui.label(RichText::new("→ войдите → «API development tools» → создайте приложение (любое название) и скопируйте api_id и api_hash.").size(12.5).color(TEXT));
            });
            let l = &mut app.ann_st.tgu;
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut l.api_id).hint_text("api_id").desired_width(110.0));
                ui.add(TextEdit::singleline(&mut l.api_hash).hint_text("api_hash").password(true).desired_width((w - 130.0).max(120.0)));
            });
            ui.label(RichText::new("2. Номер телефона аккаунта — Telegram пришлёт код в приложение.").size(12.5).color(TEXT));
            let mut go = false;
            ui.horizontal(|ui| {
                let r = ui.add(TextEdit::singleline(&mut l.phone).hint_text("+380…").desired_width((w - 140.0).max(120.0)));
                go = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                go |= main_btn(ui, if busy { "Отправляем…" } else { "Получить код" }).clicked();
            });
            if go && !busy {
                app.tgu_send_code();
            }
        }
        1 => {
            ui.label(RichText::new("Введите код, который пришёл в Telegram (в чат «Telegram»).").size(12.5).color(TEXT));
            let mut go = false;
            ui.horizontal(|ui| {
                let r = ui.add(TextEdit::singleline(&mut app.ann_st.tgu.code).hint_text("12345").desired_width(120.0));
                go = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                go |= main_btn(ui, if busy { "Входим…" } else { "Войти" }).clicked();
                if small_btn(ui, "Отмена").clicked() {
                    app.tgu_cancel();
                }
            });
            if go && !busy {
                app.tgu_sign_in();
            }
        }
        _ => {
            let h = app.ann_st.tgu.hint.clone();
            ui.label(RichText::new(if h.is_empty() { "Включена двухэтапная проверка — введите облачный пароль.".to_string() } else { format!("Введите облачный пароль (подсказка: {h}).") }).size(12.5).color(TEXT));
            let mut go = false;
            ui.horizontal(|ui| {
                let r = ui.add(TextEdit::singleline(&mut app.ann_st.tgu.password).password(true).desired_width((w - 200.0).max(120.0)));
                go = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                go |= main_btn(ui, if busy { "Входим…" } else { "Войти" }).clicked();
                if small_btn(ui, "Отмена").clicked() {
                    app.tgu_cancel();
                }
            });
            if go && !busy {
                app.tgu_password();
            }
        }
    }
    if !err.is_empty() {
        ui.label(RichText::new(err).size(12.0).color(RED));
    }
}

// ===================================================================== экран «Анонсы»: шаги вместо стены настроек

const GREEN: Color32 = Color32::from_rgb(0x2e, 0xc2, 0x7e);
const AMBER: Color32 = Color32::from_rgb(0xf0, 0xb2, 0x32);

/// Шапка шага: кружок с номером (или галочкой), название, краткое состояние, стрелка. Возвращает «нажали».
fn step_header(ui: &mut Ui, n: u8, title: &str, status: &str, done: bool, optional: bool, open: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect.expand2(vec2(6.0, 0.0)), 8.0, SURFACE2);
    }
    let c = rect.left_center() + vec2(13.0, 0.0);
    let (fill, txt) = if done { (GREEN, Color32::WHITE) } else if optional { (SURFACE2, DIM) } else { (ACCENT, Color32::WHITE) };
    p.circle_filled(c, 12.0, fill);
    if done {
        p.text(c, egui::Align2::CENTER_CENTER, '\u{E73E}', icons(12.0), txt);
    } else {
        p.text(c, egui::Align2::CENTER_CENTER, n.to_string(), egui::FontId::proportional(13.0), txt);
    }
    let x = rect.left() + 36.0;
    p.text(egui::pos2(x, rect.top() + 6.0), egui::Align2::LEFT_TOP, title, bold(14.5), TEXT);
    let st_color = if done || optional { DIM } else { AMBER };
    let max_w = rect.right() - x - 28.0;
    let st = egui::WidgetText::from(RichText::new(status).size(12.0).color(st_color))
        .into_galley(ui, Some(egui::TextWrapMode::Truncate), max_w, egui::TextStyle::Body);
    ui.painter().galley(egui::pos2(x, rect.top() + 25.0), st, st_color);
    ui.painter().text(rect.right_center() - vec2(6.0, 0.0), egui::Align2::RIGHT_CENTER, if open { '\u{E70E}' } else { '\u{E70D}' }, icons(11.0), DIM);
    resp.clicked()
}

struct StepInfo {
    bot_ok: bool,
    places: usize,
    bot_status: String,
    places_status: String,
}

fn step_info(app: &App) -> StepInfo {
    let token = !a_str(app, "tg_token").is_empty();
    let owner = !a_get(app, "tg_owner").is_null();
    let bot = a_str(app, "tg_bot");
    let on = |v: &Value| v["enabled"].as_bool().unwrap_or(true);
    let tg = a_get(app, "tg_chats").as_array().map(|a| a.iter().filter(|c| on(c)).count()).unwrap_or(0);
    let dc = a_get(app, "dc_hooks").as_array().map(|a| a.iter().filter(|c| on(c)).count()).unwrap_or(0);
    let bot_status = if !token {
        "не подключён — займёт минуту".to_string()
    } else if !owner {
        format!("откройте @{bot} и нажмите «Запустить»")
    } else {
        format!("@{bot} · тесты и итоги — вам в личку")
    };
    let mut parts = vec![];
    let pl = |n: usize, one: &str, few: &str, many: &str| -> String {
        let w = if n % 10 == 1 && n % 100 != 11 { one } else if (2..=4).contains(&(n % 10)) && !(12..=14).contains(&(n % 100)) { few } else { many };
        format!("{n} {w}")
    };
    if tg > 0 {
        parts.push(format!("Telegram — {}", pl(tg, "канал", "канала", "каналов")));
    }
    if dc > 0 {
        parts.push(format!("Discord — {}", pl(dc, "вебхук", "вебхука", "вебхуков")));
    }
    let places_status = if parts.is_empty() { "пока никуда — добавьте канал".to_string() } else { parts.join(" · ") };
    StepInfo { bot_ok: token && owner, places: tg + dc, bot_status, places_status }
}

pub fn settings_announce(app: &mut App, ui: &mut Ui) {
    let info = step_info(app);
    // при открытии вкладки раскрываем первый недоделанный шаг
    if !app.ann_st.step_init {
        app.ann_st.step_init = true;
        app.ann_st.open_step = if !info.bot_ok { 1 } else if info.places == 0 { 2 } else { 0 };
    }

    // ---- главное: включено ли и всё ли готово
    section(ui, "", |ui| {
        bool_row(app, ui, "announce.enabled", false, "Анонс начала эфира", "Запускаете стрим — пост сам уходит в Telegram и Discord");
        let enabled = app.cfg.lock().unwrap().bool("announce.enabled");
        let (color, text) = if !info.bot_ok && info.places == 0 {
            (AMBER, "Чтобы заработало: подключите бота (шаг 1) и выберите, куда публиковать (шаг 2).".to_string())
        } else if !info.bot_ok && a_str(app, "tg_token").is_empty() && info.places > 0 {
            (GREEN, format!("Готово: пост уйдёт в Discord ({}).", info.places))
        } else if !info.bot_ok {
            (AMBER, "Осталось: подключить бота Telegram (шаг 1).".to_string())
        } else if info.places == 0 {
            (AMBER, "Осталось: выбрать, куда публиковать (шаг 2).".to_string())
        } else if !enabled {
            (DIM, "Всё настроено — включите переключатель выше.".to_string())
        } else {
            (GREEN, format!("Готово: при запуске стрима пост уйдёт сюда — {}.", info.places_status))
        };
        ui.label(RichText::new(text).size(12.5).color(color));
    });

    ui.add_space(10.0);
    let mut toggle_step = 0u8;
    let open = app.ann_st.open_step;
    let card = |ui: &mut Ui, f: &mut dyn FnMut(&mut Ui)| {
        egui::Frame::new().fill(SURFACE).stroke(egui::Stroke::new(1.0, BORDER)).corner_radius(12.0)
            .inner_margin(egui::Margin::symmetric(12, 4)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                f(ui);
            });
        ui.add_space(8.0);
    };

    // ---- 1. бот
    card(ui, &mut |ui| {
        if step_header(ui, 1, "Бот Telegram", &info.bot_status, info.bot_ok, false, open == 1) {
            toggle_step = 1;
        }
        if open == 1 {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            step_bot(app, ui);
            ui.add_space(8.0);
        }
    });

    // ---- 2. куда
    card(ui, &mut |ui| {
        if step_header(ui, 2, "Куда публиковать", &info.places_status, info.places > 0, false, open == 2) {
            toggle_step = 2;
        }
        if open == 2 {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            step_where(app, ui);
            ui.add_space(8.0);
        }
    });

    // ---- 3. пост
    let style = a_str(app, "image");
    let style_name = crate::post_images::LIVE_STYLES.iter().find(|s| s.0 == style).map(|s| s.1).unwrap_or(if style == "custom" { "своя картинка" } else { "Кадр и игра" });
    let nb = a_get(app, "buttons").as_array().map(|a| a.len()).unwrap_or(0);
    let post_status = format!("картинка: {} · кнопок: {nb}", style_name.to_lowercase());
    card(ui, &mut |ui| {
        if step_header(ui, 3, "Как выглядит пост", &post_status, true, false, open == 3) {
            toggle_step = 3;
        }
        if open == 3 {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            step_post(app, ui);
            ui.add_space(8.0);
        }
    });

    // ---- 4. после эфира
    let after = match a_str(app, "after_mode").as_str() {
        "keep" => "пост остаётся как есть",
        "delete" => "пост удаляется",
        _ => "пост меняется на «эфир окончен»",
    };
    let after_status = format!("{after} · обновление во время эфира: {}", if app.cfg.lock().unwrap().get("announce.update_live").as_bool().unwrap_or(true) { "да" } else { "нет" });
    card(ui, &mut |ui| {
        if step_header(ui, 4, "Во время и после эфира", &after_status, true, false, open == 4) {
            toggle_step = 4;
        }
        if open == 4 {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            step_after(app, ui);
            ui.add_space(8.0);
        }
    });

    // ---- 5. итоги
    let sum_on = app.cfg.lock().unwrap().get("summary.enabled").as_bool().unwrap_or(true);
    card(ui, &mut |ui| {
        if step_header(ui, 5, "Итоги эфира вам в личку", if sum_on { "включены" } else { "выключены" }, sum_on && info.bot_ok, !sum_on, open == 5) {
            toggle_step = 5;
        }
        if open == 5 {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            step_summary(app, ui);
            ui.add_space(8.0);
        }
    });

    // ---- дополнительно
    let prem = a_get(app, "premium_emoji").as_array().map(|a| a.len()).unwrap_or(0);
    let acc = a_str(app, "tgu_name");
    let extra_status = match (prem, acc.is_empty()) {
        (0, true) => "премиум-эмодзи и публикация от вашего аккаунта".to_string(),
        (n, true) => format!("премиум-эмодзи: {n}"),
        (n, false) => format!("премиум-эмодзи: {n} · аккаунт {acc}"),
    };
    card(ui, &mut |ui| {
        if step_header(ui, 6, "Дополнительно (необязательно)", &extra_status, false, true, open == 6) {
            toggle_step = 6;
        }
        if open == 6 {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            if !info.bot_ok {
                hint(ui, "Сначала подключите бота (шаг 1).");
            } else {
                premium_block(app, ui);
                ui.add_space(6.0);
                ui.separator();
                account_block(app, ui);
            }
            ui.add_space(8.0);
        }
    });

    if toggle_step != 0 {
        app.ann_st.open_step = if app.ann_st.open_step == toggle_step { 0 } else { toggle_step };
    }
}

fn step_bot(app: &mut App, ui: &mut Ui) {
    let token = a_str(app, "tg_token");
    let bot = a_str(app, "tg_bot");
    if token.is_empty() {
        ui.label(RichText::new("Бот публикует посты в ваши каналы. Создаётся за минуту:").size(13.0).color(TEXT));
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("1. Откройте").size(12.5).color(TEXT));
            ui.hyperlink_to("@BotFather", "https://t.me/BotFather");
            ui.label(RichText::new("в Telegram → отправьте /newbot → придумайте имя.").size(12.5).color(TEXT));
        });
        ui.label(RichText::new("2. Он пришлёт токен (длинная строка с двоеточием) — вставьте его сюда:").size(12.5).color(TEXT));
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut app.ann_st.token_edit).password(true).hint_text("123456:ABC…").desired_width(ui.available_width() - 110.0));
            if main_btn(ui, "Подключить").clicked() {
                app.tg_connect();
            }
        });
    } else {
        row(ui, &format!("Бот @{bot}"), "", |ui| {
            if small_btn(ui, "Отключить").clicked() {
                app.tg_unlink();
            }
        });
        if a_get(app, "tg_owner").is_null() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Последний шаг: откройте").size(13.0).color(TEXT));
                ui.hyperlink_to(format!("t.me/{bot}"), format!("https://t.me/{bot}"));
                ui.label(RichText::new("и нажмите «Запустить» — бот узнает вас, туда будут приходить тесты и итоги.").size(13.0).color(TEXT));
            });
        } else {
            hint(ui, &format!("Ваш аккаунт: {} — тесты и итоги приходят туда.", a_str(app, "tg_owner_name")));
        }
    }
    if !app.ann_st.tg_error.is_empty() {
        ui.label(RichText::new(crate::announce::safe_err(&app.ann_st.tg_error, &token)).size(12.0).color(RED));
    }
}

fn step_where(app: &mut App, ui: &mut Ui) {
    let has_bot = !a_str(app, "tg_token").is_empty();
    ui.label(RichText::new("Telegram").font(bold(13.5)).color(TEXT));
    if !has_bot {
        hint(ui, "Для Telegram сначала подключите бота (шаг 1). Discord — ниже, бот для него не нужен.");
    } else {
        let mut chats: Vec<Value> = a_get(app, "tg_chats").as_array().cloned().unwrap_or_default();
        let (mut changed, mut remove, mut test) = (false, None, None);
        if chats.is_empty() {
            hint(ui, "Добавьте бота в свой канал администратором (с правом «Публикация сообщений») — канал появится здесь сам. Или впишите @канал ниже.");
        }
        for (i, c) in chats.iter_mut().enumerate() {
            let mut on = c["enabled"].as_bool().unwrap_or(true);
            let title = c["title"].as_str().unwrap_or("канал").to_string();
            let sub = match (c["type"].as_str().unwrap_or(""), c["username"].as_str().unwrap_or("")) {
                ("channel", "") => "канал".to_string(),
                ("channel", u) => format!("канал @{u}"),
                (_, "") => "группа".to_string(),
                (_, u) => format!("группа @{u}"),
            };
            ui.horizontal(|ui| {
                if toggle(ui, &mut on).on_hover_text("Выключенный канал анонсы не получает, но «Тест» работает").changed() {
                    c["enabled"] = json!(on);
                    changed = true;
                }
                ui.vertical(|ui| {
                    ui.label(RichText::new(&title).size(14.0).color(TEXT));
                    hint(ui, &sub);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(icon_text('\u{E74D}', 13.0, DIM)).frame(false)).on_hover_text("Убрать").clicked() {
                        remove = Some(i);
                    }
                    if small_btn(ui, "Тест").on_hover_text("Отправить пробный пост прямо в этот канал").clicked() {
                        test = Some(c["id"].clone());
                    }
                });
            });
        }
        if let Some(i) = remove {
            chats.remove(i);
            changed = true;
        }
        if changed {
            a_set(app, "tg_chats", Value::Array(chats));
        }
        if let Some(id) = test {
            app.ann_test_chat(id);
        }
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut app.ann_st.chat_ref).hint_text("@канал или t.me/канал").desired_width(ui.available_width() - 110.0));
            if small_btn(ui, "Добавить").clicked() {
                app.tg_add_chat();
            }
        });
    }

    ui.add_space(4.0);
    ui.separator();
    ui.label(RichText::new("Discord (необязательно)").font(bold(13.5)).color(TEXT));
    let mut hooks: Vec<Value> = a_get(app, "dc_hooks").as_array().cloned().unwrap_or_default();
    let (mut changed, mut remove) = (false, None);
    if hooks.is_empty() {
        hint(ui, "Канал Discord → ⚙ Настроить канал → Интеграции → Вебхуки → Новый вебхук → «Копировать URL вебхука».");
    }
    for (i, h) in hooks.iter_mut().enumerate() {
        let mut on = h["enabled"].as_bool().unwrap_or(true);
        ui.horizontal(|ui| {
            if toggle(ui, &mut on).changed() {
                h["enabled"] = json!(on);
                changed = true;
            }
            ui.label(RichText::new(h["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("Вебхук")).size(14.0).color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(egui::Button::new(icon_text('\u{E74D}', 13.0, DIM)).frame(false)).on_hover_text("Убрать").clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        hooks.remove(i);
        changed = true;
    }
    if changed {
        a_set(app, "dc_hooks", Value::Array(hooks.clone()));
    }
    ui.horizontal(|ui| {
        ui.add(TextEdit::singleline(&mut app.ann_st.dc_name).hint_text("Название").desired_width(100.0));
        ui.add(TextEdit::singleline(&mut app.ann_st.dc_url).hint_text("https://discord.com/api/webhooks/…").desired_width(ui.available_width() - 110.0));
        if small_btn(ui, "Добавить").clicked() {
            let url = app.ann_st.dc_url.trim().to_string();
            if !(url.starts_with("https://discord.com/api/webhooks/") || url.starts_with("https://discordapp.com/api/webhooks/") || url.starts_with("https://ptb.discord.com/api/webhooks/") || url.starts_with("https://canary.discord.com/api/webhooks/")) {
                app.toast("Это не похоже на ссылку вебхука Discord");
            } else {
                let name = if app.ann_st.dc_name.trim().is_empty() { format!("Вебхук {}", hooks.len() + 1) } else { app.ann_st.dc_name.trim().to_string() };
                hooks.push(json!({"name": name, "url": url, "enabled": true}));
                a_set(app, "dc_hooks", Value::Array(hooks.clone()));
                app.ann_st.dc_url.clear();
                app.ann_st.dc_name.clear();
            }
        }
    });
    if !hooks.is_empty() && small_btn(ui, "Тест в Discord").clicked() {
        app.ann_test("dc", "live");
    }
}

fn step_post(app: &mut App, ui: &mut Ui) {
    let mut styles: Vec<(&str, &str)> = crate::post_images::LIVE_STYLES.to_vec();
    styles.insert(styles.len() - 1, ("custom", "Своя картинка"));
    row(ui, "Картинка", "", |ui| choice(app, ui, "ann_img", "image", "combo", &styles));
    if a_str(app, "image") == "custom" {
        let path = a_str(app, "custom_image");
        row(ui, if path.is_empty() { "Файл не выбран" } else { "Файл" }, &path, |ui| {
            if small_btn(ui, "Выбрать…").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Картинка", &["png", "jpg", "jpeg", "webp", "gif"]).pick_file() {
                    a_set(app, "custom_image", json!(p.to_string_lossy()));
                }
            }
        });
    }
    ui.horizontal(|ui| {
        if small_btn(ui, if app.ann_st.preview_busy { "Рисуем…" } else { "Показать картинку" }).clicked() {
            app.ann_preview("live");
        }
        if app.ann_st.preview.is_some() && small_btn(ui, "Скрыть").clicked() {
            app.ann_st.preview = None;
        }
    });
    if let Some((key, bytes)) = &app.ann_st.preview {
        let w = ui.available_width().min(520.0);
        ui.add(egui::Image::from_bytes(format!("bytes://ann_{key}_{}.jpg", bytes.len()), bytes.clone()).max_width(w).corner_radius(8.0));
    }
    ui.label(RichText::new("Текст поста").font(bold(13.5)).color(TEXT));
    text_area(app, ui, "live_text");
    hint(ui, "Подставится само: {channel} — ник, {title} — название стрима, {game} — игра, {url} — ссылка, {date} — дата.\nОформление: <b>жирный</b>, <i>курсив</i>, <a href=\"{url}\">ссылка</a>.");
    ui.label(RichText::new("Кнопки под постом").font(bold(13.5)).color(TEXT));
    let mut buttons: Vec<Value> = a_get(app, "buttons").as_array().cloned().unwrap_or_default();
    let (mut changed, mut remove) = (false, None);
    for (i, b) in buttons.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let mut t = b["text"].as_str().unwrap_or("").to_string();
            let mut u = b["url"].as_str().unwrap_or("").to_string();
            changed |= ui.add(TextEdit::singleline(&mut t).hint_text("Текст").desired_width(100.0)).changed();
            changed |= ui.add(TextEdit::singleline(&mut u).hint_text("{url} или https://…").desired_width(ui.available_width() - 40.0)).changed();
            b["text"] = json!(t);
            b["url"] = json!(u);
            if ui.add(egui::Button::new(icon_text('\u{E74D}', 13.0, DIM)).frame(false)).on_hover_text("Убрать").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        buttons.remove(i);
        changed = true;
    }
    if buttons.len() < 6 && small_btn(ui, "+ Кнопка").clicked() {
        buttons.push(json!({"text": "Смотреть", "url": "{url}"}));
        changed = true;
    }
    if changed {
        a_set(app, "buttons", Value::Array(buttons));
    }
    if !a_str(app, "tg_token").is_empty() {
        ui.add_space(4.0);
        if main_btn(ui, "Прислать пример мне в Telegram").on_hover_text("Пост придёт вам в личку бота — в каналы ничего не уйдёт").clicked() {
            app.ann_test("tg", "live");
        }
    }
}

fn step_after(app: &mut App, ui: &mut Ui) {
    bool_row(app, ui, "announce.update_live", true, "Обновлять пост во время эфира", "Сменили название или игру — пост поправится сам");
    row(ui, "Когда эфир закончился", "", |ui| {
        choice(app, ui, "ann_after", "after_mode", "edit", &[("edit", "Заменить на «эфир окончен»"), ("keep", "Оставить как есть"), ("delete", "Удалить")]);
    });
    if a_str(app, "after_mode") == "edit" || a_str(app, "after_mode").is_empty() {
        row(ui, "Картинка после эфира", "", |ui| choice(app, ui, "ann_after_img", "after_image", "same", &[("same", "Та же"), ("offline", "Баннер «офлайн»")]));
        ui.label(RichText::new("Текст после эфира").font(bold(13.5)).color(TEXT));
        text_area(app, ui, "after_text");
        hint(ui, "Можно ещё: {duration} — сколько шёл эфир, {peak} — пик зрителей.");
        if !a_str(app, "tg_token").is_empty() && small_btn(ui, "Прислать пример мне в Telegram").clicked() {
            app.ann_test("tg", "after");
        }
    }
    let mut pause = a_get(app, "pause_min").as_f64().unwrap_or(3.0);
    row(ui, "Если стрим упал", "Вернулись за это время — пост остаётся прежним, нового анонса не будет", |ui| {
        if ui.add(egui::Slider::new(&mut pause, 1.0..=30.0).suffix(" мин").step_by(1.0)).changed() {
            a_set(app, "pause_min", json!(pause));
        }
    });
}

fn step_summary(app: &mut App, ui: &mut Ui) {
    bool_row(app, ui, "summary.enabled", true, "Присылать итоги", "После эфира: длительность, пик зрителей, чат, фолловеры, донаты, рейды");
    if app.sum_data.is_object() && app.sum_data["ended_at"].is_null() {
        let m = app.sum_data["messages"].as_i64().unwrap_or(0);
        let f = app.sum_data["follows"].as_i64().unwrap_or(0);
        hint(ui, &format!("Идёт подсчёт: {m} сообщений, {f} новых фолловеров"));
    }
    if a_str(app, "tg_token").is_empty() {
        hint(ui, "Итоги приходят в личку бота — сначала подключите его (шаг 1).");
    } else if small_btn(ui, "Прислать итоги сейчас (пример)").clicked() {
        app.sum_test();
    }
}

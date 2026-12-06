//! Настройки «Бот»: команды, таймеры, действия на награды и донаты.

use crate::app::App;
use crate::ui::*;
use egui::{vec2, Align, Color32, Layout, RichText, Ui};
use serde_json::{json, Value};

const KINDS: [(&str, &str); 4] = [("commands", "Команды"), ("timers", "Таймеры"), ("rewards", "Награды"), ("donations", "Донаты")];

fn list(app: &App, kind: &str) -> Vec<Value> {
    app.cfg.lock().unwrap().get(&format!("bot.{kind}")).as_array().cloned().unwrap_or_default()
}

fn save_item(app: &mut App, kind: &str, item: Value) {
    let mut items = list(app, kind);
    let id = item["id"].as_str().unwrap_or("").to_string();
    if let Some(x) = items.iter_mut().find(|x| !id.is_empty() && x["id"].as_str() == Some(&id)) {
        *x = item;
    } else {
        let mut n = item;
        n["id"] = json!(uuid::Uuid::new_v4().simple().to_string()[..12].to_string());
        items.push(n);
    }
    app.cfg.lock().unwrap().set(&format!("bot.{kind}"), Value::Array(items));
}

fn title_of(kind: &str, it: &Value) -> String {
    match kind {
        "commands" => it["triggers"][0].as_str().unwrap_or("Команда").to_string(),
        "rewards" => it["title"].as_str().unwrap_or("Награда").to_string(),
        "donations" => {
            let a = it["amount"].as_f64().unwrap_or(0.0);
            let cur = it["currency"].as_str().unwrap_or("");
            let words = it["contains"].as_str().unwrap_or("");
            format!("{}{a}{}{}", if it["mode"] == "min" { "от " } else { "" }, if cur.is_empty() { String::new() } else { format!(" {cur}") },
                if words.is_empty() { String::new() } else { format!(" · «{words}»") })
        }
        _ => it["name"].as_str().unwrap_or("Таймер").to_string(),
    }
}

fn sub_of(app: &App, kind: &str, it: &Value) -> String {
    let mut parts = vec![];
    match kind {
        "commands" => {
            let n = it["triggers"].as_array().map(|a| a.len()).unwrap_or(0);
            if n > 1 {
                parts.push(format!("ещё {} написаний", n - 1));
            }
            if it["gcd"].as_i64().unwrap_or(0) > 0 || it["ucd"].as_i64().unwrap_or(0) > 0 {
                parts.push(format!("кд {}/{} с", it["gcd"].as_i64().unwrap_or(0), it["ucd"].as_i64().unwrap_or(0)));
            }
            if it["mod_only"].as_bool().unwrap_or(false) {
                parts.push("только модеры".into());
            }
        }
        "timers" => {
            let iv = it["interval"].as_f64().unwrap_or(30.0);
            parts.push(format!("раз в {iv} мин{}", if it["only_live"].as_bool().unwrap_or(true) { ", в эфире" } else { "" }));
            let id = it["id"].as_str().unwrap_or("");
            if let Some(last) = app.cfg.lock().unwrap().get(&format!("bot.timer_last.{id}")).as_f64() {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
                let left = ((last + iv * 60.0 - now) / 60.0).round() as i64;
                parts.push(if left > 0 { format!("следующее через {left} мин") } else if it["only_live"].as_bool().unwrap_or(true) && !app.stats.live { "ждёт начала эфира".into() } else { "отправится в течение 15 с".into() });
            }
        }
        _ => {}
    }
    if let Some(r) = it["reply"].as_str().filter(|r| !r.is_empty()) {
        let short: String = r.chars().take(40).collect();
        parts.push(format!("«{short}{}»", if r.chars().count() > 40 { "…" } else { "" }));
    }
    let runs: Vec<String> = it["run"].as_array().cloned().unwrap_or_default().iter()
        .map(|r| {
            let a = r["args"].as_str().filter(|a| !a.is_empty()).or(r["exe"].as_str()).unwrap_or("");
            std::path::Path::new(a.trim_matches('"')).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
        })
        .collect();
    if !runs.is_empty() {
        parts.push(format!("запуск: {}", runs.join(", ")));
    }
    parts.join(" · ")
}

pub fn settings_bot(app: &mut App, ui: &mut Ui) {
    if app.bot.edit.is_some() {
        return editor(app, ui);
    }
    // награды за баллы: статус подключения
    section(ui, "Награды за баллы канала", |ui| {
        let st = app.bot.es_state.clone();
        let (color, label, sub) = match st.0.as_str() {
            "on" => (Color32::from_rgb(0x3f, 0xb9, 0x50), "подключено", "награды приходят в чат, в OBS и запускают действия".to_string()),
            "connecting" => (Color32::from_rgb(0xf5, 0xa6, 0x23), "подключаемся…", st.1.clone()),
            "need_login" => (Color32::from_rgb(0xff, 0x5c, 0x5c), "нужен доступ", "⚙ → Аккаунт → «Выйти» и снова «Войти через Twitch»".to_string()),
            _ => (DIM, "выключено", if st.1.is_empty() { "войдите в Twitch и откройте свой канал".to_string() } else { st.1.clone() }),
        };
        ui.horizontal_wrapped(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 18.0), egui::Sense::hover());
            ui.painter().circle_filled(r.center(), 4.5, color);
            ui.label(RichText::new(label).font(bold(14.0)).color(TEXT));
            ui.label(RichText::new(sub).size(12.5).color(DIM));
        });
        toggle_row(app, ui, "tts.read_rewards", "Озвучивать награды", "«Ник получает награду …»");
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        for (k, name) in KINDS {
            let n = list(app, k).len();
            let sel = app.bot.tab == k;
            let label = if n > 0 { format!("{name} {n}") } else { name.to_string() };
            let b = egui::Button::new(RichText::new(label).size(14.0).color(if sel { TEXT } else { DIM }))
                .fill(if sel { SURFACE2 } else { Color32::TRANSPARENT }).corner_radius(8.0).min_size(vec2(80.0, 30.0));
            if ui.add(b).clicked() {
                app.bot.tab = k.to_string();
            }
        }
    });
    let kind = app.bot.tab.clone();
    let items = list(app, &kind);
    section(ui, "", |ui| {
        if items.is_empty() {
            ui.label(RichText::new("Пока пусто").color(DIM));
        }
        for it in &items {
            let sub = sub_of(app, &kind, it);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let mut t = RichText::new(title_of(&kind, it)).font(bold(14.5)).color(TEXT);
                    if !it["enabled"].as_bool().unwrap_or(true) {
                        t = t.color(DIM);
                    }
                    ui.label(t);
                    if !sub.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&sub).size(12.0).color(DIM)).truncate());
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("✏").on_hover_text("Изменить").clicked() {
                        app.bot.edit = Some((kind.clone(), it.clone()));
                    }
                    if ui.small_button("▶").on_hover_text("Выполнить сейчас (проверка)").clicked() {
                        let me = if app.me_display.is_empty() { app.cfg.lock().unwrap().str("login") } else { app.me_display.clone() };
                        let user = format!("@{me}");
                        if kind == "timers" {
                            app.bot_fire_timer(it);
                        } else {
                            let amount = it["amount"].as_f64().unwrap_or(100.0).to_string();
                            let reward = it["title"].as_str().unwrap_or("").to_string();
                            app.bot_action(it, &[("user", &user), ("display", &me), ("args", ""), ("amount", &amount), ("reward", &reward)]);
                        }
                        app.toast("Выполнено");
                    }
                    let mut on = it["enabled"].as_bool().unwrap_or(true);
                    if toggle(ui, &mut on).changed() {
                        let mut n = it.clone();
                        n["enabled"] = json!(on);
                        save_item(app, &kind, n);
                    }
                });
            });
            ui.separator();
        }
        let add_label = match kind.as_str() {
            "commands" => "+ Добавить команду",
            "timers" => "+ Добавить таймер",
            "rewards" => "+ Добавить действие на награду",
            _ => "+ Добавить правило доната",
        };
        if ui.button(add_label).clicked() {
            let blank = match kind.as_str() {
                "commands" => json!({"triggers": ["!"], "reply": "", "run": [], "gcd": 30, "ucd": 60, "mod_only": false, "enabled": true}),
                "timers" => json!({"name": "Таймер", "reply": "", "run": [], "interval": 30, "min_lines": 5, "only_live": true, "enabled": true}),
                "rewards" => json!({"title": "", "reply": "", "run": [], "enabled": true}),
                _ => json!({"name": "", "amount": 100, "mode": "exact", "contains": "", "currency": "", "reply": "", "run": [], "enabled": true}),
            };
            app.bot.edit = Some((kind.clone(), blank));
        }
    });
    ui.label(RichText::new("В ответе: {user} — @ник, {display} — имя, {args} — текст после команды, {amount} — сумма доната, {reward} — название награды.").size(12.0).color(DIM));
}

fn text_field(ui: &mut Ui, label: &str, v: &mut Value, key: &str, hint: &str, multiline: bool) {
    ui.label(RichText::new(label).color(TEXT));
    let mut s = v[key].as_str().unwrap_or("").to_string();
    let w = if multiline {
        ui.add(egui::TextEdit::multiline(&mut s).hint_text(hint).desired_rows(2).desired_width(f32::INFINITY))
    } else {
        ui.add(egui::TextEdit::singleline(&mut s).hint_text(hint).desired_width(f32::INFINITY))
    };
    if w.changed() {
        v[key] = json!(s);
    }
}

fn num_field(ui: &mut Ui, label: &str, v: &mut Value, key: &str, range: std::ops::RangeInclusive<f64>, suffix: &str) {
    let mut n = v[key].as_f64().unwrap_or(0.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(TEXT));
        if ui.add(egui::DragValue::new(&mut n).range(range).suffix(suffix)).changed() {
            v[key] = json!(n);
        }
    });
}

fn editor(app: &mut App, ui: &mut Ui) {
    let (kind, mut it) = app.bot.edit.clone().unwrap();
    let mut close = false;
    if ui.button("← Назад к списку").clicked() {
        close = true;
    }
    section(ui, if it["id"].as_str().unwrap_or("").is_empty() { "Новое" } else { "Изменить" }, |ui| {
        match kind.as_str() {
            "commands" => {
                ui.label(RichText::new("Команда — каждое написание с новой строки (регистр не важен)").color(TEXT));
                let mut t = it["triggers"].as_array().cloned().unwrap_or_default().iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>().join("\n");
                if ui.add(egui::TextEdit::multiline(&mut t).hint_text("!тг\n!telegram").desired_rows(3).desired_width(f32::INFINITY)).changed() {
                    let trig: Vec<Value> = t.lines().map(|l| l.trim()).filter(|l| l.chars().count() > 1)
                        .map(|l| json!(if l.starts_with('!') { l.to_string() } else { format!("!{l}") })).collect();
                    it["triggers"] = Value::Array(trig);
                }
                text_field(ui, "Ответ в чат", &mut it, "reply", "{user} Подписывайся на мой ТГ! https://t.me/…", true);
                num_field(ui, "Перезарядка общая", &mut it, "gcd", 0.0..=3600.0, " с");
                num_field(ui, "Перезарядка для зрителя", &mut it, "ucd", 0.0..=3600.0, " с");
                let mut m = it["mod_only"].as_bool().unwrap_or(false);
                row(ui, "Только стример и модераторы", "", |ui| {
                    if toggle(ui, &mut m).changed() {
                        it["mod_only"] = json!(m);
                    }
                });
            }
            "timers" => {
                text_field(ui, "Название", &mut it, "name", "Реклама ТГ", false);
                text_field(ui, "Сообщение в чат", &mut it, "reply", "Подписывайся на мой ТГ! https://t.me/…", true);
                num_field(ui, "Раз в", &mut it, "interval", 1.0..=600.0, " мин");
                num_field(ui, "Минимум сообщений в чате между", &mut it, "min_lines", 0.0..=500.0, "");
                let mut l = it["only_live"].as_bool().unwrap_or(true);
                row(ui, "Только во время эфира", "", |ui| {
                    if toggle(ui, &mut l).changed() {
                        it["only_live"] = json!(l);
                    }
                });
            }
            "rewards" => {
                text_field(ui, "Название награды (точно как на Twitch)", &mut it, "title", "Не трогать клаву 2 минуты", false);
                text_field(ui, "Ответ в чат (необязательно)", &mut it, "reply", "{user} заблокировал клавиатуру!", true);
            }
            _ => {
                ui.horizontal(|ui| {
                    let mode = it["mode"].as_str().unwrap_or("exact").to_string();
                    egui::ComboBox::from_id_salt("don_mode").selected_text(if mode == "min" { "от (и больше)" } else { "ровно" }).show_ui(ui, |ui| {
                        if ui.selectable_label(mode != "min", "ровно").clicked() {
                            it["mode"] = json!("exact");
                        }
                        if ui.selectable_label(mode == "min", "от (и больше)").clicked() {
                            it["mode"] = json!("min");
                        }
                    });
                    let mut a = it["amount"].as_f64().unwrap_or(0.0);
                    if ui.add(egui::DragValue::new(&mut a).range(0.0..=1_000_000.0)).changed() {
                        it["amount"] = json!(a);
                    }
                    let cur = it["currency"].as_str().unwrap_or("").to_string();
                    egui::ComboBox::from_id_salt("don_cur").selected_text(if cur.is_empty() { "любая валюта".into() } else { cur.clone() }).show_ui(ui, |ui| {
                        for (k, n) in [("", "любая валюта"), ("UAH", "₴ UAH"), ("RUB", "₽ RUB"), ("USD", "$ USD"), ("EUR", "€ EUR")] {
                            if ui.selectable_label(cur == k, n).clicked() {
                                it["currency"] = json!(k);
                            }
                        }
                    });
                });
                text_field(ui, "Слова в сообщении (через запятую; пусто — любое)", &mut it, "contains", "клав, клава", false);
                text_field(ui, "Ответ в чат (необязательно)", &mut it, "reply", "{user} спасибо за донат!", true);
            }
        }
        // программы
        ui.add_space(4.0);
        ui.label(RichText::new("Запустить программы (например, скрипт AutoHotkey)").color(TEXT));
        let mut runs = it["run"].as_array().cloned().unwrap_or_default();
        let mut remove = None;
        // ширину берём один раз: иначе строка чуть шире окна растягивает рамку, и каждая следующая — ещё шире («лесенка»)
        let full = ui.available_width();
        let gap = ui.spacing().item_spacing.x;
        let btn = 28.0;
        let w = ((full - 2.0 * btn - 3.0 * gap) / 2.0 - 1.0).max(60.0);
        for (i, r) in runs.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let mut exe = r["exe"].as_str().unwrap_or("").to_string();
                let mut args = r["args"].as_str().unwrap_or("").to_string();
                if ui.add_sized([w, btn], egui::TextEdit::singleline(&mut exe).hint_text("программа .exe")).changed() {
                    r["exe"] = json!(exe);
                }
                if ui.add_sized([w, btn], egui::TextEdit::singleline(&mut args).hint_text("аргументы / скрипт")).changed() {
                    r["args"] = json!(args);
                }
                if small_icon(ui, '\u{E8B7}', btn).on_hover_text("Выбрать скрипт").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                        r["args"] = json!(p.to_string_lossy());
                    }
                }
                if small_icon(ui, '\u{E711}', btn).on_hover_text("Убрать").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            runs.remove(i);
        }
        if ui.button("+ Добавить программу").clicked() {
            let exe = runs.first().and_then(|r| r["exe"].as_str()).unwrap_or(r"C:\Program Files\AutoHotkey\v2\AutoHotkey64.exe").to_string();
            runs.push(json!({"exe": exe, "args": ""}));
        }
        it["run"] = Value::Array(runs);
    });
    ui.add_space(8.0);
    if ui.add(egui::Button::new(RichText::new("Сохранить").color(Color32::WHITE)).fill(ACCENT).min_size(vec2(ui.available_width(), 34.0))).clicked() {
        let ok = match kind.as_str() {
            "commands" => it["triggers"].as_array().map(|a| !a.is_empty()).unwrap_or(false),
            "rewards" => !it["title"].as_str().unwrap_or("").trim().is_empty(),
            "timers" => !it["reply"].as_str().unwrap_or("").trim().is_empty() || it["run"].as_array().map(|a| !a.is_empty()).unwrap_or(false),
            _ => true,
        };
        if !ok {
            app.toast("Заполните команду / название / сообщение");
        } else {
            if kind == "commands" {
                it["name"] = it["triggers"][0].clone();
            }
            save_item(app, &kind, it.clone());
            app.toast("Сохранено");
            close = true;
        }
    }
    if !it["id"].as_str().unwrap_or("").is_empty() && ui.add(egui::Button::new(RichText::new("Удалить").color(Color32::from_rgb(0xff, 0x6b, 0x6b))).frame(false)).clicked() {
        let id = it["id"].clone();
        let items: Vec<Value> = list(app, &kind).into_iter().filter(|x| x["id"] != id).collect();
        app.cfg.lock().unwrap().set(&format!("bot.{kind}"), Value::Array(items));
        close = true;
    }
    app.bot.edit = if close { None } else { Some((kind, it)) };
}

/// Квадратная кнопка-значок ровно `size`×`size` (обычная кнопка с эмодзи получается шире и распирает строку).
fn small_icon(ui: &mut Ui, glyph: char, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), egui::Sense::click());
    let fill = if resp.hovered() { Color32::from_rgb(0x3a, 0x3a, 0x44) } else { SURFACE2 };
    ui.painter().rect_filled(rect, 6.0, fill);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, icons(13.0), TEXT);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

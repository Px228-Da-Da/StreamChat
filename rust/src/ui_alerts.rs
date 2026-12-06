//! Настройки «Донаты» и «Оверлей OBS».

use crate::app::{open_url, App};
use crate::donations::{self, Donation, DA_REDIRECT, DK_TOKEN_URL};
use crate::ui::*;
use egui::{vec2, Align, Color32, Frame, Layout, Margin, RichText, Sense, Stroke, Ui};
use serde_json::{json, Value};

fn status_line(ui: &mut Ui, st: &(String, String)) {
    let (color, label) = match st.0.as_str() {
        "on" => (Color32::from_rgb(0x3f, 0xb9, 0x50), "подключено"),
        "connecting" => (Color32::from_rgb(0xf5, 0xa6, 0x23), "подключаемся…"),
        "error" => (Color32::from_rgb(0xff, 0x5c, 0x5c), "ошибка"),
        _ => (DIM, "не подключено"),
    };
    ui.horizontal_wrapped(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 4.5, color);
        ui.label(RichText::new(label).font(bold(14.0)).color(TEXT));
        if !st.1.is_empty() {
            ui.label(RichText::new(&st.1).size(13.0).color(if st.0 == "error" { color } else { DIM }));
        }
    });
}

fn wide_button(ui: &mut Ui, text: &str, fill: Color32, text_color: Color32) -> bool {
    ui.add(egui::Button::new(RichText::new(text).color(text_color)).fill(fill).min_size(vec2(ui.available_width(), 34.0))).clicked()
}

/// Логотип DonationAlerts (оранжевая «D») или Donatik (жёлтый круг с ₴).
pub fn service_logo(ui: &mut Ui, kind: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let p = ui.painter();
    if kind == "points" {
        // значок баллов канала: кольцо с разрывом
        let c = Color32::from_rgb(0x00, 0xc8, 0xaf);
        let r = size * 0.36;
        let pts: Vec<egui::Pos2> = (0..=28).map(|i| {
            let a = std::f32::consts::PI * (0.25 + 1.5 * i as f32 / 28.0);
            rect.center() + vec2(a.cos() * r, a.sin() * r)
        }).collect();
        p.add(egui::Shape::line(pts, Stroke::new(size * 0.14, c)));
        return;
    }
    if kind == "dk" {
        p.rect_filled(rect, size * 0.3, Color32::from_rgb(0xff, 0xc4, 0x00));
        p.text(rect.center(), egui::Align2::CENTER_CENTER, "₴", bold(size * 0.75), Color32::from_rgb(0x1a, 0x14, 0x00));
    } else {
        let c = Color32::from_rgb(0xf5, 0x7d, 0x07);
        let r = rect.shrink(size * 0.1);
        p.rect_stroke(r, egui::CornerRadius { nw: 2, sw: 2, ne: (size * 0.45) as u8, se: (size * 0.45) as u8 }, Stroke::new(size * 0.16, c), egui::StrokeKind::Inside);
    }
}

// ===================================================================== Донаты
pub fn settings_donations(app: &mut App, ui: &mut Ui) {
    let (da_linked, dk_linked) = {
        let c = app.cfg.lock().unwrap();
        (!c.str("da.token").is_empty(), !c.str("dk.token").is_empty())
    };
    section(ui, "DonationAlerts", |ui| {
        ui.horizontal(|ui| {
            service_logo(ui, "da", 22.0);
            status_line(ui, &app.al.da_state.clone());
        });
        if da_linked {
            ui.horizontal(|ui| {
                if ui.button("Переподключить").clicked() {
                    app.start_donations();
                }
                if ui.add(egui::Button::new(RichText::new("Отключить").color(Color32::from_rgb(0xff, 0x6b, 0x6b)))).clicked() {
                    app.da_logout();
                }
            });
        } else {
            if wide_button(ui, "Подключить DonationAlerts", Color32::from_rgb(0xf5, 0x7d, 0x07), Color32::WHITE) {
                app.da_connect();
            }
            egui::CollapsingHeader::new(RichText::new("Своё приложение DonationAlerts (необязательно)").size(12.5).color(DIM)).id_salt("own_da").show(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut app.al.da_client_edit).hint_text("ID приложения").desired_width(f32::INFINITY));
                ui.label(RichText::new(format!(
                    "donationalerts.com/application/clients → «Создать новое приложение», URL перенаправления — {DA_REDIRECT}."
                )).size(12.0).color(DIM));
            });
        }
    });
    section(ui, "Donatik", |ui| {
        ui.horizontal(|ui| {
            service_logo(ui, "dk", 22.0);
            status_line(ui, &app.al.dk_state.clone());
        });
        if dk_linked {
            if ui.add(egui::Button::new(RichText::new("Отключить").color(Color32::from_rgb(0xff, 0x6b, 0x6b)))).clicked() {
                app.dk_logout();
            }
        } else {
            ui.add(egui::TextEdit::singleline(&mut app.al.dk_token_edit).password(true).hint_text("API-токен").desired_width(f32::INFINITY));
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Токен: ").size(12.5).color(DIM));
                if ui.link("admin.donatik.ua → Інтеграції → API").clicked() {
                    open_url(DK_TOKEN_URL);
                }
            });
            if wide_button(ui, "Подключить Donatik", Color32::from_rgb(0xff, 0xc4, 0x00), Color32::from_rgb(0x1a, 0x14, 0x00)) {
                app.dk_connect();
            }
        }
    });
    section(ui, "Показ", |ui| {
        toggle_row(app, ui, "da.show", "Показывать донаты в чате", "");
        toggle_row(app, ui, "da.tts", "Озвучивать донаты", "имя, сумму и сообщение — после звука оповещения");
    });
    section(ui, "Проверка", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut app.al.test_name).hint_text("Имя").desired_width(150.0));
            ui.add(egui::TextEdit::singleline(&mut app.al.test_amount).hint_text("Сумма").desired_width(70.0));
            egui::ComboBox::from_id_salt("test_cur").selected_text(app.al.test_cur.clone()).width(70.0).show_ui(ui, |ui| {
                for c in ["UAH", "RUB", "USD", "EUR"] {
                    ui.selectable_value(&mut app.al.test_cur, c.to_string(), c);
                }
            });
            egui::ComboBox::from_id_salt("test_src").selected_text(if app.al.test_src == "dk" { "Donatik" } else { "DonationAlerts" }).show_ui(ui, |ui| {
                ui.selectable_value(&mut app.al.test_src, "dk".to_string(), "Donatik");
                ui.selectable_value(&mut app.al.test_src, "da".to_string(), "DonationAlerts");
            });
        });
        ui.add(egui::TextEdit::singleline(&mut app.al.test_msg).hint_text("Сообщение").desired_width(f32::INFINITY));
        if wide_button(ui, "Отправить тестовый донат", ACCENT, Color32::WHITE) {
            let amount: f64 = app.al.test_amount.replace(',', ".").parse().unwrap_or(0.0);
            if amount <= 0.0 {
                app.toast("Введите сумму");
            } else {
                let d = Donation {
                    username: app.al.test_name.clone(), amount, currency: app.al.test_cur.clone(), message: app.al.test_msg.clone(),
                    source: if app.al.test_src == "dk" { "dk" } else { "da" }, ..Default::default()
                };
                app.on_donation(d, true);
                app.toast("Тестовый донат отправлен в чат и в OBS");
            }
        }
        ui.label(RichText::new("Донат появится в чате, в OBS и озвучится, но никуда не отправляется и в сбор не идёт.").size(12.0).color(DIM));
    });
    if da_linked || dk_linked {
        section(ui, "Последние донаты", |ui| {
            ui.horizontal(|ui| {
                if da_linked && ui.button("DonationAlerts").clicked() {
                    app.load_recent("da");
                }
                if dk_linked && ui.button("Donatik").clicked() {
                    app.load_recent("dk");
                }
            });
            let recent = app.al.recent.clone();
            match recent {
                None => {}
                Some((_, Err(e))) => {
                    ui.label(RichText::new(format!("Не удалось загрузить: {e}")).color(Color32::from_rgb(0xff, 0x6b, 0x6b)));
                }
                Some((_, Ok(list))) if list.is_empty() => {
                    ui.label(RichText::new("Загрузка… или донатов пока нет").color(DIM));
                }
                Some((_, Ok(list))) => {
                    for d in list {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&d.username).font(bold(14.0)).color(TEXT));
                            ui.label(RichText::new(donations::fmt_amount(d.amount, &d.currency)).font(bold(14.0)).color(Color32::from_rgb(0xf5, 0xa6, 0x23)));
                            ui.label(RichText::new(d.created_at.chars().take(16).collect::<String>()).size(12.0).color(DIM));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("▶").on_hover_text("Показать и озвучить ещё раз").clicked() {
                                    app.on_donation(d.clone(), true);
                                }
                            });
                        });
                        if !d.message.is_empty() {
                            ui.label(RichText::new(&d.message).size(13.0).color(DIM));
                        }
                    }
                }
            }
        });
    }
}

// ===================================================================== Оверлей OBS
const EVENTS: [(&str, &str); 6] = [("donation", "Донаты"), ("follow", "Фолловы"), ("sub", "Подписки"), ("raid", "Рейды"), ("bits", "Битсы"), ("reward", "Награды за баллы")];

fn file_name(p: &str) -> String {
    std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// Ссылка для OBS и её состояние (и в настройках, и в знакомстве с программой).
pub fn overlay_link(app: &mut App, ui: &mut Ui) {
    let ov = app.al.overlay.clone();
    let url = ov.url();
    let running = *ov.running.lock().unwrap();
    let err = ov.error.lock().unwrap().clone();
    let clients = ov.clients();
    section(ui, "Ссылка для OBS", |ui| {
        let st = if !running {
            ("error".to_string(), if err.is_empty() { "не запущен".to_string() } else { err.clone() })
        } else if clients > 0 {
            ("on".to_string(), format!("OBS подключён, открыто окон: {clients}"))
        } else {
            ("connecting".to_string(), "ждём OBS — добавьте ссылку".to_string())
        };
        status_line(ui, &st);
        ui.horizontal(|ui| {
            let mut u = url.clone();
            ui.add(egui::TextEdit::singleline(&mut u).desired_width(ui.available_width() - 110.0));
            if ui.add(egui::Button::new(RichText::new("Копировать").color(Color32::WHITE)).fill(ACCENT).min_size(vec2(100.0, 30.0))).clicked() {
                ui.ctx().copy_text(url.clone());
                app.toast("Ссылка скопирована");
            }
        });
        ui.label(RichText::new("В OBS: Источники → + → Браузер → вставьте ссылку, ширина 1920, высота 1080. Один источник заменяет виджеты DonationAlerts, Donatik и фолловов.").size(12.5).color(DIM));
        if crate::overlay::find_ffmpeg().is_none() {
            ui.label(RichText::new("ffmpeg не найден — звуки .mov могут не играть. Используйте mp3/wav/ogg.").size(12.5).color(Color32::from_rgb(0xff, 0x6b, 0x6b)));
        }
        if !running && ui.button("Запустить снова").clicked() {
            ov.start();
        }
    });
}

pub fn settings_overlay(app: &mut App, ui: &mut Ui) {
    if app.al.rule_edit.is_some() {
        return rule_editor(app, ui);
    }
    overlay_link(app, ui);
    let ov = app.al.overlay.clone();
    let url = ov.url();
    section(ui, "Расположение", |ui| {
        ui.label(RichText::new("Экран стрима 1920×1080. Перетаскивайте блоки мышью, за уголок справа внизу — меняйте размер. В OBS всё меняется сразу.").size(12.5).color(DIM));
        ui.add_space(6.0);
        layout_editor(app, ui, &ov);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new(RichText::new("Вернуть как было по умолчанию").size(12.5).color(DIM)).frame(false)).clicked() {
                ov.save_layout(&json!({"layout": default_layout()}));
                app.toast("Расположение сброшено");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(egui::Button::new(RichText::new("с образцами — в браузере ↗").size(12.5).color(DIM)).frame(false))
                    .on_hover_text("Тот же редактор, но с настоящими алертами внутри блоков").clicked() {
                    open_url(&format!("{url}?edit=1"));
                }
            });
        });
    });

    // ---- сбор на цель
    let g = app.cfg.lock().unwrap().get("overlay.goal").clone();
    section(ui, "Сбор на цель", |ui| {
        let mut on = g["enabled"].as_bool().unwrap_or(false);
        row(ui, "Показывать сбор", "полоска в том же источнике OBS", |ui| {
            if toggle(ui, &mut on).changed() {
                app.cfg.lock().unwrap().set("overlay.goal.enabled", json!(on));
                ov.push_goal();
            }
        });
        let mut title = g["title"].as_str().unwrap_or("").to_string();
        ui.label(RichText::new("Название").color(TEXT));
        if ui.add(egui::TextEdit::singleline(&mut title).desired_width(f32::INFINITY)).changed() {
            app.cfg.lock().unwrap().set("overlay.goal.title", json!(title));
            ov.push_goal();
        }
        let mut target = g["target"].as_f64().unwrap_or(0.0);
        let mut collected = g["collected"].as_f64().unwrap_or(0.0);
        let cur = g["currency"].as_str().unwrap_or("UAH").to_string();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Цель").color(TEXT));
            if ui.add(egui::DragValue::new(&mut target).speed(10.0).range(0.0..=100_000_000.0)).changed() {
                app.cfg.lock().unwrap().set("overlay.goal.target", json!(target));
                ov.push_goal();
            }
            egui::ComboBox::from_id_salt("goal_cur").selected_text(cur.clone()).width(70.0).show_ui(ui, |ui| {
                for c in ["UAH", "RUB", "USD", "EUR"] {
                    if ui.selectable_label(cur == c, c).clicked() {
                        app.cfg.lock().unwrap().set("overlay.goal.currency", json!(c));
                        ov.push_goal();
                    }
                }
            });
            ui.label(RichText::new("Собрано").color(TEXT));
            if ui.add(egui::DragValue::new(&mut collected).speed(10.0).range(0.0..=100_000_000.0)).changed() {
                app.cfg.lock().unwrap().set("overlay.goal.collected", json!(collected));
                ov.push_goal();
            }
            if ui.button("Обнулить").clicked() {
                app.cfg.lock().unwrap().set("overlay.goal.collected", json!(0.0));
                ov.push_goal();
            }
        });
        let mut color = crate::chat::hex_color(g["color"].as_str().unwrap_or("#9146ff")).unwrap_or(ACCENT);
        row(ui, "Цвет полоски", "", |ui| {
            if ui.color_edit_button_srgba(&mut color).changed() {
                app.cfg.lock().unwrap().set("overlay.goal.color", json!(format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())));
                ov.push_goal();
            }
        });
        // превью полоски
        let pct = if target > 0.0 { (collected / target).clamp(0.0, 1.0) } else { 0.0 };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
        ui.painter().rect_filled(rect, 11.0, SURFACE2);
        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, vec2(rect.width() * pct as f32, rect.height())), 11.0, color);
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER,
            format!("{} / {} · {}%", donations::fmt_amount(collected, &cur), donations::fmt_amount(target, &cur), (pct * 100.0) as i64),
            bold(12.5), TEXT);
        ui.label(RichText::new("Донаты прибавляются сами. Другие валюты — по примерному курсу: 1 ₽ ≈ 0,45 ₴, 1 $ ≈ 41,5 ₴, 1 € ≈ 45 ₴.").size(12.0).color(DIM));
    });

    // ---- оповещения
    section(ui, "Оповещения", |ui| {
        toggle_row(app, ui, "overlay.enabled", "Оверлей включён", "");
        let mode = app.cfg.lock().unwrap().str("overlay.sound_mode");
        row(ui, "Где играть звук", if mode == "obs" { "из «Браузера» в OBS" } else { "из StreamChat — ловит «Захват звука приложения» в OBS" }, |ui| {
            egui::ComboBox::from_id_salt("snd_mode").selected_text(if mode == "obs" { "В источнике OBS" } else { "В программе" }).show_ui(ui, |ui| {
                for (k, n) in [("app", "В программе"), ("obs", "В источнике OBS")] {
                    if ui.selectable_label(mode == k, n).clicked() {
                        app.cfg.lock().unwrap().set("overlay.sound_mode", json!(k));
                    }
                }
            });
        });
        let mut vol = app.cfg.lock().unwrap().i64("overlay.volume");
        row(ui, "Громкость", "", |ui| {
            if ui.add(egui::Slider::new(&mut vol, 0..=100).suffix("%")).changed() {
                app.cfg.lock().unwrap().set("overlay.volume", json!(vol));
                ov.push_cfg();
            }
        });
        let mut dur = app.cfg.lock().unwrap().i64("overlay.duration");
        row(ui, "На экране минимум", "если звук длиннее — до конца звука", |ui| {
            if ui.add(egui::Slider::new(&mut dur, 3..=20).suffix(" с")).changed() {
                app.cfg.lock().unwrap().set("overlay.duration", json!(dur));
                ov.push_cfg();
            }
        });
    });

    let rules: Vec<Value> = app.cfg.lock().unwrap().get("overlay.rules").as_array().cloned().unwrap_or_default();
    for (ev, title) in EVENTS {
        let mut list: Vec<&Value> = rules.iter().filter(|r| r["event"] == ev).collect();
        if ev == "donation" {
            list.sort_by(|a, b| {
                let (ca, cb) = (a["currency"].as_str().unwrap_or(""), b["currency"].as_str().unwrap_or(""));
                (ca.is_empty()).cmp(&cb.is_empty()).then(ca.cmp(cb)).then(b["min"].as_f64().unwrap_or(0.0).total_cmp(&a["min"].as_f64().unwrap_or(0.0)))
            });
        }
        section(ui, title, |ui| {
            for r in &list {
                let head = if ev == "donation" {
                    let min = r["min"].as_f64().unwrap_or(0.0);
                    let cur = r["currency"].as_str().unwrap_or("");
                    if min > 0.0 { format!("от {}", donations::fmt_amount(min, cur)) } else if cur.is_empty() { "остальные донаты".into() } else { format!("любой {cur}") }
                } else {
                    title.to_string()
                };
                let img = r["image"].as_str().unwrap_or("");
                let snd = r["sound"].as_str().unwrap_or("");
                let sub = format!(
                    "{} · {}",
                    if img.is_empty() { "без картинки".into() } else { format!("{}{}", if std::path::Path::new(img).exists() { "🖼 " } else { "⚠ " }, file_name(img)) },
                    if snd.is_empty() { "без звука".into() } else { format!("{}{}", if std::path::Path::new(snd).exists() { "🔊 " } else { "⚠ " }, file_name(snd)) }
                );
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&head).font(bold(14.0)).color(TEXT));
                        ui.label(RichText::new(sub).size(12.0).color(DIM));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("✏").on_hover_text("Изменить").clicked() {
                            app.al.rule_edit = Some((*r).clone());
                        }
                        if ui.small_button("▶").on_hover_text("Тест в OBS").clicked() {
                            if ev == "donation" {
                                let d = Donation {
                                    username: "Тестер".into(), amount: r["min"].as_f64().unwrap_or(10.0).max(1.0),
                                    currency: r["currency"].as_str().filter(|c| !c.is_empty()).unwrap_or("UAH").into(),
                                    message: "Это тестовый донат!".into(), source: "dk", ..Default::default()
                                };
                                app.on_donation(d, true);
                            } else {
                                app.test_alert(ev);
                            }
                        }
                        let mut on = r["enabled"].as_bool().unwrap_or(true);
                        if toggle(ui, &mut on).changed() {
                            set_rule(app, &json!({"id": r["id"], "enabled": on}));
                        }
                    });
                });
            }
            if (ev == "donation" || list.is_empty()) && ui.button(if ev == "donation" { "+ Добавить порог доната" } else { "+ Добавить оповещение" }).clicked() {
                app.al.rule_edit = Some(json!({"id": "", "event": ev, "min": if ev == "donation" { 100 } else { 0 }, "currency": if ev == "donation" { "UAH" } else { "" }, "sound": "", "image": "", "enabled": true}));
            }
        });
    }
}

/// Обновить правило по id (частично) или добавить новое.
fn set_rule(app: &mut App, patch: &Value) {
    let mut c = app.cfg.lock().unwrap();
    let mut rules = c.get("overlay.rules").as_array().cloned().unwrap_or_default();
    let id = patch["id"].as_str().unwrap_or("").to_string();
    if let Some(r) = rules.iter_mut().find(|r| r["id"].as_str() == Some(&id) && !id.is_empty()) {
        for (k, v) in patch.as_object().unwrap() {
            r[k] = v.clone();
        }
    } else {
        let mut n = patch.clone();
        n["id"] = json!(uuid::Uuid::new_v4().simple().to_string()[..12].to_string());
        rules.push(n);
    }
    c.set("overlay.rules", Value::Array(rules));
}

fn rule_editor(app: &mut App, ui: &mut Ui) {
    let mut r = app.al.rule_edit.clone().unwrap();
    let mut close = false;
    if ui.button("← Назад").clicked() {
        close = true;
    }
    let ev = r["event"].as_str().unwrap_or("").to_string();
    let title = EVENTS.iter().find(|e| e.0 == ev).map(|e| e.1).unwrap_or("Оповещение");
    section(ui, title, |ui| {
        if ev == "donation" {
            let mut min = r["min"].as_f64().unwrap_or(0.0);
            let mut cur = r["currency"].as_str().unwrap_or("").to_string();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Донат от суммы").color(TEXT));
                if ui.add(egui::DragValue::new(&mut min).speed(5.0).range(0.0..=1_000_000.0)).changed() {
                    r["min"] = json!(min);
                }
                egui::ComboBox::from_id_salt("rule_cur").selected_text(if cur.is_empty() { "любая валюта".to_string() } else { cur.clone() }).show_ui(ui, |ui| {
                    for (k, n) in [("UAH", "₴ UAH"), ("RUB", "₽ RUB"), ("USD", "$ USD"), ("EUR", "€ EUR"), ("", "любая валюта")] {
                        if ui.selectable_label(cur == k, n).clicked() {
                            cur = k.into();
                            r["currency"] = json!(k);
                        }
                    }
                });
            });
        }
        for (key, label, filter_name, exts) in [
            ("image", "Картинка / GIF", "Картинки", &["png", "gif", "jpg", "jpeg", "webp", "apng"][..]),
            ("sound", "Звук", "Звуки", &["mp3", "wav", "ogg", "mov", "mp4", "m4a", "webm", "aac", "flac"][..]),
        ] {
            ui.label(RichText::new(label).color(TEXT));
            ui.horizontal(|ui| {
                let mut v = r[key].as_str().unwrap_or("").to_string();
                if ui.add(egui::TextEdit::singleline(&mut v).hint_text("нет").desired_width(ui.available_width() - 150.0)).changed() {
                    r[key] = json!(v);
                }
                if ui.button("Выбрать…").clicked() {
                    let start = std::path::Path::new(&v).parent().map(|p| p.to_path_buf());
                    let mut dlg = rfd::FileDialog::new().add_filter(filter_name, exts);
                    if let Some(s) = start.filter(|p| p.exists()) {
                        dlg = dlg.set_directory(s);
                    }
                    if let Some(p) = dlg.pick_file() {
                        r[key] = json!(p.to_string_lossy());
                    }
                }
                if ui.button("✕").on_hover_text("Убрать").clicked() {
                    r[key] = json!("");
                }
            });
        }
    });
    ui.add_space(8.0);
    if wide_button(ui, "Сохранить", ACCENT, Color32::WHITE) {
        set_rule(app, &r);
        close = true;
        app.toast("Сохранено");
    }
    if !r["id"].as_str().unwrap_or("").is_empty() && ui.add(egui::Button::new(RichText::new("Удалить").color(Color32::from_rgb(0xff, 0x6b, 0x6b))).frame(false)).clicked() {
        let id = r["id"].clone();
        let mut c = app.cfg.lock().unwrap();
        let rules: Vec<Value> = c.get("overlay.rules").as_array().cloned().unwrap_or_default().into_iter().filter(|x| x["id"] != id).collect();
        c.set("overlay.rules", Value::Array(rules));
        close = true;
    }
    app.al.rule_edit = if close { None } else { Some(r) };
    let _ = (Frame::new(), Margin::ZERO);
}

// ===================================================================== редактор расположения оверлея
const LAYOUT_BOXES: [(&str, &str, Color32); 4] = [
    ("donations", "Донаты", Color32::from_rgb(0xf5, 0x7c, 0x00)),
    ("follows", "Фолловы", Color32::from_rgb(0x91, 0x46, 0xff)),
    ("events", "Подписки, рейды, битсы", Color32::from_rgb(0x1f, 0xb5, 0x8f)),
    ("goal", "Сбор на цель", Color32::from_rgb(0x3d, 0x8b, 0xfd)),
];

fn default_layout() -> Value {
    json!({
        "donations": {"x": 560, "y": 40, "w": 800, "h": 520}, "follows": {"x": 40, "y": 600, "w": 520, "h": 360},
        "events": {"x": 1360, "y": 600, "w": 520, "h": 360}, "goal": {"x": 660, "y": 960, "w": 600, "h": 90}
    })
}

/// Макет экрана 1920×1080 с блоками оверлея прямо в программе (раньше — только в браузере).
fn layout_editor(app: &mut App, ui: &mut Ui, ov: &crate::overlay::Overlay) {
    let mut lay = app.cfg.lock().unwrap().get("overlay.layout").clone();
    let goal_on = app.cfg.lock().unwrap().bool("overlay.goal.enabled");
    let w = ui.available_width();
    let (canvas, _) = ui.allocate_exact_size(vec2(w, w * 9.0 / 16.0), Sense::hover());
    let s = w / 1920.0;
    let p = ui.painter_at(canvas);
    p.rect_filled(canvas, 8.0, Color32::from_rgb(0x0e, 0x0e, 0x12));
    // сетка на трети — ориентир, как в OBS
    for i in 1..3 {
        let x = canvas.left() + canvas.width() * i as f32 / 3.0;
        let y = canvas.top() + canvas.height() * i as f32 / 3.0;
        p.line_segment([egui::pos2(x, canvas.top()), egui::pos2(x, canvas.bottom())], Stroke::new(1.0, Color32::from_white_alpha(10)));
        p.line_segment([egui::pos2(canvas.left(), y), egui::pos2(canvas.right(), y)], Stroke::new(1.0, Color32::from_white_alpha(10)));
    }
    p.rect_stroke(canvas, 8.0, Stroke::new(1.0, BORDER), egui::StrokeKind::Inside);
    let mut changed = false;
    for (key, title, color) in LAYOUT_BOXES {
        let b = &lay[key];
        let (mut x, mut y, mut bw, mut bh) = (b["x"].as_f64().unwrap_or(0.0) as f32, b["y"].as_f64().unwrap_or(0.0) as f32,
            b["w"].as_f64().unwrap_or(400.0) as f32, b["h"].as_f64().unwrap_or(200.0) as f32);
        let rect = egui::Rect::from_min_size(canvas.min + vec2(x * s, y * s), vec2(bw * s, bh * s));
        let handle = egui::Rect::from_center_size(rect.right_bottom() - vec2(5.0, 5.0), vec2(14.0, 14.0));
        // уголок проверяем первым — он поверх блока
        let hr = ui.interact(handle, ui.id().with(("ov_resize", key)), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeNwSe);
        let br = ui.interact(rect, ui.id().with(("ov_move", key)), Sense::drag());
        let br = br.on_hover_cursor(egui::CursorIcon::Grab);
        let active = hr.dragged() || br.dragged();
        if hr.dragged() {
            let d = hr.drag_delta() / s;
            bw = (bw + d.x).clamp(80.0, 1920.0 - x);
            bh = (bh + d.y).clamp(40.0, 1080.0 - y);
            changed = true;
        } else if br.dragged() {
            let d = br.drag_delta() / s;
            x = (x + d.x).clamp(0.0, 1920.0 - bw);
            y = (y + d.y).clamp(0.0, 1080.0 - bh);
            changed = true;
        }
        let rect = egui::Rect::from_min_size(canvas.min + vec2(x * s, y * s), vec2(bw * s, bh * s));
        let dim = key == "goal" && !goal_on;
        let alpha = if dim { 30 } else if active || br.hovered() { 90 } else { 55 };
        p.rect_filled(rect, 4.0, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha));
        p.rect_stroke(rect, 4.0, Stroke::new(if active { 2.0 } else { 1.0 }, color), egui::StrokeKind::Inside);
        let label = if dim { format!("{title} (выкл.)") } else { title.to_string() };
        p.with_clip_rect(rect.shrink(1.0)).text(rect.left_top() + vec2(6.0, 4.0), egui::Align2::LEFT_TOP, label, egui::FontId::proportional(11.5), TEXT);
        if active {
            p.with_clip_rect(rect).text(rect.left_bottom() + vec2(6.0, -4.0), egui::Align2::LEFT_BOTTOM, format!("{}×{}  ({}, {})", bw as i32, bh as i32, x as i32, y as i32),
                egui::FontId::proportional(10.5), DIM);
        }
        p.rect_filled(egui::Rect::from_min_max(rect.right_bottom() - vec2(9.0, 9.0), rect.right_bottom()), 2.0, color);
        if changed && active {
            lay[key] = json!({"x": x.round() as i64, "y": y.round() as i64, "w": bw.round() as i64, "h": bh.round() as i64});
        }
    }
    if changed {
        // сразу в OBS: оверлей получает новую раскладку через SSE
        ov.save_layout(&json!({"layout": lay}));
    }
}

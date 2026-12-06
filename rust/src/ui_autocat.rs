//! Настройки «Категория»: автосмена категории Twitch по запущенной игре.

use crate::app::App;
use crate::ui::*;
use egui::{Align, Color32, Layout, RichText, TextEdit, Ui};
use serde_json::{json, Value};

fn hint(ui: &mut Ui, t: &str) {
    ui.label(RichText::new(t).size(12.0).color(DIM));
}
fn small_btn(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).size(13.0).color(TEXT)).fill(SURFACE2).corner_radius(7.0))
}
fn cat_name(c: &Value) -> String {
    c["name"].as_str().unwrap_or("").to_string()
}

/// Окно выбора категории (поиск по Twitch).
fn picker(app: &mut App, ui: &mut Ui) {
    let Some(target) = app.ac.search_for.clone() else { return };
    let title = if target.is_empty() { "Категория, когда игр нет".to_string() } else { format!("Категория для «{target}»") };
    section(ui, &title, |ui| {
        ui.horizontal(|ui| {
            let r = ui.add(TextEdit::singleline(&mut app.ac.search).hint_text("Название категории").desired_width(ui.available_width() - 150.0));
            if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) | small_btn(ui, if app.ac.searching { "Ищем…" } else { "Найти" }).clicked() {
                app.autocat_search();
            }
            if small_btn(ui, "Отмена").clicked() {
                app.ac.search_for = None;
                app.ac.found.clear();
            }
        });
        let mut pick = None;
        for c in &app.ac.found {
            if ui.add(egui::Button::new(RichText::new(cat_name(c)).size(14.0).color(TEXT)).fill(SURFACE2).corner_radius(7.0)
                .min_size(egui::vec2(ui.available_width(), 30.0))).clicked() {
                pick = Some(c.clone());
            }
        }
        if let Some(c) = pick {
            app.toast(format!("Категория: {}", cat_name(&c)));
            app.autocat_set(&target, c);
            app.ac.search_for = None;
            app.ac.found.clear();
        }
    });
}

fn open_picker(app: &mut App, target: &str) {
    app.ac.search_for = Some(target.to_string());
    app.ac.search = if target.is_empty() { "Just Chatting".into() } else { target.to_string() };
    app.ac.found.clear();
    app.autocat_search();
}

pub fn settings_autocat(app: &mut App, ui: &mut Ui) {
    let a = app.cfg.lock().unwrap().get("autocat").clone();
    section(ui, "", |ui| {
        let mut on = a["enabled"].as_bool().unwrap_or(false);
        row(ui, "Автокатегория", "Запустили игру — на Twitch её категория. Закрыли — «Общение»", |ui| {
            if toggle(ui, &mut on).changed() {
                app.cfg.lock().unwrap().set("autocat.enabled", json!(on));
                app.ac.current = None; // при включении сразу сверить
            }
        });
        if app.ac.own_id.is_empty() {
            hint(ui, "Категорию можно менять только на своём канале — войдите в Twitch (⚙ → Аккаунт).");
        } else {
            hint(ui, "Категорию меняем только когда сменилась игра: если поменяете вручную на Twitch, программа не перебьёт.");
        }
    });

    picker(app, ui);

    section(ui, "Сейчас запущено", |ui| {
        if app.ac.running.is_empty() {
            hint(ui, &format!("Игр не видно (на ПК найдено игр: {}).", app.ac.installed.len()));
        }
        let running = app.ac.running.clone();
        for g in &running {
            let cat = app.autocat_known(Some(&g.game));
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&g.game).size(14.5).color(TEXT));
                        if g.front {
                            ui.label(RichText::new("на экране").size(11.0).color(ACCENT));
                        }
                    });
                    hint(ui, &format!("{} → {}", g.exe, cat.as_ref().map(cat_name).unwrap_or_else(|| "найдём на Twitch".into())));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if small_btn(ui, "Категория…").clicked() {
                        open_picker(app, &g.game);
                    }
                });
            });
        }
        let cur = match &app.ac.current {
            Some(Some(g)) => format!("Выставлено под: {g}"),
            Some(None) => "Выставлено: игр нет".into(),
            None => "Ещё не выставляли".into(),
        };
        ui.horizontal(|ui| {
            hint(ui, &cur);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(egui::Button::new(RichText::new("Поставить сейчас").size(13.0).color(Color32::WHITE)).fill(ACCENT).corner_radius(7.0)).clicked() {
                    app.autocat_now();
                }
            });
        });
    });

    section(ui, "Когда игр нет", |ui| {
        let fb = app.autocat_known(None).unwrap_or_default();
        row(ui, &cat_name(&fb), "", |ui| {
            if small_btn(ui, "Изменить").clicked() {
                open_picker(app, "");
            }
        });
    });

    section(ui, "Задержки", |ui| {
        let mut dg = a["delay_game"].as_f64().unwrap_or(20.0);
        row(ui, "Игра запущена", "Столько секунд ждём, прежде чем сменить категорию", |ui| {
            if ui.add(egui::Slider::new(&mut dg, 5.0..=180.0).suffix(" с").step_by(5.0).fixed_decimals(0)).changed() {
                app.cfg.lock().unwrap().set("autocat.delay_game", json!(dg));
            }
        });
        let mut dn = a["delay_none"].as_f64().unwrap_or(60.0);
        row(ui, "Игру закрыли", "Через столько секунд без игр — «когда игр нет»", |ui| {
            if ui.add(egui::Slider::new(&mut dn, 10.0..=600.0).suffix(" с").step_by(10.0).fixed_decimals(0)).changed() {
                app.cfg.lock().unwrap().set("autocat.delay_none", json!(dn));
            }
        });
    });

    section(ui, "Запомненные игры", |ui| {
        let learned: Vec<(String, Value)> = a["learned"].as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
        if learned.is_empty() {
            hint(ui, "Пока пусто: категория для игры ищется на Twitch при первом запуске и запоминается.");
        }
        for (game, cat) in learned {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(&game).size(14.0).color(TEXT));
                    hint(ui, &format!("→ {}", cat_name(&cat)));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(icon_text('\u{E74D}', 13.0, DIM)).frame(false)).on_hover_text("Забыть").clicked() {
                        app.autocat_forget(&game);
                    }
                    if small_btn(ui, "Изменить").clicked() {
                        open_picker(app, &game);
                    }
                });
            });
        }
    });

    section(ui, "Папки с играми", |ui| {
        hint(ui, "Steam, Epic Games и Riot находятся сами. Здесь — папки, где каждая подпапка = игра.");
        let mut dirs: Vec<String> = a["extra_dirs"].as_array().cloned().unwrap_or_default().iter().filter_map(|d| d.as_str().map(String::from)).collect();
        let mut changed = false;
        let mut remove = None;
        for (i, d) in dirs.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(d).size(14.0).color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(icon_text('\u{E74D}', 13.0, DIM)).frame(false)).clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            dirs.remove(i);
            changed = true;
        }
        if small_btn(ui, "+ Папка").clicked() {
            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                dirs.push(p.to_string_lossy().to_string());
                changed = true;
            }
        }
        if changed {
            app.cfg.lock().unwrap().set("autocat.extra_dirs", json!(dirs));
            app.ac.rescan_now();
        }
    });
}

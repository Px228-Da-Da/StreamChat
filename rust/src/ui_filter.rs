//! Настройки «Фильтр»: запрещённые слова и ссылки.

use crate::app::App;
use crate::ui::*;
use egui::{Id, RichText, TextEdit, Ui};
use serde_json::{json, Value};

fn hint(ui: &mut Ui, t: &str) {
    ui.add(egui::Label::new(RichText::new(t).size(12.0).color(DIM)).wrap());
}

fn action_combo(app: &App, ui: &mut Ui, id: &str, key: &str, ban: bool) {
    let cur = app.cfg.lock().unwrap().str(key);
    let mut opts = vec![("hide", "Только скрыть у меня"), ("delete", "Удалить в чате"), ("timeout", "Удалить + таймаут")];
    if ban {
        opts.push(("ban", "Удалить + бан"));
    }
    let shown = opts.iter().find(|o| o.0 == cur).map(|o| o.1).unwrap_or("Удалить в чате");
    egui::ComboBox::from_id_salt(id).selected_text(shown).width(180.0).show_ui(ui, |ui| {
        for (k, name) in &opts {
            if ui.selectable_label(cur == *k, *name).clicked() {
                app.cfg.lock().unwrap().set(key, json!(k));
            }
        }
    });
}

/// Многострочный список (по одному в строке), правится в буфере и сохраняется при уходе из поля.
fn list_edit(app: &App, ui: &mut Ui, key: &str, rows: usize) {
    let id = Id::new(("list_edit", key));
    let saved: Vec<String> = app.cfg.lock().unwrap().get(key).as_array().cloned().unwrap_or_default().iter().filter_map(|v| v.as_str().map(String::from)).collect();
    let mut buf = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(|| saved.join("\n"));
    egui::ScrollArea::vertical().id_salt(id).max_height(rows as f32 * 19.0).show(ui, |ui| {
        let r = ui.add(TextEdit::multiline(&mut buf).desired_rows(rows).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
        if r.changed() {
            ui.data_mut(|d| d.insert_temp(id, buf.clone()));
        }
        if r.lost_focus() {
            let mut list: Vec<String> = vec![];
            for l in buf.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()) {
                if !list.contains(&l) {
                    list.push(l);
                }
            }
            app.cfg.lock().unwrap().set(key, json!(list));
            ui.data_mut(|d| d.remove::<String>(id));
        }
    });
}

pub fn settings_filter(app: &mut App, ui: &mut Ui) {
    let f: Value = app.cfg.lock().unwrap().get("filter").clone();
    section(ui, "", |ui| {
        toggle_row(app, ui, "filter.enabled", "Фильтр чата", "Прячет сообщения с запрещёнными словами и ссылками, не озвучивает их");
        hint(ui, "Сообщения стримера и модераторов не фильтруются. Удалять и давать таймаут можно на своём канале или если вы модератор.");
    });

    section(ui, "Запрещённые слова", |ui| {
        let n = f["words"].as_array().map(|a| a.len()).unwrap_or(0);
        row(ui, &format!("Слов в списке: {n}"), "", |ui| {
            if ui.add(egui::Button::new(RichText::new("+ Базовый список Twitch").size(13.0).color(TEXT)).fill(SURFACE2).corner_radius(7.0)).clicked() {
                let mut words: Vec<Value> = f["words"].as_array().cloned().unwrap_or_default();
                let mut added = 0;
                for w in crate::chatfilter::TWITCH_PRESET {
                    if !words.iter().any(|x| x == w) {
                        words.push(json!(w));
                        added += 1;
                    }
                }
                app.cfg.lock().unwrap().set("filter.words", Value::Array(words));
                app.cfg.lock().unwrap().set("filter.enabled", json!(true));
                ui.data_mut(|d| d.remove::<String>(Id::new(("list_edit", "filter.words"))));
                app.toast(if added > 0 { format!("Добавлено слов: {added}") } else { "Базовый список уже добавлен".into() });
            }
        });
        hint(ui, "По одному в строке. слово — только целое слово; слово* — и всё, что с него начинается; *слово* — где угодно, даже «с.л.о.в.о». Регистр, ё/е и похожие латинские буквы не важны.");
        list_edit(app, ui, "filter.words", 9);
        row(ui, "Что делать", "", |ui| action_combo(app, ui, "fw_act", "filter.words_action", true));
        toggle_row(app, ui, "filter.donations", "И в донатах", "Текст доната с запрещённым словом не показывается и не озвучивается");
    });

    section(ui, "Ссылки", |ui| {
        toggle_row(app, ui, "filter.links", "Запретить ссылки", "Кроме сайтов из списка ниже; VIP можно всегда");
        if f["links"].as_bool().unwrap_or(true) {
            row(ui, "Что делать", "", |ui| action_combo(app, ui, "fl_act", "filter.links_action", false));
            toggle_row(app, ui, "filter.links_subs", "Подписчикам можно", "");
            ui.label(RichText::new("Разрешённые сайты").font(bold(13.5)).color(TEXT));
            list_edit(app, ui, "filter.links_allow", 4);
        }
    });

    section(ui, "Таймаут", |ui| {
        let mut m = (f["timeout"].as_f64().unwrap_or(600.0) / 60.0).max(1.0);
        row(ui, "Длительность", "Для «Удалить + таймаут»", |ui| {
            if ui.add(egui::Slider::new(&mut m, 1.0..=60.0).suffix(" мин").step_by(1.0).fixed_decimals(0)).changed() {
                app.cfg.lock().unwrap().set("filter.timeout", json!((m * 60.0) as i64));
            }
        });
    });
}

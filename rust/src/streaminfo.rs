//! Информация о трансляции: название, категория, теги (Helix PATCH /channels). Кнопка с карандашом в заголовке.

use crate::app::{App, Panel};
use crate::ui::*;
use egui::{vec2, Align, Color32, Layout, RichText, TextEdit, Ui};
use serde_json::{json, Value};

#[derive(Default)]
pub struct StreamInfo {
    pub loaded: bool,
    pub loading: bool,
    pub error: String,
    pub title: String,
    pub game: (String, String, String), // id, название, картинка
    pub tags: Vec<String>,
    pub tag_input: String,
    pub search: String,
    pub found: Vec<Value>,
    pub searching: bool,
    pub saving: bool,
    pub login: String,
}

fn boxart(url: &str) -> String {
    url.replace("{width}", "52").replace("{height}", "72").replace("52x72", "52x72")
}

fn clean_tag(t: &str) -> String {
    t.chars().filter(|c| c.is_alphanumeric() || *c == '_').take(25).collect()
}

impl App {
    pub fn info_open(&mut self) {
        let bid = self.cfg.lock().unwrap().str("user_id");
        self.info = StreamInfo { login: self.cfg.lock().unwrap().str("login"), ..Default::default() };
        if bid.is_empty() || !self.cfg.lock().unwrap().logged_in() {
            self.info.error = "Войдите в Twitch (⚙ → Аккаунт).".into();
            return;
        }
        self.info.loading = true;
        let h = self.helix.clone();
        self.spawn(
            move || -> Result<(String, (String, String, String), Vec<String>), String> {
                let ch = h.get("/channels", &[("broadcaster_id", &bid)]).map_err(|e| e.to_string())?["data"][0].clone();
                let gid = ch["game_id"].as_str().unwrap_or("").to_string();
                let img = if gid.is_empty() { String::new() } else {
                    h.get("/games", &[("id", &gid)]).ok().and_then(|g| g["data"][0]["box_art_url"].as_str().map(boxart)).unwrap_or_default()
                };
                let tags = ch["tags"].as_array().map(|a| a.iter().filter_map(|t| t.as_str().map(String::from)).collect()).unwrap_or_default();
                Ok((ch["title"].as_str().unwrap_or("").to_string(), (gid, ch["game_name"].as_str().unwrap_or("").to_string(), img), tags))
            },
            |app, r| {
                app.info.loading = false;
                match r {
                    Ok((title, game, tags)) => {
                        app.info.title = title;
                        app.info.game = game;
                        app.info.tags = tags;
                        app.info.loaded = true;
                    }
                    Err(e) => app.info.error = e,
                }
            },
        );
    }

    fn info_search(&mut self) {
        let q = self.info.search.trim().to_string();
        if q.is_empty() || self.info.searching {
            return;
        }
        self.info.searching = true;
        let h = self.helix.clone();
        self.spawn(
            move || -> Result<Vec<Value>, String> {
                let r = h.get("/search/categories", &[("query", &q), ("first", "10")]).map_err(|e| e.to_string())?;
                Ok(r["data"].as_array().cloned().unwrap_or_default().iter()
                    .map(|c| json!({"id": c["id"], "name": c["name"], "img": boxart(c["box_art_url"].as_str().unwrap_or(""))})).collect())
            },
            |app, r| {
                app.info.searching = false;
                match r {
                    Ok(v) => {
                        if v.is_empty() {
                            app.toast("Ничего не нашлось");
                        }
                        app.info.found = v;
                    }
                    Err(e) => app.toast(format!("Поиск: {e}")),
                }
            },
        );
    }

    fn info_save(&mut self) {
        let title = self.info.title.trim().to_string();
        if title.is_empty() {
            return self.toast("Название не может быть пустым");
        }
        let bid = self.cfg.lock().unwrap().str("user_id");
        let mut body = json!({"title": title.chars().take(140).collect::<String>()});
        if !self.info.game.0.is_empty() {
            body["game_id"] = json!(self.info.game.0);
        }
        body["tags"] = json!(self.info.tags.iter().map(|t| clean_tag(t)).filter(|t| !t.is_empty()).take(10).collect::<Vec<_>>());
        self.info.saving = true;
        self.toast("Сохраняем…");
        let h = self.helix.clone();
        self.spawn(
            move || h.request("PATCH", "/channels", &[("broadcaster_id", &bid)], Some(&body)),
            |app, r| {
                app.info.saving = false;
                match r {
                    Ok(_) => {
                        app.toast("Сохранено на Twitch");
                        app.panel = Panel::None;
                        app.last_stats_now(); // анонс подхватит новое название/игру
                    }
                    Err(e) => app.toast(format!("Не сохранилось: {e}")),
                }
            },
        );
    }
}

fn cat_row(ui: &mut Ui, name: &str, img: &str) {
    ui.horizontal(|ui| {
        if !img.is_empty() {
            ui.add(egui::Image::new(img.to_string()).fit_to_exact_size(vec2(26.0, 36.0)).corner_radius(3.0));
        }
        ui.label(RichText::new(name).font(bold(14.5)).color(TEXT));
    });
}

pub fn info_panel(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        if ui.add(egui::Button::new(icon_text('\u{E72B}', 14.0, TEXT)).frame(false)).clicked() {
            app.panel = Panel::None;
        }
        ui.label(RichText::new("Информация о трансляции").font(bold(18.0)).color(TEXT));
    });
    if !app.info.error.is_empty() {
        ui.add_space(8.0);
        ui.label(RichText::new(&app.info.error).size(13.0).color(Color32::from_rgb(0xff, 0x6b, 0x6b)));
        return;
    }
    if !app.info.loaded {
        ui.add_space(8.0);
        ui.label(RichText::new("Загрузка…").color(DIM));
        return;
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(ui.available_width() - 8.0);
        section(ui, "Название", |ui| {
            ui.add(TextEdit::multiline(&mut app.info.title).char_limit(140).desired_rows(3).desired_width(f32::INFINITY));
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                ui.label(RichText::new(format!("{}/140", app.info.title.chars().count())).size(12.0).color(DIM));
            });
        });

        section(ui, "Категория", |ui| {
            if app.info.game.0.is_empty() {
                ui.label(RichText::new("не выбрана").color(DIM));
            } else {
                let (_, n, i) = app.info.game.clone();
                cat_row(ui, &n, &i);
            }
            ui.horizontal(|ui| {
                let r = ui.add(TextEdit::singleline(&mut app.info.search).hint_text("найти категорию").desired_width(ui.available_width() - 80.0));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let b = ui.add(egui::Button::new(RichText::new(if app.info.searching { "Ищем…" } else { "Найти" }).size(13.0).color(TEXT)).fill(SURFACE2).corner_radius(7.0));
                if enter || b.clicked() {
                    app.info_search();
                }
            });
            let mut pick = None;
            for c in &app.info.found {
                let r = ui.horizontal(|ui| cat_row(ui, c["name"].as_str().unwrap_or(""), c["img"].as_str().unwrap_or(""))).response.interact(egui::Sense::click());
                if r.hovered() {
                    ui.painter().rect_stroke(r.rect.expand(2.0), 6.0, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Outside);
                }
                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    pick = Some(c.clone());
                }
            }
            if let Some(c) = pick {
                app.info.game = (c["id"].as_str().unwrap_or("").into(), c["name"].as_str().unwrap_or("").into(), c["img"].as_str().unwrap_or("").into());
                app.info.found.clear();
            }
            ui.add(egui::Label::new(RichText::new("Если включена автокатегория, она сменит категорию снова, только когда вы запустите или закроете игру.").size(12.0).color(DIM)).wrap());
        });

        section(ui, "Теги", |ui| {
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                for (i, t) in app.info.tags.iter().enumerate() {
                    let b = egui::Button::new(RichText::new(format!("{t}  ✕")).size(13.0).color(TEXT)).fill(SURFACE2).corner_radius(12.0);
                    if ui.add(b).on_hover_text("Убрать").clicked() {
                        remove = Some(i);
                    }
                }
            });
            if let Some(i) = remove {
                app.info.tags.remove(i);
            }
            ui.horizontal(|ui| {
                let r = ui.add(TextEdit::singleline(&mut app.info.tag_input).char_limit(25).hint_text("тег и Enter").desired_width(ui.available_width() - 130.0));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let b = ui.add(egui::Button::new(RichText::new("Добавить").size(13.0).color(TEXT)).fill(SURFACE2).corner_radius(7.0));
                ui.label(RichText::new(format!("{}/10", app.info.tags.len())).size(12.0).color(DIM));
                if enter || b.clicked() {
                    let v = clean_tag(&app.info.tag_input);
                    if v.is_empty() {
                    } else if app.info.tags.len() >= 10 {
                        app.toast("Не больше 10 тегов");
                    } else {
                        if !app.info.tags.iter().any(|x| x.to_lowercase() == v.to_lowercase()) {
                            app.info.tags.push(v);
                        }
                        app.info.tag_input.clear();
                        r.request_focus();
                    }
                }
            });
            ui.label(RichText::new("До 10 тегов, до 25 символов, без пробелов и спецсимволов.").size(12.0).color(DIM));
        });

        section(ui, "Уведомление о трансляции", |ui| {
            ui.add(egui::Label::new(RichText::new("Twitch не даёт сторонним программам менять текст уведомления — только на своём сайте. Кнопка откроет нужную страницу.").size(12.0).color(DIM)).wrap());
            if ui.add(egui::Button::new(RichText::new("Изменить уведомление на Twitch").size(13.0).color(TEXT)).fill(SURFACE2).corner_radius(7.0)).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(format!("https://dashboard.twitch.tv/u/{}/stream-manager", app.info.login)));
            }
        });

        ui.add_space(10.0);
        let b = egui::Button::new(RichText::new(if app.info.saving { "Сохраняем…" } else { "Сохранить на Twitch" }).size(14.5).color(Color32::WHITE))
            .fill(ACCENT).corner_radius(8.0).min_size(vec2(ui.available_width(), 36.0));
        if ui.add(b).clicked() && !app.info.saving {
            app.info_save();
        }
    });
}

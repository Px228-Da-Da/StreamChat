//! Панель смайлов у поля сообщения: смайлы канала, свои (подписки), глобальные и недавние.
//! Список грузится с Twitch при первом открытии, картинки — только видимые (через общий загрузчик с диск-кэшем).

use crate::app::App;
use crate::ui::{ACCENT, BORDER, DIM, SURFACE2, TEXT};
use egui::{vec2, Align2, Color32, CornerRadius, Frame, Id, Margin, Rect, RichText, Sense, Stroke};
use serde_json::{json, Value};

const RECENT_MAX: usize = 27;
const CELL: f32 = 38.0;

#[derive(Clone, Debug)]
pub struct Emote {
    pub id: String,
    pub name: String,
}

#[derive(Default)]
pub struct EmoteState {
    pub open: bool,
    loading: bool,
    /// для какого канала загружено (broadcaster_id)
    loaded_for: Option<String>,
    sections: Vec<(String, Vec<Emote>)>,
    error: String,
    search: String,
    focus_search: bool,
    /// загружены ли «свои» смайлы (нужно разрешение user:read:emotes — после повторного входа)
    pub own_ok: bool,
}

pub fn static_url(id: &str) -> String {
    format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/static/dark/2.0")
}

fn parse(list: &Value) -> Vec<(Emote, String, String)> {
    list["data"].as_array().cloned().unwrap_or_default().iter().filter_map(|e| {
        let id = e["id"].as_str()?.to_string();
        let name = e["name"].as_str()?.to_string();
        Some((Emote { id, name }, e["emote_type"].as_str().unwrap_or("").to_string(), e["owner_id"].as_str().unwrap_or("").to_string()))
    }).collect()
}

fn dedup(v: Vec<Emote>) -> Vec<Emote> {
    let mut seen = std::collections::HashSet::new();
    v.into_iter().filter(|e| seen.insert(e.id.clone())).collect()
}

impl App {
    pub fn emotes_toggle(&mut self) {
        let e = &mut self.emo;
        e.open = !e.open;
        if e.open {
            e.search.clear();
            e.focus_search = true;
            self.emotes_load();
        }
    }

    /// Twitch не присылает своё сообщение обратно, поэтому смайлы в нём находим сами — по названиям
    /// из загруженных списков (как тег emotes из IRC: "id:начало-конец/…", позиции в символах).
    pub fn local_emote_tag(&self, text: &str) -> String {
        let mut names: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for e in self.emotes_recent().into_iter().chain(self.emo.sections.iter().flat_map(|(_, v)| v.iter().cloned())) {
            names.entry(e.name).or_insert(e.id);
        }
        if names.is_empty() {
            return String::new();
        }
        let mut by_id: Vec<(String, Vec<String>)> = vec![];
        let mut pos = 0usize;
        for word in text.split(' ') {
            let n = word.chars().count();
            if let Some(id) = names.get(word).filter(|_| n > 0) {
                let r = format!("{}-{}", pos, pos + n - 1);
                match by_id.iter_mut().find(|(i, _)| i == id) {
                    Some((_, v)) => v.push(r),
                    None => by_id.push((id.clone(), vec![r])),
                }
            }
            pos += n + 1;
        }
        by_id.iter().map(|(id, v)| format!("{id}:{}", v.join(","))).collect::<Vec<_>>().join("/")
    }

    pub fn emotes_load(&mut self) {
        let bid = self.broadcaster_id.clone();
        if self.emo.loading || self.emo.loaded_for.as_deref() == Some(bid.as_str()) {
            return;
        }
        self.emo.loading = true;
        self.emo.error.clear();
        let h = self.helix.clone();
        let me = self.cfg.lock().unwrap().str("user_id");
        let chan = self.cfg.lock().unwrap().str("channel");
        self.spawn(
            move || {
                // всё одновременно: свои (если есть разрешение), канала, глобальные
                let (own, ch, gl) = std::thread::scope(|s| {
                    let own = s.spawn(|| {
                        if me.is_empty() {
                            return None;
                        }
                        let mut all = vec![];
                        let mut after = String::new();
                        for _ in 0..20 {
                            let mut q = vec![("user_id", me.as_str())];
                            if !bid.is_empty() {
                                q.push(("broadcaster_id", bid.as_str()));
                            }
                            if !after.is_empty() {
                                q.push(("after", after.as_str()));
                            }
                            let v = h.get("/chat/emotes/user", &q).ok()?;
                            all.extend(parse(&v));
                            after = v["pagination"]["cursor"].as_str().unwrap_or("").to_string();
                            if after.is_empty() {
                                break;
                            }
                        }
                        Some(all)
                    });
                    let ch = s.spawn(|| if bid.is_empty() { None } else { h.get("/chat/emotes", &[("broadcaster_id", &bid)]).ok() });
                    let gl = s.spawn(|| h.get("/chat/emotes/global", &[]).ok());
                    (own.join().ok().flatten(), ch.join().ok().flatten(), gl.join().ok().flatten())
                });
                let mut sections: Vec<(String, Vec<Emote>)> = vec![];
                let own_ok = own.is_some();
                let title = if chan.is_empty() { "Этот канал".to_string() } else { format!("Канал {chan}") };
                match own {
                    Some(own) => {
                        let own: Vec<_> = own.into_iter().filter(|(_, t, _)| t != "smilies").collect();
                        let this: Vec<Emote> = own.iter().filter(|(_, _, o)| *o == bid && !bid.is_empty()).map(|(e, _, _)| e.clone()).collect();
                        let other: Vec<Emote> = own.iter().filter(|(_, t, o)| *o != bid && t != "globals" && o != "0").map(|(e, _, _)| e.clone()).collect();
                        sections.push((title, dedup(this)));
                        sections.push(("Ваши смайлы".into(), dedup(other)));
                    }
                    None => {
                        let this = ch.as_ref().map(|v| parse(v).into_iter().map(|(e, _, _)| e).collect()).unwrap_or_default();
                        sections.push((title, dedup(this)));
                    }
                }
                let gl: Vec<Emote> = gl.as_ref().map(|v| parse(v).into_iter().map(|(e, _, _)| e).collect()).unwrap_or_default();
                sections.push(("Глобальные".into(), dedup(gl)));
                sections.retain(|(_, v)| !v.is_empty());
                (bid, sections, own_ok)
            },
            |app, (bid, sections, own_ok)| {
                app.emo.loading = false;
                if sections.is_empty() {
                    app.emo.error = "Не удалось загрузить смайлы — проверьте интернет".into();
                    return;
                }
                app.emo.loaded_for = Some(bid);
                app.emo.sections = sections;
                app.emo.own_ok = own_ok;
            },
        );
    }

    fn emotes_recent(&self) -> Vec<Emote> {
        self.cfg.lock().unwrap().get("emotes.recent").as_array().cloned().unwrap_or_default().iter().filter_map(|x| {
            Some(Emote { id: x[0].as_str()?.to_string(), name: x[1].as_str()?.to_string() })
        }).collect()
    }

    fn emote_pick(&mut self, e: &Emote) {
        if !self.input.is_empty() && !self.input.ends_with(' ') {
            self.input.push(' ');
        }
        self.input.push_str(&e.name);
        self.input.push(' ');
        let mut recent = self.emotes_recent();
        recent.retain(|r| r.id != e.id);
        recent.insert(0, e.clone());
        recent.truncate(RECENT_MAX);
        let v: Vec<Value> = recent.iter().map(|r| json!([r.id, r.name])).collect();
        self.cfg.lock().unwrap().set("emotes.recent", Value::Array(v));
    }
}

/// Сетка смайлов; возвращает выбранный.
fn grid(ui: &mut egui::Ui, salt: &str, list: &[Emote]) -> Option<Emote> {
    let w = ui.available_width();
    let cols = ((w / CELL).floor() as usize).max(1);
    let mut picked = None;
    for row in list.chunks(cols) {
        let (rect, _) = ui.allocate_exact_size(vec2(w, CELL), Sense::hover());
        // картинки грузим и рисуем только для видимых строк
        if !ui.is_rect_visible(rect) {
            continue;
        }
        for (i, e) in row.iter().enumerate() {
            let cell = Rect::from_min_size(rect.min + vec2(i as f32 * CELL, 0.0), vec2(CELL, CELL));
            let resp = ui.interact(cell, Id::new(("emote", salt, &e.id)), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(cell.shrink(1.0), 6.0, SURFACE2);
            }
            egui::Image::new(static_url(&e.id)).fit_to_exact_size(vec2(28.0, 28.0)).paint_at(ui, Rect::from_center_size(cell.center(), vec2(28.0, 28.0)));
            let resp = resp.on_hover_text(&e.name).on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                picked = Some(e.clone());
            }
        }
    }
    picked
}

/// Всплывающая панель над полем сообщения. `anchor` — прямоугольник строки ввода, `button` — кнопка смайлов.
pub fn picker(app: &mut App, ctx: &egui::Context, anchor: Rect, button: Rect) {
    if !app.emo.open {
        return;
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.emo.open = false;
        return;
    }
    let screen = ctx.content_rect();
    let width = anchor.width().min(420.0);
    let height = 340.0f32.min(anchor.top() - screen.top() - 60.0).max(160.0);
    let pos = egui::pos2(anchor.left(), anchor.top() - height - 6.0);
    let mut picked: Option<Emote> = None;
    let area = egui::Area::new(Id::new("emote_picker")).fixed_pos(pos).order(egui::Order::Foreground).show(ctx, |ui| {
        Frame::new().fill(Color32::from_rgb(0x1f, 0x1f, 0x25)).stroke(Stroke::new(1.0, BORDER)).corner_radius(12.0)
            .inner_margin(Margin::same(10))
            .shadow(egui::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(150) })
            .show(ui, |ui| {
                ui.set_width(width - 20.0);
                ui.set_height(height - 20.0);
                let te = ui.add(egui::TextEdit::singleline(&mut app.emo.search).hint_text("Поиск смайла").desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(10, 6)).background_color(SURFACE2));
                if app.emo.focus_search {
                    app.emo.focus_search = false;
                    te.request_focus();
                }
                if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    // Enter — первый найденный
                    let q = app.emo.search.to_lowercase();
                    if !q.is_empty() {
                        picked = app.emo.sections.iter().flat_map(|(_, v)| v.iter()).find(|e| e.name.to_lowercase().contains(&q)).cloned();
                    }
                }
                ui.add_space(6.0);
                if app.emo.loading && app.emo.sections.is_empty() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Загружаем смайлы…").color(DIM));
                    });
                    return;
                }
                if !app.emo.error.is_empty() {
                    ui.label(RichText::new(&app.emo.error).color(DIM));
                    return;
                }
                let q = app.emo.search.trim().to_lowercase();
                let recent = app.emotes_recent();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let head = |ui: &mut egui::Ui, t: &str| {
                        ui.add_space(4.0);
                        ui.label(RichText::new(t.to_uppercase()).size(11.5).strong().color(DIM));
                        ui.add_space(2.0);
                    };
                    if !q.is_empty() {
                        let mut found: Vec<Emote> = app.emo.sections.iter().flat_map(|(_, v)| v.iter())
                            .filter(|e| e.name.to_lowercase().contains(&q)).cloned().collect();
                        found = dedup(found);
                        if found.is_empty() {
                            ui.label(RichText::new("Ничего не найдено").color(DIM));
                        } else if let Some(e) = grid(ui, "found", &found) {
                            picked = Some(e);
                        }
                        return;
                    }
                    if !recent.is_empty() {
                        head(ui, "Недавние");
                        if let Some(e) = grid(ui, "recent", &recent) {
                            picked = Some(e);
                        }
                    }
                    for (title, list) in &app.emo.sections {
                        head(ui, title);
                        if let Some(e) = grid(ui, title, list) {
                            picked = Some(e);
                        }
                    }
                    if !app.emo.own_ok && !app.irc_anon {
                        ui.add_space(6.0);
                        ui.label(RichText::new("Смайлы подписок на другие каналы появятся после повторного входа: ⚙ → Аккаунт → Выйти и Войти.")
                            .size(12.0).color(DIM));
                    }
                });
            });
    });
    if let Some(e) = picked {
        app.emote_pick(&e);
        ctx.memory_mut(|m| m.request_focus(Id::new("composer_input")));
    }
    // клик мимо панели и мимо кнопки — закрыть
    let clicked_out = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().map(|p| !area.response.rect.contains(p) && !button.contains(p)).unwrap_or(false));
    if clicked_out {
        app.emo.open = false;
    }
}

/// Кнопка смайлов: фиолетовая плитка со смайликом.
pub fn button(app: &App, ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let hot = resp.hovered() || app.emo.open;
    let fill = if hot { Color32::from_rgb(0xa3, 0x66, 0xff) } else { ACCENT };
    ui.painter().rect_filled(rect, CornerRadius::from(size * 0.22), fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, '\u{E76E}', crate::ui::icons(size * 0.55), TEXT);
    resp.on_hover_text("Смайлы").on_hover_cursor(egui::CursorIcon::PointingHand)
}

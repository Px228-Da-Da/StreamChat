//! Кто сейчас в чате: владелец, модераторы, VIP, зрители (Helix /chat/chatters — свой канал или если вы модератор).

use crate::app::{App, CardUser};
use crate::ui::*;
use egui::{vec2, Align, Layout, RichText, TextEdit, Ui};
use serde_json::Value;
use std::time::Instant;

#[derive(Default)]
pub struct Chatters {
    pub loading: bool,
    pub error: String,
    /// (название группы, [(логин, ник)])
    pub groups: Vec<(&'static str, Vec<(String, String)>)>,
    pub total: usize,
    pub search: String,
    pub loaded_at: Option<Instant>,
}

fn paged(h: &crate::twitch::Helix, path: &str, q: &[(&str, &str)]) -> crate::twitch::TResult<Vec<Value>> {
    let mut out = vec![];
    let mut after = String::new();
    for _ in 0..10 {
        let mut qq = q.to_vec();
        qq.push(("first", "100"));
        if !after.is_empty() {
            qq.push(("after", after.as_str()));
        }
        let j = h.get(path, &qq)?;
        out.extend(j["data"].as_array().cloned().unwrap_or_default());
        after = j["pagination"]["cursor"].as_str().unwrap_or("").to_string();
        if after.is_empty() {
            break;
        }
    }
    Ok(out)
}

impl App {
    pub fn load_chatters(&mut self) {
        let bid = self.broadcaster_id.clone();
        let me = self.cfg.lock().unwrap().str("user_id");
        if bid.is_empty() || !self.cfg.lock().unwrap().logged_in() {
            self.chatters.error = "Войдите в Twitch и откройте свой канал (⚙ → Аккаунт).".into();
            return;
        }
        if self.chatters.loading {
            return;
        }
        self.chatters.loading = true;
        let owner = self.channel_user.as_ref().and_then(|u| u["login"].as_str().map(String::from))
            .unwrap_or_else(|| self.cfg.lock().unwrap().str("channel").to_lowercase());
        let h = self.helix.clone();
        self.spawn(
            move || -> Result<(Vec<(&'static str, Vec<(String, String)>)>, usize), String> {
                let list = paged(&h, "/chat/chatters", &[("broadcaster_id", &bid), ("moderator_id", &me)]).map_err(|e| {
                    if e.status == 401 || e.status == 403 { "Список зрителей виден только на своём канале или если вы модератор.".into() } else { e.to_string() }
                })?;
                let logins = |path: &str| -> Vec<String> {
                    paged(&h, path, &[("broadcaster_id", &bid)]).map(|v| v.iter().filter_map(|x| x["user_login"].as_str().map(String::from)).collect()).unwrap_or_default()
                };
                let (mods, vips) = (logins("/moderation/moderators"), logins("/channels/vips"));
                let mut g: [Vec<(String, String)>; 4] = Default::default();
                for c in &list {
                    let login = c["user_login"].as_str().unwrap_or("").to_string();
                    let name = c["user_name"].as_str().filter(|s| !s.is_empty()).unwrap_or(&login).to_string();
                    let i = if login == owner { 0 } else if mods.contains(&login) { 1 } else if vips.contains(&login) { 2 } else { 3 };
                    g[i].push((login, name));
                }
                for x in g.iter_mut() {
                    x.sort_by_key(|(_, n)| n.to_lowercase());
                }
                let [a, b, c, d] = g;
                Ok((vec![("Владелец", a), ("Модераторы", b), ("VIP", c), ("Зрители", d)], list.len()))
            },
            |app, r| {
                app.chatters.loading = false;
                app.chatters.loaded_at = Some(Instant::now());
                match r {
                    Ok((groups, total)) => {
                        app.chatters.groups = groups;
                        app.chatters.total = total;
                        app.chatters.error.clear();
                    }
                    Err(e) => app.chatters.error = e,
                }
            },
        );
    }
}

pub fn chatters_panel(app: &mut App, ui: &mut Ui) {
    // раз в минуту обновляем, пока панель открыта
    if app.chatters.loaded_at.map(|t| t.elapsed().as_secs() > 60).unwrap_or(true) && !app.chatters.loading && app.chatters.error.is_empty() {
        app.load_chatters();
    }
    ui.horizontal(|ui| {
        if ui.add(egui::Button::new(icon_text('\u{E72B}', 14.0, TEXT)).frame(false)).clicked() {
            app.panel = crate::app::Panel::None;
        }
        ui.label(RichText::new("Зрители в чате").font(bold(18.0)).color(TEXT));
        if app.chatters.total > 0 {
            ui.label(RichText::new(app.chatters.total.to_string()).font(bold(15.0)).color(DIM));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let t = if app.chatters.loading { "Загрузка…" } else { "Обновить" };
            if ui.add(egui::Button::new(RichText::new(t).size(13.0).color(TEXT)).fill(SURFACE2).corner_radius(7.0)).clicked() {
                app.chatters.error.clear();
                app.load_chatters();
            }
        });
    });
    ui.add_space(4.0);
    ui.add(TextEdit::singleline(&mut app.chatters.search).hint_text("Поиск по нику").desired_width(f32::INFINITY));
    if !app.chatters.error.is_empty() {
        ui.add_space(8.0);
        ui.label(RichText::new(&app.chatters.error).size(13.0).color(egui::Color32::from_rgb(0xff, 0x6b, 0x6b)));
        return;
    }
    let q = app.chatters.search.trim().to_lowercase();
    let mut open = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(ui.available_width() - 8.0);
        for (title, list) in &app.chatters.groups {
            let shown: Vec<&(String, String)> = list.iter().filter(|(l, n)| q.is_empty() || l.contains(&q) || n.to_lowercase().contains(&q)).collect();
            if shown.is_empty() {
                continue;
            }
            ui.add_space(10.0);
            ui.label(RichText::new(format!("{} · {}", title.to_uppercase(), shown.len())).font(bold(12.0)).color(DIM));
            for (login, name) in shown {
                let color = crate::chat::name_color_peek(login, "");
                let note = app.cfg.lock().unwrap().str(&format!("notes.{login}"));
                let r = ui.horizontal(|ui| {
                    let r = ui.add(egui::Label::new(RichText::new(name).font(bold(14.5)).color(color)).sense(egui::Sense::click()));
                    if !note.is_empty() {
                        ui.label(RichText::new(format!("📝 {note}")).size(12.0).color(DIM)).on_hover_text(&note);
                    }
                    r
                }).inner;
                if r.clicked() {
                    open = Some(CardUser { login: login.clone(), display: name.clone(), color, pos: r.rect.left_bottom() + vec2(0.0, 4.0), ..Default::default() });
                }
                r.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
        }
        if app.chatters.groups.is_empty() && app.chatters.loading {
            ui.add_space(10.0);
            ui.label(RichText::new("Загрузка…").color(DIM));
        }
    });
    if let Some(c) = open {
        app.open_card(c);
    }
}

// без консольного окна в релизной сборке
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alerts;
mod announce;
mod tg_user;
mod autocat;
mod summary;
mod app;
mod bot;
mod eventsub;
mod donations;
mod overlay;
mod post_images;
mod chat;
mod chatfilter;
mod filter_preset;
mod chatters;
mod streaminfo;
mod config;
mod drm;
mod loader;
mod tts;
mod twitch;
mod ui;
mod ui_alerts;
mod ui_ann;
mod ui_filter;
mod ui_autocat;
mod ui_bot;
mod onboarding;
mod emotes;

use egui::{Color32, FontData, FontDefinitions, FontFamily};
use std::sync::Arc;

pub static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
/// STREAMCHAT_TIMING=1 — время этапов запуска в stderr.
pub fn tlog(what: &str) {
    if std::env::var("STREAMCHAT_TIMING").is_ok() {
        eprintln!("[{:>7.1} ms] {what}", T0.get_or_init(std::time::Instant::now).elapsed().as_secs_f64() * 1000.0);
    }
}

fn load_font(fonts: &mut FontDefinitions, name: &str, files: &[&str]) -> bool {
    for f in files {
        // файл отображается в память, а не копируется: в ОЗУ попадают только реально нужные глифы
        // (эмодзи-шрифт весит 13 МБ, из них используется малая часть)
        let path = format!("C:\\Windows\\Fonts\\{f}");
        let Ok(file) = std::fs::File::open(&path) else { continue };
        let data = match unsafe { memmap2::Mmap::map(&file) } {
            Ok(m) => FontData::from_blob(Arc::new(m), 0),
            Err(_) => match std::fs::read(&path) {
                Ok(b) => FontData::from_owned(b),
                Err(_) => continue,
            },
        };
        fonts.font_data.insert(name.to_string(), Arc::new(data));
        return true;
    }
    false
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let have_ui = load_font(&mut fonts, "segoe", &["segoeui.ttf"]);
    let have_bold = load_font(&mut fonts, "segoe_bold", &["seguisb.ttf", "segoeuib.ttf"]);
    let have_emoji = load_font(&mut fonts, "emoji", &["seguiemj.ttf"]);
    let have_sym = load_font(&mut fonts, "symbol", &["seguisym.ttf"]);
    let have_icons = load_font(&mut fonts, "icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    let prop = fonts.families.entry(FontFamily::Proportional).or_default();
    if have_ui {
        prop.insert(0, "segoe".into());
    }
    if have_emoji {
        prop.push("emoji".into());
    }
    if have_sym {
        prop.push("symbol".into());
    }
    let mut bold = vec![];
    if have_bold {
        bold.push("segoe_bold".to_string());
    }
    bold.extend(fonts.families[&FontFamily::Proportional].clone());
    fonts.families.insert(FontFamily::Name("bold".into()), bold);
    let mut icons = vec![];
    if have_icons {
        icons.push("icons".to_string());
    }
    icons.extend(fonts.families[&FontFamily::Proportional].clone());
    fonts.families.insert(FontFamily::Name("icons".into()), icons);
    ctx.set_fonts(fonts);
}

fn setup_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = ui::BG;
    v.window_fill = ui::SURFACE;
    v.extreme_bg_color = ui::SURFACE2;
    v.override_text_color = Some(ui::TEXT);
    v.selection.bg_fill = ui::ACCENT;
    v.hyperlink_color = Color32::from_rgb(0xbf, 0x94, 0xff);
    v.widgets.inactive.weak_bg_fill = ui::SURFACE2;
    v.widgets.inactive.corner_radius = 8.into();
    v.widgets.hovered.corner_radius = 8.into();
    v.widgets.active.corner_radius = 8.into();
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(14.5));
        s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
    });
}

fn app_icon() -> egui::IconData {
    let n = 64usize;
    let mut rgba = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let r = 14.0;
            let cx = fx.clamp(r, n as f32 - r);
            let cy = fy.clamp(r, n as f32 - r);
            let inside = (fx - cx).powi(2) + (fy - cy).powi(2) <= r * r;
            let eye = ((22.0..28.0).contains(&fx) || (36.0..42.0).contains(&fx)) && (20.0..36.0).contains(&fy);
            let i = (y * n + x) * 4;
            if inside {
                let c = if eye { [255, 255, 255] } else { [0x91, 0x46, 0xff] };
                rgba[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
    }
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}

struct Shell {
    app: app::App,
    last_rect: Option<egui::Rect>,
    on_top_applied: bool,
    fps: (u32, Option<std::time::Instant>),
    draw_ms: f64,
    last_frame: Option<std::time::Instant>,
}

impl eframe::App for Shell {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // не чаще 60 кадров в секунду: на мониторах 144/165 Гц драйвер OpenGL при ожидании
        // vsync крутит процессор, и прокрутка/движение мыши съедали целое ядро
        let min = std::time::Duration::from_micros(1_000_000 / 60);
        if let Some(last) = self.last_frame {
            let dt = last.elapsed();
            if dt < min {
                std::thread::sleep(min - dt);
            }
        }
        self.last_frame = Some(std::time::Instant::now());
        self.app.pump();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let first = !self.on_top_applied;
        if !self.on_top_applied {
            self.on_top_applied = true;
            if self.app.cfg.lock().unwrap().bool("ui.always_on_top") {
                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            }
        }
        let t = std::time::Instant::now();
        ui::draw(&mut self.app, ui);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        self.draw_ms += ms;
        if ms > 12.0 {
            tlog(&format!("slow frame {ms:.1} ms, panel {}", self.app.panel_name()));
        }
        if first {
            tlog("first frame drawn");
        }
        // STREAMCHAT_TIMING: сколько кадров в секунду реально рисуется
        self.fps.0 += 1;
        let since = *self.fps.1.get_or_insert_with(std::time::Instant::now);
        if since.elapsed().as_secs_f32() >= 5.0 {
            tlog(&format!("fps {:.1}, draw {:.2} ms/frame", self.fps.0 as f32 / since.elapsed().as_secs_f32(), self.draw_ms / self.fps.0 as f64));
            self.draw_ms = 0.0;
            self.fps = (0, Some(std::time::Instant::now()));
        }
        // запоминаем положение и размер окна (когда отпустили мышь)
        let (rect, maximized, minimized, down) = ctx.input(|i| {
            (i.viewport().outer_rect, i.viewport().maximized.unwrap_or(false), i.viewport().minimized.unwrap_or(false), i.pointer.any_down())
        });
        if let Some(r) = rect {
            // свёрнутое окно Windows «прячет» на -32000 — такое не запоминаем
            let sane = r.min.x > -20000.0 && r.min.y > -20000.0 && r.width() >= 300.0 && r.height() >= 320.0;
            if sane && !maximized && !minimized && !down && self.last_rect != Some(r) {
                self.last_rect = Some(r);
                self.app.cfg.lock().unwrap().set(
                    "ui.geometry",
                    serde_json::json!([r.min.x as i64, r.min.y as i64, r.width() as i64, r.height() as i64]),
                );
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.app.cfg.lock().unwrap().flush();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let c = ui::BG;
        [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, 1.0]
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attrs: *const std::ffi::c_void, owner: i32, name: *const u16) -> isize;
    fn GetLastError() -> u32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> isize;
    fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
    fn SetForegroundWindow(hwnd: isize) -> i32;
}

/// Только одна копия программы на папку настроек: вторая копия «съела» бы одноразовый
/// refresh-токен Twitch (первая вылетела бы из аккаунта), заняла бы порт оверлея и могла бы
/// дважды опубликовать анонс. Вместо запуска второй — показываем уже открытое окно.
fn already_running() -> bool {
    use sha2::Digest;
    let dir = config::app_dir().to_string_lossy().to_lowercase();
    let h = hex::encode(&sha2::Sha256::digest(dir.as_bytes())[..8]);
    let name: Vec<u16> = format!("Local\\StreamChatRS-{h}").encode_utf16().chain([0]).collect();
    unsafe {
        let m = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if m == 0 || GetLastError() != 183 {
            // мьютекс живёт, пока жив процесс (хэндл не закрываем)
            return false;
        }
        let title: Vec<u16> = "StreamChat".encode_utf16().chain([0]).collect();
        let w = FindWindowW(std::ptr::null(), title.as_ptr());
        if w != 0 {
            ShowWindow(w, 9); // SW_RESTORE
            SetForegroundWindow(w);
        }
    }
    true
}

fn main() -> eframe::Result {
    T0.get_or_init(std::time::Instant::now);
    if already_running() {
        return Ok(());
    }
    // если программа упадёт — причина остаётся в crash.log (её можно прислать разработчику)
    std::panic::set_hook(Box::new(|info| {
        let bt = std::backtrace::Backtrace::force_capture();
        let text = format!("[{}] StreamChat {}\n{info}\n{bt}\n\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), env!("CARGO_PKG_VERSION"));
        let path = config::app_dir().join("crash.log");
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        // файл не растёт бесконечно: оставляем последние ~100 КБ (по границе символа)
        let keep = if old.len() > 200_000 {
            let mut cut = old.len() - 100_000;
            while !old.is_char_boundary(cut) {
                cut += 1;
            }
            old[cut..].to_string()
        } else {
            old
        };
        let _ = std::fs::write(&path, keep + &text);
        eprintln!("{text}");
    }));
    let cfg = config::Config::load();
    tlog("config loaded");
    let geo = cfg.get("ui.geometry").as_array().cloned().unwrap_or_default();
    let mut vp = egui::ViewportBuilder::default()
        .with_title("StreamChat")
        .with_decorations(false)
        .with_min_inner_size([300.0, 320.0])
        .with_inner_size([440.0, 820.0])
        .with_icon(Arc::new(app_icon()));
    if geo.len() == 4 {
        let g: Vec<f32> = geo.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect();
        if g[2] >= 300.0 && g[3] >= 320.0 && g[0] > -20000.0 && g[1] > -20000.0 {
            vp = vp.with_position([g[0], g[1]]).with_inner_size([g[2], g[3]]);
        }
    }
    let opts = eframe::NativeOptions { viewport: vp, ..Default::default() };
    eframe::run_native(
        "StreamChat",
        opts,
        Box::new(move |cc| {
            tlog("window created");
            setup_fonts(&cc.egui_ctx);
            tlog("fonts");
            setup_style(&cc.egui_ctx);
            egui_extras::install_image_loaders(&cc.egui_ctx);
            cc.egui_ctx.add_bytes_loader(Arc::new(loader::TwitchImages::default()));
            let app = app::App::new(cfg, cc.egui_ctx.clone());
            tlog("App::new");
            Ok(Box::new(Shell { app, last_rect: None, on_top_applied: false, fps: (0, None), draw_ms: 0.0, last_frame: None }))
        }),
    )
}

//! Автокатегория: какая игра запущена на ПК -> такая категория на Twitch. Нет игры -> «Общение» (Just Chatting).
//!
//! Игры узнаём по папке, из которой запущен процесс: библиотеки Steam (appmanifest), Epic Games (манифесты),
//! Riot и папки из настроек. Плюс список известных .exe. Категорию ищем на Twitch по названию игры,
//! нашли — запоминаем. Меняем только когда игра сменилась, поэтому ручную смену на Twitch не «перебиваем».

use crate::app::App;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const JUST_CHATTING: (&str, &str) = ("509658", "Just Chatting");
const POLL: Duration = Duration::from_secs(15);

const NOT_GAMES: &[&str] = &["blender", "godot engine", "obs studio", "wallpaper_engine", "wallpaper engine", "steamworks shared",
    "steam controller configs", "proton hotfix", "satomichat", "steamvr", "steam linux runtime"];
const SKIP_EXE: &[&str] = &["steam.exe", "steamwebhelper.exe", "epicgameslauncher.exe", "epicwebhelper.exe", "riotclientservices.exe",
    "riotclientux.exe", "unitycrashhandler64.exe", "crashreportclient.exe", "easyanticheat.exe", "easyanticheat_eos.exe",
    "battleye.exe", "beservice.exe", "launcher.exe", "updater.exe"];
/// известные .exe (когда игра стоит не в Steam/Epic); "" — точно не игра
const KNOWN_EXE: &[(&str, &str)] = &[
    ("cs2.exe", "Counter-Strike"), ("csgo.exe", "Counter-Strike"), ("dota2.exe", "Dota 2"), ("gta5.exe", "Grand Theft Auto V"),
    ("gta5_enhanced.exe", "Grand Theft Auto V"), ("playgtav.exe", "Grand Theft Auto V"), ("ragemp_v.exe", "Grand Theft Auto V"),
    ("valorant-win64-shipping.exe", "VALORANT"), ("league of legends.exe", "League of Legends"),
    ("fortniteclient-win64-shipping.exe", "Fortnite"), ("r5apex.exe", "Apex Legends"), ("r5apex_dx12.exe", "Apex Legends"),
    ("robloxplayerbeta.exe", "Roblox"), ("minecraft.exe", "Minecraft"), ("javaw.exe", ""),
    ("rustclient.exe", "Rust"), ("deadlock.exe", "Deadlock"), ("project8.exe", "Deadlock"), ("overwatch.exe", "Overwatch 2"),
    ("worldoftanks.exe", "World of Tanks"), ("wotlauncher.exe", ""), ("phasmophobia.exe", "Phasmophobia"),
    ("peak.exe", "PEAK"), ("repo.exe", "R.E.P.O."), ("naraka.exe", "NARAKA: BLADEPOINT"), ("nms.exe", "No Man's Sky"),
    ("forzahorizon5.exe", "Forza Horizon 5"), ("bf6.exe", "Battlefield 6"),
];
/// название игры (из Steam/папки) -> точная категория Twitch, где поиск ошибается
const NAME_FIX: &[(&str, &str)] = &[
    ("counter-strike global offensive", "Counter-Strike"), ("counter-strike 2", "Counter-Strike"),
    ("gta5rp", "Grand Theft Auto V"), ("grand theft auto v", "Grand Theft Auto V"),
    ("grand theft auto v enhanced", "Grand Theft Auto V"), ("grand theft auto v legacy", "Grand Theft Auto V"), ("forzahorizon5", "Forza Horizon 5"), ("repo", "R.E.P.O."),
    ("wwz", "World War Z: Aftermath"), ("naraka bladepoint", "NARAKA: BLADEPOINT"),
    ("need for speed(tm) most wanted", "Need for Speed: Most Wanted"), ("need for speed™ most wanted", "Need for Speed: Most Wanted"),
];

fn norm(s: &str) -> String {
    s.to_lowercase().replace(['™', '®'], "").chars().filter(|c| c.is_ascii_alphanumeric() || ('а'..='я').contains(c) || *c == 'ё').collect()
}
fn normcase(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}
fn is_not_game(name: &str) -> bool {
    let n = norm(name);
    NOT_GAMES.iter().any(|x| norm(x) == n)
}
fn subdirs(dir: &str) -> Vec<(String, String)> {
    std::fs::read_dir(dir).map(|rd| rd.flatten().filter(|e| e.path().is_dir())
        .map(|e| (e.path().to_string_lossy().to_string(), e.file_name().to_string_lossy().to_string())).collect()).unwrap_or_default()
}

fn steam_libraries() -> Vec<String> {
    let mut libs = vec![];
    let hk = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    if let Ok(steam) = hk.open_subkey("Software\\Valve\\Steam").and_then(|k| k.get_value::<String, _>("SteamPath")) {
        let steam = steam.replace('/', "\\");
        libs.push(steam.clone());
        if let Ok(vdf) = std::fs::read_to_string(format!("{steam}\\steamapps\\libraryfolders.vdf")) {
            for line in vdf.lines() {
                let t = line.trim();
                if let Some(rest) = t.strip_prefix("\"path\"") {
                    let p = rest.trim().trim_matches('"').replace("\\\\", "\\");
                    if !p.is_empty() {
                        libs.push(p);
                    }
                }
            }
        }
    }
    let mut seen = vec![];
    libs.retain(|l| {
        let k = normcase(l);
        let new = !seen.contains(&k);
        seen.push(k);
        new
    });
    libs
}

fn vdf_value(txt: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    txt.lines().find_map(|l| l.trim().strip_prefix(&pat).map(|r| r.trim().trim_matches('"').to_string()))
}

/// {папка игры (lower): название} — Steam, Epic, Riot, папки пользователя.
pub fn scan_installed(extra_dirs: &[String]) -> Vec<(String, String)> {
    let mut games: HashMap<String, String> = HashMap::new();
    for lib in steam_libraries() {
        let apps = format!("{lib}\\steamapps");
        for e in std::fs::read_dir(&apps).into_iter().flatten().flatten() {
            let f = e.file_name().to_string_lossy().to_string();
            if !(f.starts_with("appmanifest_") && f.ends_with(".acf")) {
                continue;
            }
            let Ok(txt) = std::fs::read_to_string(e.path()) else { continue };
            let (Some(name), Some(inst)) = (vdf_value(&txt, "name"), vdf_value(&txt, "installdir")) else { continue };
            if is_not_game(&name) || is_not_game(&inst) {
                continue;
            }
            games.insert(normcase(&format!("{apps}\\common\\{inst}")), name);
        }
        // папки без манифеста (перенесённые игры) — по имени папки
        for (path, name) in subdirs(&format!("{apps}\\common")) {
            let k = normcase(&path);
            if !games.contains_key(&k) && !is_not_game(&name) {
                games.insert(k, name);
            }
        }
    }
    for e in std::fs::read_dir("C:\\ProgramData\\Epic\\EpicGamesLauncher\\Data\\Manifests").into_iter().flatten().flatten() {
        if e.path().extension().map(|x| x == "item").unwrap_or(false) {
            if let Some(j) = std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
                if let (Some(loc), Some(name)) = (j["InstallLocation"].as_str(), j["DisplayName"].as_str()) {
                    games.insert(normcase(loc), name.to_string());
                }
            }
        }
    }
    for base in ["C:\\Riot Games", "D:\\Riot Games"] {
        for (path, name) in subdirs(base) {
            if !name.eq_ignore_ascii_case("riot client") {
                games.insert(normcase(&path), name);
            }
        }
    }
    for base in extra_dirs {
        for (path, name) in subdirs(base) {
            if !is_not_game(&name) {
                games.insert(normcase(&path), name);
            }
        }
    }
    let mut v: Vec<_> = games.into_iter().collect();
    v.sort_by_key(|(k, _)| std::cmp::Reverse(k.len())); // самые глубокие папки — первыми
    v
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> isize;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
}

fn foreground_pid() -> u32 {
    let mut pid = 0u32;
    unsafe {
        let h = GetForegroundWindow();
        if h != 0 {
            GetWindowThreadProcessId(h, &mut pid);
        }
    }
    pid
}

#[derive(Clone, Debug)]
pub struct Running {
    pub game: String,
    pub exe: String,
    pub front: bool,
    pub started: u64,
}

/// Запущенные игры. mapping: exe (lower) -> название игры из своих правил.
pub fn detect_games(sys: &mut sysinfo::System, installed: &[(String, String)], mapping: &HashMap<String, String>) -> Vec<Running> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, UpdateKind};
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet));
    let fg = foreground_pid();
    let mut found: HashMap<String, Running> = HashMap::new();
    for (pid, p) in sys.processes() {
        let name = p.name().to_string_lossy().to_lowercase();
        let Some(exe) = p.exe().map(|e| e.to_string_lossy().to_string()) else { continue };
        if exe.is_empty() || SKIP_EXE.contains(&name.as_str()) {
            continue;
        }
        let game = if let Some(g) = mapping.get(&name) {
            Some(if g.is_empty() { name.clone() } else { g.clone() })
        } else {
            let low = normcase(&exe);
            installed.iter().find(|(folder, _)| low.starts_with(&format!("{folder}\\"))).map(|(_, g)| g.clone())
                .or_else(|| KNOWN_EXE.iter().find(|(e, g)| *e == name && !g.is_empty()).map(|(_, g)| g.to_string()))
        };
        let Some(game) = game else { continue };
        let item = Running { game: game.clone(), exe: name, front: pid.as_u32() == fg, started: p.start_time() };
        let better = match found.get(&game) {
            None => true,
            Some(prev) => item.front || (!prev.front && item.started < prev.started),
        };
        if better {
            found.insert(game, item);
        }
    }
    let mut v: Vec<_> = found.into_values().collect();
    v.sort_by(|a, b| b.front.cmp(&a.front).then(a.started.cmp(&b.started)));
    v
}

/// Категория Twitch по названию игры: поиск + выбор лучшего совпадения.
pub fn search_category(helix: &crate::twitch::Helix, game: &str) -> Result<Option<Value>, String> {
    let query = NAME_FIX.iter().find(|(k, _)| k.eq_ignore_ascii_case(game)).map(|(_, v)| v.to_string()).unwrap_or_else(|| game.to_string());
    let res = helix.get("/search/categories", &[("query", &query), ("first", "10")]).map_err(|e| e.to_string())?;
    let list = res["data"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        return Ok(None);
    }
    let (nq, lq) = (norm(&query), query.to_lowercase());
    // «World War Z» подходит к «World War Z: Aftermath», но не к «World War Zero»
    let word_prefix = |a: &str, b: &str| a.starts_with(b) && a[b.len()..].chars().next().map(|c| !c.is_alphanumeric()).unwrap_or(true);
    let name = |c: &Value| c["name"].as_str().unwrap_or("").to_string();
    let best = list.iter().find(|c| norm(&name(c)) == nq)
        .or_else(|| list.iter().find(|c| { let n = name(c).to_lowercase(); word_prefix(&n, &lq) || word_prefix(&lq, &n) }))
        .unwrap_or(&list[0]);
    Ok(Some(json!({"id": best["id"], "name": best["name"]})))
}

pub fn search_list(helix: &crate::twitch::Helix, query: &str) -> Result<Vec<Value>, String> {
    let res = helix.get("/search/categories", &[("query", query), ("first", "10")]).map_err(|e| e.to_string())?;
    Ok(res["data"].as_array().cloned().unwrap_or_default().iter().map(|c| json!({"id": c["id"], "name": c["name"]})).collect())
}

pub struct AutoCat {
    pub sys: Arc<Mutex<Option<sysinfo::System>>>,
    pub installed: Arc<Vec<(String, String)>>,
    pub running: Vec<Running>,
    /// игра, под которую уже выставлена категория: None — ещё не решали, Some(None) — «без игры»
    pub current: Option<Option<String>>,
    candidate: Option<Option<String>>,
    since: Instant,
    busy: bool,
    next_tick: Instant,
    rescan_at: Instant,
    pub own_id: String,
    pub search: String,
    pub search_for: Option<String>, // для какой игры выбираем ("" — когда игр нет)
    pub found: Vec<Value>,
    pub searching: bool,
}

impl Default for AutoCat {
    fn default() -> Self {
        AutoCat {
            sys: Arc::new(Mutex::new(None)),
            installed: Arc::new(vec![]),
            running: vec![],
            current: None,
            candidate: None,
            since: Instant::now(),
            busy: false,
            next_tick: Instant::now() + Duration::from_secs(3),
            rescan_at: Instant::now(),
            own_id: String::new(),
            search: String::new(),
            search_for: None,
            found: vec![],
            searching: false,
        }
    }
}

impl AutoCat {
    pub fn rescan_now(&mut self) {
        self.rescan_at = Instant::now();
        self.next_tick = Instant::now();
    }
}

fn dry() -> bool {
    std::env::var("STREAMCHAT_AUTOCAT_DRY").is_ok()
}

impl App {
    fn ac_cfg(&self) -> Value {
        self.cfg.lock().unwrap().get("autocat").clone()
    }

    /// Свой канал загружен — можно менять категорию.
    pub fn autocat_start(&mut self, broadcaster_id: &str) {
        let own = self.cfg.lock().unwrap().str("user_id");
        self.ac.own_id = if broadcaster_id == own { broadcaster_id.to_string() } else { String::new() };
        self.ac.current = None;
        self.ac.candidate = None;
        self.ac.next_tick = Instant::now() + Duration::from_secs(3);
    }

    pub fn autocat_tick(&mut self) {
        if self.ac.busy || Instant::now() < self.ac.next_tick {
            return;
        }
        let a = self.ac_cfg();
        // смотрим процессы только когда это нужно: функция включена или открыта её вкладка
        let panel = matches!(self.panel, crate::app::Panel::Settings(crate::app::Tab::Category));
        if !a["enabled"].as_bool().unwrap_or(false) && !panel {
            self.ac.next_tick = Instant::now() + POLL;
            return;
        }
        self.ac.busy = true;
        self.ac.next_tick = Instant::now() + if panel { Duration::from_secs(5) } else { POLL };
        let mapping: HashMap<String, String> = a["rules"].as_object().map(|m| m.iter()
            .map(|(k, v)| (k.to_lowercase(), v["game"].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
        let rescan = Instant::now() >= self.ac.rescan_at;
        let dirs: Vec<String> = a["extra_dirs"].as_array().cloned().unwrap_or_default().iter().filter_map(|d| d.as_str().map(String::from)).collect();
        let (sys, installed) = (self.ac.sys.clone(), self.ac.installed.clone());
        self.spawn(
            move || {
                let inst = if rescan { Arc::new(scan_installed(&dirs)) } else { installed };
                let mut g = sys.lock().unwrap();
                if g.is_none() {
                    *g = sysinfo::System::new().ok();
                }
                let games = g.as_mut().map(|s| detect_games(s, &inst, &mapping)).unwrap_or_default();
                (inst, games)
            },
            move |app, (inst, games)| {
                app.ac.busy = false;
                if rescan {
                    app.ac.rescan_at = Instant::now() + Duration::from_secs(600); // библиотеки игр — раз в 10 минут
                }
                app.ac.installed = inst;
                app.ac.running = games;
                app.autocat_decide();
            },
        );
    }

    fn autocat_decide(&mut self) {
        let a = self.ac_cfg();
        if !a["enabled"].as_bool().unwrap_or(false) || (self.ac.own_id.is_empty() && !dry()) {
            return;
        }
        // главная игра: на переднем плане; иначе запущенная раньше всех (список уже так отсортирован)
        let main = self.ac.running.first().map(|g| g.game.clone());
        if self.ac.candidate.as_ref() != Some(&main) {
            self.ac.candidate = Some(main);
            self.ac.since = Instant::now();
            return;
        }
        let need = if main.is_some() { a["delay_game"].as_f64().unwrap_or(20.0) } else { a["delay_none"].as_f64().unwrap_or(60.0) };
        if self.ac.since.elapsed().as_secs_f64() < need || self.ac.current.as_ref() == Some(&main) {
            return;
        }
        self.ac.current = Some(main.clone());
        self.autocat_apply(main);
    }

    /// Категория для игры без сети: своё правило -> запомненная -> «когда игр нет».
    pub fn autocat_known(&self, game: Option<&str>) -> Option<Value> {
        let a = self.ac_cfg();
        let Some(game) = game else {
            return Some(if a["fallback"]["id"].is_string() { a["fallback"].clone() } else { json!({"id": JUST_CHATTING.0, "name": JUST_CHATTING.1}) });
        };
        if let Some(r) = a["rules"].as_object().and_then(|m| m.iter().find(|(exe, r)| {
            let g = r["game"].as_str().filter(|g| !g.is_empty()).unwrap_or(exe);
            g == game && r["category"]["id"].is_string()
        })) {
            return Some(r.1["category"].clone());
        }
        a["learned"].get(game).filter(|c| c["id"].is_string()).cloned()
    }

    pub fn autocat_apply(&mut self, game: Option<String>) {
        let known = self.autocat_known(game.as_deref());
        let bid = self.ac.own_id.clone();
        let helix = self.helix.clone();
        let g2 = game.clone();
        if dry() {
            let what = known.as_ref().and_then(|c| c["name"].as_str().map(String::from)).unwrap_or_else(|| "(искали бы на Twitch)".into());
            let msg = format!("[проверка] Автокатегория поставила бы: {what} ({})", game.as_deref().map(|g| format!("запущена {g}")).unwrap_or("игр не запущено".into()));
            eprintln!("{msg}");
            return self.system(&msg, false);
        }
        self.spawn(
            move || -> Result<(Value, bool, bool), String> {
                let (cat, learned) = match known {
                    Some(c) => (c, false),
                    None => match search_category(&helix, g2.as_deref().unwrap_or(""))? {
                        Some(c) => (c, true),
                        None => return Err(format!("на Twitch не нашлась категория для «{}» — выберите её в ⚙ → Категория", g2.unwrap_or_default())),
                    },
                };
                let cur = helix.get("/channels", &[("broadcaster_id", &bid)]).map_err(|e| e.to_string())?;
                if cur["data"][0]["game_id"] == cat["id"] {
                    return Ok((cat, false, learned));
                }
                helix.request("PATCH", "/channels", &[("broadcaster_id", &bid)], Some(&json!({"game_id": cat["id"]})))
                    .map_err(|e| if e.status == 401 || e.status == 403 { "нет доступа к смене категории — выйдите и войдите в Twitch заново".to_string() } else { e.to_string() })?;
                Ok((cat, true, learned))
            },
            move |app, r| match r {
                Ok((cat, did, learned)) => {
                    if let (true, Some(g)) = (learned, &game) {
                        let mut a = app.ac_cfg(); // целиком: в названиях игр бывают точки (R.E.P.O.)
                        if !a["learned"].is_object() {
                            a["learned"] = json!({});
                        }
                        a["learned"][g.as_str()] = cat.clone();
                        app.cfg.lock().unwrap().set("autocat", a);
                    }
                    if did {
                        let why = game.as_deref().map(|g| format!("запущена {g}")).unwrap_or_else(|| "игр не запущено".into());
                        app.system(&format!("Категория на Twitch: {} ({why})", cat["name"].as_str().unwrap_or("")), false);
                        app.last_stats_now();
                    }
                }
                Err(e) => app.system(&format!("Автокатегория: {e}"), true),
            },
        );
    }

    /// Выбор категории вручную для игры (или для «игр нет»).
    pub fn autocat_set(&mut self, target: &str, cat: Value) {
        let mut a = self.ac_cfg();
        if target.is_empty() {
            a["fallback"] = cat;
        } else {
            if !a["learned"].is_object() {
                a["learned"] = json!({});
            }
            a["learned"][target] = cat;
        }
        self.cfg.lock().unwrap().set("autocat", a);
        // эта игра запущена прямо сейчас — сразу ставим новую категорию
        let now: Option<String> = if target.is_empty() { None } else { Some(target.to_string()) };
        if self.ac.current.as_ref() == Some(&now) && !self.ac.own_id.is_empty() {
            self.autocat_apply(now);
        }
    }

    pub fn autocat_forget(&mut self, game: &str) {
        let mut a = self.ac_cfg();
        if let Some(m) = a["learned"].as_object_mut() {
            m.remove(game);
        }
        self.cfg.lock().unwrap().set("autocat", a);
    }

    pub fn autocat_now(&mut self) {
        if self.ac.own_id.is_empty() && !dry() {
            return self.toast("Категорию можно менять только на своём канале (войдите в Twitch)");
        }
        let main = self.ac.running.first().map(|g| g.game.clone());
        self.ac.current = Some(main.clone());
        self.autocat_apply(main);
    }

    pub fn autocat_search(&mut self) {
        let q = self.ac.search.trim().to_string();
        if q.is_empty() || self.ac.searching {
            return;
        }
        self.ac.searching = true;
        let helix = self.helix.clone();
        self.spawn(move || search_list(&helix, &q), |app, r| {
            app.ac.searching = false;
            match r {
                Ok(v) => {
                    if v.is_empty() {
                        app.toast("Ничего не нашлось");
                    }
                    app.ac.found = v;
                }
                Err(e) => app.system(&format!("Поиск категории: {e}"), true),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn scan_and_detect() {
        let inst = super::scan_installed(&["C:\\Games".into(), "D:\\Games".into()]);
        println!("установлено игр: {}", inst.len());
        for (k, v) in inst.iter().take(15) {
            println!("  {v}  <- {k}");
        }
        let mut sys = sysinfo::System::new().unwrap();
        let t = std::time::Instant::now();
        let r = super::detect_games(&mut sys, &inst, &Default::default());
        println!("запущено: {r:?} за {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let _ = super::detect_games(&mut sys, &inst, &Default::default());
        println!("повторно за {:?}", t.elapsed());
    }
}

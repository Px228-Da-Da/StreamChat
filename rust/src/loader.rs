//! Загрузка картинок Twitch (значки, эмоуты, аватары).
//! CDN Twitch иногда отдаёт PNG с типом «binary/octet-stream» — стандартный загрузчик egui такие отбрасывает,
//! поэтому тип определяем сами по первым байтам файла.

use egui::load::{BytesLoadResult, BytesLoader, BytesPoll, LoadError};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
enum Entry {
    Pending,
    Ready(Arc<[u8]>, String),
    Failed(String),
}

#[derive(Default)]
pub struct TwitchImages {
    cache: Arc<Mutex<HashMap<String, Entry>>>,
}

const HOSTS: &[&str] = &["https://static-cdn.jtvnw.net/", "https://cdn.7tv.app/", "https://cdn.betterttv.net/", "https://cdn.frankerfacez.com/"];

fn sniff(b: &[u8]) -> &'static str {
    if b.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if b.starts_with(b"GIF8") {
        "image/gif"
    } else if b.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg"
    } else if b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/png"
    }
}

/// Одно соединение (keep-alive) на все картинки, а не новое TLS-рукопожатие на каждую.
fn http() -> &'static ureq::Agent {
    static A: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    A.get_or_init(crate::twitch::agent)
}

fn download(uri: &str) -> Result<Vec<u8>, String> {
    let mut r = http().get(uri).call().map_err(|e| e.to_string())?;
    if r.status().as_u16() >= 400 {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    r.body_mut().with_config().limit(20 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())
}

fn img_dir() -> &'static std::path::PathBuf {
    static D: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    D.get_or_init(|| {
        let d = crate::config::cache_dir("img");
        // чистим то, к чему не обращались больше 30 дней
        let d2 = d.clone();
        std::thread::spawn(move || {
            let old = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 86400);
            for e in std::fs::read_dir(&d2).into_iter().flatten().flatten() {
                if e.metadata().and_then(|m| m.modified()).map(|t| t < old).unwrap_or(false) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        });
        d
    })
}

fn disk_path(uri: &str) -> std::path::PathBuf {
    use sha2::Digest;
    let h = sha2::Sha256::digest(uri.as_bytes());
    img_dir().join(hex::encode(&h[..12]))
}

impl BytesLoader for TwitchImages {
    fn id(&self) -> &str {
        "streamchat::TwitchImages"
    }

    fn load(&self, ctx: &egui::Context, uri: &str) -> BytesLoadResult {
        if !HOSTS.iter().any(|h| uri.starts_with(h)) {
            return Err(LoadError::NotSupported);
        }
        let mut cache = self.cache.lock().unwrap();
        if let Some(e) = cache.get(uri).cloned() {
            return match e {
                Entry::Pending => Ok(BytesPoll::Pending { size: None }),
                Entry::Ready(bytes, mime) => Ok(BytesPoll::Ready { size: None, bytes: egui::load::Bytes::Shared(bytes), mime: Some(mime) }),
                Entry::Failed(err) => Err(LoadError::Loading(err)),
            };
        }
        cache.insert(uri.to_string(), Entry::Pending);
        drop(cache);
        let (uri, cache, ctx) = (uri.to_string(), self.cache.clone(), ctx.clone());
        std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            let file = disk_path(&uri);
            // с диска (скачано в прошлые разы) — мгновенно; иначе из сети и сохраняем
            let (res, from_disk) = match std::fs::read(&file) {
                Ok(b) if !b.is_empty() => (Ok(b), true),
                _ => (download(&uri), false),
            };
            if let (Ok(b), false) = (&res, from_disk) {
                let tmp = file.with_extension("tmp");
                if std::fs::write(&tmp, b).is_ok() {
                    let _ = std::fs::rename(&tmp, &file);
                }
            }
            let entry = match res {
                Ok(b) => {
                    let mime = sniff(&b).to_string();
                    Entry::Ready(Arc::from(b), mime)
                }
                Err(e) => Entry::Failed(e),
            };
            crate::tlog(&format!("img {:.0} ms {} {}", t0.elapsed().as_secs_f64() * 1000.0, if from_disk { "disk" } else { "net" }, &uri[uri.len().saturating_sub(40)..]));
            cache.lock().unwrap().insert(uri, entry);
            ctx.request_repaint();
        });
        Ok(BytesPoll::Pending { size: None })
    }

    fn forget(&self, uri: &str) {
        self.cache.lock().unwrap().remove(uri);
    }

    fn forget_all(&self) {
        self.cache.lock().unwrap().clear();
    }

    fn byte_size(&self) -> usize {
        self.cache.lock().unwrap().values().map(|e| if let Entry::Ready(b, _) = e { b.len() } else { 0 }).sum()
    }

    fn has_pending(&self) -> bool {
        self.cache.lock().unwrap().values().any(|e| matches!(e, Entry::Pending))
    }
}

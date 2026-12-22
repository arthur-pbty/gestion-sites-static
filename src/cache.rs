//! Fichiers texte des sites, gardés en mémoire prêts à partir : minifiés si l'option est
//! active, et compressés au maximum en arrière-plan. Les originaux ne sont jamais modifiés.
//!
//! La première demande d'un fichier n'attend pas cette compression : elle est compressée à la
//! volée. Une entrée ne sert plus dès que le fichier change (taille ou date).

use std::{
    collections::{HashMap, hash_map},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{body::Bytes, http::HeaderValue};
use tokio::{sync::Semaphore, task::spawn_blocking};

use crate::{
    compress,
    minify::{self, Kind},
    util,
};

/// Fichiers plus gros : envoyés depuis le disque.
const MAX_SOURCE: u64 = 8 * 1024 * 1024;
/// Au-delà, la compression la plus forte prendrait trop longtemps pour un gain minime.
const BEST_UP_TO: usize = 1024 * 1024;
/// Place comptée en plus du contenu de chaque fichier (chemin, dates…).
const OVERHEAD: usize = 512;

#[derive(Clone)]
pub struct Entry {
    pub raw: Bytes,
    /// Version Brotli, dès qu'elle est prête.
    pub br: Option<Bytes>,
    pub etag: String,
    pub modified: SystemTime,
    pub content_type: HeaderValue,
}

struct Slot {
    entry: Entry,
    minified: bool,
    len: u64,
    /// Rang du dernier envoi : le plus ancien part en premier quand la place manque.
    used: u64,
}

#[derive(Default)]
struct Inner {
    map: HashMap<PathBuf, Slot>,
    size: usize,
    clock: u64,
}

pub struct TextCache {
    inner: Mutex<Inner>,
    max: usize,
    /// Une compression à la fois : le service des pages passe avant.
    slot: Semaphore,
    /// Dossiers en cours de préparation, et l'option demandée entre-temps s'il faut recommencer.
    warming: Mutex<HashMap<PathBuf, Option<bool>>>,
}

fn content_type(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "geojson" => "application/geo+json",
        "svg" => "image/svg+xml",
        "txt" | "log" | "map" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "xml" => "text/xml",
        "vtt" => "text/vtt",
        "ics" => "text/calendar",
        "wasm" => "application/wasm",
        _ => return None,
    })
}

/// Ce fichier est-il d'un type que le cache prend en charge ?
pub fn handles(path: &Path) -> bool {
    content_type(path).is_some()
}

fn weight(e: &Entry) -> usize {
    e.raw.len() + e.br.as_ref().map_or(0, Bytes::len) + OVERHEAD
}

impl Inner {
    fn remove(&mut self, path: &Path) {
        if let Some(s) = self.map.remove(path) {
            self.size -= weight(&s.entry);
        }
    }

    fn trim(&mut self, max: usize) {
        while self.size > max {
            let oldest = self.map.iter().min_by_key(|(_, s)| s.used).map(|(p, _)| p.clone());
            let Some(p) = oldest else { return };
            self.remove(&p);
        }
    }
}

impl TextCache {
    pub fn new(max: usize) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::default(),
            max,
            slot: Semaphore::new(1),
            warming: Mutex::default(),
        })
    }

    /// Contenu à envoyer, ou `None` s'il faut servir le fichier depuis le disque.
    pub async fn get(self: &Arc<Self>, path: &Path, minify: bool) -> Option<Entry> {
        let (entry, fresh) = self.load(path, minify).await?;
        if fresh {
            let (me, path, etag) = (self.clone(), path.to_path_buf(), entry.etag.clone());
            let raw = entry.raw.clone();
            tokio::spawn(async move { me.pack(&path, &etag, raw).await });
        }
        Some(entry)
    }

    /// Entrée à jour, et si elle vient d'être lue (donc à compresser).
    async fn load(&self, path: &Path, minify: bool) -> Option<(Entry, bool)> {
        let kind = content_type(path)?;
        let meta = tokio::fs::metadata(path).await.ok()?;
        if !meta.is_file() || meta.len() > MAX_SOURCE {
            return None;
        }
        let (len, modified) = (meta.len(), meta.modified().ok()?);
        let minifier = Kind::of(path).filter(|_| minify);
        // Une version `.br` fournie avec le site reste prioritaire sur la nôtre.
        if minifier.is_none() && tokio::fs::try_exists(with_suffix(path, ".br")).await.is_ok_and(|b| b) {
            return None;
        }
        {
            let mut g = self.inner.lock().unwrap();
            g.clock += 1;
            let now = g.clock;
            let same = |s: &&mut Slot| {
                s.minified == minifier.is_some() && s.entry.modified == modified && s.len == len
            };
            if let Some(s) = g.map.get_mut(path).filter(same) {
                s.used = now;
                return Some((s.entry.clone(), false));
            }
        }
        let src = tokio::fs::read(path).await.ok()?;
        // Calcul dans un thread à part ; une éventuelle panique du minifieur reste isolée.
        let (raw, utf8) = spawn_blocking(move || {
            let utf8 = std::str::from_utf8(&src).is_ok();
            (minifier.and_then(|k| minify::minify(&src, k)).unwrap_or(src), utf8)
        })
        .await
        .ok()?;
        let nanos = modified.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let mode = if minifier.is_some() { "m" } else { "t" };
        let entry = Entry {
            // Empreinte « faible » : la même vaut pour la version compressée et la simple.
            etag: format!("W/\"{mode}{len:x}-{nanos:x}\""),
            // L'encodage n'est annoncé que s'il est sûr : une page latin-1 garde le sien.
            content_type: if utf8 && kind.starts_with("text/") {
                HeaderValue::from_str(&format!("{kind}; charset=utf-8")).unwrap()
            } else {
                HeaderValue::from_static(kind)
            },
            raw: raw.into(),
            br: None,
            modified,
        };
        let mut g = self.inner.lock().unwrap();
        g.remove(path);
        g.size += weight(&entry);
        let slot = Slot { entry: entry.clone(), minified: minifier.is_some(), len, used: g.clock };
        g.map.insert(path.to_path_buf(), slot);
        g.trim(self.max);
        Some((entry, true))
    }

    /// Ajoute la version compressée à une entrée, si elle est encore là quand vient son tour.
    async fn pack(&self, path: &Path, etag: &str, raw: Bytes) {
        let Ok(_turn) = self.slot.acquire().await else { return };
        let current = |g: &Inner| g.map.get(path).is_some_and(|s| s.entry.etag == etag);
        if !current(&self.inner.lock().unwrap()) {
            return;
        }
        let quality = if raw.len() > BEST_UP_TO { 9 } else { compress::BEST };
        let len = raw.len();
        let Ok(br) = spawn_blocking(move || compress::brotli(&raw, quality)).await else { return };
        let mut g = self.inner.lock().unwrap();
        if br.len() < len && current(&g) {
            g.size += br.len();
            g.map.get_mut(path).unwrap().entry.br = Some(br.into());
            g.trim(self.max);
        }
    }

    /// Prépare en arrière-plan tous les fichiers d'un dossier (ou un seul fichier), jusqu'aux
    /// trois quarts de la place : le reste est pour ce que les visiteurs demandent vraiment.
    pub fn warm(self: &Arc<Self>, dir: PathBuf, minify: bool) {
        match self.warming.lock().unwrap().entry(dir.clone()) {
            hash_map::Entry::Occupied(mut e) => {
                e.insert(Some(minify)); // déjà en cours : recommencera à la fin
                return;
            }
            hash_map::Entry::Vacant(e) => e.insert(None),
        };
        let (me, mut minify) = (self.clone(), minify);
        tokio::spawn(async move {
            loop {
                me.warm_once(&dir, minify).await;
                let mut w = me.warming.lock().unwrap();
                match w.get_mut(&dir).and_then(Option::take) {
                    Some(next) => minify = next,
                    None => {
                        w.remove(&dir);
                        return;
                    }
                }
            }
        });
    }

    async fn warm_once(&self, dir: &Path, minify: bool) {
        let d = dir.to_path_buf();
        let files = spawn_blocking(move || util::files(&d)).await.unwrap_or_default();
        for f in files.iter().filter(|f| handles(f)) {
            if self.inner.lock().unwrap().size >= self.max / 4 * 3 {
                return;
            }
            if let Some((e, true)) = self.load(f, minify).await {
                self.pack(f, &e.etag, e.raw).await;
            }
        }
    }

    /// Oublie tout un dossier (site renommé ou supprimé).
    pub fn forget(&self, dir: &Path) {
        let mut g = self.inner.lock().unwrap();
        let gone: Vec<_> = g.map.keys().filter(|p| p.starts_with(dir)).cloned().collect();
        for p in gone {
            g.remove(&p);
        }
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(suffix);
    p.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dossier de fichiers d'environ 10 000 octets chacun.
    fn folder(names: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for n in names {
            std::fs::write(dir.path().join(n), "abcdefghi\n".repeat(1000)).unwrap();
        }
        dir
    }

    fn kept(c: &TextCache) -> Vec<String> {
        let g = c.inner.lock().unwrap();
        assert!(g.size <= c.max);
        assert_eq!(g.size, g.map.values().map(|s| weight(&s.entry)).sum::<usize>());
        let mut names: Vec<_> =
            g.map.keys().map(|p| p.file_name().unwrap().to_str().unwrap().to_string()).collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn cache_borne() {
        let dir = folder(&["a.txt", "b.txt", "c.txt"]);
        let cache = TextCache::new(25_000); // de la place pour deux fichiers
        for n in ["a.txt", "b.txt", "a.txt", "c.txt"] {
            cache.get(&dir.path().join(n), true).await.unwrap();
        }
        assert_eq!(kept(&cache), ["a.txt", "c.txt"], "le moins récemment servi doit partir");
        cache.forget(dir.path());
        assert!(kept(&cache).is_empty());
    }

    #[tokio::test]
    async fn preparation_d_un_dossier() {
        let dir = folder(&["1.txt", "2.txt", "3.txt", "4.txt", "5.txt", "6.txt", "7.txt", "8.txt", ".env.txt", "x.png"]);
        let cache = TextCache::new(60_000);
        cache.warm(dir.path().to_path_buf(), true);
        cache.warm(dir.path().to_path_buf(), true); // sans effet double
        while !cache.warming.lock().unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let names = kept(&cache);
        assert_eq!(names.len(), 5, "arrêt aux trois quarts : {names:?}");
        assert!(names.iter().all(|n| n.len() == 5), "fichier caché ou image préparés : {names:?}");
        assert!(cache.inner.lock().unwrap().map.values().all(|s| s.entry.br.is_some()));
    }
}

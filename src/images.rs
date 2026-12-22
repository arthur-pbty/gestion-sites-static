//! Optimisation automatique des images : une version WebP de chaque PNG/JPEG est générée
//! en arrière-plan et servie aux navigateurs qui l'acceptent (en-tête `Accept`).
//! Les fichiers d'origine et leurs noms ne changent pas : le HTML/CSS n'a pas à être modifié.
//! Les versions WebP sont rangées à part, dans `data/cache/images/<site>/<chemin>.webp`.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use tokio::sync::Semaphore;

use crate::util;

/// Qualité WebP (0-100) : très bon compromis visuel / poids.
const QUALITY: f32 = 82.0;
/// Images plus grandes ignorées (mémoire).
const MAX_PIXELS: u64 = 40_000_000;
const MAX_SOURCE: u64 = 30 * 1024 * 1024;

pub struct Images {
    root: PathBuf,
    in_flight: Mutex<HashSet<PathBuf>>,
    slots: Arc<Semaphore>,
}

pub fn is_convertible(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg"))
}

impl Images {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            root: data_dir.join("cache").join("images"),
            in_flight: Mutex::new(HashSet::new()),
            // Encodage limité à la moitié des cœurs pour ne pas pénaliser le service des pages.
            slots: Arc::new(Semaphore::new(
                (std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(2)
                    / 2)
                .max(1),
            )),
        }
    }

    fn variant_path(&self, site: &str, rel: &Path) -> PathBuf {
        let mut p = self.root.join(site).join(rel).into_os_string();
        p.push(".webp");
        PathBuf::from(p)
    }

    /// Chemin de la version WebP si elle existe et est à jour. Sinon, lance sa génération
    /// en arrière-plan et renvoie `None` (l'original est servi en attendant).
    pub async fn variant(
        self: &Arc<Self>,
        site: &str,
        rel: &Path,
        source: &Path,
    ) -> Option<PathBuf> {
        let src_meta = tokio::fs::metadata(source).await.ok()?;
        let v = self.variant_path(site, rel);
        match tokio::fs::metadata(&v).await {
            // Même date que l'original : après un renommage ou une restauration, une image plus
            // ancienne peut prendre la place d'une autre.
            Ok(m) if m.modified().ok()? == src_meta.modified().ok()? => {
                // Fichier vide = conversion inutile (WebP pas plus léger) : on garde l'original.
                return (m.len() > 0).then_some(v);
            }
            _ => {}
        }
        self.schedule(source.to_path_buf(), v);
        None
    }

    /// Génère la version WebP en tâche de fond (appelé aussi juste après un import).
    pub fn schedule(self: &Arc<Self>, source: PathBuf, dest: PathBuf) {
        if !self.in_flight.lock().unwrap().insert(dest.clone()) {
            return; // déjà en cours
        }
        let me = self.clone();
        tokio::spawn(async move {
            let Ok(_permit) = me.slots.clone().acquire_owned().await else {
                return;
            };
            let (s, d) = (source.clone(), dest.clone());
            let res = tokio::task::spawn_blocking(move || convert(&s, &d)).await;
            if let Ok(Err(e)) = res {
                tracing::warn!("optimisation de {} impossible : {e}", source.display());
                // Image illisible : inutile de réessayer tant qu'elle n'a pas changé.
                if let Ok(t) = std::fs::metadata(&source).and_then(|m| m.modified()) {
                    let _ = write_atomic(&dest, &[], t);
                }
            }
            me.in_flight.lock().unwrap().remove(&dest);
        });
    }

    /// Pré-génère les variantes de toutes les images d'un dossier, ou d'une seule image.
    pub fn schedule_dir(self: &Arc<Self>, site: String, site_root: PathBuf, dir: PathBuf) {
        let me = self.clone();
        tokio::spawn(async move {
            let found = tokio::task::spawn_blocking(move || util::files(&dir))
                .await
                .unwrap_or_default();
            for src in found.iter().filter(|p| is_convertible(p)) {
                if let Ok(rel) = src.strip_prefix(&site_root) {
                    // `variant` planifie la conversion si nécessaire.
                    let _ = me.variant(&site, rel, src).await;
                }
            }
        });
    }

    pub async fn remove_site(&self, site: &str) {
        let _ = tokio::fs::remove_dir_all(self.root.join(site)).await;
    }

    pub async fn rename_site(&self, from: &str, to: &str) {
        let _ = tokio::fs::rename(self.root.join(from), self.root.join(to)).await;
    }
}

fn convert(source: &Path, dest: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(source).map_err(|e| e.to_string())?;
    let modified = meta.modified().map_err(|e| e.to_string())?;
    // Version vide = « pas de version WebP pour cette image ».
    let none = || write_atomic(dest, &[], modified);
    if meta.len() > MAX_SOURCE {
        return none();
    }
    let reader = image::ImageReader::open(source)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let (w, h) = reader.into_dimensions().map_err(|e| e.to_string())?;
    if u64::from(w) * u64::from(h) > MAX_PIXELS || w == 0 || h == 0 || w > 16383 || h > 16383 {
        return none();
    }
    let img = image::ImageReader::open(source)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    let encoded: Vec<u8> = if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        webp::Encoder::from_rgba(&rgba, w, h)
            .encode(QUALITY)
            .to_vec()
    } else {
        let rgb = img.to_rgb8();
        webp::Encoder::from_rgb(&rgb, w, h).encode(QUALITY).to_vec()
    };
    // Gain d'au moins 10 % exigé, sinon l'original est conservé.
    if encoded.is_empty() || encoded.len() as u64 > meta.len() * 9 / 10 {
        return none();
    }
    write_atomic(dest, &encoded, modified)
}

/// Écrit la variante avec la date de l'original, qui prouve ensuite qu'elle lui correspond.
fn write_atomic(dest: &Path, data: &[u8], modified: SystemTime) -> Result<(), String> {
    if let Some(p) = dest.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    let f = std::fs::File::options().write(true).open(&tmp).map_err(|e| e.to_string())?;
    f.set_modified(modified).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dest).map_err(|e| e.to_string())
}

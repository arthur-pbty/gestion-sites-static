//! Registre des sites (persisté dans `data/sites.json`) et API de gestion.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json,
    extract::{Path as AxPath, State as AxState},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    State,
    auth::Admin,
    util::{ApiError, ApiResult, safe_rel},
};

#[derive(Clone, Serialize, Deserialize)]
pub struct SiteMeta {
    /// Fichier servi à `/nom/`, relatif à la racine du site.
    pub index: String,
    #[serde(default)]
    pub created: u64,
    /// Minifier HTML/CSS/JS envoyés aux visiteurs.
    #[serde(default = "yes")]
    pub minify: bool,
    /// Servir une version WebP optimisée des images PNG/JPEG.
    #[serde(default = "yes")]
    pub images: bool,
}

fn yes() -> bool {
    true
}

pub struct Sites {
    map: RwLock<BTreeMap<String, Arc<SiteMeta>>>,
    /// Sérialise les écritures de `sites.json`.
    persist_lock: tokio::sync::Mutex<()>,
    file: PathBuf,
    root: PathBuf,
}

/// Noms réservés : `en` est la version anglaise de la connexion et des pages légales (/en/…).
pub const RESERVED: [&str; 1] = ["en"];

pub fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    !RESERVED.contains(&name)
        && !b.is_empty()
        && b.len() <= 63
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-' || *c == b'_')
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn valid_index(index: &str) -> Option<String> {
    let p = safe_rel(index)?;
    let s = p.to_str()?.replace('\\', "/");
    (!s.is_empty()).then_some(s)
}

impl Sites {
    pub fn load(data_dir: &Path, sites_dir: &Path) -> Result<Self, String> {
        let file = data_dir.join("sites.json");
        let mut map: BTreeMap<String, Arc<SiteMeta>> = match std::fs::read_to_string(&file) {
            Ok(s) => {
                let m: BTreeMap<String, SiteMeta> =
                    serde_json::from_str(&s).map_err(|e| e.to_string())?;
                m.into_iter().map(|(k, v)| (k, Arc::new(v))).collect()
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.to_string()),
        };
        // Retire les sites dont le dossier n'existe plus, ajoute les dossiers non référencés.
        map.retain(|k, _| valid_name(k) && sites_dir.join(k).is_dir());
        if let Ok(rd) = std::fs::read_dir(sites_dir) {
            for e in rd.flatten() {
                if let Some(n) = e.file_name().to_str() {
                    if valid_name(n) && e.path().is_dir() && !map.contains_key(n) {
                        map.insert(
                            n.into(),
                            Arc::new(SiteMeta {
                                index: "index.html".into(),
                                created: now(),
                                minify: true,
                                images: true,
                            }),
                        );
                    }
                }
            }
        }
        let s = Self {
            map: RwLock::new(map),
            persist_lock: tokio::sync::Mutex::new(()),
            file,
            root: sites_dir.to_path_buf(),
        };
        s.write_file_sync().map_err(|e| e.to_string())?;
        Ok(s)
    }

    pub fn get(&self, name: &str) -> Option<Arc<SiteMeta>> {
        self.map.read().unwrap().get(name).cloned()
    }

    pub fn dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn snapshot(&self) -> String {
        let m = self.map.read().unwrap();
        let plain: BTreeMap<&String, &SiteMeta> = m.iter().map(|(k, v)| (k, v.as_ref())).collect();
        serde_json::to_string_pretty(&plain).unwrap()
    }

    fn write_file_sync(&self) -> std::io::Result<()> {
        let tmp = self.file.with_extension("json.tmp");
        std::fs::write(&tmp, self.snapshot())?;
        std::fs::rename(tmp, &self.file)
    }

    async fn persist(&self) -> ApiResult<()> {
        let _g = self.persist_lock.lock().await;
        let tmp = self.file.with_extension("json.tmp");
        tokio::fs::write(&tmp, self.snapshot()).await?;
        tokio::fs::rename(tmp, &self.file).await?;
        Ok(())
    }

    /// Vérifie qu'un site existe et renvoie son dossier.
    pub fn require(&self, name: &str) -> ApiResult<PathBuf> {
        if valid_name(name) && self.get(name).is_some() {
            Ok(self.dir(name))
        } else {
            Err(ApiError::not_found("Site introuvable"))
        }
    }
}

/// Prépare en arrière-plan ce que recevront les visiteurs (textes compressés, images WebP),
/// pour un fichier ou un dossier qui vient de changer.
pub fn refresh(st: &State, name: &str, changed: &Path) {
    let Some(meta) = st.sites.get(name) else { return };
    st.texts.warm(changed.to_path_buf(), meta.minify);
    if meta.images {
        st.images.schedule_dir(name.to_string(), st.sites.dir(name), changed.to_path_buf());
    }
}

/// Même préparation pour tous les sites, au démarrage.
pub fn refresh_all(st: &State) {
    let names: Vec<String> = st.sites.map.read().unwrap().keys().cloned().collect();
    for n in names {
        refresh(st, &n, &st.sites.dir(&n));
    }
}

fn site_json(name: &str, m: &SiteMeta) -> Value {
    json!({ "name": name, "index": m.index, "created": m.created, "minify": m.minify, "images": m.images })
}

pub async fn list(AxState(st): AxState<State>, _a: Admin) -> Json<Value> {
    let m = st.sites.map.read().unwrap();
    Json(Value::Array(
        m.iter().map(|(k, v)| site_json(k, v)).collect(),
    ))
}

#[derive(Deserialize)]
pub struct CreateBody {
    name: String,
    index: Option<String>,
}

pub async fn create(
    AxState(st): AxState<State>,
    _a: Admin,
    Json(b): Json<CreateBody>,
) -> ApiResult<Json<Value>> {
    let name = b.name.trim().to_ascii_lowercase();
    if !valid_name(&name) {
        return Err(ApiError::bad(
            "Nom invalide : lettres minuscules, chiffres, « - » et « _ » uniquement (63 max.)",
        ));
    }
    let index = match b.index.as_deref().map(str::trim) {
        None | Some("") => "index.html".to_string(),
        Some(i) => valid_index(i).ok_or_else(|| ApiError::bad("Fichier par défaut invalide"))?,
    };
    let meta = SiteMeta {
        index,
        created: now(),
        minify: true,
        images: true,
    };
    {
        let mut m = st.sites.map.write().unwrap();
        if m.contains_key(&name) {
            return Err(ApiError::bad("Un site porte déjà ce nom"));
        }
        m.insert(name.clone(), Arc::new(meta.clone()));
    }
    if let Err(e) = tokio::fs::create_dir_all(st.sites.dir(&name)).await {
        st.sites.map.write().unwrap().remove(&name);
        return Err(e.into());
    }
    st.sites.persist().await?;
    tracing::info!("site créé : {name}");
    Ok(Json(site_json(&name, &meta)))
}

#[derive(Deserialize)]
pub struct UpdateBody {
    index: Option<String>,
    minify: Option<bool>,
    images: Option<bool>,
}

pub async fn update(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Json(b): Json<UpdateBody>,
) -> ApiResult<Json<Value>> {
    st.sites.require(&name)?;
    let index = match &b.index {
        Some(i) => {
            Some(valid_index(i).ok_or_else(|| ApiError::bad("Fichier par défaut invalide"))?)
        }
        None => None,
    };
    let meta = {
        let mut m = st.sites.map.write().unwrap();
        let entry = m
            .get_mut(&name)
            .ok_or_else(|| ApiError::not_found("Site introuvable"))?;
        let meta = SiteMeta {
            index: index.unwrap_or_else(|| entry.index.clone()),
            created: entry.created,
            minify: b.minify.unwrap_or(entry.minify),
            images: b.images.unwrap_or(entry.images),
        };
        *entry = Arc::new(meta.clone());
        meta
    };
    st.sites.persist().await?;
    refresh(&st, &name, &st.sites.dir(&name));
    Ok(Json(site_json(&name, &meta)))
}

#[derive(Deserialize)]
pub struct RenameBody {
    to: String,
}

pub async fn rename(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Json(b): Json<RenameBody>,
) -> ApiResult<Json<Value>> {
    st.sites.require(&name)?;
    let to = b.to.trim().to_ascii_lowercase();
    if !valid_name(&to) {
        return Err(ApiError::bad(
            "Nom invalide : lettres minuscules, chiffres, « - » et « _ » uniquement (63 max.)",
        ));
    }
    if to == name {
        return Err(ApiError::bad("Le nom est identique"));
    }
    let meta = {
        // Verrou d'écriture tenu pendant le renommage : aucune requête ne voit d'état incohérent.
        let mut m = st.sites.map.write().unwrap();
        if m.contains_key(&to) || st.sites.dir(&to).exists() {
            return Err(ApiError::bad("Un site porte déjà ce nom"));
        }
        std::fs::rename(st.sites.dir(&name), st.sites.dir(&to))?;
        let meta = m
            .remove(&name)
            .ok_or_else(|| ApiError::not_found("Site introuvable"))?;
        m.insert(to.clone(), meta.clone());
        meta
    };
    st.texts.forget(&st.sites.dir(&name));
    st.stats.rename(&name, &to);
    st.images.rename_site(&name, &to).await;
    st.drafts.remove_site(&name);
    st.sites.persist().await?;
    refresh(&st, &to, &st.sites.dir(&to));
    tracing::info!("site renommé : {name} → {to}");
    Ok(Json(site_json(&to, &meta)))
}

pub async fn remove(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
) -> ApiResult<Json<Value>> {
    let dir = st.sites.require(&name)?;
    st.sites.map.write().unwrap().remove(&name);
    st.sites.persist().await?;
    // Renommage atomique puis suppression : le site disparaît immédiatement.
    let trash = st.cfg.tmp_dir.join(format!("del-{name}-{}", now()));
    match tokio::fs::rename(&dir, &trash).await {
        Ok(()) => {
            tokio::spawn(async move {
                let _ = tokio::fs::remove_dir_all(trash).await;
            });
        }
        Err(_) => tokio::fs::remove_dir_all(&dir).await?,
    }
    st.texts.forget(&dir);
    st.stats.remove(&name);
    st.images.remove_site(&name).await;
    st.drafts.remove_site(&name);
    tracing::info!("site supprimé : {name}");
    Ok(Json(json!({ "ok": true })))
}

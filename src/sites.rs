//! Registre des sites (persisté dans `data/sites.json`) et API de gestion.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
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
    trash::{Item, Kind},
    util::{ApiError, ApiResult, exclusive, now, safe_rel},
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

/// Nom demandé pour un site, ou l'explication de ce qui ne va pas.
fn site_name(input: &str) -> ApiResult<String> {
    let name = input.trim().to_ascii_lowercase();
    if valid_name(&name) {
        Ok(name)
    } else if RESERVED.contains(&name.as_str()) {
        Err(ApiError::bad(format!("Le nom « {name} » est réservé à l'outil")))
    } else {
        Err(ApiError::bad(
            "Nom invalide : lettres minuscules, chiffres, « - » et « _ » uniquement (63 max.)",
        ))
    }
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
            file,
            root: sites_dir.to_path_buf(),
        };
        s.save().map_err(|e| e.to_string())?;
        Ok(s)
    }

    pub fn get(&self, name: &str) -> Option<Arc<SiteMeta>> {
        self.map.read().unwrap().get(name).cloned()
    }

    /// Tous les sites, par ordre alphabétique.
    pub fn all(&self) -> Vec<(String, Arc<SiteMeta>)> {
        self.map.read().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    pub fn dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn snapshot(&self) -> String {
        let m = self.map.read().unwrap();
        let plain: BTreeMap<&String, &SiteMeta> = m.iter().map(|(k, v)| (k, v.as_ref())).collect();
        serde_json::to_string_pretty(&plain).unwrap()
    }

    /// Enregistre `sites.json` (toujours pendant une modification exclusive).
    fn save(&self) -> std::io::Result<()> {
        let tmp = self.file.with_extension("json.tmp");
        std::fs::write(&tmp, self.snapshot())?;
        std::fs::rename(tmp, &self.file)
    }

    /// Ce nom est-il déjà pris, par un site ou par un dossier ?
    fn taken(&self, name: &str) -> bool {
        self.get(name).is_some() || self.dir(name).exists()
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

fn taken(name: &str) -> ApiError {
    ApiError::conflict(format!("Un site s'appelle déjà « {name} »"))
}

/// Nom d'un nouveau site, s'il est valable et libre.
pub fn free_name(st: &State, input: &str) -> ApiResult<String> {
    let name = site_name(input)?;
    if st.sites.taken(&name) { Err(taken(&name)) } else { Ok(name) }
}

/// Ajoute un site vide (toujours pendant une modification exclusive).
pub fn add(st: &State, name: &str, index: String) -> ApiResult<SiteMeta> {
    std::fs::create_dir_all(st.sites.dir(name))?;
    let meta = SiteMeta { index, created: now(), minify: true, images: true };
    st.sites.map.write().unwrap().insert(name.to_string(), Arc::new(meta.clone()));
    st.sites.save()?;
    tracing::info!("site créé : {name}");
    Ok(meta)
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
    for (name, _) in st.sites.all() {
        refresh(st, &name, &st.sites.dir(&name));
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
    let index = match b.index.as_deref().map(str::trim) {
        None | Some("") => "index.html".to_string(),
        Some(i) => valid_index(i).ok_or_else(|| ApiError::bad("Fichier par défaut invalide"))?,
    };
    exclusive(&st, move |st| {
        let name = free_name(st, &b.name)?;
        let meta = add(st, &name, index)?;
        Ok(Json(site_json(&name, &meta)))
    })
    .await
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
    let index = match &b.index {
        Some(i) => Some(valid_index(i).ok_or_else(|| ApiError::bad("Fichier par défaut invalide"))?),
        None => None,
    };
    exclusive(&st, move |st| {
        st.sites.require(&name)?;
        let meta = {
            let mut m = st.sites.map.write().unwrap();
            let entry = m.get_mut(&name).ok_or_else(|| ApiError::not_found("Site introuvable"))?;
            let meta = SiteMeta {
                index: index.unwrap_or_else(|| entry.index.clone()),
                created: entry.created,
                minify: b.minify.unwrap_or(entry.minify),
                images: b.images.unwrap_or(entry.images),
            };
            *entry = Arc::new(meta.clone());
            meta
        };
        st.sites.save()?;
        refresh(st, &name, &st.sites.dir(&name));
        Ok(Json(site_json(&name, &meta)))
    })
    .await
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
    exclusive(&st, move |st| {
        let dir = st.sites.require(&name)?;
        let to = site_name(&b.to)?;
        if to == name {
            return Err(ApiError::bad("Le nom est identique"));
        }
        if st.sites.taken(&to) {
            return Err(taken(&to));
        }
        let meta = {
            // Verrou tenu pendant le renommage : aucune visite ne voit d'état intermédiaire.
            let mut m = st.sites.map.write().unwrap();
            std::fs::rename(&dir, st.sites.dir(&to))?;
            let meta = m.remove(&name).ok_or_else(|| ApiError::not_found("Site introuvable"))?;
            m.insert(to.clone(), meta.clone());
            meta
        };
        st.sites.save()?;
        st.texts.forget(&dir);
        st.stats.rename(&name, &to);
        st.images.rename_site(&name, &to);
        st.drafts.remove_site(&name);
        st.trash.rename_site(&name, &to, meta.created)?;
        refresh(st, &to, &st.sites.dir(&to));
        tracing::info!("site renommé : {name} → {to}");
        Ok(Json(site_json(&to, &meta)))
    })
    .await
}

/// Le site part à la corbeille avec ses réglages et ses statistiques.
pub async fn remove(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
) -> ApiResult<Json<Value>> {
    exclusive(&st, move |st| {
        let dir = st.sites.require(&name)?;
        let meta = st.sites.get(&name).ok_or_else(|| ApiError::not_found("Site introuvable"))?;
        let about = json!({ "meta": &*meta, "stats": st.stats.export(&name) });
        let mut kept = st.trash.open(Kind::Site, &name, meta.created, "");
        {
            let mut m = st.sites.map.write().unwrap();
            if dir.exists() {
                kept.discard_site(&dir, &about)?;
            }
            m.remove(&name);
        }
        st.sites.save()?;
        st.texts.forget(&dir);
        st.stats.remove(&name);
        st.images.remove_site(&name);
        st.drafts.remove_site(&name);
        tracing::info!("site mis à la corbeille : {name}");
        Ok(Json(json!({ "ok": true, "trash": kept.finish() })))
    })
    .await
}

/// Remet en ligne un site de la corbeille, sous son nom ou un autre ; renvoie ce nom.
pub fn restore(st: &State, id: &str, item: &Item, to: Option<String>) -> ApiResult<String> {
    let name = site_name(to.as_deref().unwrap_or(&item.site))?;
    if st.sites.taken(&name) {
        return Err(taken(&name));
    }
    let about = st.trash.about(id);
    let meta = serde_json::from_value(about["meta"].clone()).unwrap_or(SiteMeta {
        index: "index.html".into(),
        created: item.created,
        minify: true,
        images: true,
    });
    // Le dossier en dernier : après un arrêt brutal, le site est encore entier dans la corbeille.
    st.stats.import(&name, about["stats"].clone());
    st.stats.flush();
    st.sites.map.write().unwrap().insert(name.clone(), Arc::new(meta));
    let dir = st.sites.dir(&name);
    if let Err(e) = st.sites.save().and_then(|()| st.trash.restore_site(id, &dir)) {
        st.sites.map.write().unwrap().remove(&name);
        st.stats.remove(&name);
        let _ = st.sites.save();
        return Err(e.into());
    }
    st.trash.delete(id)?;
    st.trash.rename_site(&item.site, &name, item.created)?;
    refresh(st, &name, &dir);
    tracing::info!("site restauré : {name}");
    Ok(name)
}

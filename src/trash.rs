//! Corbeille : tout ce qui est supprimé ou remplacé y reste 30 jours.
//!
//! Une entrée par action : `data/trash/<id>/item.json` (quoi, quel site, quand) et
//! `data/trash/<id>/files/…` (les fichiers, rangés comme dans le site). Un site supprimé y
//! ajoute `site.json` : ses réglages et ses statistiques.
//!
//! L'ancienne version d'un fichier est d'abord liée ici (lien physique : instantané et sans
//! copie), puis la nouvelle prend sa place par renommage. À aucun moment un fichier ne manque,
//! ni pour les visiteurs, ni pour la corbeille.

use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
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
    sites,
    util::{ApiError, ApiResult, exclusive, no_symlink, now},
};

pub const KEEP_DAYS: u64 = 30;
const DAY: u64 = 86_400;

/// Ce qui a rempli l'entrée.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Site entier supprimé.
    Site,
    /// Fichier ou dossier supprimé.
    Delete,
    /// Fichiers remplacés par un import.
    Replace,
    /// Version précédente d'un fichier enregistré dans l'éditeur.
    Edit,
    /// Versions remplacées par une restauration.
    Restore,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Item {
    pub kind: Kind,
    pub site: String,
    /// Date de création du site : distingue deux sites qui ont porté le même nom.
    pub created: u64,
    /// Fichier ou dossier concerné, relatif au site (vide : le site entier ou sa racine).
    pub path: String,
    pub at: u64,
    // Mesuré sur le disque, jamais enregistré.
    #[serde(skip)]
    dir: bool,
    #[serde(skip)]
    files: usize,
    #[serde(skip)]
    bytes: u64,
    /// Quelques noms, pour reconnaître l'entrée.
    #[serde(skip)]
    names: Vec<String>,
}

impl Item {
    fn expires(&self) -> u64 {
        self.at + KEEP_DAYS * DAY
    }

    fn measure(&mut self, files: &Path) {
        (self.files, self.bytes, self.names) = (0, 0, Vec::new());
        self.dir = files.join(&self.path).is_dir();
        for (rel, t) in tree(files).into_iter().filter(|(_, t)| !t.is_dir()) {
            self.files += 1;
            if t.is_file() {
                self.bytes += fs::metadata(files.join(&rel)).map_or(0, |m| m.len());
            }
            if self.names.len() < 3 {
                self.names.push(rel.to_string_lossy().into_owned());
            }
        }
    }
}

pub struct Trash {
    root: PathBuf,
    items: Mutex<BTreeMap<String, Item>>,
    /// Milliseconde du dernier identifiant : les entrées se rangent toujours dans l'ordre.
    last: Mutex<u64>,
}

/// Contenu d'un dossier, chaque dossier avant ce qu'il contient, liens symboliques compris.
fn tree(root: &Path) -> Vec<(PathBuf, fs::FileType)> {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(root.join(&d)).into_iter().flatten().flatten() {
            let Ok(t) = e.file_type() else { continue };
            let rel = d.join(e.file_name());
            if t.is_dir() {
                stack.push(rel.clone());
            }
            out.push((rel, t));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Entrée sans rien à restaurer : action interrompue avant d'avoir déplacé quoi que ce soit.
/// Pour un site, la présence du dossier suffit : un site peut être vide.
fn nothing_kept(kind: Kind, files: &Path) -> bool {
    match kind {
        Kind::Site => !files.exists(),
        _ => fs::read_dir(files).map_or(true, |mut d| d.next().is_none()),
    }
}

fn valid_id(id: &str) -> bool {
    id.split_once('-').is_some_and(|(ms, r)| {
        ms.len() == 13
            && ms.bytes().all(|b| b.is_ascii_digit())
            && r.len() == 6
            && r.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

fn same_content(a: &Path, b: &Path) -> io::Result<bool> {
    use io::Read;
    if fs::metadata(a)?.len() != fs::metadata(b)?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (fs::File::open(a)?, fs::File::open(b)?);
    let (mut x, mut y) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

fn clash(rel: &Path, dir: bool) -> ApiError {
    let what = if dir { "Un dossier" } else { "Un fichier" };
    ApiError::conflict(format!("{what} porte déjà le nom « {} ». Renommez-le d'abord.", rel.display()))
}

/// Vérifie avant de toucher à quoi que ce soit que tout pourra être mis en place, `true`
/// désignant un dossier : ni dossier à la place d'un fichier, ni l'inverse, ni lien symbolique.
pub fn check<'a>(root: &Path, items: impl Iterator<Item = (&'a Path, bool)>) -> ApiResult<()> {
    let items: Vec<_> = items.collect();
    let files: HashSet<&Path> = items.iter().filter(|(_, dir)| !dir).map(|(p, _)| *p).collect();
    let mut seen = HashSet::new();
    for (rel, dir) in items {
        for p in rel.ancestors().take_while(|p| !p.as_os_str().is_empty()) {
            let want_dir = dir || p != rel;
            if !seen.insert((p, want_dir)) {
                break; // ce dossier et ceux au-dessus sont déjà vérifiés
            }
            if want_dir && files.contains(p) {
                return Err(clash(p, false));
            }
            if let Ok(m) = fs::symlink_metadata(root.join(p)) {
                if m.is_symlink() {
                    return Err(ApiError::bad("Lien symbolique refusé"));
                }
                if m.is_dir() != want_dir {
                    return Err(clash(p, m.is_dir()));
                }
            }
        }
    }
    Ok(())
}

/// Garde une version sous un second nom. Copie seulement si le disque refuse les liens.
fn keep_copy(from: &Path, to: &Path) -> io::Result<()> {
    if fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    fs::copy(from, to)?;
    fs::File::options().write(true).open(to)?.set_modified(fs::metadata(from)?.modified()?)
}

impl Trash {
    /// Relit la corbeille au démarrage et retire les restes d'une action interrompue.
    pub fn load(data_dir: &Path) -> io::Result<Self> {
        let root = data_dir.join("trash");
        fs::create_dir_all(&root)?;
        let me = Self { root, items: Mutex::default(), last: Mutex::default() };
        for e in fs::read_dir(&me.root)?.flatten() {
            let id = e.file_name().to_string_lossy().into_owned();
            if !valid_id(&id) {
                continue;
            }
            match me.read_json::<Item>(&id, "item.json") {
                Ok(i) if nothing_kept(i.kind, &me.files(&id)) => fs::remove_dir_all(e.path())?,
                Ok(mut item) => {
                    item.measure(&me.files(&id));
                    me.items.lock().unwrap().insert(id, item);
                }
                Err(e) => tracing::warn!("corbeille : entrée {id} illisible, laissée en place ({e})"),
            }
        }
        Ok(me)
    }

    fn new_id(&self) -> String {
        let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis() as u64);
        let mut last = self.last.lock().unwrap();
        *last = now.max(*last + 1);
        let mut r = [0u8; 3];
        rand::fill(&mut r[..]);
        format!("{:013}-{:02x}{:02x}{:02x}", *last, r[0], r[1], r[2])
    }

    fn files(&self, id: &str) -> PathBuf {
        self.root.join(id).join("files")
    }

    fn read_json<T: serde::de::DeserializeOwned>(&self, id: &str, name: &str) -> io::Result<T> {
        Ok(serde_json::from_slice(&fs::read(self.root.join(id).join(name))?)?)
    }

    fn write_json(&self, id: &str, name: &str, v: &impl Serialize) -> io::Result<()> {
        let tmp = self.root.join(id).join("ecriture.tmp");
        fs::write(&tmp, serde_json::to_vec(v)?)?;
        fs::rename(tmp, self.root.join(id).join(name))
    }

    /// Commence une action. Rien n'est créé tant qu'il n'y a rien à garder.
    pub fn open(&self, kind: Kind, site: &str, created: u64, path: &str) -> Batch<'_> {
        let item = Item {
            kind,
            site: site.into(),
            created,
            path: path.into(),
            at: now(),
            dir: false,
            files: 0,
            bytes: 0,
            names: Vec::new(),
        };
        Batch { trash: self, id: self.new_id(), item, started: false, fresh: HashSet::new() }
    }

    /// Reprend l'entrée d'un import envoyé en plusieurs fois.
    pub fn resume(&self, id: &str, site: &str) -> Option<Batch<'_>> {
        let item = self.get(id).filter(|i| i.site == site && i.kind == Kind::Replace)?;
        Some(Batch { trash: self, id: id.into(), item, started: true, fresh: HashSet::new() })
    }

    pub fn get(&self, id: &str) -> Option<Item> {
        self.items.lock().unwrap().get(id).cloned()
    }

    /// Réglages et statistiques d'un site supprimé.
    pub fn about(&self, id: &str) -> Value {
        self.read_json(id, "site.json").unwrap_or_default()
    }

    /// Nombre d'entrées et poids total.
    pub fn totals(&self) -> (usize, u64) {
        let g = self.items.lock().unwrap();
        (g.len(), g.values().map(|i| i.bytes).sum())
    }

    /// Le site a changé de nom : ses entrées le suivent.
    pub fn rename_site(&self, from: &str, to: &str, created: u64) -> io::Result<()> {
        let mut g = self.items.lock().unwrap();
        for (id, i) in g.iter_mut().filter(|(_, i)| i.site == from && i.created == created) {
            i.site = to.into();
            self.write_json(id, "item.json", i)?;
        }
        Ok(())
    }

    /// Efface une entrée pour de bon.
    pub fn delete(&self, id: &str) -> io::Result<()> {
        fs::remove_dir_all(self.root.join(id))?;
        self.items.lock().unwrap().remove(id);
        Ok(())
    }

    /// Efface tout ce qui a plus de 30 jours ; renvoie le nombre d'entrées effacées.
    pub fn purge(&self, now: u64) -> usize {
        self.delete_all(|i| i.expires() <= now)
    }

    fn delete_all(&self, which: impl Fn(&Item) -> bool) -> usize {
        let g = self.items.lock().unwrap();
        let ids: Vec<String> = g.iter().filter(|(_, i)| which(i)).map(|(id, _)| id.clone()).collect();
        drop(g);
        let gone = |id: &&String| {
            self.delete(id).inspect_err(|e| tracing::error!("corbeille : {id} : {e}")).is_ok()
        };
        ids.iter().filter(gone).count()
    }

    /// Remet le dossier d'un site supprimé à sa place.
    pub fn restore_site(&self, id: &str, dir: &Path) -> io::Result<()> {
        fs::rename(self.files(id), dir)
    }

    /// Remet des fichiers à leur place. Ce qu'ils remplacent part à son tour dans la corbeille :
    /// renvoie l'entrée créée, s'il y en a une. En cas de conflit, rien ne bouge.
    pub fn restore_files(&self, id: &str, item: &Item, root: &Path) -> ApiResult<Option<String>> {
        let files = self.files(id);
        let content = tree(&files);
        check(root, content.iter().map(|(rel, t)| (rel.as_path(), t.is_dir())))?;
        if let Some((rel, _)) = content.iter().find(|(p, t)| t.is_symlink() && root.join(p).exists()) {
            return Err(clash(rel, false));
        }
        let whole = root.join(&item.path);
        if item.kind == Kind::Delete && !whole.exists() {
            // Rien à la place : tout revient d'un seul coup.
            fs::create_dir_all(whole.parent().unwrap_or(root))?;
            fs::rename(files.join(&item.path), &whole)?;
            self.delete(id)?;
            return Ok(None);
        }
        let mut replaced = self.open(Kind::Restore, &item.site, item.created, &item.path);
        for (rel, t) in &content {
            if t.is_dir() {
                fs::create_dir_all(root.join(rel))?;
            } else {
                replaced.place(root, rel, &files.join(rel))?;
            }
        }
        self.delete(id)?;
        Ok(replaced.finish())
    }
}

#[derive(PartialEq, Debug)]
pub enum Placed {
    New,
    /// Contenu identique : le fichier en place n'a pas bougé, ni sa date.
    Same,
    Replaced,
}

/// Une action en cours et ce qu'elle met à la corbeille.
pub struct Batch<'a> {
    trash: &'a Trash,
    id: String,
    item: Item,
    started: bool,
    /// Fichiers créés par cette action même : les remplacer ensuite ne laisse rien à garder.
    fresh: HashSet<PathBuf>,
}

impl Batch<'_> {
    fn start(&mut self) -> io::Result<()> {
        if !self.started {
            // La fiche d'abord : après un arrêt brutal, les fichiers déjà gardés restent visibles.
            fs::create_dir_all(self.trash.root.join(&self.id))?;
            self.trash.write_json(&self.id, "item.json", &self.item)?;
            self.started = true;
        }
        Ok(())
    }

    /// Place réservée à un fichier dans la corbeille.
    fn slot(&mut self, rel: &Path) -> io::Result<PathBuf> {
        self.start()?;
        let p = self.trash.files(&self.id).join(rel);
        fs::create_dir_all(p.parent().unwrap())?;
        Ok(p)
    }

    /// Met `new` à la place de `root/rel`, en gardant l'ancienne version.
    pub fn place(&mut self, root: &Path, rel: &Path, new: &Path) -> ApiResult<Placed> {
        let dest = root.join(rel);
        no_symlink(root, &dest)?;
        let placed = match fs::symlink_metadata(&dest) {
            Ok(m) if m.is_dir() => {
                return Err(clash(rel, true));
            }
            Ok(_) if same_content(&dest, new)? => {
                fs::remove_file(new)?;
                return Ok(Placed::Same);
            }
            Ok(_) => {
                if !self.fresh.contains(rel) {
                    let kept = self.slot(rel)?;
                    // Remplacé deux fois par la même action : la version d'avant l'action compte.
                    if !kept.exists() {
                        keep_copy(&dest, &kept)?;
                    }
                }
                Placed::Replaced
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(dest.parent().unwrap_or(root))?;
                self.fresh.insert(rel.into());
                Placed::New
            }
            Err(e) => return Err(e.into()),
        };
        fs::rename(new, &dest)?;
        Ok(placed)
    }

    /// Met un fichier ou un dossier entier à la corbeille.
    pub fn discard(&mut self, root: &Path, rel: &Path) -> ApiResult<()> {
        let from = root.join(rel);
        no_symlink(root, &from)?;
        fs::symlink_metadata(&from)?;
        let to = self.slot(rel)?;
        Ok(fs::rename(from, to)?)
    }

    /// Met un site entier à la corbeille, avec ses réglages et ses statistiques.
    pub fn discard_site(&mut self, dir: &Path, about: &Value) -> ApiResult<()> {
        self.start()?;
        self.trash.write_json(&self.id, "site.json", about)?;
        Ok(fs::rename(dir, self.trash.files(&self.id))?)
    }

    /// Termine l'action ; renvoie son entrée si quelque chose a été gardé.
    pub fn finish(mut self) -> Option<String> {
        self.close();
        self.trash.get(&self.id).map(|_| self.id.clone())
    }

    fn close(&mut self) {
        if !std::mem::take(&mut self.started) {
            return;
        }
        let files = self.trash.files(&self.id);
        if nothing_kept(self.item.kind, &files) {
            let _ = fs::remove_dir_all(self.trash.root.join(&self.id));
            return;
        }
        self.item.measure(&files);
        self.trash.items.lock().unwrap().insert(self.id.clone(), self.item.clone());
    }
}

/// Une action interrompue par une erreur garde quand même dans la corbeille ce qu'elle a déplacé.
impl Drop for Batch<'_> {
    fn drop(&mut self) {
        self.close();
    }
}

/* ---------- API ---------- */

pub async fn list(AxState(st): AxState<State>, _a: Admin) -> Json<Value> {
    let (_, bytes) = st.trash.totals();
    let now = now();
    let g = st.trash.items.lock().unwrap();
    let items: Vec<Value> = g
        .iter()
        .rev()
        .map(|(id, i)| {
            json!({
                "id": id, "kind": i.kind, "site": i.site, "path": i.path, "dir": i.dir, "at": i.at,
                "days_left": i.expires().saturating_sub(now).div_ceil(DAY),
                "files": i.files, "bytes": i.bytes, "names": i.names,
                "site_exists": st.sites.get(&i.site).is_some(),
            })
        })
        .collect();
    Json(json!({ "items": items, "bytes": bytes }))
}

fn missing() -> ApiError {
    ApiError::not_found("Cet élément n'est plus dans la corbeille")
}

#[derive(Deserialize)]
pub struct RestoreBody {
    /// Autre nom pour un site, si le sien a été repris.
    to: Option<String>,
}

pub async fn restore(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(id): AxPath<String>,
    Json(b): Json<RestoreBody>,
) -> ApiResult<Json<Value>> {
    exclusive(&st, move |st| {
        let item = st.trash.get(&id).ok_or_else(missing)?;
        if item.kind == Kind::Site {
            let site = sites::restore(st, &id, &item, b.to)?;
            return Ok(Json(json!({ "ok": true, "site": site, "trash": null })));
        }
        if st.sites.get(&item.site).is_none() {
            return Err(ApiError::conflict(format!(
                "Le site « {} » n'existe plus. Restaurez-le d'abord.",
                item.site
            )));
        }
        let root = st.sites.dir(&item.site);
        let kept = st.trash.restore_files(&id, &item, &root)?;
        sites::refresh(st, &item.site, &root);
        Ok(Json(json!({ "ok": true, "site": item.site, "trash": kept })))
    })
    .await
}

pub async fn delete(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(id): AxPath<String>,
) -> ApiResult<Json<Value>> {
    exclusive(&st, move |st| {
        st.trash.get(&id).ok_or_else(missing)?;
        st.trash.delete(&id)?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

pub async fn empty(AxState(st): AxState<State>, _a: Admin) -> ApiResult<Json<Value>> {
    exclusive(&st, |st| Ok(Json(json!({ "ok": true, "deleted": st.trash.delete_all(|_| true) })))).await
}

//! Gestion des fichiers d'un site : liste, upload (fichiers, dossiers, zip), dossiers, suppression.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use axum::{
    Json,
    extract::{Multipart, Path as AxPath, Query, State as AxState, multipart::MultipartError},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::{
    State,
    auth::Admin,
    sites::{self, refresh},
    trash::{self, Batch, Kind, Placed},
    util::{ApiError, ApiResult, exclusive, inner_rel, join_safe, no_symlink, safe_rel},
};

const MAX_ZIP_ENTRIES: usize = 50_000;

#[derive(Deserialize)]
pub struct PathQuery {
    #[serde(default)]
    path: String,
}

fn target(root: &Path, rel: &str) -> ApiResult<PathBuf> {
    join_safe(root, rel).ok_or_else(|| ApiError::bad("Chemin invalide"))
}

pub async fn list(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<PathQuery>,
) -> ApiResult<Json<Value>> {
    let root = st.sites.require(&name)?;
    let dir = target(&root, &q.path)?;
    no_symlink(&root, &dir)?;
    let mut rd = tokio::fs::read_dir(&dir).await?;
    let mut entries = Vec::new();
    while let Some(e) = rd.next_entry().await? {
        let Ok(m) = e.metadata().await else { continue };
        let modified = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        entries.push(json!({
            "name": e.file_name().to_string_lossy(),
            "dir": m.is_dir(),
            "size": if m.is_dir() { 0 } else { m.len() },
            "modified": modified,
        }));
    }
    entries.sort_by(|a, b| {
        b["dir"].as_bool().cmp(&a["dir"].as_bool()).then_with(|| {
            a["name"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
        })
    });
    let index_ok = st.sites.get(&name).is_some_and(|m| root.join(&m.index).is_file());
    Ok(Json(json!({ "path": q.path, "entries": entries, "index_ok": index_ok })))
}

#[derive(Deserialize)]
pub struct MkdirBody {
    path: String,
}

pub async fn mkdir(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Json(b): Json<MkdirBody>,
) -> ApiResult<Json<Value>> {
    exclusive(&st, move |st| {
        let root = st.sites.require(&name)?;
        let dir = root.join(inner_rel(&b.path)?);
        no_symlink(&root, &dir)?;
        std::fs::create_dir_all(&dir)?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

#[derive(Deserialize)]
pub struct RenameBody {
    from: String,
    to: String,
}

pub async fn rename(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Json(b): Json<RenameBody>,
) -> ApiResult<Json<Value>> {
    exclusive(&st, move |st| {
        let root = st.sites.require(&name)?;
        let (from, to) = (inner_rel(&b.from)?, inner_rel(&b.to)?);
        if to.starts_with(&from) {
            return Err(ApiError::bad("Impossible de déplacer un dossier dans lui-même"));
        }
        let (from, to) = (root.join(from), root.join(to));
        no_symlink(&root, &from)?;
        no_symlink(&root, &to)?;
        if to.exists() {
            return Err(ApiError::bad("La destination existe déjà"));
        }
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::rename(&from, &to)?;
        refresh(st, &name, &to);
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

/// Le fichier ou le dossier part à la corbeille.
pub async fn remove(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<PathQuery>,
) -> ApiResult<Json<Value>> {
    exclusive(&st, move |st| {
        let root = st.sites.require(&name)?;
        let rel = inner_rel(&q.path)?;
        let mut kept = open_trash(st, Kind::Delete, &name, &rel);
        kept.discard(&root, &rel)?;
        Ok(Json(json!({ "ok": true, "trash": kept.finish() })))
    })
    .await
}

/// Action de la corbeille pour un fichier ou un dossier de ce site.
fn open_trash<'a>(st: &'a State, kind: Kind, site: &str, rel: &Path) -> Batch<'a> {
    let created = st.sites.get(site).map_or(0, |m| m.created);
    st.trash.open(kind, site, created, &rel.to_string_lossy())
}

#[derive(Deserialize)]
pub struct UploadQuery {
    /// Dossier de destination, relatif à la racine du site.
    #[serde(default)]
    path: String,
    /// Décompresser automatiquement les fichiers .zip (1 par défaut).
    #[serde(default = "yes")]
    unzip: u8,
    /// 1 = nouveau site, créé seulement si tout est bien arrivé.
    #[serde(default)]
    create: u8,
    /// Entrée de la corbeille ouverte par l'envoi précédent d'un même import.
    trash: Option<String>,
}

fn yes() -> u8 {
    1
}

/// Ce qui a été reçu, encore à part : place dans le site et fichier temporaire.
#[derive(Default)]
struct Import {
    files: Vec<(PathBuf, PathBuf)>,
    dirs: Vec<PathBuf>,
}

/// Import de fichiers, dossiers ou archives .zip. Chaque fichier peut être précédé d'un champ
/// texte `rel` contenant son chemin relatif (pour l'envoi de dossiers complets).
///
/// Tout est reçu et décompressé à part, puis mis en place d'un coup : une connexion coupée ou
/// une archive abîmée ne change rien au site.
pub async fn upload(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<UploadQuery>,
    mut mp: Multipart,
) -> ApiResult<Json<Value>> {
    let create = q.create != 0;
    // Vérifié avant de recevoir quoi que ce soit, puis de nouveau au moment d'écrire.
    let destination = move |st: &State, name: &str| {
        if create { sites::free_name(st, name) } else { st.sites.require(name).map(|_| name.to_string()) }
    };
    let name = destination(&st, &name)?;
    let base = safe_rel(&q.path).ok_or_else(|| ApiError::bad("Chemin invalide"))?;
    let broken = |e: MultipartError| ApiError::bad(format!("Envoi interrompu : {e}"));

    let mut tmp = tempfile::Builder::new().prefix("up-").tempdir_in(&st.cfg.tmp_dir)?;
    let mut import = Import::default();
    let mut room = st.cfg.max_unzip;
    let (mut sent, mut extracted) = (0usize, 0usize);
    let mut pending_rel: Option<String> = None;
    while let Some(mut field) = mp.next_field().await.map_err(broken)? {
        match field.name() {
            Some("rel") => pending_rel = Some(field.text().await.map_err(broken)?),
            Some("file") => {
                let given = pending_rel
                    .take()
                    .or_else(|| field.file_name().map(str::to_string))
                    .ok_or_else(|| ApiError::bad("Nom de fichier manquant"))?;
                let place = safe_rel(&given)
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|rel| base.join(rel))
                    .ok_or_else(|| ApiError::bad(format!("Nom de fichier invalide : {given}")))?;
                // Écrit au fil de la réception, jamais tout en mémoire.
                let part = tmp.path().join(sent.to_string());
                let mut out = tokio::fs::File::create(&part).await?;
                while let Some(chunk) = field.chunk().await.map_err(broken)? {
                    out.write_all(&chunk).await?;
                }
                out.flush().await?;
                drop(out);
                if q.unzip != 0 && place.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
                    // Le dossier temporaire suit la décompression : il est nettoyé dans tous les cas.
                    let n;
                    (tmp, import, room, n) = tokio::task::spawn_blocking(move || {
                        let into = part.with_extension("zip");
                        let parent = place.parent().unwrap_or(Path::new(""));
                        let n = extract_zip(&part, &into, parent, &mut import, &mut room)?;
                        std::fs::remove_file(&part)?;
                        ApiResult::Ok((tmp, import, room, n))
                    })
                    .await
                    .map_err(ApiError::internal)??;
                    extracted += n;
                } else {
                    import.files.push((place, part));
                }
                sent += 1;
            }
            _ => {} // champ inconnu : ignoré
        }
    }

    exclusive(&st, move |st| {
        let _tmp = tmp; // effacé à la fin, quoi qu'il arrive
        let name = destination(st, &name)?;
        let root = st.sites.dir(&name);
        let files = import.files.iter().map(|(place, _)| (place.as_path(), false));
        trash::check(&root, files.chain(import.dirs.iter().map(|d| (d.as_path(), true))))?;
        if create {
            sites::add(st, &name, "index.html".into())?;
        }
        let mut kept = q
            .trash
            .and_then(|id| st.trash.resume(&id, &name))
            .unwrap_or_else(|| open_trash(st, Kind::Replace, &name, &base));
        let (mut replaced, mut unchanged) = (0, 0);
        for d in &import.dirs {
            std::fs::create_dir_all(root.join(d))?;
        }
        for (place, file) in &import.files {
            match kept.place(&root, place, file)? {
                Placed::Replaced => replaced += 1,
                Placed::Same => unchanged += 1,
                Placed::New => {}
            }
        }
        refresh(st, &name, &root.join(&base));
        Ok(Json(json!({
            "ok": true, "files": sent, "extracted": extracted,
            "replaced": replaced, "unchanged": unchanged, "trash": kept.finish(),
        })))
    })
    .await
}

/// Décompresse une archive dans `into` et ajoute son contenu à l'import, sous `parent` :
/// - chemins assainis (pas de `..`, pas de chemin absolu : « zip slip »),
/// - liens symboliques ignorés,
/// - taille décompressée réelle limitée à `room` (« zip bomb »),
/// - si toute l'archive est dans un unique dossier racine, celui-ci est retiré.
fn extract_zip(
    archive: &Path,
    into: &Path,
    parent: &Path,
    import: &mut Import,
    room: &mut u64,
) -> ApiResult<usize> {
    let damaged = |e: &dyn std::fmt::Display| {
        tracing::warn!("archive refusée : {e}");
        ApiError::bad("Cette archive .zip est abîmée ou incomplète")
    };
    let f = std::fs::File::open(archive)?;
    let mut ar = zip::ZipArchive::new(std::io::BufReader::new(f))
        .map_err(|e| damaged(&e))?;
    if ar.len() > MAX_ZIP_ENTRIES {
        return Err(ApiError::bad("Archive contenant trop de fichiers"));
    }

    // Collecte des chemins valides.
    let mut items: Vec<(usize, PathBuf, bool)> = Vec::with_capacity(ar.len());
    for i in 0..ar.len() {
        let e = ar.by_index_raw(i).map_err(|e| damaged(&e))?;
        if e.is_symlink() {
            continue;
        }
        let Some(rel) = e.enclosed_name().and_then(|n| n.to_str().and_then(safe_rel)) else {
            continue;
        };
        let first = rel.components().next().map(|c| c.as_os_str().to_owned());
        let fname = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let junk = first.as_deref() == Some("__MACOSX".as_ref())
            || fname == ".DS_Store"
            || fname == "Thumbs.db";
        if !junk && !rel.as_os_str().is_empty() {
            items.push((i, rel, e.is_dir()));
        }
    }

    // Dossier racine commun unique ? (ex. « monsite/index.html », « monsite/css/... »)
    let strip: Option<PathBuf> = {
        let mut roots = items.iter().map(|(_, p, _)| p.components().next());
        let first = roots.next().flatten();
        let all_same = first.is_some() && roots.all(|r| r == first);
        let has_nested = items.iter().any(|(_, p, d)| !*d && p.components().count() > 1);
        let root_is_file = items.iter().any(|(_, p, d)| !*d && p.components().count() == 1);
        (all_same && has_nested && !root_is_file).then(|| PathBuf::from(first.unwrap().as_os_str()))
    };

    std::fs::create_dir_all(into)?;
    let mut count = 0usize;
    let mut buf = vec![0u8; 256 * 1024];
    for (i, rel, is_dir) in items {
        let rel = match &strip {
            Some(s) => rel.strip_prefix(s).map(Path::to_path_buf).unwrap_or(rel),
            None => rel,
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        if is_dir {
            import.dirs.push(parent.join(rel));
            continue;
        }
        let mut entry = ar.by_index(i).map_err(|e| damaged(&e))?;
        let part = into.join(i.to_string());
        let mut out = std::fs::File::create(&part)?;
        loop {
            // Une erreur de lecture vient de l'archive ; une erreur d'écriture, du disque.
            let n = entry.read(&mut buf).map_err(|e| damaged(&e))?;
            if n == 0 {
                break;
            }
            *room = room.checked_sub(n as u64).ok_or_else(|| {
                ApiError::bad("Archive trop volumineuse une fois décompressée")
            })?;
            out.write_all(&buf[..n])?;
        }
        import.files.push((parent.join(rel), part));
        count += 1;
    }
    Ok(count)
}

/// Taille max d'un fichier modifiable dans l'éditeur.
pub const MAX_EDIT: usize = 5 * 1024 * 1024;

fn mtime(m: &std::fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub async fn read_content(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<PathQuery>,
) -> ApiResult<Json<Value>> {
    let root = st.sites.require(&name)?;
    let path = root.join(inner_rel(&q.path)?);
    no_symlink(&root, &path)?;
    let m = tokio::fs::metadata(&path).await?;
    if !m.is_file() {
        return Err(ApiError::bad("Ce n'est pas un fichier"));
    }
    if m.len() as usize > MAX_EDIT {
        return Err(ApiError::bad(
            "Fichier trop volumineux pour l'éditeur (5 Mo max.)",
        ));
    }
    let bytes = tokio::fs::read(&path).await?;
    let content = String::from_utf8(bytes)
        .map_err(|_| ApiError::bad("Fichier binaire : il ne peut pas être modifié ici"))?;
    Ok(Json(
        json!({ "path": q.path, "content": content, "modified": mtime(&m) }),
    ))
}

#[derive(Deserialize)]
pub struct WriteQuery {
    path: String,
    /// 1 = création d'un nouveau fichier (erreur s'il existe déjà).
    #[serde(default)]
    create: u8,
}

pub async fn write_content(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<WriteQuery>,
    body: String,
) -> ApiResult<Json<Value>> {
    if body.len() > MAX_EDIT {
        return Err(ApiError::bad("Contenu trop volumineux (5 Mo max.)"));
    }
    exclusive(&st, move |st| {
        let root = st.sites.require(&name)?;
        let rel = inner_rel(&q.path)?;
        let path = root.join(&rel);
        no_symlink(&root, &path)?;
        match std::fs::metadata(&path) {
            Ok(m) if m.is_dir() => return Err(ApiError::bad("Un dossier porte ce nom")),
            Ok(_) if q.create != 0 => return Err(ApiError::bad("Ce fichier existe déjà")),
            Err(_) if q.create == 0 => return Err(ApiError::not_found("Fichier introuvable")),
            _ => {}
        }
        // Écrit à part, puis mis en place d'un coup ; la version d'avant va à la corbeille.
        let tmp = tempfile::Builder::new()
            .prefix("edit-")
            .tempfile_in(&st.cfg.tmp_dir)?
            .into_temp_path();
        std::fs::write(&tmp, body.as_bytes())?;
        let mut kept = open_trash(st, Kind::Edit, &name, &rel);
        kept.place(&root, &rel, &tmp)?;
        let kept = kept.finish();
        if let Some(r) = crate::preview::norm(&q.path) {
            st.drafts.remove(&name, &r);
        }
        refresh(st, &name, &path);
        let m = std::fs::metadata(&path)?;
        Ok(Json(json!({ "ok": true, "size": m.len(), "modified": mtime(&m), "trash": kept })))
    })
    .await
}

/// Extensions déjà compressées : stockées telles quelles dans le zip (plus rapide).
fn already_compressed(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "avif"
                | "zip"
                | "gz"
                | "br"
                | "mp4"
                | "webm"
                | "mp3"
                | "ogg"
                | "woff"
                | "woff2"
                | "pdf"
        )
    })
}

fn build_zip(dir: &Path, out: &Path) -> Result<usize, String> {
    use zip::{CompressionMethod, write::SimpleFileOptions};
    let file = std::fs::File::create(out).map_err(|e| e.to_string())?;
    let mut zw = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let deflate = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(true);
    let stored = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .large_file(true);
    let mut stack = vec![dir.to_path_buf()];
    let mut count = 0;
    while let Some(d) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&d)
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let Ok(t) = e.file_type() else { continue };
            let Some(rel) = p.strip_prefix(dir).ok().and_then(|r| r.to_str()) else {
                continue;
            };
            let rel = rel.replace('\\', "/");
            if t.is_dir() {
                zw.add_directory(format!("{rel}/"), deflate)
                    .map_err(|e| e.to_string())?;
                stack.push(p);
            } else if t.is_file() {
                let opts = if already_compressed(&p) {
                    stored
                } else {
                    deflate
                };
                zw.start_file(rel, opts).map_err(|e| e.to_string())?;
                let mut f = std::fs::File::open(&p).map_err(|e| e.to_string())?;
                std::io::copy(&mut f, &mut zw).map_err(|e| e.to_string())?;
                count += 1;
            }
        }
    }
    zw.finish().map_err(|e| e.to_string())?;
    Ok(count)
}

/// Télécharge un dossier (ou tout le site) en `.zip`, ou un fichier tel qu'il a été importé.
pub async fn download(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<PathQuery>,
) -> ApiResult<axum::response::Response> {
    use axum::{body::Body, http::header, response::IntoResponse};
    let root = st.sites.require(&name)?;
    let path = target(&root, &q.path)?;
    no_symlink(&root, &path)?;
    let own = path.file_name().unwrap_or_default().to_string_lossy();
    let (file, kind, saved_as) = if tokio::fs::metadata(&path).await?.is_dir() {
        let tmp = tempfile::Builder::new()
            .prefix("dl-")
            .suffix(".zip")
            .tempfile_in(&st.cfg.tmp_dir)
            .map_err(ApiError::internal)?
            .into_temp_path();
        let (dir, zip) = (path.clone(), tmp.to_path_buf());
        tokio::task::spawn_blocking(move || build_zip(&dir, &zip))
            .await
            .map_err(ApiError::internal)?
            .map_err(ApiError::internal)?;
        // Sous Linux, l'archive reste lisible une fois effacée tant qu'elle est ouverte.
        let file = tokio::fs::File::open(&tmp).await?;
        let saved_as = if path == root { format!("{name}.zip") } else { format!("{name}-{own}.zip") };
        (file, "application/zip", saved_as)
    } else {
        (tokio::fs::File::open(&path).await?, "application/octet-stream", own.into_owned())
    };
    let len = file.metadata().await?.len();
    Ok((
        [
            (header::CONTENT_TYPE, kind.to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
            (header::CONTENT_DISPOSITION, attachment(&saved_as)),
        ],
        Body::from_stream(tokio_util::io::ReaderStream::with_capacity(file, 256 * 1024)),
    )
        .into_response())
}

/// Nom proposé au navigateur pour enregistrer un fichier, accents compris (RFC 6266).
fn attachment(name: &str) -> String {
    let mut out = String::from("attachment; filename*=UTF-8''");
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

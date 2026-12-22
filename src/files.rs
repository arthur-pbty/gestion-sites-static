//! Gestion des fichiers d'un site : liste, upload (fichiers, dossiers, zip), dossiers, suppression.

use std::{
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use axum::{
    Json,
    extract::{Multipart, Path as AxPath, Query, State as AxState},
};
use futures_util::TryStreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::{
    State,
    auth::Admin,
    sites::refresh,
    trash::{Batch, Kind},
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
    Ok(Json(json!({ "path": q.path, "entries": entries })))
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
}

fn yes() -> u8 {
    1
}

/// Upload multipart. Chaque fichier peut être précédé d'un champ texte `rel`
/// contenant son chemin relatif (pour l'envoi de dossiers complets).
pub async fn upload(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<UploadQuery>,
    mut mp: Multipart,
) -> ApiResult<Json<Value>> {
    let root = st.sites.require(&name)?;
    let base_rel = safe_rel(&q.path).ok_or_else(|| ApiError::bad("Chemin invalide"))?;
    let base = root.join(&base_rel);
    no_symlink(&root, &base)?;

    let mut pending_rel: Option<String> = None;
    let mut files = 0usize;
    let mut extracted = 0usize;

    while let Some(field) = mp
        .next_field()
        .await
        .map_err(|e| ApiError::bad(e.to_string()))?
    {
        match field.name() {
            Some("rel") => {
                pending_rel = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| ApiError::bad(e.to_string()))?,
                );
            }
            Some("file") => {
                let rel_str = pending_rel
                    .take()
                    .or_else(|| field.file_name().map(str::to_string))
                    .ok_or_else(|| ApiError::bad("Nom de fichier manquant"))?;
                let rel = safe_rel(&rel_str)
                    .filter(|p| !p.as_os_str().is_empty())
                    .ok_or_else(|| ApiError::bad(format!("Nom de fichier invalide : {rel_str}")))?;
                let dest = base.join(&rel);
                no_symlink(&root, &dest)?;

                // Écriture en flux dans un fichier temporaire (jamais tout en mémoire).
                let tmp = tempfile::Builder::new()
                    .prefix("up-")
                    .tempfile_in(&st.cfg.tmp_dir)
                    .map_err(ApiError::internal)?
                    .into_temp_path();
                let mut out = tokio::fs::File::create(&tmp).await?;
                let mut stream = field;
                while let Some(chunk) = stream
                    .try_next()
                    .await
                    .map_err(|e| ApiError::bad(e.to_string()))?
                {
                    out.write_all(&chunk).await?;
                }
                out.flush().await?;
                drop(out);

                let is_zip = rel
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
                if q.unzip != 0 && is_zip {
                    let dest_dir = dest.parent().unwrap_or(&base).to_path_buf();
                    let max = st.cfg.max_unzip;
                    let tmp_path = tmp.to_path_buf();
                    let n =
                        tokio::task::spawn_blocking(move || extract_zip(&tmp_path, &dest_dir, max))
                            .await
                            .map_err(ApiError::internal)??;
                    extracted += n;
                    drop(tmp); // supprime le zip temporaire
                } else {
                    if let Some(p) = dest.parent() {
                        tokio::fs::create_dir_all(p).await?;
                    }
                    if tokio::fs::metadata(&dest).await.is_ok_and(|m| m.is_dir()) {
                        return Err(ApiError::bad(format!(
                            "Un dossier porte déjà ce nom : {rel_str}"
                        )));
                    }
                    // Remplacement atomique (même système de fichiers que data/).
                    tmp.persist(&dest)
                        .map_err(|e| ApiError::internal(e.error))?;
                }
                files += 1;
            }
            _ => {} // champ inconnu : ignoré
        }
    }
    refresh(&st, &name, &base);
    Ok(Json(
        json!({ "ok": true, "files": files, "extracted": extracted }),
    ))
}

/// Décompresse une archive en toute sécurité :
/// - chemins assainis (pas de `..`, pas de chemin absolu : « zip slip »),
/// - liens symboliques ignorés,
/// - taille décompressée réelle limitée (« zip bomb »),
/// - si toute l'archive est dans un unique dossier racine, celui-ci est retiré.
fn extract_zip(zip_path: &Path, dest: &Path, max_total: u64) -> ApiResult<usize> {
    let f = std::fs::File::open(zip_path)?;
    let mut ar = zip::ZipArchive::new(std::io::BufReader::new(f))
        .map_err(|e| ApiError::bad(format!("Archive zip invalide : {e}")))?;
    if ar.len() > MAX_ZIP_ENTRIES {
        return Err(ApiError::bad("Archive contenant trop de fichiers"));
    }

    // Collecte des chemins valides.
    let mut items: Vec<(usize, PathBuf, bool)> = Vec::with_capacity(ar.len());
    for i in 0..ar.len() {
        let e = ar
            .by_index_raw(i)
            .map_err(|e| ApiError::bad(e.to_string()))?;
        if e.is_symlink() {
            continue;
        }
        let Some(name) = e.enclosed_name() else {
            continue;
        };
        let Some(rel) = name.to_str().and_then(safe_rel) else {
            continue;
        };
        let first = rel.components().next().map(|c| c.as_os_str().to_owned());
        let fname = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if first.as_deref() == Some("__MACOSX".as_ref())
            || fname == ".DS_Store"
            || fname == "Thumbs.db"
        {
            continue;
        }
        if rel.as_os_str().is_empty() {
            continue;
        }
        items.push((i, rel, e.is_dir()));
    }

    // Dossier racine commun unique ? (ex. « monsite/index.html », « monsite/css/... »)
    let strip: Option<PathBuf> = {
        let mut roots = items.iter().map(|(_, p, _)| p.components().next());
        let first = roots.next().flatten();
        let all_same = first.is_some() && roots.all(|r| r == first);
        let has_nested = items
            .iter()
            .any(|(_, p, d)| !*d && p.components().count() > 1);
        let root_is_file = items
            .iter()
            .any(|(_, p, d)| !*d && p.components().count() == 1);
        (all_same && has_nested && !root_is_file).then(|| PathBuf::from(first.unwrap().as_os_str()))
    };

    std::fs::create_dir_all(dest)?;
    let mut total: u64 = 0;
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
        let out_path = dest.join(&rel);
        if is_dir {
            std::fs::create_dir_all(&out_path)?;
            continue;
        }
        if let Some(p) = out_path.parent() {
            std::fs::create_dir_all(p)?;
        }
        if out_path.is_dir() {
            continue;
        }
        let mut entry = ar.by_index(i).map_err(|e| ApiError::bad(e.to_string()))?;
        let tmp = out_path.with_file_name(format!(
            ".{}.part",
            out_path.file_name().and_then(|n| n.to_str()).unwrap_or("f")
        ));
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        loop {
            let n = match entry.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(ApiError::bad(format!("Archive corrompue : {e}")));
                }
            };
            total += n as u64;
            if total > max_total {
                drop(out);
                let _ = std::fs::remove_file(&tmp);
                return Err(ApiError::bad(
                    "Archive trop volumineuse une fois décompressée",
                ));
            }
            std::io::Write::write_all(&mut out, &buf[..n])?;
        }
        std::io::Write::flush(&mut out)?;
        drop(out);
        std::fs::rename(&tmp, &out_path)?;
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

/// Télécharge un site entier (ou un dossier) sous forme d'archive .zip.
pub async fn download(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<PathQuery>,
) -> ApiResult<axum::response::Response> {
    use axum::{body::Body, http::header, response::IntoResponse};
    let root = st.sites.require(&name)?;
    let dir = target(&root, &q.path)?;
    no_symlink(&root, &dir)?;
    if !tokio::fs::metadata(&dir).await?.is_dir() {
        return Err(ApiError::bad("Ce n'est pas un dossier"));
    }
    let tmp = tempfile::Builder::new()
        .prefix("dl-")
        .suffix(".zip")
        .tempfile_in(&st.cfg.tmp_dir)
        .map_err(ApiError::internal)?
        .into_temp_path();
    let (d, t) = (dir.clone(), tmp.to_path_buf());
    tokio::task::spawn_blocking(move || build_zip(&d, &t))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    let file = tokio::fs::File::open(&tmp).await?;
    let len = file.metadata().await?.len();
    // Sous Linux, le fichier reste lisible après suppression tant qu'il est ouvert.
    drop(tmp);
    let base = match dir.file_name().and_then(|n| n.to_str()) {
        Some(n) if !q.path.is_empty() => format!("{name}-{n}"),
        _ => name.clone(),
    };
    let fname: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let body = Body::from_stream(tokio_util::io::ReaderStream::with_capacity(
        file,
        256 * 1024,
    ));
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{fname}.zip\""),
            ),
        ],
        body,
    )
        .into_response())
}

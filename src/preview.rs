//! Aperçu en direct pour l'éditeur.
//!
//! Pendant l'édition, le contenu non enregistré est envoyé comme « brouillon » (en mémoire).
//! L'aperçu `/_admin/preview/<site>/<chemin>` sert le site tel qu'il est sur le disque, sauf
//! les fichiers ayant un brouillon : modifier un CSS met donc à jour l'aperçu de la page
//! qui l'utilise. Réservé à l'admin connecté ; rien n'est visible par les visiteurs.

use std::{collections::HashMap, sync::Mutex};

use axum::{
    Json,
    body::Body,
    extract::{Path as AxPath, Query, Request, State as AxState},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{
    State,
    auth::Admin,
    files::MAX_EDIT,
    util::{ApiError, ApiResult, safe_rel},
};

const MAX_DRAFTS_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
pub struct Drafts {
    map: Mutex<HashMap<(String, String), String>>,
}

impl Drafts {
    fn total(map: &HashMap<(String, String), String>) -> usize {
        map.values().map(String::len).sum()
    }

    pub fn remove(&self, site: &str, rel: &str) {
        self.map
            .lock()
            .unwrap()
            .remove(&(site.to_string(), rel.to_string()));
    }

    pub fn remove_site(&self, site: &str) {
        self.map.lock().unwrap().retain(|(s, _), _| s != site);
    }
}

/// Chemin normalisé (« a/b.css ») ou erreur.
pub fn norm(rel: &str) -> Option<String> {
    let p = safe_rel(rel)?;
    let s = p.to_str()?.replace('\\', "/");
    (!s.is_empty()).then_some(s)
}

#[derive(Deserialize)]
pub struct DraftQuery {
    path: String,
}

pub async fn put_draft(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<DraftQuery>,
    body: String,
) -> ApiResult<Json<Value>> {
    st.sites.require(&name)?;
    let rel = norm(&q.path).ok_or_else(|| ApiError::bad("Chemin invalide"))?;
    if body.len() > MAX_EDIT {
        return Err(ApiError::bad("Contenu trop volumineux"));
    }
    let mut map = st.drafts.map.lock().unwrap();
    map.insert((name, rel), body);
    if Drafts::total(&map) > MAX_DRAFTS_BYTES {
        map.clear(); // garde-fou mémoire
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_draft(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<DraftQuery>,
) -> ApiResult<Json<Value>> {
    if let Some(rel) = norm(&q.path) {
        st.drafts.remove(&name, &rel);
    }
    Ok(Json(json!({ "ok": true })))
}

fn frame_headers(res: &mut Response) {
    let h = res.headers_mut();
    h.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("SAMEORIGIN"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
}

pub async fn preview_root(
    st: AxState<State>,
    a: Admin,
    AxPath(name): AxPath<String>,
    req: Request,
) -> Response {
    preview(st, a, AxPath((name, String::new())), req).await
}

pub async fn preview(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath((name, path)): AxPath<(String, String)>,
    req: Request,
) -> Response {
    let Ok(root) = st.sites.require(&name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let meta = st.sites.get(&name).unwrap();
    let rel = if path.is_empty() {
        if meta.index.contains('/') {
            return Redirect::temporary(&format!("/_admin/preview/{name}/{}", meta.index))
                .into_response();
        }
        meta.index.clone()
    } else {
        match norm(&path) {
            Some(r) => r,
            None => return StatusCode::NOT_FOUND.into_response(),
        }
    };

    let draft = st
        .drafts
        .map
        .lock()
        .unwrap()
        .get(&(name.clone(), rel.clone()))
        .cloned();
    let mut res = if let Some(content) = draft {
        let mime = mime_guess::from_path(&rel).first_or_text_plain();
        let ct =
            if mime.type_() == "text" || mime.subtype() == "javascript" || mime.subtype() == "json"
            {
                format!("{mime}; charset=utf-8")
            } else {
                mime.to_string()
            };
        ([(header::CONTENT_TYPE, ct)], content).into_response()
    } else {
        let mut file = root.join(&rel);
        if tokio::fs::metadata(&file).await.is_ok_and(|m| m.is_dir()) {
            file = file.join("index.html");
        }
        match ServeFile::new(&file).oneshot(req).await {
            Ok(r) => r.map(Body::new),
            Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    };
    frame_headers(&mut res);
    res
}

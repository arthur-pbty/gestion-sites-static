//! Recherche de fichiers et de dossiers par leur nom, sans tenir compte des accents ni des
//! majuscules.

use std::time::UNIX_EPOCH;

use axum::{
    Json,
    extract::{Path as AxPath, Query, State as AxState},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::task::spawn_blocking;

use crate::{
    State,
    auth::Admin,
    util::{ApiError, ApiResult, walk},
};

const MAX_RESULTS: usize = 200;

/// Texte comparable : minuscules, sans accents (y compris décomposés, comme les écrit macOS).
fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => out.push('a'),
            'ç' => out.push('c'),
            'è' | 'é' | 'ê' | 'ë' => out.push('e'),
            'ì' | 'í' | 'î' | 'ï' => out.push('i'),
            'ñ' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => out.push('o'),
            'ù' | 'ú' | 'û' | 'ü' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'œ' => out.push_str("oe"),
            'æ' => out.push_str("ae"),
            'ß' => out.push_str("ss"),
            '\u{300}'..='\u{36f}' => {} // accent seul, posé après sa lettre
            c => out.push(c),
        }
    }
    out
}

#[derive(Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    q: String,
}

pub async fn search(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<SearchQuery>,
) -> ApiResult<Json<Value>> {
    let root = st.sites.require(&name)?;
    let wanted = fold(&q.q);
    spawn_blocking(move || {
        let words: Vec<&str> = wanted.split_whitespace().collect();
        let all_in = |text: &str| words.iter().all(|w| text.contains(w));
        // Trouvé par son nom (`false`, donc en premier) ou seulement par son dossier.
        let mut found: Vec<(bool, String, bool)> = Vec::new();
        if !words.is_empty() {
            walk(&root, |p, dir| {
                let Some(rel) = p.strip_prefix(&root).ok().and_then(|r| r.to_str()) else { return };
                let path = fold(rel);
                if all_in(&path) {
                    let by_name = all_in(path.rsplit('/').next().unwrap_or(&path));
                    found.push((!by_name, rel.to_string(), dir));
                }
            });
        }
        found.sort_by_cached_key(|(by_path, rel, _)| (*by_path, fold(rel)));
        let more = found.len() > MAX_RESULTS;
        found.truncate(MAX_RESULTS);
        let results: Vec<Value> = found
            .into_iter()
            .map(|(_, path, dir)| {
                let m = root.join(&path).metadata().ok();
                let modified = m.as_ref().and_then(|m| m.modified().ok());
                let modified = modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                json!({
                    "path": path, "dir": dir,
                    "size": m.filter(|_| !dir).map_or(0, |m| m.len()),
                    "modified": modified.map_or(0, |t| t.as_secs()),
                })
            })
            .collect();
        Json(json!({ "results": results, "more": more }))
    })
    .await
    .map_err(ApiError::internal)
}

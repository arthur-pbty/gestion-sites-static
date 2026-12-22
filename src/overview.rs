//! Chiffres de l'accueil : poids, fichiers, dernière modification et visiteurs de chaque site.

use std::time::UNIX_EPOCH;

use axum::{Json, extract::State as AxState};
use serde_json::{Value, json};
use tokio::task::spawn_blocking;

use crate::{
    State,
    auth::Admin,
    util::{ApiError, ApiResult, walk},
};

pub async fn get(AxState(st): AxState<State>, _a: Admin) -> ApiResult<Json<Value>> {
    spawn_blocking(move || {
        let (days, visitors) = st.stats.week();
        let sites: Vec<Value> = st
            .sites
            .all()
            .into_iter()
            .map(|(name, meta)| {
                let root = st.sites.dir(&name);
                let (mut files, mut bytes, mut modified) = (0u64, 0u64, None);
                walk(&root, |p, dir| {
                    if let Some(m) = (!dir).then(|| p.metadata().ok()).flatten() {
                        files += 1;
                        bytes += m.len();
                        let t = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                        modified = modified.max(t.map(|t| t.as_secs()));
                    }
                });
                json!({
                    "name": name, "index": meta.index, "index_ok": root.join(&meta.index).is_file(),
                    "created": meta.created, "minify": meta.minify, "images": meta.images,
                    "files": files, "bytes": bytes, "modified": modified,
                    "visitors": visitors.get(&name).copied().unwrap_or_default(),
                })
            })
            .collect();
        let (count, bytes) = st.trash.totals();
        Json(json!({ "days": days, "sites": sites, "trash": { "count": count, "bytes": bytes } }))
    })
    .await
    .map_err(ApiError::internal)
}

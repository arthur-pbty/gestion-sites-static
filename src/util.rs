use std::{
    net::{IpAddr, SocketAddr},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json,
    extract::{ConnectInfo, Request},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;

use crate::State;

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; \
connect-src 'self'; frame-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'";

/// Erreur d'API renvoyée au client sous forme JSON `{ "error": "..." }`.
pub struct ApiError(pub StatusCode, pub String);

impl ApiError {
    pub fn bad(msg: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, msg.into())
    }
    pub fn not_found(msg: impl Into<String>) -> Self {
        Self(StatusCode::NOT_FOUND, msg.into())
    }
    pub fn conflict(msg: impl Into<String>) -> Self {
        Self(StatusCode::CONFLICT, msg.into())
    }
    pub fn internal(e: impl std::fmt::Display) -> Self {
        tracing::error!("erreur interne : {e}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Erreur interne du serveur".into(),
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => Self::not_found("Fichier ou dossier introuvable"),
            std::io::ErrorKind::AlreadyExists => Self::bad("Existe déjà"),
            std::io::ErrorKind::NotADirectory => {
                Self::conflict("Un fichier porte déjà le nom d'un des dossiers")
            }
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => {
                tracing::error!("disque plein : {e}");
                Self(StatusCode::INSUFFICIENT_STORAGE, "Plus de place sur le disque du serveur".into())
            }
            _ => Self::internal(e),
        }
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// Transforme un chemin relatif fourni par le client en chemin sûr
/// (aucun `..`, aucun chemin absolu, aucun caractère de contrôle).
/// Renvoie `None` si le chemin est invalide. Un chemin vide donne `Some("")`.
pub fn safe_rel(input: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in input.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." => return None,
            p if p.len() > 255 || p.chars().any(|c| c.is_control()) => return None,
            p => out.push(p),
        }
    }
    // Double vérification : uniquement des composants "normaux".
    if out.components().all(|c| matches!(c, Component::Normal(_))) {
        Some(out)
    } else {
        None
    }
}

/// Chemin d'un fichier ou d'un dossier à l'intérieur d'un site (jamais sa racine).
pub fn inner_rel(input: &str) -> ApiResult<PathBuf> {
    safe_rel(input)
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| ApiError::bad("Chemin invalide"))
}

/// Refuse de suivre un lien symbolique à l'intérieur du site (défense en profondeur).
pub fn no_symlink(root: &Path, path: &Path) -> ApiResult<()> {
    let inside = path.ancestors().take_while(|p| *p != root);
    for p in inside {
        if std::fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink()) {
            return Err(ApiError::bad("Lien symbolique refusé"));
        }
    }
    Ok(())
}

/// Secondes depuis 1970.
pub fn now() -> u64 {
    UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs())
}

/// Exécute une modification jusqu'au bout, même si le navigateur coupe la connexion, et jamais
/// deux à la fois : aucune ne voit l'état intermédiaire d'une autre.
pub async fn exclusive<T: Send + 'static>(
    st: &State,
    work: impl FnOnce(&State) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    let st = st.clone();
    tokio::spawn(async move {
        let _turn = st.changes.lock().await;
        let me = st.clone();
        tokio::task::spawn_blocking(move || work(&me)).await.map_err(ApiError::internal)?
    })
    .await
    .map_err(ApiError::internal)?
}

/// Fait rendre au système chaque gros bloc de mémoire dès qu'il est libéré. Sans cela, la glibc
/// garde en réserve celle des images converties : plus de 100 Mo, jusqu'au prochain redémarrage.
pub fn release_big_blocks() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        const M_MMAP_THRESHOLD: i32 = -3;
        unsafe extern "C" {
            safe fn mallopt(param: i32, value: i32) -> i32;
        }
        mallopt(M_MMAP_THRESHOLD, 256 * 1024);
    }
}

/// Joint `rel` à `root` après validation.
pub fn join_safe(root: &Path, rel: &str) -> Option<PathBuf> {
    safe_rel(rel).map(|r| root.join(r))
}

pub fn client_ip(headers: &HeaderMap, conn: &ConnectInfo<SocketAddr>, trust_proxy: bool) -> IpAddr {
    if trust_proxy {
        // On prend la dernière valeur : c'est celle ajoutée par notre reverse proxy.
        if let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|v| v.trim().parse().ok())
        {
            return ip;
        }
        if let Some(ip) = headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok())
        {
            return ip;
        }
    }
    conn.0.ip()
}

pub fn set_admin_headers(h: &mut HeaderMap) {
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
}

pub async fn admin_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    set_admin_headers(res.headers_mut());
    res
}

/// Ajoute un en-tête à `Vary` s'il n'y est pas déjà.
pub fn add_vary(h: &mut HeaderMap, name: &'static str) {
    let known = h.get_all(header::VARY).iter().any(|v| {
        v.to_str()
            .is_ok_and(|v| v.split(',').any(|n| n.trim().eq_ignore_ascii_case(name)))
    });
    if !known {
        h.append(header::VARY, HeaderValue::from_static(name));
    }
}

/// Le navigateur a-t-il déjà cette version ? L'empreinte passe avant la date.
pub fn not_modified(h: &HeaderMap, etag: &str, modified: Option<SystemTime>) -> bool {
    let bare = |t: &str| t.trim().trim_start_matches("W/").to_string();
    if let Some(inm) = h.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        return inm.split(',').any(|t| t.trim() == "*" || bare(t) == bare(etag));
    }
    let secs = |t: SystemTime| t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let since = h
        .get(header::IF_MODIFIED_SINCE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| httpdate::parse_http_date(v).ok());
    matches!((since, modified), (Some(s), Some(m)) if secs(m) <= secs(s))
}

/// Parcourt un dossier à toute profondeur : `found(chemin, est_un_dossier)`.
/// Liens symboliques ignorés.
pub fn walk(dir: &Path, mut found: impl FnMut(PathBuf, bool)) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    stack.push(e.path());
                    found(e.path(), true);
                }
                Ok(t) if t.is_file() => found(e.path(), false),
                _ => {}
            }
        }
    }
}

/// Fichiers que les visiteurs peuvent recevoir (pas les fichiers cachés) ; `path` peut aussi
/// être un seul fichier.
pub fn files(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_path_buf()];
    }
    let hidden = |p: &Path| p.file_name().is_some_and(|n| n.as_encoded_bytes().starts_with(b"."));
    let mut out = Vec::new();
    walk(path, |p, dir| {
        if !dir && !hidden(&p) {
            out.push(p);
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_traversal() {
        assert!(safe_rel("../etc/passwd").is_none());
        assert!(safe_rel("a/../../b").is_none());
        assert!(safe_rel("a\\..\\b").is_none());
        assert!(safe_rel("a/\0b").is_none());
        assert_eq!(safe_rel("/a//b/./c").unwrap(), PathBuf::from("a/b/c"));
        assert_eq!(safe_rel("").unwrap(), PathBuf::new());
    }

    /// Mémoire réellement occupée, en Mo.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn resident() -> usize {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
        line.split_whitespace().nth(1).unwrap().parse::<usize>().unwrap() / 1024
    }

    #[test]
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn gros_blocs_rendus_au_systeme() {
        // Mesuré dans un programme à part : les autres essais, en parallèle, fausseraient le compte.
        if std::env::var_os("MESURE_SEULE").is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "util::tests::gros_blocs_rendus_au_systeme"])
                .env("MESURE_SEULE", "1")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains("1 passed"), "{text}");
            return;
        }
        release_big_blocks();
        // Comme une conversion d'image : dans un autre fil, qui a déjà libéré un très gros bloc.
        std::thread::spawn(|| {
            drop(vec![1u8; 20 << 20]);
            let mut blocks: Vec<Vec<u8>> = (0..50).map(|_| vec![1; 1 << 20]).collect();
            let last = blocks.pop(); // encore utilisé : retient tout ce qui est rangé avant lui
            let full = resident();
            drop(blocks);
            assert!(resident() + 40 < full, "{full} Mo, puis {} Mo", resident());
            drop(last);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn version_deja_connue() {
        let with = |k: header::HeaderName, v: &str| {
            let mut h = HeaderMap::new();
            h.insert(k, v.parse().unwrap());
            h
        };
        let t = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let date = httpdate::fmt_http_date(t);
        assert!(not_modified(&with(header::IF_NONE_MATCH, "\"a\", W/\"b\""), "\"b\"", None));
        assert!(not_modified(&with(header::IF_NONE_MATCH, "*"), "\"b\"", None));
        assert!(not_modified(&with(header::IF_MODIFIED_SINCE, &date), "\"b\"", Some(t)));
        assert!(!not_modified(&HeaderMap::new(), "\"b\"", Some(t)));
        // Une empreinte différente l'emporte sur une date identique.
        let mut h = with(header::IF_NONE_MATCH, "\"a\"");
        h.insert(header::IF_MODIFIED_SINCE, date.parse().unwrap());
        assert!(!not_modified(&h, "\"b\"", Some(t)));
    }
}

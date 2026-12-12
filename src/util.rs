use std::{
    net::{IpAddr, SocketAddr},
    path::{Component, Path, PathBuf},
};

use axum::{
    Json,
    extract::{ConnectInfo, Request},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Redirect, Response},
};
use serde_json::json;

use crate::auth::MaybeSession;

const LOGIN_HTML: &str = include_str!("../assets/login.html");
const ADMIN_HTML: &str = include_str!("../assets/admin.html");
const MENTIONS_HTML: &str = include_str!("../assets/mentions-legales.html");
const CONFIDENTIALITE_HTML: &str = include_str!("../assets/confidentialite.html");
const LOGIN_EN_HTML: &str = include_str!("../assets/en/login.html");
const LEGAL_NOTICE_HTML: &str = include_str!("../assets/en/legal-notice.html");
const PRIVACY_HTML: &str = include_str!("../assets/en/privacy.html");
const LANG_JS: &str = include_str!("../assets/lang.js");
const APP_JS: &str = include_str!("../assets/app.js");
const APP_CSS: &str = include_str!("../assets/app.css");
const FONT_DM_SANS: &[u8] = include_bytes!("../assets/fonts/dm-sans.woff2");
const FONT_DM_MONO_400: &[u8] = include_bytes!("../assets/fonts/dm-mono-400.woff2");
const FONT_DM_MONO_500: &[u8] = include_bytes!("../assets/fonts/dm-mono-500.woff2");
const FONT_SPACE_GROTESK: &[u8] = include_bytes!("../assets/fonts/space-grotesk.woff2");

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

fn set_admin_headers(h: &mut HeaderMap) {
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

fn html_page(body: &'static str) -> Response {
    let lang = if body.starts_with("<!doctype html>\n<html lang=\"en\">") { "en" } else { "fr" };
    let mut res = ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CONTENT_LANGUAGE, lang)], body).into_response();
    set_admin_headers(res.headers_mut());
    res
}

/// Page `/` : interface d'administration si connecté, sinon formulaire de connexion.
pub async fn home(MaybeSession(s): MaybeSession) -> Response {
    if s.is_some() {
        html_page(ADMIN_HTML)
    } else {
        html_page(LOGIN_HTML)
    }
}

/// Pages légales, communes à l'outil et aux sites qu'il sert.
pub async fn mentions_legales() -> Response {
    html_page(MENTIONS_HTML)
}

pub async fn confidentialite() -> Response {
    html_page(CONFIDENTIALITE_HTML)
}

/// Version anglaise : connexion sous /en/ (l'administration, réservée à l'éditeur, reste en français)
/// et pages légales sous /en/legal-notice et /en/privacy.
pub async fn home_en(MaybeSession(s): MaybeSession) -> Response {
    if s.is_some() {
        Redirect::to("/").into_response()
    } else {
        html_page(LOGIN_EN_HTML)
    }
}

pub async fn legal_notice() -> Response {
    html_page(LEGAL_NOTICE_HTML)
}

pub async fn privacy() -> Response {
    html_page(PRIVACY_HTML)
}

pub async fn redirect_en() -> Redirect {
    Redirect::permanent("/en/")
}

pub async fn asset_lang_js() -> Response {
    static_asset("text/javascript; charset=utf-8", LANG_JS)
}

pub async fn redirect_home() -> Redirect {
    Redirect::to("/")
}

fn static_asset(ct: &'static str, body: &'static str) -> Response {
    let mut res = ([(header::CONTENT_TYPE, ct)], body).into_response();
    set_admin_headers(res.headers_mut());
    // Assets embarqués dans le binaire : ils changent seulement avec une nouvelle version.
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

pub async fn asset_js() -> Response {
    static_asset("text/javascript; charset=utf-8", APP_JS)
}

pub async fn asset_css() -> Response {
    static_asset("text/css; charset=utf-8", APP_CSS)
}

/// Polices du portfolio (licence SIL OFL 1.1), servies par l'application : aucun service tiers.
pub async fn asset_font(axum::extract::Path(file): axum::extract::Path<String>) -> Response {
    let body: &'static [u8] = match file.as_str() {
        "dm-sans.woff2" => FONT_DM_SANS,
        "dm-mono-400.woff2" => FONT_DM_MONO_400,
        "dm-mono-500.woff2" => FONT_DM_MONO_500,
        "space-grotesk.woff2" => FONT_SPACE_GROTESK,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let mut res = ([(header::CONTENT_TYPE, "font/woff2")], body).into_response();
    set_admin_headers(res.headers_mut());
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    res
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_anglaise() {
        for page in [super::LOGIN_EN_HTML, super::LEGAL_NOTICE_HTML, super::PRIVACY_HTML] {
            assert!(page.starts_with("<!doctype html>\n<html lang=\"en\">"));
            assert!(page.contains(r#"href="/en/legal-notice""#) && page.contains(r#"href="/en/privacy""#));
            assert!(page.contains(r#"hreflang="x-default""#) && page.contains(r#"class="lang-switch""#));
            assert!(page.contains("/_admin/lang.js") && page.contains("data-lang-hint=\"fr\""));
        }
        for page in [super::LOGIN_HTML, super::MENTIONS_HTML, super::CONFIDENTIALITE_HTML] {
            assert!(page.contains(r#"hreflang="en""#) && page.contains("data-lang-hint=\"en\""));
        }
        assert!(super::LOGIN_EN_HTML.contains(r#"id="login-form""#) && super::LOGIN_EN_HTML.contains("Sign in"));
        assert!(super::PRIVACY_HTML.contains("lang-hint-dismissed") && super::CONFIDENTIALITE_HTML.contains("lang-hint-dismissed"));
    }

    #[test]
    fn pages_legales_et_liens() {
        for page in [super::LOGIN_HTML, super::MENTIONS_HTML, super::CONFIDENTIALITE_HTML] {
            assert!(page.contains(r#"href="/mentions-legales""#) && page.contains(r#"href="/confidentialite""#));
        }
        assert!(super::MENTIONS_HTML.contains("<h1>Mentions légales"));
        assert!(super::CONFIDENTIALITE_HTML.contains("<h1>Confidentialité"));
    }

    use super::*;

    #[test]
    fn theme_clair_et_barre_du_portfolio() {
        assert!(!APP_CSS.contains("prefers-color-scheme"), "thème sombre automatique encore présent");
        assert!(!APP_CSS.contains("data-theme=dark"), "thème sombre encore présent");
        assert!(!ADMIN_HTML.contains("btn-theme"), "bouton de thème encore présent");
        for page in [LOGIN_HTML, ADMIN_HTML] {
            assert!(page.contains("Puechberty."), "logo du portfolio absent");
            assert!(page.contains(r#"href="https://arthurp.fr""#), "lien vers arthurp.fr absent");
        }
    }

    #[test]
    fn rejects_traversal() {
        assert!(safe_rel("../etc/passwd").is_none());
        assert!(safe_rel("a/../../b").is_none());
        assert!(safe_rel("a\\..\\b").is_none());
        assert!(safe_rel("a/\0b").is_none());
        assert_eq!(safe_rel("/a//b/./c").unwrap(), PathBuf::from("a/b/c"));
        assert_eq!(safe_rel("").unwrap(), PathBuf::new());
    }
}

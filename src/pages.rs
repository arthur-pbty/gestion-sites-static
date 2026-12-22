//! Pages de l'outil : connexion, administration et pages légales, en français et en anglais.

use std::{collections::HashMap, sync::OnceLock};

use axum::{
    body::Bytes,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use sha2::{Digest, Sha256};

use crate::{
    assets,
    auth::MaybeSession,
    compress,
    util::{add_vary, not_modified, set_admin_headers},
};

/// Page prête à envoyer : adresses des fichiers remplies, version compressée, empreinte.
struct Page {
    raw: Bytes,
    br: Bytes,
    etag: String,
    lang: &'static str,
}

impl Page {
    fn new(source: &str) -> Self {
        let lang = if source.contains("<html lang=\"en\">") { "en" } else { "fr" };
        let raw = Bytes::from(assets::all().fill(source));
        let hash: String = Sha256::digest(&raw)[..8].iter().map(|b| format!("{b:02x}")).collect();
        Self {
            br: compress::brotli(&raw, compress::BEST).into(),
            etag: format!("W/\"{hash}\""),
            raw,
            lang,
        }
    }

    fn respond(&self, method: &Method, h: &HeaderMap) -> Response {
        let mut res = compress::respond(method, h, &self.raw, Some(&self.br));
        let rh = res.headers_mut();
        set_admin_headers(rh);
        rh.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
        rh.insert(header::CONTENT_LANGUAGE, HeaderValue::from_static(self.lang));
        res
    }

    /// Le navigateur garde la page et demande seulement si elle a changé.
    fn respond_cached(&self, method: &Method, h: &HeaderMap) -> Response {
        let mut res = if not_modified(h, &self.etag, None) {
            let mut res = StatusCode::NOT_MODIFIED.into_response();
            set_admin_headers(res.headers_mut());
            res
        } else {
            self.respond(method, h)
        };
        let rh = res.headers_mut();
        rh.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
        rh.insert(header::ETAG, HeaderValue::from_str(&self.etag).unwrap());
        add_vary(rh, "Cookie");
        res
    }
}

const SOURCES: [(&str, &str); 7] = [
    ("login", include_str!("../assets/login.html")),
    ("admin", include_str!("../assets/admin.html")),
    ("mentions-legales", include_str!("../assets/mentions-legales.html")),
    ("confidentialite", include_str!("../assets/confidentialite.html")),
    ("en/login", include_str!("../assets/en/login.html")),
    ("en/legal-notice", include_str!("../assets/en/legal-notice.html")),
    ("en/privacy", include_str!("../assets/en/privacy.html")),
];

fn page(name: &str) -> &'static Page {
    static PAGES: OnceLock<HashMap<&str, Page>> = OnceLock::new();
    &PAGES.get_or_init(|| SOURCES.map(|(name, source)| (name, Page::new(source))).into())[name]
}

/// Prépare les pages et leurs fichiers avant la première visite.
pub fn prepare() {
    page("login");
}

/// Page `/` : interface d'administration si connecté, sinon formulaire de connexion.
pub async fn home(MaybeSession(s): MaybeSession, method: Method, h: HeaderMap) -> Response {
    if s.is_some() {
        page("admin").respond(&method, &h) // `no-store` : jamais gardée par le navigateur
    } else {
        page("login").respond_cached(&method, &h)
    }
}

/// Version anglaise : connexion sous /en/ (l'administration, réservée à l'éditeur, reste en français)
/// et pages légales sous /en/legal-notice et /en/privacy.
pub async fn home_en(MaybeSession(s): MaybeSession, method: Method, h: HeaderMap) -> Response {
    if s.is_some() {
        Redirect::to("/").into_response()
    } else {
        page("en/login").respond_cached(&method, &h)
    }
}

/// Pages légales, communes à l'outil et aux sites qu'il sert.
pub async fn mentions_legales(method: Method, h: HeaderMap) -> Response {
    page("mentions-legales").respond_cached(&method, &h)
}

pub async fn confidentialite(method: Method, h: HeaderMap) -> Response {
    page("confidentialite").respond_cached(&method, &h)
}

pub async fn legal_notice(method: Method, h: HeaderMap) -> Response {
    page("en/legal-notice").respond_cached(&method, &h)
}

pub async fn privacy(method: Method, h: HeaderMap) -> Response {
    page("en/privacy").respond_cached(&method, &h)
}

pub async fn redirect_en() -> Redirect {
    Redirect::permanent("/en/")
}

pub async fn redirect_home() -> Redirect {
    Redirect::to("/")
}

#[cfg(test)]
mod tests {
    const LOGIN: &str = include_str!("../assets/login.html");
    const ADMIN: &str = include_str!("../assets/admin.html");
    const MENTIONS: &str = include_str!("../assets/mentions-legales.html");
    const CONFIDENTIALITE: &str = include_str!("../assets/confidentialite.html");
    const LOGIN_EN: &str = include_str!("../assets/en/login.html");
    const LEGAL_NOTICE: &str = include_str!("../assets/en/legal-notice.html");
    const PRIVACY: &str = include_str!("../assets/en/privacy.html");

    #[test]
    fn version_anglaise() {
        for page in [LOGIN_EN, LEGAL_NOTICE, PRIVACY] {
            assert!(page.starts_with("<!doctype html>\n<html lang=\"en\">"));
            assert!(page.contains(r#"href="/en/legal-notice""#) && page.contains(r#"href="/en/privacy""#));
            assert!(page.contains(r#"hreflang="x-default""#) && page.contains(r#"class="lang-switch""#));
            assert!(page.contains("data-lang-hint=\"fr\""));
        }
        for page in [LOGIN, MENTIONS, CONFIDENTIALITE] {
            assert!(page.contains(r#"hreflang="en""#) && page.contains("data-lang-hint=\"en\""));
        }
        assert!(LOGIN_EN.contains(r#"id="login-form""#) && LOGIN_EN.contains("Sign in"));
        assert!(PRIVACY.contains("lang-hint-dismissed") && CONFIDENTIALITE.contains("lang-hint-dismissed"));
    }

    #[test]
    fn pages_legales_et_liens() {
        for page in [LOGIN, MENTIONS, CONFIDENTIALITE] {
            assert!(page.contains(r#"href="/mentions-legales""#) && page.contains(r#"href="/confidentialite""#));
        }
        assert!(MENTIONS.contains("<h1>Mentions légales"));
        assert!(CONFIDENTIALITE.contains("<h1>Confidentialité"));
    }

    #[test]
    fn barre_du_portfolio() {
        for page in [LOGIN, ADMIN, MENTIONS, CONFIDENTIALITE] {
            assert!(page.contains("Puechberty."), "logo du portfolio absent");
            assert!(page.contains(r#"href="https://arthurp.fr""#), "lien vers arthurp.fr absent");
        }
        assert!(!ADMIN.contains("btn-theme"), "bouton de thème encore présent");
    }

    /// La mesure d'audience ne concerne que les pages publiques de l'outil.
    #[test]
    fn mesure_d_audience_sur_les_pages_publiques() {
        for page in [LOGIN, MENTIONS, CONFIDENTIALITE, LOGIN_EN, LEGAL_NOTICE, PRIVACY] {
            assert!(page.contains(r#"src="/_a/v.js""#));
        }
        assert!(!ADMIN.contains("/_a/"));
    }
}

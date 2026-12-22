//! Pages de l'outil : connexion, administration, pages légales et page introuvable, en français
//! et en anglais.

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
        let (lang, home) = if source.contains("<html lang=\"en\">") {
            ("en", "https://arthurp.fr/en/")
        } else {
            ("fr", "https://arthurp.fr")
        };
        let raw = Bytes::from(assets::all().fill(source).replace(HOME, home));
        let hash: String = Sha256::digest(&raw)[..8].iter().map(|b| format!("{b:02x}")).collect();
        Self {
            br: compress::brotli(&raw, compress::BEST).into(),
            etag: format!("W/\"{hash}\""),
            raw,
            lang,
        }
    }

    fn respond(&self, method: &Method, h: &HeaderMap) -> Response {
        html(compress::respond(method, h, &self.raw, Some(&self.br)), self.lang)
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

fn html(mut res: Response, lang: &'static str) -> Response {
    let rh = res.headers_mut();
    set_admin_headers(rh);
    rh.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    rh.insert(header::CONTENT_LANGUAGE, HeaderValue::from_static(lang));
    res
}

/// Repère, dans une page 404, de l'accueil où renvoyer le visiteur.
const HOME: &str = "{{retour}}";

const SOURCES: [(&str, &str); 9] = [
    ("login", include_str!("../assets/login.html")),
    ("admin", include_str!("../assets/admin.html")),
    ("mentions-legales", include_str!("../assets/mentions-legales.html")),
    ("confidentialite", include_str!("../assets/confidentialite.html")),
    ("en/login", include_str!("../assets/en/login.html")),
    ("en/legal-notice", include_str!("../assets/en/legal-notice.html")),
    ("en/privacy", include_str!("../assets/en/privacy.html")),
    ("404", include_str!("../assets/404.html")),
    ("en/404", include_str!("../assets/en/404.html")),
];

fn source(name: &str) -> &'static str {
    SOURCES.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("page {name} absente")).1
}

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

/// Page introuvable, dans la langue du visiteur, avec un lien vers l'accueil du site s'il en a un.
/// Pour une image ou un script manquant, quelques octets suffisent.
pub fn not_found(method: &Method, h: &HeaderMap, site: Option<&str>) -> Response {
    let accept = h.get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let mut res = if accept.contains("text/html") {
        let (name, lang) = if prefers_french(h) { ("404", "fr") } else { ("en/404", "en") };
        match site {
            None => page(name).respond(method, h),
            Some(site) => {
                let text = assets::all().fill(source(name)).replace(HOME, &format!("/{site}/"));
                html(compress::respond(method, h, &text.into(), None), lang)
            }
        }
    } else {
        let mut res = "404 : introuvable\n".into_response();
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res
    };
    *res.status_mut() = StatusCode::NOT_FOUND;
    add_vary(res.headers_mut(), "Accept");
    add_vary(res.headers_mut(), "Accept-Language");
    res
}

/// Le visiteur préfère-t-il le français ? Oui aussi quand son navigateur ne dit rien.
fn prefers_french(h: &HeaderMap) -> bool {
    let list = h.get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let mut best = ("fr", 0.0);
    for item in list.split(',') {
        let (tag, q) = item.split_once(";q=").unwrap_or((item, "1"));
        let q: f32 = q.trim().parse().unwrap_or(0.0);
        if q > best.1 && !tag.trim().is_empty() {
            best = (tag.trim(), q);
        }
    }
    best.0.get(..2).is_some_and(|t| t.eq_ignore_ascii_case("fr"))
}

pub async fn redirect_en() -> Redirect {
    Redirect::permanent("/en/")
}

pub async fn redirect_home() -> Redirect {
    Redirect::to("/")
}

#[cfg(test)]
mod tests {
    use super::{HOME, SOURCES, source};

    const FR: [&str; 3] = ["login", "mentions-legales", "confidentialite"];
    const EN: [&str; 3] = ["en/login", "en/legal-notice", "en/privacy"];

    /// Chaque page existe dans les deux langues, et chacune renvoie vers l'autre.
    #[test]
    fn deux_langues() {
        for (fr, en) in FR.into_iter().zip(EN) {
            let (f, e) = (source(fr), source(en));
            assert!(f.starts_with("<!doctype html>\n<html lang=\"fr\">"), "{fr}");
            assert!(e.starts_with("<!doctype html>\n<html lang=\"en\">"), "{en}");
            let path = |n: &str| if n == "login" { String::new() } else { n.replace("en/login", "en/") };
            for (html, other, lang) in [(f, path(en), "en"), (e, path(fr), "fr")] {
                assert!(html.contains(&format!("class=\"lang-switch\" href=\"/{other}\" hreflang=\"{lang}\"")), "/{other}");
                assert!(html.contains(&format!("data-lang-hint=\"{lang}\"")), "/{other}");
                for (code, p) in [("fr", path(fr)), ("en", path(en)), ("x-default", path(fr))] {
                    assert!(html.contains(&format!("hreflang=\"{code}\" href=\"https://sites.arthurp.fr/{p}\"")), "{code} {p}");
                }
            }
        }
        for page in ["confidentialite", "en/privacy"] {
            assert!(source(page).contains("lang-hint-dismissed"), "{page}");
        }
    }

    #[test]
    fn pages_legales_et_liens() {
        for page in FR.into_iter().chain(["404"]) {
            let html = source(page);
            assert!(html.contains("href=\"/mentions-legales\"") && html.contains("href=\"/confidentialite\""), "{page}");
        }
        for page in EN.into_iter().chain(["en/404"]) {
            let html = source(page);
            assert!(html.contains("href=\"/en/legal-notice\"") && html.contains("href=\"/en/privacy\""), "{page}");
        }
        assert!(source("mentions-legales").contains("<h1>Mentions légales"));
        assert!(source("confidentialite").contains("<h1>Confidentialité"));
    }

    #[test]
    fn barre_du_portfolio() {
        for (name, html) in SOURCES {
            assert!(html.contains("href=\"https://portfolio.arthurp.fr\""), "{name} : logo sans lien");
            assert!(html.contains("Arthur <b>Puechberty.</b>"), "{name} : logo absent");
            assert!(html.contains("href=\"https://arthurp.fr"), "{name} : lien vers arthurp.fr absent");
            assert!(html.contains("rel=\"icon\" href=\"{{favicon.ico}}\""), "{name} : icône absente");
        }
    }

    /// La mesure d'audience ne concerne que la connexion et les pages légales.
    #[test]
    fn mesure_d_audience_sur_les_pages_publiques() {
        for (name, html) in SOURCES {
            let measured = FR.contains(&name) || EN.contains(&name);
            assert_eq!(html.contains("/_a/"), measured, "{name}");
        }
    }

    /// La politique de sécurité bloquerait tout style ou script écrit dans une page.
    #[test]
    fn aucun_style_ni_script_dans_le_html() {
        for (name, html) in SOURCES {
            assert!(!html.contains(" style=") && !html.contains("<style"), "{name} : style");
            for tag in html.split("<script").skip(1) {
                let attrs = tag.split('>').next().unwrap();
                assert!(attrs.contains("src=\""), "{name} : script{attrs}");
            }
            let handler = html.split(" on").skip(1).any(|s| {
                s.split_once('=').is_some_and(|(n, _)| n.len() < 20 && n.chars().all(|c| c.is_ascii_lowercase()))
            });
            assert!(!handler, "{name} : gestionnaire d'événement dans le HTML");
        }
    }

    /// Tous les repères `{{…}}` désignent un fichier qui existe.
    #[test]
    fn aucun_repere_oublie() {
        for (name, html) in SOURCES {
            let filled = crate::assets::all().fill(html).replace(HOME, "");
            assert!(!filled.contains("{{"), "{name} : {:?}", filled.split("{{").nth(1).map(|s| &s[..20]));
        }
    }
}

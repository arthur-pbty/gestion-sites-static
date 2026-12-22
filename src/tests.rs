//! Essais de bout en bout : de vraies requêtes passées au serveur complet,
//! sur un dossier de données temporaire.

use std::{io::Read, net::SocketAddr, path::PathBuf};

use argon2::{Algorithm, Argon2, Params, Version, password_hash::PasswordHasher};
use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode},
};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{AppState, Config, State, app};

const PASSWORD: &str = "mot-de-passe-des-essais";

/// Un serveur complet et une session d'administration ouverte.
pub struct T {
    pub dir: tempfile::TempDir,
    pub st: State,
    app: Router,
    cookie: String,
    csrf: String,
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Reply {
    /// Valeur d'un en-tête ; s'il est répété, les valeurs sont réunies comme le fait un navigateur.
    pub fn header(&self, name: &str) -> String {
        let all: Vec<_> = self.headers.get_all(name).iter().map(|v| v.to_str().unwrap()).collect();
        all.join(", ")
    }
    pub fn text(&self) -> String {
        String::from_utf8(self.body.to_vec()).unwrap()
    }
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| panic!("JSON attendu : {}", self.text()))
    }
    /// Contenu une fois décompressé, quelle que soit la compression choisie.
    pub fn plain(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self.header("content-encoding").as_str() {
            "br" => brotli::Decompressor::new(&self.body[..], 4096).read_to_end(&mut out),
            "gzip" => flate2::read::GzDecoder::new(&self.body[..]).read_to_end(&mut out),
            "" => return self.body.to_vec(),
            other => panic!("compression inattendue : {other}"),
        }
        .unwrap();
        out
    }
}

impl T {
    pub async fn new() -> Self {
        Self::with(|_| {}).await
    }

    pub async fn with(change: impl FnOnce(&mut Config)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Hachage volontairement léger : les essais se connectent pour de vrai.
        let cheap = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(8, 1, 1, None).unwrap());
        let hash = cheap.hash_password(PASSWORD.as_bytes()).unwrap().to_string();
        std::fs::write(
            dir.path().join("admin.json"),
            json!({ "username": "admin", "password_hash": hash }).to_string(),
        )
        .unwrap();
        Self::open(dir, change).await
    }

    /// Redémarre un serveur sur les mêmes données.
    pub async fn restart(self) -> Self {
        Self::open(self.dir, |_| {}).await
    }

    async fn open(dir: tempfile::TempDir, change: impl FnOnce(&mut Config)) -> Self {
        let mut cfg = Config::new(dir.path().to_path_buf());
        cfg.cookie_secure = false;
        change(&mut cfg);
        let st = AppState::open(cfg).unwrap();
        let mut t = Self { app: app(st.clone()), st, dir, cookie: String::new(), csrf: String::new() };
        let r = t
            .send("POST", "/_admin/login", &[], json!({ "username": "admin", "password": PASSWORD }).into())
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        t.cookie = r.header("set-cookie").split(';').next().unwrap().to_string();
        t.csrf = t.admin("GET", "/_admin/api/me", None).await.json()["csrf"].as_str().unwrap().to_string();
        t
    }

    async fn send(&self, method: &str, uri: &str, headers: &[(&str, &str)], body: Payload) -> Reply {
        let mut req = Request::builder().method(method).uri(uri).header("host", "essai.test");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        if let Some(ct) = body.content_type {
            req = req.header("content-type", ct);
        }
        let mut req = req.body(Body::from(body.data)).unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 7], 4000))));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let (parts, body) = res.into_parts();
        Reply { status: parts.status, headers: parts.headers, body: to_bytes(body, usize::MAX).await.unwrap() }
    }

    /// Un visiteur, sans session.
    pub async fn get(&self, uri: &str, headers: &[(&str, &str)]) -> Reply {
        self.send("GET", uri, headers, Payload::default()).await
    }

    /// L'administrateur connecté.
    pub async fn admin(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        self.admin_send(method, uri, body.map(Payload::from).unwrap_or_default()).await
    }

    pub async fn admin_send(&self, method: &str, uri: &str, body: Payload) -> Reply {
        self.send(method, uri, &[("cookie", &self.cookie), ("x-csrf-token", &self.csrf)], body).await
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }
}

#[derive(Default)]
pub struct Payload {
    pub content_type: Option<String>,
    pub data: Vec<u8>,
}

impl From<Value> for Payload {
    fn from(v: Value) -> Self {
        Self { content_type: Some("application/json".into()), data: v.to_string().into_bytes() }
    }
}

const BR: (&str, &str) = ("accept-encoding", "gzip, deflate, br");

/// Adresses des fichiers de l'interface cités par une page.
fn assets_of(html: &str) -> Vec<String> {
    html.split("/_admin/assets/")
        .skip(1)
        .map(|s| format!("/_admin/assets/{}", s.split('"').next().unwrap()))
        .collect()
}

/* ---------- Fichiers de l'interface ---------- */

#[tokio::test]
async fn interface_prete_a_servir() {
    let t = T::new().await;
    let mut pages = Vec::new();
    for uri in ["/", "/en/", "/mentions-legales", "/confidentialite", "/en/legal-notice", "/en/privacy"] {
        pages.push((uri, t.get(uri, &[]).await.text()));
    }
    pages.push(("administration", t.admin("GET", "/", None).await.text()));
    for (uri, html) in pages {
        let assets = assets_of(&html);
        assert!(assets.iter().any(|a| a.ends_with(".css")), "{uri} : pas de feuille de style");
        assert!(!html.contains("{{"), "{uri} : repère non remplacé");
        for a in assets {
            let (plain, packed) = (t.get(&a, &[]).await, t.get(&a, &[BR]).await);
            assert_eq!(plain.status, StatusCode::OK, "{uri} → {a}");
            assert_eq!(packed.header("cache-control"), "public, max-age=31536000, immutable", "{a}");
            assert_eq!(packed.plain(), plain.body, "{a} : contenu différent une fois décompressé");
            if a.ends_with(".css") || a.ends_with(".js") {
                assert_eq!(packed.header("content-encoding"), "br", "{a}");
                assert_eq!(packed.header("content-length"), packed.body.len().to_string(), "{a} : non préparé d'avance");
                assert!(packed.header("vary").to_ascii_lowercase().contains("accept-encoding"), "{a}");
            }
        }
    }
}

#[tokio::test]
async fn les_polices_du_css_existent() {
    let t = T::new().await;
    let html = t.get("/", &[]).await.text();
    let css = assets_of(&html).into_iter().find(|a| a.ends_with(".css")).unwrap();
    let css = t.get(&css, &[]).await.text();
    let fonts: Vec<&str> = css.split("url(").skip(1).map(|u| u.split(')').next().unwrap().trim_matches('"')).collect();
    assert!(fonts.len() >= 4, "{fonts:?}");
    for f in fonts {
        assert_eq!(t.get(f, &[]).await.status, StatusCode::OK, "{f}");
    }
}

#[tokio::test]
async fn connexion_sans_code_admin() {
    let t = T::new().await;
    for uri in ["/", "/en/"] {
        let html = t.get(uri, &[]).await.text();
        assert!(html.contains("login-form"));
        for src in html.split("src=\"/_admin/").skip(1).map(|s| s.split('"').next().unwrap()) {
            let js = t.get(&format!("/_admin/{src}"), &[]).await.text();
            assert!(!js.contains("rename-site"), "{uri} charge le code de l'administration ({src})");
        }
    }
}

#[tokio::test]
async fn page_inchangee_304() {
    let t = T::new().await;
    for uri in ["/", "/en/", "/mentions-legales", "/en/privacy"] {
        let first = t.get(uri, &[BR]).await;
        assert_eq!(first.header("cache-control"), "private, no-cache", "{uri}");
        assert_eq!(first.header("content-encoding"), "br", "{uri}");
        let etag = first.header("etag");
        assert!(!etag.is_empty(), "{uri}");
        let again = t.get(uri, &[BR, ("if-none-match", &etag)]).await;
        assert_eq!((again.status, again.body.len()), (StatusCode::NOT_MODIFIED, 0), "{uri}");
        assert_eq!(t.get(uri, &[BR, ("if-none-match", "\"autre\"")]).await.status, StatusCode::OK);
    }
    // La même adresse montre la connexion ou l'administration selon la session.
    assert!(t.get("/", &[]).await.header("vary").to_ascii_lowercase().contains("cookie"));
}

#[tokio::test]
async fn admin_jamais_en_cache() {
    let t = T::new().await;
    let r = t.admin("GET", "/", None).await;
    assert!(r.text().contains("data-page=\"admin\""));
    assert_eq!((r.header("cache-control").as_str(), r.header("etag").as_str()), ("no-store", ""));
    // Une page de connexion gardée par le navigateur n'est pas prise pour l'administration.
    let etag = t.get("/", &[]).await.header("etag");
    let r = t.send("GET", "/", &[("cookie", &t.cookie), ("if-none-match", &etag)], Payload::default()).await;
    assert_eq!(r.status, StatusCode::OK);
}

#[tokio::test]
async fn empreinte_inconnue_404() {
    let t = T::new().await;
    for f in ["admin.000000000000.js", "admin.js", "..%2f..%2fadmin.json", ""] {
        assert_eq!(t.get(&format!("/_admin/assets/{f}"), &[]).await.status, StatusCode::NOT_FOUND, "{f}");
    }
}

#[tokio::test]
async fn gzip_si_pas_de_brotli() {
    let t = T::new().await;
    let html = t.get("/", &[]).await.text();
    let css = assets_of(&html).into_iter().find(|a| a.ends_with(".css")).unwrap();
    let (plain, gz) = (t.get(&css, &[]).await, t.get(&css, &[("accept-encoding", "gzip")]).await);
    assert_eq!(gz.header("content-encoding"), "gzip");
    assert_eq!(gz.plain(), plain.body);
    let refused = t.get(&css, &[("accept-encoding", "br;q=0, gzip")]).await;
    assert_eq!(refused.header("content-encoding"), "gzip");
}

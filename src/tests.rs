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

    /// Écrit un fichier directement dans les données, comme s'il était là depuis longtemps.
    pub fn write(&self, rel: &str, data: impl AsRef<[u8]>) {
        let p = self.path(&format!("sites/{rel}"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }

    /// Crée un site par l'API, puis y range ces fichiers.
    pub async fn site(&self, name: &str, files: &[(&str, &[u8])]) {
        let r = self.admin("POST", "/_admin/api/sites", Some(json!({ "name": name }))).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        for (rel, data) in files {
            self.write(&format!("{name}/{rel}"), data);
        }
    }

    /// Redemande une adresse jusqu'à ce que la réponse convienne (travail en arrière-plan).
    pub async fn until(&self, uri: &str, headers: &[(&str, &str)], ready: impl Fn(&Reply) -> bool) -> Reply {
        for _ in 0..200 {
            let r = self.get(uri, headers).await;
            if ready(&r) {
                return r;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("{uri} : la réponse attendue n'est jamais arrivée");
    }
}

/// Réponse compressée d'avance : sa taille est connue, contrairement à une compression à la volée.
fn prepared(r: &Reply) -> bool {
    r.header("content-encoding") == "br" && r.header("content-length") == r.body.len().to_string()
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

/* ---------- Fichiers des sites ---------- */

const PAGE: &str = "<!doctype html>\n<html>\n  <body>\n    <!-- note -->\n    <p>Bonjour    à tous</p>\n    <p>Bonjour à tous, bonjour à toutes</p>\n  </body>\n</html>\n";

#[tokio::test]
async fn brotli_prepare_en_arriere_plan() {
    let t = T::new().await;
    let css: String = (0..20).map(|i| format!(".bloc-{i} {{\n  color: #ff0000;\n  margin: {i}px;\n}}\n")).collect();
    t.site("essai", &[("index.html", PAGE.as_bytes()), ("a.css", css.as_bytes())]).await;
    for (uri, kind) in [("/essai/", "text/html; charset=utf-8"), ("/essai/a.css", "text/css; charset=utf-8")] {
        let plain = t.get(uri, &[]).await;
        assert_eq!(plain.header("content-type"), kind);
        assert!(!plain.text().contains("note") && !plain.text().contains("\n  "), "{}", plain.text());
        let packed = t.until(uri, &[BR], prepared).await;
        assert_eq!(packed.plain(), plain.body);
        assert_eq!(packed.header("cache-control"), "no-cache");
        assert!(packed.header("vary").to_ascii_lowercase().contains("accept-encoding"));
        let head = t.send("HEAD", uri, &[BR], Payload::default()).await;
        assert_eq!((head.header("content-length"), head.body.len()), (packed.header("content-length"), 0));
    }
}

#[tokio::test]
async fn json_svg_et_txt() {
    let t = T::new().await;
    let json = format!("{{ \"liste\": [{}] }}", "1, ".repeat(200) + "2");
    let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\">{}</svg>", "<path d=\"M0 0h9\"/>".repeat(30));
    let txt = "Été à la mer, août à la plage.\n".repeat(20);
    let files = [
        ("d.json", json.as_bytes(), "application/json"),
        ("l.svg", svg.as_bytes(), "image/svg+xml"),
        ("n.txt", txt.as_bytes(), "text/plain; charset=utf-8"),
    ];
    t.site("essai", &files.map(|(n, d, _)| (n, d))).await;
    for (name, data, kind) in files {
        let uri = format!("/essai/{name}");
        let packed = t.until(&uri, &[BR], prepared).await;
        assert_eq!(packed.header("content-type"), kind);
        assert_eq!(packed.plain(), data, "{name} : contenu modifié");
        // Reprise d'un téléchargement : toujours possible.
        let part = t.get(&uri, &[("range", "bytes=0-9")]).await;
        assert_eq!((part.status, &part.body[..]), (StatusCode::PARTIAL_CONTENT, &data[..10]), "{name}");
    }
}

#[tokio::test]
async fn revalidation_304() {
    let t = T::new().await;
    t.site("essai", &[("index.html", PAGE.as_bytes()), ("d.json", b"{ \"valeur\": 1 }")]).await;
    for uri in ["/essai/", "/essai/d.json"] {
        let etag = t.get(uri, &[BR]).await.header("etag");
        let again = t.get(uri, &[BR, ("if-none-match", &etag)]).await;
        assert_eq!((again.status, again.body.len()), (StatusCode::NOT_MODIFIED, 0), "{uri}");
        assert_eq!(again.header("etag"), etag);
    }
    let etag = t.get("/essai/d.json", &[]).await.header("etag");
    t.write("essai/d.json", b"{ \"valeur\": 22 }");
    let changed = t.get("/essai/d.json", &[("if-none-match", &etag)]).await;
    assert_eq!((changed.status, changed.text().as_str()), (StatusCode::OK, "{ \"valeur\": 22 }"));
}

#[tokio::test]
async fn changer_l_option_change_l_etag() {
    let t = T::new().await;
    t.site("essai", &[("index.html", PAGE.as_bytes())]).await;
    let etag = t.until("/essai/", &[BR], prepared).await.header("etag");
    t.admin("PUT", "/_admin/api/sites/essai", Some(json!({ "minify": false }))).await;
    let r = t.get("/essai/", &[("if-none-match", &etag)]).await;
    assert_eq!((r.status, r.text().as_str()), (StatusCode::OK, PAGE));
    assert_ne!(r.header("etag"), etag);
}

#[tokio::test]
async fn latin1_intact() {
    let t = T::new().await;
    let page = b"<!doctype html><meta charset=\"iso-8859-1\"><p>\xe9t\xe9</p>";
    t.site("essai", &[("index.html", page)]).await;
    let r = t.get("/essai/", &[]).await;
    // Annoncer « utf-8 » casserait les accents d'une page qui déclare un autre encodage.
    assert_eq!(r.header("content-type"), "text/html");
    assert_eq!(&r.body[..], page);
}

#[tokio::test]
async fn br_fourni_utilise() {
    let t = T::new().await;
    let given = crate::compress::brotli(b"// version fournie", 5);
    t.site("essai", &[("a.js", b"// version simple"), ("a.js.br", &given)]).await;
    t.admin("PUT", "/_admin/api/sites/essai", Some(json!({ "minify": false }))).await;
    let r = t.get("/essai/a.js", &[BR]).await;
    assert_eq!(r.plain(), b"// version fournie");
}

fn picture(seed: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(160, 120, |x, y| {
        let n = (x * 7 + y * 13 + seed * 97).wrapping_mul(2_654_435_761) >> 28;
        image::Rgb([(x + n) as u8, (y * 2 + n) as u8, (seed * 40 + n) as u8])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[tokio::test]
async fn image_renommee_sans_ancienne_variante() {
    let t = T::new().await;
    let webp = &[("accept", "image/avif,image/webp,*/*")];
    let ready = |r: &Reply| r.header("content-type") == "image/webp";
    t.site("essai", &[("b.png", &picture(5)), ("a.png", &picture(1))]).await;
    let old = t.until("/essai/a.png", webp, ready).await;
    assert_eq!(old.header("vary"), "Accept");
    // `b.png`, plus ancienne que la version WebP de `a.png`, prend sa place.
    std::fs::rename(t.path("sites/essai/b.png"), t.path("sites/essai/a.png")).unwrap();
    assert_ne!(t.get("/essai/a.png", webp).await.body, old.body, "ancienne image encore servie");
    assert_ne!(t.until("/essai/a.png", webp, ready).await.body, old.body);
}

#[tokio::test]
async fn isolation_aussi_sur_le_404_du_site() {
    let t = T::with(|c| c.site_isolation = true).await;
    t.site("essai", &[("404.html", b"<h1>Perdu ?</h1>")]).await;
    let r = t.get("/essai/absent", &[]).await;
    assert_eq!((r.status, r.text().as_str()), (StatusCode::NOT_FOUND, "<h1>Perdu ?</h1>"));
    assert!(r.header("content-security-policy").starts_with("sandbox"));
    assert_eq!(r.header("x-content-type-options"), "nosniff");
}

#[tokio::test]
async fn visites_comptees() {
    let t = T::new().await;
    t.site("essai", &[("index.html", PAGE.as_bytes()), ("a.css", b"p{color:red}")]).await;
    const UA: (&str, &str) = ("user-agent", "Mozilla/5.0 (X11; Linux x86_64) Firefox/140.0");
    let etag = t.get("/essai/", &[UA]).await.header("etag");
    t.get("/essai/index.html", &[UA, ("if-none-match", &etag)]).await;
    t.get("/essai/a.css", &[UA]).await; // pas une page
    t.get("/essai/absent.html", &[UA]).await; // n'existe pas
    t.get("/essai/", &[("user-agent", "Googlebot/2.1")]).await; // robot
    t.send("GET", "/essai/", &[UA, ("cookie", &t.cookie)], Payload::default()).await; // administrateur
    let s = t.admin("GET", "/_admin/api/sites/essai/stats?days=1", None).await.text();
    assert!(s.contains("\"/\"") && s.contains("Firefox"), "{s}");
    let v: Value = serde_json::from_str(&s).unwrap();
    assert_eq!((v["views"].as_u64(), v["visitors"].as_u64()), (Some(2), Some(1)), "{s}");
}

//! Essais de bout en bout : de vraies requêtes passées au serveur complet,
//! sur un dossier de données temporaire.

use std::{io::Read, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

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

    /// Même serveur, avec un mot de passe aussi long à vérifier qu'en vrai.
    async fn slow() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let hash = Argon2::default().hash_password(PASSWORD.as_bytes()).unwrap().to_string();
        let file = json!({ "username": "admin", "password_hash": hash }).to_string();
        std::fs::write(dir.path().join("admin.json"), file).unwrap();
        Self::open(dir, |_| {}).await
    }

    async fn sign_in(&self, password: &str) -> StatusCode {
        let body = json!({ "username": "admin", "password": password });
        self.send("POST", "/_admin/login", &[], body.into()).await.status
    }

    /// Envoie un essai puis coupe la connexion sans attendre la réponse.
    async fn sign_in_and_hang_up(&self, password: &str) {
        tokio::select! {
            biased;
            _ = self.sign_in(password) => {},
            () = std::future::ready(()) => {},
        }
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
    let etag = t.get("/essai/", &[FIREFOX]).await.header("etag");
    t.get("/essai/index.html", &[FIREFOX, ("if-none-match", &etag)]).await;
    t.get("/essai/a.css", &[FIREFOX]).await; // pas une page
    t.get("/essai/absent.html", &[FIREFOX]).await; // n'existe pas
    t.get("/essai/", &[("user-agent", "Googlebot/2.1")]).await; // robot
    t.send("GET", "/essai/", &[FIREFOX, ("cookie", &t.cookie)], Payload::default()).await; // administrateur
    let s = t.admin("GET", "/_admin/api/sites/essai/stats?days=1", None).await.text();
    assert!(s.contains("\"/\"") && s.contains("Firefox"), "{s}");
    let v: Value = serde_json::from_str(&s).unwrap();
    assert_eq!((v["views"].as_u64(), v["visitors"].as_u64()), (Some(2), Some(1)), "{s}");
}

/// Au-delà des premières lignes, le reste est regroupé : les parts affichées font bien 100 %.
#[tokio::test]
async fn repartitions_completes() {
    let t = T::new().await;
    let pages: Vec<String> = (10..22).map(|i| format!("p{i}.html")).collect();
    let files: Vec<(&str, &[u8])> = pages.iter().map(|p| (p.as_str(), PAGE.as_bytes())).collect();
    t.site("essai", &files).await;
    for (i, page) in pages.iter().enumerate() {
        let (ua, from) = (format!("Mozilla/5.0 Firefox/{}.0", 100 + i), format!("https://site{i}.fr/lien"));
        t.get(&format!("/essai/{page}"), &[("user-agent", &ua), ("referer", &from)]).await;
    }
    let v = t.admin("GET", "/_admin/api/sites/essai/stats?days=7", None).await.json();
    let total = |list: &str, field: &str| v[list].as_array().unwrap().iter().map(|x| x[field].as_u64().unwrap()).sum::<u64>();
    assert_eq!((v["views"].as_u64(), v["visitors"].as_u64()), (Some(12), Some(12)), "{v}");
    assert_eq!((total("top", "views"), total("sources", "count")), (12, 12), "{v}");
    assert_eq!(v["sources"].as_array().unwrap().last().unwrap(), &json!({ "name": "Autres", "count": 4 }));
    assert_eq!(v["top"].as_array().unwrap().last().unwrap(), &json!({ "path": "(autres pages)", "views": 2 }));
}

/* ---------- Corbeille ---------- */

const TRASH: &str = "/_admin/api/trash";

impl T {
    /// Entrées de la corbeille, la plus récente d'abord.
    async fn trash(&self) -> Vec<Value> {
        let r = self.admin("GET", TRASH, None).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        r.json()["items"].as_array().unwrap().clone()
    }

    async fn restore(&self, item: &Value, to: Option<&str>) -> Reply {
        let uri = format!("{TRASH}/{}/restore", item["id"].as_str().unwrap());
        self.admin("POST", &uri, Some(json!({ "to": to }))).await
    }

    /// Supprime un fichier ou un dossier par l'API ; renvoie l'entrée créée dans la corbeille.
    async fn delete(&self, site: &str, path: &str) -> Value {
        let enc = percent_encoding::utf8_percent_encode(path, percent_encoding::NON_ALPHANUMERIC);
        let r = self.admin("DELETE", &format!("/_admin/api/sites/{site}/files?path={enc}"), None).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        let item = self.trash().await.remove(0);
        assert_eq!(item["id"], r.json()["trash"]);
        item
    }

    async fn save(&self, site: &str, path: &str, text: &str) -> Value {
        let create = u8::from(!self.path(&format!("sites/{site}/{path}")).exists());
        let uri = format!("/_admin/api/sites/{site}/content?path={path}&create={create}");
        let body = Payload { content_type: Some("text/plain".into()), data: text.into() };
        let r = self.admin_send("PUT", &uri, body).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        r.json()
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path(&format!("sites/{rel}"))).unwrap_or_else(|e| panic!("{rel} : {e}"))
    }

    fn date(&self, rel: &str) -> std::time::SystemTime {
        std::fs::metadata(self.path(&format!("sites/{rel}"))).unwrap().modified().unwrap()
    }

    /// Tout ce que contient un dossier des données : chemins, et contenu des fichiers.
    fn tree(&self, rel: &str) -> Vec<(String, Option<Vec<u8>>)> {
        let root = self.path(rel);
        let mut out = Vec::new();
        crate::util::walk(&root, |p, dir| {
            let name = p.strip_prefix(&root).unwrap().to_str().unwrap().to_string();
            out.push((name, (!dir).then(|| std::fs::read(&p).unwrap())));
        });
        out.sort();
        out
    }
}

#[tokio::test]
async fn fichier_supprime_puis_restaure() {
    let t = T::new().await;
    t.site("essai", &[("a.html", b"<p>un</p>"), ("b.html", b"deux")]).await;
    let date = t.date("essai/a.html");
    let item = t.delete("essai", "a.html").await;
    assert_eq!(t.get("/essai/a.html", &[]).await.status, StatusCode::NOT_FOUND);
    for (k, v) in [("kind", json!("delete")), ("site", json!("essai")), ("path", json!("a.html")), ("days_left", json!(30)),
        ("files", json!(1)), ("bytes", json!(9)), ("dir", json!(false)), ("site_exists", json!(true))] {
        assert_eq!(item[k], v, "{k}");
    }
    let r = t.restore(&item, None).await;
    assert_eq!((r.status, r.json()["site"].as_str().unwrap()), (StatusCode::OK, "essai"));
    assert_eq!(t.get("/essai/a.html", &[]).await.text(), "<p>un</p>");
    assert_eq!(t.date("essai/a.html"), date, "la date d'origine revient aussi");
    assert!(t.trash().await.is_empty() && t.tree("trash").is_empty());
}

#[tokio::test]
async fn dossier_supprime_puis_restaure() {
    let t = T::new().await;
    // Accents composés et décomposés (macOS), dièse, pourcent, apostrophe, sous-dossier vide.
    t.site("essai", &[("photos/été #1 100 %.html", b"1"), ("photos/l'e\u{301}te\u{301}/a.txt", b"2"), ("photos/b.txt", b"3")]).await;
    std::fs::create_dir(t.path("sites/essai/photos/vide")).unwrap();
    let before = t.tree("sites/essai");
    let item = t.delete("essai", "photos").await;
    assert_eq!((&item["dir"], &item["files"]), (&json!(true), &json!(3)));
    assert!(t.tree("sites/essai").is_empty());
    assert_eq!(t.restore(&item, None).await.status, StatusCode::OK);
    assert_eq!(t.tree("sites/essai"), before);
    // Un fichier au nom difficile, seul.
    let item = t.delete("essai", "photos/été #1 100 %.html").await;
    assert_eq!(t.restore(&item, None).await.status, StatusCode::OK);
    assert_eq!(t.tree("sites/essai"), before);
}

#[tokio::test]
async fn enregistrer_garde_l_ancienne_version() {
    let t = T::new().await;
    t.site("essai", &[("css/a.css", b"p{color:red}")]).await;
    t.save("essai", "css/nouveau.css", "x").await;
    assert!(t.trash().await.is_empty(), "un nouveau fichier ne remplace rien");
    let r = t.save("essai", "css/a.css", "p{color:blue}").await;
    let items = t.trash().await;
    assert_eq!((items.len(), &items[0]["id"], items[0]["kind"].as_str()), (1, &r["trash"], Some("edit")));
    assert_eq!(items[0]["path"], "css/a.css");
    t.restore(&items[0], None).await;
    assert_eq!(t.read("essai/css/a.css"), "p{color:red}");
}

#[tokio::test]
async fn enregistrer_a_l_identique() {
    let t = T::new().await;
    t.site("essai", &[("a.css", b"p{color:red}")]).await;
    let date = t.date("essai/a.css");
    let r = t.save("essai", "a.css", "p{color:red}").await;
    assert_eq!(r["trash"], Value::Null);
    assert_eq!(t.date("essai/a.css"), date, "les visiteurs retéléchargeraient un fichier inchangé");
    assert!(t.trash().await.is_empty() && t.tree("trash").is_empty() && t.tree("tmp").is_empty());
}

#[tokio::test]
async fn restaurer_garde_la_version_actuelle() {
    let t = T::new().await;
    t.site("essai", &[("a.html", b"version 1")]).await;
    let first = t.delete("essai", "a.html").await;
    t.save("essai", "a.html", "version 2").await;
    let r = t.restore(&first, None).await.json();
    assert_eq!(t.read("essai/a.html"), "version 1");
    let items = t.trash().await;
    assert_eq!((items.len(), &items[0]["id"], items[0]["kind"].as_str()), (1, &r["trash"], Some("restore")));
    t.restore(&items[0], None).await; // « Annuler »
    assert_eq!(t.read("essai/a.html"), "version 2");
}

const FIREFOX: (&str, &str) = ("user-agent", "Mozilla/5.0 (X11; Linux x86_64) Firefox/140.0");

#[tokio::test]
async fn site_supprime_puis_restaure() {
    let t = T::new().await;
    t.site("essai", &[("accueil.html", b"<p>bonjour</p>"), ("img/a.txt", b"a")]).await;
    t.admin("PUT", "/_admin/api/sites/essai", Some(json!({ "index": "accueil.html", "minify": false }))).await;
    t.get("/essai/", &[FIREFOX]).await;
    let state = async |t: &T| {
        let sites = t.admin("GET", "/_admin/api/sites", None).await.text();
        (sites, t.admin("GET", "/_admin/api/sites/essai/stats?days=7", None).await.text(), t.tree("sites"))
    };
    let before = state(&t).await;
    let r = t.admin("DELETE", "/_admin/api/sites/essai", None).await.json();
    assert_eq!(t.get("/essai/", &[]).await.status, StatusCode::NOT_FOUND);
    let items = t.trash().await;
    assert_eq!((&items[0]["id"], items[0]["kind"].as_str(), &items[0]["files"]), (&r["trash"], Some("site"), &json!(2)));
    // Un redémarrage entre les deux ne change rien.
    let t = t.restart().await;
    assert_eq!(t.trash().await, items);
    assert_eq!(t.restore(&items[0], None).await.json()["site"], "essai");
    assert_eq!(state(&t).await, before);
    let t = t.restart().await;
    assert_eq!(state(&t).await, before, "perdu au redémarrage");
    assert!(t.trash().await.is_empty());
}

#[tokio::test]
async fn site_restaure_sous_un_autre_nom() {
    let t = T::new().await;
    t.site("essai", &[("index.html", b"ancien"), ("a.txt", b"a")]).await;
    t.delete("essai", "a.txt").await;
    t.admin("DELETE", "/_admin/api/sites/essai", None).await;
    t.site("essai", &[("index.html", b"nouveau")]).await;
    let old = t.trash().await.into_iter().find(|i| i["kind"] == "site").unwrap();
    assert_eq!(t.restore(&old, None).await.status, StatusCode::CONFLICT);
    assert_eq!(t.restore(&old, Some("essai")).await.status, StatusCode::CONFLICT);
    assert_eq!(t.restore(&old, Some("../x")).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(t.trash().await.len(), 2, "un refus ne doit rien perdre");
    let r = t.restore(&old, Some("essai-2")).await;
    assert_eq!((r.status, r.json()["site"].as_str().unwrap()), (StatusCode::OK, "essai-2"));
    assert_eq!((t.read("essai/index.html"), t.read("essai-2/index.html")), ("nouveau".into(), "ancien".into()));
    // Le fichier supprimé de l'ancien site suit son nouveau nom.
    let file = &t.trash().await[0];
    assert_eq!(file["site"], "essai-2");
    t.restore(file, None).await;
    assert_eq!(t.read("essai-2/a.txt"), "a");
}

#[tokio::test]
async fn restaurer_sans_le_site() {
    let t = T::new().await;
    t.site("essai", &[("index.html", b"x"), ("a.txt", b"a")]).await;
    let file = t.delete("essai", "a.txt").await;
    t.admin("DELETE", "/_admin/api/sites/essai", None).await;
    let items = t.trash().await;
    assert_eq!((items.len(), &items[1]["site_exists"]), (2, &json!(false)));
    let r = t.restore(&file, None).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert!(r.text().contains("essai"), "{}", r.text());
    assert_eq!(t.trash().await.len(), 2);
    t.restore(&items[0], None).await;
    assert_eq!(t.restore(&file, None).await.status, StatusCode::OK);
    assert_eq!(t.read("essai/a.txt"), "a");
}

#[tokio::test]
async fn conflit_dossier_a_la_place_du_fichier() {
    let t = T::new().await;
    t.site("essai", &[("d/x.html", b"x"), ("d/y.html", b"y"), ("d/z.html", b"z")]).await;
    let item = t.delete("essai", "d").await;
    let refused = async |what: &str| {
        let (sites, trash) = (t.tree("sites"), t.tree("trash"));
        let r = t.restore(&item, None).await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{what}");
        assert_eq!((t.tree("sites"), t.tree("trash")), (sites, trash), "{what} : rien ne doit bouger");
    };
    t.write("essai/d/y.html/page.html", "un dossier porte maintenant le nom du fichier");
    refused("dossier à la place d'un fichier").await;
    std::fs::remove_dir_all(t.path("sites/essai/d")).unwrap();
    t.write("essai/d", "un fichier porte maintenant le nom du dossier");
    refused("fichier à la place d'un dossier").await;
}

#[tokio::test]
async fn renommer_un_site_suit() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a")]).await;
    t.delete("essai", "a.txt").await;
    let r = t.admin("POST", "/_admin/api/sites/essai/rename-site", Some(json!({ "to": "neuf" }))).await;
    assert_eq!(r.status, StatusCode::OK);
    let t = t.restart().await;
    let item = &t.trash().await[0];
    assert_eq!((&item["site"], &item["site_exists"]), (&json!("neuf"), &json!(true)));
    t.restore(item, None).await;
    assert_eq!(t.read("neuf/a.txt"), "a");
}

#[tokio::test]
async fn purge_apres_30_jours() {
    const DAY: u64 = 86_400;
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a")]).await;
    let at = t.delete("essai", "a.txt").await["at"].as_u64().unwrap();
    assert_eq!(t.st.trash.purge(at + 30 * DAY - 1), 0);
    assert_eq!(t.trash().await.len(), 1);
    assert_eq!(t.st.trash.purge(at + 30 * DAY), 1);
    assert!(t.trash().await.is_empty() && t.tree("trash").is_empty());
}

#[tokio::test]
async fn vider() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a"), ("b.txt", b"bb"), ("c.txt", b"ccc")]).await;
    for f in ["a.txt", "b.txt", "c.txt"] {
        t.delete("essai", f).await;
    }
    assert_eq!(t.admin("GET", TRASH, None).await.json()["bytes"], 6);
    let middle = t.trash().await[1]["id"].as_str().unwrap().to_string();
    assert_eq!(t.admin("DELETE", &format!("{TRASH}/{middle}"), None).await.status, StatusCode::OK);
    let paths: Vec<Value> = t.trash().await.iter().map(|i| i["path"].clone()).collect();
    assert_eq!(paths, ["c.txt", "a.txt"]);
    assert_eq!(t.admin("DELETE", TRASH, None).await.status, StatusCode::OK);
    assert!(t.trash().await.is_empty() && t.tree("trash").is_empty());
}

#[tokio::test]
async fn actions_rapprochees_dans_l_ordre() {
    let t = T::new().await;
    let names: Vec<String> = (0..60).map(|i| format!("{i:02}.txt")).collect();
    t.site("essai", &names.iter().map(|n| (n.as_str(), n.as_bytes())).collect::<Vec<_>>()).await;
    let root = t.path("sites/essai");
    for n in &names {
        // Bien plus vite que l'API : plusieurs suppressions par milliseconde.
        let mut kept = t.st.trash.open(crate::trash::Kind::Delete, "essai", 0, n);
        assert!(kept.discard(&root, n.as_ref()).is_ok());
        kept.finish().unwrap();
    }
    let listed: Vec<Value> = t.trash().await.iter().rev().map(|i| i["path"].clone()).collect();
    assert_eq!(listed, names);
}

#[tokio::test]
async fn identifiant_invalide() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a")]).await;
    for id in ["..", "x", "%2e%2e%2fsites", "..%2fsites%2fessai", "1234567890123-zzzzzz", "1234567890123-abcdef"] {
        let r = t.admin("POST", &format!("{TRASH}/{id}/restore"), Some(json!({}))).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{id}");
        assert_eq!(t.admin("DELETE", &format!("{TRASH}/{id}"), None).await.status, StatusCode::NOT_FOUND, "{id}");
    }
    assert_eq!(t.read("essai/a.txt"), "a");
}

#[tokio::test]
async fn relue_au_demarrage() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a"), ("d/b.txt", b"b")]).await;
    t.delete("essai", "a.txt").await;
    t.delete("essai", "d").await;
    let items = t.trash().await;
    // Restes d'un arrêt brutal : une entrée encore vide, une autre illisible.
    let (empty, broken) = ("1700000000000-aaaaaa", "1700000000001-bbbbbb");
    std::fs::create_dir_all(t.path(&format!("trash/{empty}/files"))).unwrap();
    std::fs::copy(t.path(&format!("trash/{}/item.json", items[0]["id"].as_str().unwrap())), t.path(&format!("trash/{empty}/item.json"))).unwrap();
    std::fs::create_dir_all(t.path(&format!("trash/{broken}/files"))).unwrap();
    std::fs::write(t.path(&format!("trash/{broken}/files/x.txt")), "x").unwrap();
    let t = t.restart().await;
    assert_eq!(t.trash().await, items);
    assert!(!t.path(&format!("trash/{empty}")).exists());
    assert!(t.path(&format!("trash/{broken}/files/x.txt")).exists(), "ne jamais effacer ce qu'on ne comprend pas");
}

#[tokio::test]
async fn corbeille_reservee_a_l_admin() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a")]).await;
    let id = t.delete("essai", "a.txt").await["id"].as_str().unwrap().to_string();
    let one = format!("{TRASH}/{id}");
    for (method, uri) in [("GET", TRASH.to_string()), ("DELETE", TRASH.to_string()), ("DELETE", one.clone()), ("POST", format!("{one}/restore"))] {
        let r = t.send(method, &uri, &[], json!({}).into()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        if method != "GET" {
            let r = t.send(method, &uri, &[("cookie", &t.cookie)], json!({}).into()).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{method} {uri} sans jeton");
        }
    }
    assert_eq!(t.trash().await.len(), 1);
}

#[tokio::test]
async fn action_terminee_meme_si_le_navigateur_part() {
    let t = T::new().await;
    t.site("essai", &[("index.html", b"x")]).await;
    // La requête est abandonnée juste après son départ.
    let gone = futures_util::FutureExt::now_or_never(t.admin("DELETE", "/_admin/api/sites/essai", None));
    assert!(gone.is_none());
    for _ in 0..200 {
        if t.trash().await.len() == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(t.trash().await.len(), 1);
    assert_eq!(t.admin("GET", "/_admin/api/sites", None).await.text(), "[]");
    let t = t.restart().await;
    assert_eq!(t.admin("GET", "/_admin/api/sites", None).await.text(), "[]");
}

#[tokio::test]
async fn site_vide_supprime_puis_restaure() {
    let t = T::new().await;
    t.site("vide", &[]).await;
    t.admin("DELETE", "/_admin/api/sites/vide", None).await;
    let t = t.restart().await;
    let items = t.trash().await;
    assert_eq!((items.len(), &items[0]["files"]), (1, &json!(0)));
    assert_eq!(t.restore(&items[0], None).await.status, StatusCode::OK);
    assert!(t.path("sites/vide").is_dir() && t.trash().await.is_empty());
}

/* ---------- Import ---------- */

/// Envoi de fichiers comme le fait la page : un champ `rel` (son chemin) avant chaque fichier.
fn multipart(files: &[(&str, &[u8])]) -> Payload {
    let mut data = Vec::new();
    for (rel, content) in files {
        data.extend(format!("--XX\r\nContent-Disposition: form-data; name=\"rel\"\r\n\r\n{rel}\r\n").bytes());
        data.extend(b"--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f\"\r\n\r\n");
        data.extend(*content);
        data.extend(b"\r\n");
    }
    data.extend(b"--XX--\r\n");
    Payload { content_type: Some("multipart/form-data; boundary=XX".into()), data }
}

/// Archive `.zip` ; un nom terminé par `/` est un dossier.
fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in files {
        if name.ends_with('/') {
            z.add_directory(*name, opts).unwrap();
        } else {
            z.start_file(*name, opts).unwrap();
            std::io::Write::write_all(&mut z, content).unwrap();
        }
    }
    z.finish().unwrap().into_inner()
}

impl T {
    async fn upload(&self, site: &str, query: &str, files: &[(&str, &[u8])]) -> Reply {
        let uri = format!("/_admin/api/sites/{site}/upload?{query}");
        self.admin_send("POST", &uri, multipart(files)).await
    }

    /// Vérifie qu'un envoi est refusé et que rien n'a bougé.
    async fn refused(&self, status: StatusCode, send: impl Future<Output = Reply>) -> String {
        let before = (self.tree("sites"), self.tree("trash"));
        let r = send.await;
        assert_eq!(r.status, status, "{}", r.text());
        assert_eq!((self.tree("sites"), self.tree("trash")), before, "le site a changé");
        assert!(self.tree("tmp").is_empty(), "restes dans tmp : {:?}", self.tree("tmp"));
        r.text()
    }
}

#[tokio::test]
async fn reimport_identique() {
    let t = T::new().await;
    let files: [(&str, &[u8]); 3] = [("index.html", b"<p>1</p>"), ("css/a.css", b"p{}"), ("été #1.txt", b"2")];
    t.site("essai", &[]).await;
    let r = t.upload("essai", "", &files).await.json();
    assert_eq!(r, json!({ "ok": true, "files": 3, "extracted": 0, "replaced": 0, "unchanged": 0, "trash": null }));
    let dates = files.map(|(n, _)| t.date(&format!("essai/{n}")));
    let r = t.upload("essai", "", &files).await.json();
    assert_eq!(r, json!({ "ok": true, "files": 3, "extracted": 0, "replaced": 0, "unchanged": 3, "trash": null }));
    // Même contenu dans un zip.
    let r = t.upload("essai", "", &[("site.zip", &zip(&files))]).await.json();
    assert_eq!(r, json!({ "ok": true, "files": 1, "extracted": 3, "replaced": 0, "unchanged": 3, "trash": null }));
    assert_eq!(files.map(|(n, _)| t.date(&format!("essai/{n}"))), dates);
    assert!(t.tree("trash").is_empty() && t.tree("tmp").is_empty());
}

#[tokio::test]
async fn import_garde_les_versions_remplacees() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a1"), ("d/b.txt", b"b1"), ("c.txt", b"c1")]).await;
    let before = t.tree("sites/essai");
    let r = t.upload("essai", "", &[("a.txt", b"a2"), ("d/b.txt", b"b2"), ("c.txt", b"c1"), ("neuf.txt", b"n")]).await.json();
    assert_eq!((&r["replaced"], &r["unchanged"]), (&json!(2), &json!(1)));
    let items = t.trash().await;
    assert_eq!((items.len(), &items[0]["id"], &items[0]["kind"], &items[0]["files"]), (1, &r["trash"], &json!("replace"), &json!(2)));
    assert_eq!(items[0]["names"], json!(["a.txt", "d/b.txt"]));
    t.restore(&items[0], None).await;
    std::fs::remove_file(t.path("sites/essai/neuf.txt")).unwrap();
    assert_eq!(t.tree("sites/essai"), before);
}

#[tokio::test]
async fn zip_abime_ne_change_rien() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a1")]).await;
    let mut z = zip(&[("a.txt", b"a2"), ("b.txt", b"contenu bien reconnaissable")]);
    let at = z.windows(4).position(|w| w == b"bien").unwrap();
    z[at] ^= 0xff; // le second fichier ne correspond plus à sa somme de contrôle
    t.refused(StatusCode::BAD_REQUEST, t.upload("essai", "", &[("x.zip", &z)])).await;
    let why = t.refused(StatusCode::BAD_REQUEST, t.upload("essai", "", &[("a.txt", b"a2"), ("x.zip", b"pas un zip")])).await;
    assert_eq!(why, r#"{"error":"Cette archive .zip est abîmée ou incomplète"}"#, "un message sans jargon");
}

#[tokio::test]
async fn creer_un_site_en_deposant() {
    let t = T::new().await;
    let r = t.upload("neuf", "create=1", &[("index.html", b"<p>neuf</p>"), ("css/a.css", b"p{}")]).await;
    assert_eq!((r.status, &r.json()["files"], &r.json()["trash"]), (StatusCode::OK, &json!(2), &Value::Null));
    assert_eq!(t.get("/neuf/", &[]).await.text(), "<p>neuf</p>");
    // La suite d'un gros dossier arrive comme un import ordinaire.
    assert_eq!(t.upload("neuf", "", &[("img/b.txt", b"b")]).await.status, StatusCode::OK);
    let z = zip(&[("mon site/index.html", b"<p>zip</p>"), ("mon site/a/b.txt", b"b")]);
    assert_eq!(t.upload("par-zip", "create=1", &[("mon site.zip", &z)]).await.status, StatusCode::OK);
    assert_eq!((t.read("par-zip/index.html"), t.read("par-zip/a/b.txt")), ("<p>zip</p>".into(), "b".into()));
    let t = t.restart().await;
    let sites = t.admin("GET", "/_admin/api/sites", None).await.json();
    let names: Vec<_> = sites.as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["neuf", "par-zip"]);
}

#[tokio::test]
async fn creation_refusee_ne_laisse_rien() {
    let t = T::new().await;
    t.site("pris", &[("index.html", b"1")]).await;
    let files: [(&str, &[u8]); 1] = [("index.html", b"2")];
    t.refused(StatusCode::CONFLICT, t.upload("pris", "create=1", &files)).await;
    t.refused(StatusCode::BAD_REQUEST, t.upload("en", "create=1", &files)).await;
    t.refused(StatusCode::BAD_REQUEST, t.upload("Mon%20Site", "create=1", &files)).await;
    t.refused(StatusCode::BAD_REQUEST, t.upload("neuf", "create=1", &[("x.zip", b"pas un zip")])).await;
    t.refused(StatusCode::NOT_FOUND, t.upload("neuf", "", &files)).await;
    let sites = t.admin("GET", "/_admin/api/sites", None).await.json();
    assert_eq!(sites.as_array().unwrap().len(), 1, "{sites}");
}

#[tokio::test]
async fn zip_trop_gros_ne_change_rien() {
    let t = T::with(|c| c.max_unzip = 1000).await;
    t.site("essai", &[("a.txt", b"a1")]).await;
    let (half, more) = ([b'x'; 500], [b'y'; 600]);
    t.refused(StatusCode::BAD_REQUEST, t.upload("essai", "", &[("x.zip", &zip(&[("a.txt", &half), ("b.txt", &more)]))])).await;
    // La limite vaut pour tout l'envoi, pas pour chaque archive.
    let (x, y) = (zip(&[("a.txt", &half)]), zip(&[("b.txt", &more)]));
    t.refused(StatusCode::BAD_REQUEST, t.upload("essai", "", &[("x.zip", &x), ("y.zip", &y)])).await;
    assert_eq!(t.upload("essai", "", &[("x.zip", &x)]).await.status, StatusCode::OK);
}

#[tokio::test]
async fn import_interrompu_ne_change_rien() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a1")]).await;
    let mut body = multipart(&[("a.txt", b"a2"), ("b.txt", b"0123456789")]);
    body.data.truncate(body.data.len() - 14); // connexion coupée au milieu du second fichier
    t.refused(StatusCode::BAD_REQUEST, t.admin_send("POST", "/_admin/api/sites/essai/upload", body)).await;
}

#[tokio::test]
async fn import_en_conflit_ne_change_rien() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a1"), ("d/x.txt", b"x")]).await;
    let why = t.refused(StatusCode::CONFLICT, t.upload("essai", "", &[("a.txt", b"a2"), ("d", b"fichier")])).await;
    assert!(why.contains("« d »"), "{why}");
    let why = t.refused(StatusCode::CONFLICT, t.upload("essai", "", &[("b.txt", b"b"), ("a.txt/c.txt", b"c")])).await;
    assert!(why.contains("« a.txt »"), "{why}");
    t.refused(StatusCode::CONFLICT, t.upload("essai", "", &[("n", b"fichier"), ("n/x.txt", b"dossier")])).await;
    t.refused(StatusCode::BAD_REQUEST, t.upload("essai", "", &[("b.txt", b"b"), ("../dehors.txt", b"c")])).await;
}

#[tokio::test]
async fn plusieurs_envois_une_seule_entree() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a1"), ("b.txt", b"b1"), ("c.txt", b"c1")]).await;
    let first = t.upload("essai", "", &[("a.txt", b"a2")]).await.json();
    let query = format!("trash={}", first["trash"].as_str().unwrap());
    assert_eq!(t.upload("essai", &query, &[("neuf.txt", b"n")]).await.json()["trash"], first["trash"]);
    assert_eq!(t.upload("essai", &query, &[("b.txt", b"b2")]).await.json()["trash"], first["trash"]);
    let items = t.trash().await;
    assert_eq!((items.len(), &items[0]["files"]), (1, &json!(2)));
    // Un identifiant inconnu, ou celui d'un autre site, ouvre simplement une nouvelle entrée.
    t.site("autre", &[("a.txt", b"a1")]).await;
    let r = t.upload("autre", &query, &[("a.txt", b"a2")]).await.json();
    assert!(r["trash"].is_string() && r["trash"] != first["trash"]);
    let r = t.upload("essai", "trash=../../x", &[("c.txt", b"c2")]).await.json();
    assert!(r["trash"].is_string() && r["trash"] != first["trash"]);
}

#[tokio::test]
async fn meme_fichier_deux_fois() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"avant")]).await;
    let r = t.upload("essai", "", &[("a.txt", b"un"), ("a.txt", b"deux"), ("n.txt", b"un"), ("n.txt", b"deux")]).await.json();
    let query = format!("trash={}", r["trash"].as_str().unwrap());
    t.upload("essai", &query, &[("a.txt", b"trois")]).await;
    assert_eq!((t.read("essai/a.txt"), t.read("essai/n.txt")), ("trois".into(), "deux".into()));
    let items = t.trash().await;
    assert_eq!((items.len(), &items[0]["files"]), (1, &json!(1)), "seule la version d'avant l'import compte");
    t.restore(&items[0], None).await;
    assert_eq!(t.read("essai/a.txt"), "avant");
}

#[tokio::test]
async fn zip_sans_dossier_englobant() {
    let t = T::new().await;
    t.site("essai", &[]).await;
    let z = zip(&[("mon site/index.html", b"i"), ("mon site/css/a.css", b"c"), ("mon site/vide/", b""),
        ("mon site/.DS_Store", b"x"), ("__MACOSX/mon site/._index.html", b"x")]);
    t.upload("essai", "", &[("mon site.zip", &z)]).await;
    let names: Vec<String> = t.tree("sites/essai").into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["css", "css/a.css", "index.html", "vide"]);
    // Dans un sous-dossier, et sans dossier englobant à retirer.
    let r = t.upload("essai", "path=img", &[("lot/x.zip", &zip(&[("1.txt", b"1"), ("s/2.txt", b"2")]))]).await.json();
    assert_eq!(r["extracted"], 2);
    assert_eq!((t.read("essai/img/lot/1.txt"), t.read("essai/img/lot/s/2.txt")), ("1".into(), "2".into()));
    // Option désactivée : l'archive reste une archive.
    t.upload("essai", "unzip=0", &[("x.zip", &z)]).await;
    assert_eq!(std::fs::read(t.path("sites/essai/x.zip")).unwrap(), z);
}

#[tokio::test]
async fn zip_malveillant() {
    let t = T::new().await;
    t.site("essai", &[]).await;
    let z = zip(&[("../../dehors.txt", b"x"), ("/racine.txt", b"x"), ("ok/../../../dehors2.txt", b"x"), ("bon.txt", b"b")]);
    t.upload("essai", "", &[("x.zip", &z)]).await;
    let outside: Vec<String> = t.tree("").into_iter().map(|(n, _)| n)
        .filter(|n| n.contains("dehors") || (n.contains("racine") && !n.starts_with("sites/essai/")))
        .collect();
    assert!(outside.is_empty(), "{outside:?}");
    assert_eq!(t.read("essai/bon.txt"), "b");
}

/* ---------- Accueil et recherche ---------- */

const OVERVIEW: &str = "/_admin/api/overview";

#[tokio::test]
async fn chiffres_de_l_accueil() {
    let t = T::new().await;
    t.site("essai", &[("index.html", b"<p>bonjour</p>"), ("img/a.txt", b"123456")]).await;
    t.site("vide", &[]).await;
    t.get("/essai/", &[FIREFOX]).await;
    t.get("/essai/", &[("user-agent", "Mozilla/5.0 (Windows NT 10.0) Chrome/140.0 Safari/537.36")]).await;
    let last = t.date("essai/img/a.txt").duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let v = t.admin("GET", OVERVIEW, None).await.json();
    let days = v["days"].as_array().unwrap();
    assert_eq!(days.len(), 7);
    assert!(days.windows(2).all(|d| d[0].as_str() < d[1].as_str()), "{days:?}");
    let s = &v["sites"][0];
    for (k, want) in [("name", json!("essai")), ("index", json!("index.html")), ("index_ok", json!(true)), ("files", json!(2)),
        ("bytes", json!(20)), ("modified", json!(last)), ("visitors", json!([0, 0, 0, 0, 0, 0, 2])), ("minify", json!(true)), ("images", json!(true))] {
        assert_eq!(s[k], want, "{k}");
    }
    let empty = &v["sites"][1];
    assert_eq!((&empty["name"], &empty["files"], &empty["modified"], &empty["index_ok"]), (&json!("vide"), &json!(0), &Value::Null, &json!(false)));
    assert_eq!(v["trash"], json!({ "count": 0, "bytes": 0 }));
    t.delete("essai", "img/a.txt").await;
    let v = t.admin("GET", OVERVIEW, None).await.json();
    assert_eq!((&v["trash"], &v["sites"][0]["files"]), (&json!({ "count": 1, "bytes": 6 }), &json!(1)));
    assert_eq!(t.get(OVERVIEW, &[]).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn page_par_defaut_absente() {
    let t = T::new().await;
    t.site("essai", &[("galerie.html", b"x"), ("d/a.txt", b"x")]).await;
    let ok = async |index: &str| {
        t.admin("PUT", "/_admin/api/sites/essai", Some(json!({ "index": index }))).await;
        t.admin("GET", OVERVIEW, None).await.json()["sites"][0]["index_ok"].clone()
    };
    assert_eq!((ok("index.html").await, ok("galerie.html").await, ok("d").await), (json!(false), json!(true), json!(false)));
}

impl T {
    /// Chemins trouvés par une recherche, dans l'ordre d'affichage.
    async fn find(&self, q: &str) -> Vec<String> {
        let q = percent_encoding::utf8_percent_encode(q, percent_encoding::NON_ALPHANUMERIC);
        let r = self.admin("GET", &format!("/_admin/api/sites/essai/search?q={q}"), None).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        r.json()["results"].as_array().unwrap().iter().map(|i| i["path"].as_str().unwrap().to_string()).collect()
    }
}

#[tokio::test]
async fn recherche_sans_accents_ni_majuscules() {
    let t = T::new().await;
    t.site("essai", &[("Été/Photo-Où.JPG", b"123"), ("été.html", b"1"), ("autre.txt", b"1"), ("œuvre #1 100 %.txt", b"1")]).await;
    // Le nom d'abord, puis ce qui n'est trouvé que par son dossier.
    assert_eq!(t.find("ete").await, ["Été", "été.html", "Été/Photo-Où.JPG"]);
    assert_eq!(t.find("ÉTÉ").await, t.find("ete").await);
    assert_eq!(t.find("photo-ou.jpg").await, ["Été/Photo-Où.JPG"]);
    assert_eq!(t.find("OEUVRE").await, ["œuvre #1 100 %.txt"]);
    assert_eq!(t.find("#1 100 %").await, ["œuvre #1 100 %.txt"]);
    assert!(t.find("absent").await.is_empty() && t.find("   ").await.is_empty());
    let r = t.admin("GET", "/_admin/api/sites/essai/search?q=photo", None).await.json();
    let one = &r["results"][0];
    assert_eq!((&one["size"], &one["dir"], one["modified"].is_u64(), &r["more"]), (&json!(3), &json!(false), true, &json!(false)));
}

#[tokio::test]
async fn recherche_accents_decomposes() {
    let t = T::new().await;
    let mac = "e\u{301}te\u{301}.html"; // comme les écrit macOS
    t.site("essai", &[(mac, b"1")]).await;
    assert_eq!(t.find("été").await, [mac]);
    assert_eq!(t.find("ete").await, [mac]);
    assert_eq!(t.find("e\u{301}te\u{301}").await, [mac]);
}

#[tokio::test]
async fn recherche_plusieurs_mots() {
    let t = T::new().await;
    t.site("essai", &[("etapes/07/index.html", b"1"), ("etapes/08/index.html", b"1"), ("index.html", b"1")]).await;
    assert_eq!(t.find("07 index").await, ["etapes/07/index.html"]);
    assert_eq!(t.find("index").await, ["etapes/07/index.html", "etapes/08/index.html", "index.html"]);
}

#[tokio::test]
async fn recherche_limitee() {
    let t = T::new().await;
    let names: Vec<String> = (0..230).map(|i| format!("page-{i:03}.html")).collect();
    t.site("essai", &names.iter().map(|n| (n.as_str(), &b"1"[..])).collect::<Vec<_>>()).await;
    let r = t.admin("GET", "/_admin/api/sites/essai/search?q=page", None).await.json();
    assert_eq!((r["results"].as_array().unwrap().len(), &r["more"]), (200, &json!(true)));
    assert_eq!(r["results"][0]["path"], "page-000.html");
}

/* ---------- Pages publiques ---------- */

/// Ce qu'un navigateur demande en ouvrant une adresse.
const HTML: (&str, &str) = ("accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8");

#[tokio::test]
async fn page_404_dans_la_bonne_langue() {
    let t = T::new().await;
    for (accept_language, lang, title) in [
        ("fr-FR,fr;q=0.9,en;q=0.8", "fr", "Hors trajectoire."),
        ("en-US,en;q=0.9,fr;q=0.8", "en", "Off course."),
        ("en;q=0.5, fr;q=0.9", "fr", "Hors trajectoire."),
        ("de", "en", "Off course."),
        ("", "fr", "Hors trajectoire."),
    ] {
        let r = t.get("/inconnu/", &[HTML, ("accept-language", accept_language)]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{accept_language}");
        assert_eq!(r.header("content-language"), lang, "{accept_language}");
        assert!(r.text().contains(title), "{accept_language} : {}", r.text());
        assert!(r.text().contains(&format!("<html lang=\"{lang}\">")), "{accept_language}");
        for name in ["Accept", "Accept-Language"] {
            assert!(r.header("vary").split(',').any(|v| v.trim() == name), "Vary : {}", r.header("vary"));
        }
        // Un fichier déposé juste après doit apparaître tout de suite.
        assert_eq!(r.header("cache-control"), "no-store");
        assert!(!r.text().contains("/_a/"), "pas de mesure d'audience");
        for asset in assets_of(&r.text()) {
            assert_eq!(t.get(&asset, &[]).await.status, StatusCode::OK, "{asset}");
        }
    }
    let r = t.get("/inconnu/", &[HTML, BR]).await;
    assert!(prepared(&r) && r.plain().len() > r.body.len());
    let head = t.send("HEAD", "/inconnu/", &[HTML], Payload::default()).await;
    assert_eq!((head.status, head.body.len()), (StatusCode::NOT_FOUND, 0));
}

#[tokio::test]
async fn page_404_ramene_au_site() {
    let t = T::new().await;
    t.site("essai", &[("index.html", b"<p>x</p>")]).await;
    t.site("vide", &[]).await;
    let home = async |uri: &str| {
        let html = t.get(uri, &[HTML]).await.text();
        let main = html.split("<main").nth(1).unwrap().to_string();
        main.split("href=\"").nth(1).unwrap().split('"').next().unwrap().to_string()
    };
    assert_eq!(home("/essai/absent.html").await, "/essai/");
    assert_eq!(home("/essai/dossier/absent/").await, "/essai/");
    assert_eq!(home("/essai/.git/config").await, "/essai/");
    assert_eq!(home("/inconnu/page").await, "https://arthurp.fr");
    // L'accueil du site n'existe pas : y renvoyer tournerait en rond.
    assert_eq!(home("/vide/").await, "https://arthurp.fr");
    assert_eq!(home("/vide/absent.html").await, "https://arthurp.fr");
    let en = t.get("/inconnu/", &[HTML, ("accept-language", "en")]).await.text();
    assert!(en.contains("href=\"https://arthurp.fr/en/\""));
}

#[tokio::test]
async fn page_404_courte_pour_un_fichier() {
    let t = T::new().await;
    t.site("essai", &[("index.html", b"<p>x</p>")]).await;
    for accept in ["image/avif,image/webp,*/*;q=0.8", "text/css,*/*;q=0.1", "*/*"] {
        let r = t.get("/essai/absent.png", &[("accept", accept)]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
        assert!(r.body.len() < 64, "{accept} : {} octets", r.body.len());
        assert_eq!(r.header("content-type"), "text/plain; charset=utf-8");
    }
}

#[tokio::test]
async fn page_404_du_site_conservee() {
    let t = T::new().await;
    t.site("essai", &[("404.html", b"<h1>Perdu ?</h1>")]).await;
    let r = t.get("/essai/absent", &[HTML]).await;
    assert_eq!((r.status, r.text().as_str()), (StatusCode::NOT_FOUND, "<h1>Perdu ?</h1>"));
}

/// Les sites hébergés sans icône n'héritent pas de celle de l'outil.
#[tokio::test]
async fn favicon_ico_toujours_absent() {
    let t = T::new().await;
    assert_eq!(t.get("/favicon.ico", &[]).await.status, StatusCode::NOT_FOUND);
    let html = t.get("/", &[]).await.text();
    let icon = html.split("rel=\"icon\" href=\"").nth(1).unwrap().split('"').next().unwrap();
    let r = t.get(icon, &[]).await;
    assert_eq!((r.status, r.header("content-type").as_str()), (StatusCode::OK, "image/x-icon"));
    assert_eq!(&r.body[..], include_bytes!("../assets/favicon.ico"));
}

#[tokio::test]
async fn poids_de_la_connexion() {
    let t = T::new().await;
    for uri in ["/", "/en/"] {
        let html = t.get(uri, &[]).await.text();
        let mut total = 0;
        for a in assets_of(&html).iter().filter(|a| a.ends_with(".css") || a.ends_with(".js")) {
            total += t.get(a, &[BR]).await.body.len();
        }
        assert!((1000..=4000).contains(&total), "{uri} : {total} octets"); // 22 818 avant la refonte
    }
}

#[tokio::test]
async fn poids_de_l_administration() {
    let t = T::new().await;
    let html = t.admin("GET", "/", None).await.text();
    let mut total = 0;
    for a in assets_of(&html).iter().filter(|a| a.ends_with(".css") || a.ends_with(".js")) {
        total += t.get(a, &[BR]).await.body.len();
    }
    println!("administration : {total} octets");
    assert!((10_000..=32_000).contains(&total), "{total} octets");
}

/// Le message d'erreur anglais dépend du code de la réponse, pas du texte français.
#[tokio::test]
async fn erreurs_de_connexion_traduisibles() {
    let t = T::new().await;
    let body = json!({ "username": "admin", "password": "faux" });
    let mut statuses = Vec::new();
    for _ in 0..12 {
        let r = t.send("POST", "/_admin/login", &[], Payload::from(body.clone())).await;
        statuses.push(r.status.as_u16());
        if r.status == StatusCode::TOO_MANY_REQUESTS {
            assert!(r.json()["error"].as_str().unwrap().contains(char::is_numeric), "{}", r.text());
            break;
        }
    }
    statuses.dedup();
    assert_eq!(statuses, [401, 429]);
}

/// Envoyer tous les essais en même temps ne permet pas d'en faire plus.
#[tokio::test(flavor = "multi_thread")]
async fn essais_simultanes() {
    let t = Arc::new(T::new().await);
    let tries: Vec<_> = (0..20)
        .map(|_| {
            let t = t.clone();
            tokio::spawn(async move { t.sign_in("faux").await })
        })
        .collect();
    let mut wrong = 0;
    for one in tries {
        wrong += u32::from(one.await.unwrap() == StatusCode::UNAUTHORIZED);
    }
    assert_eq!(wrong, 5);
}

/// Couper la connexion pendant le calcul n'efface pas l'échec.
#[tokio::test]
async fn essais_abandonnes() {
    let t = T::slow().await;
    for _ in 0..8 {
        t.sign_in_and_hang_up("faux").await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(t.sign_in(PASSWORD).await, StatusCode::TOO_MANY_REQUESTS);
}

/// Un calcul abandonné garde sa place jusqu'au bout : sinon, chaque essai coupé en lancerait
/// un de plus, et leur mémoire (19 Mo chacun) s'additionnerait sans limite.
#[tokio::test]
async fn essais_abandonnes_un_par_un() {
    let t = T::slow().await;
    for _ in 0..20 {
        t.sign_in_and_hang_up("faux").await;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    // Un seul calcul a eu lieu, donc un seul échec : la connexion reste possible.
    assert_eq!(t.sign_in(PASSWORD).await, StatusCode::OK);
}

/* ---------- Page d'un site ---------- */

#[tokio::test]
async fn liste_dit_si_la_page_par_defaut_existe() {
    let t = T::new().await;
    t.site("essai", &[("a.txt", b"a"), ("public/accueil.html", b"<p>1</p>")]).await;
    let found = async |path: &str| {
        let r = t.admin("GET", &format!("/_admin/api/sites/essai/files?path={path}"), None).await.json();
        r["index_ok"].clone()
    };
    assert_eq!((found("").await, found("public").await), (json!(false), json!(false)));
    t.admin("PUT", "/_admin/api/sites/essai", Some(json!({ "index": "public/accueil.html" }))).await;
    assert_eq!((found("").await, found("public").await), (json!(true), json!(true)));
}

#[tokio::test]
async fn telecharger_un_fichier_tel_quel() {
    let t = T::new().await;
    let page = b"<!-- note -->\n<p>  tel quel  </p>\n";
    t.site("essai", &[("été #1.html", page), ("img/a.txt", b"a")]).await;
    let get = async |path: &str| t.admin("GET", &format!("/_admin/api/sites/essai/download?path={path}"), None).await;
    let r = get("%C3%A9t%C3%A9%20%231.html").await;
    assert_eq!((r.status, &r.body[..]), (StatusCode::OK, &page[..]));
    assert_eq!(r.header("content-type"), "application/octet-stream");
    let name = r.header("content-disposition");
    assert!(name.starts_with("attachment") && name.contains("%C3%A9t%C3%A9%20%231.html"), "{name}");
    // Un dossier reste une archive, et rien ne sort du site.
    assert_eq!(get("img").await.header("content-type"), "application/zip");
    assert_eq!(get("..%2f..%2fadmin.json").await.status, StatusCode::BAD_REQUEST);
    assert_eq!(get("absent.txt").await.status, StatusCode::NOT_FOUND);
}

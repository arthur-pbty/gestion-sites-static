//! Fichiers de l'interface (styles, scripts, polices, icône), préparés une seule fois au démarrage :
//! assemblés, minifiés, compressés au maximum, puis nommés d'après leur contenu. Une nouvelle
//! version change l'adresse : le navigateur peut donc garder chaque fichier un an.

use std::{collections::HashMap, sync::OnceLock};

use axum::{
    body::Bytes,
    extract::Path as AxPath,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};

use crate::{
    compress,
    minify::{self, Kind},
    util::set_admin_headers,
};

/// Polices du portfolio (licence SIL OFL 1.1), servies par l'application : aucun service tiers.
const FONT: &str = "font/woff2";
const READY: [(&str, &str, &[u8]); 5] = [
    ("dm-sans.woff2", FONT, include_bytes!("../assets/fonts/dm-sans.woff2")),
    ("dm-mono-400.woff2", FONT, include_bytes!("../assets/fonts/dm-mono-400.woff2")),
    ("dm-mono-500.woff2", FONT, include_bytes!("../assets/fonts/dm-mono-500.woff2")),
    ("space-grotesk.woff2", FONT, include_bytes!("../assets/fonts/space-grotesk.woff2")),
    // Celle de tous les autres sites d'arthurp.fr.
    ("favicon.ico", "image/x-icon", include_bytes!("../assets/favicon.ico")),
];

const BASE_CSS: &str = include_str!("../assets/css/base.css");

/// Une seule feuille de style par page, avec seulement ce qu'elle utilise.
const STYLES: [(&str, &[&str]); 4] = [
    ("login.css", &[BASE_CSS, include_str!("../assets/css/login.css")]),
    ("legal.css", &[BASE_CSS, include_str!("../assets/css/legal.css")]),
    ("error.css", &[BASE_CSS, include_str!("../assets/css/error.css")]),
    ("admin.css", &[BASE_CSS, include_str!("../assets/css/admin.css")]),
];

const LANG_JS: &str = include_str!("../assets/js/lang.js");

const SCRIPTS: [(&str, &[&str]); 3] = [
    ("login.js", &[LANG_JS, include_str!("../assets/js/login.js")]),
    ("lang.js", &[LANG_JS]),
    (
        "admin.js",
        &[
            include_str!("../assets/js/admin/core.js"),
            include_str!("../assets/js/admin/dialogs.js"),
            include_str!("../assets/js/admin/home.js"),
            include_str!("../assets/js/admin/settings.js"),
            include_str!("../assets/js/admin/files.js"),
            include_str!("../assets/js/admin/highlight.js"),
            include_str!("../assets/js/admin/editor.js"),
            include_str!("../assets/js/admin/stats.js"),
            include_str!("../assets/js/admin/trash.js"),
            include_str!("../assets/js/admin/upload.js"),
            include_str!("../assets/js/admin/main.js"),
        ],
    ),
];

struct Asset {
    content_type: &'static str,
    raw: Bytes,
    br: Option<Bytes>,
}

#[derive(Default)]
pub struct Assets {
    /// `admin.3f2a….css` → contenu.
    files: HashMap<String, Asset>,
    /// `admin.css` → `/_admin/assets/admin.3f2a….css`.
    urls: HashMap<&'static str, String>,
}

/// Fichiers préparés au premier appel, fait au démarrage du serveur.
pub fn all() -> &'static Assets {
    static ALL: OnceLock<Assets> = OnceLock::new();
    ALL.get_or_init(Assets::build)
}

impl Assets {
    fn build() -> Self {
        let mut a = Self::default();
        for (name, content_type, data) in READY {
            a.add(name, content_type, Bytes::from_static(data), None);
        }
        // Les adresses des polices sont connues : le reste peut être préparé en parallèle.
        let ready: Vec<_> = std::thread::scope(|s| {
            let styles = STYLES.map(|(name, parts)| {
                let source = a.fill(&parts.concat());
                s.spawn(move || (name, "text/css; charset=utf-8", pack(source, Kind::Css)))
            });
            let scripts = SCRIPTS.map(|(name, parts)| {
                // Une fonction englobante : les noms internes peuvent être raccourcis.
                let source = format!("(()=>{{\"use strict\";\n{}\n}})();", parts.concat());
                s.spawn(move || (name, "text/javascript; charset=utf-8", pack(source, Kind::Js)))
            });
            styles.into_iter().chain(scripts).map(|t| t.join().unwrap()).collect()
        });
        for (name, content_type, (raw, br)) in ready {
            a.add(name, content_type, raw, Some(br));
        }
        a
    }

    fn add(&mut self, name: &'static str, content_type: &'static str, raw: Bytes, br: Option<Bytes>) {
        let hash: String = Sha256::digest(&raw)[..6].iter().map(|b| format!("{b:02x}")).collect();
        let (stem, ext) = name.rsplit_once('.').unwrap();
        let file = format!("{stem}.{hash}.{ext}");
        self.urls.insert(name, format!("/_admin/assets/{file}"));
        self.files.insert(file, Asset { content_type, raw, br });
    }

    /// Remplace les repères `{{admin.css}}` par l'adresse du fichier.
    pub fn fill(&self, text: &str) -> String {
        let mut out = text.to_string();
        for (name, url) in &self.urls {
            out = out.replace(&format!("{{{{{name}}}}}"), url);
        }
        out
    }
}

fn pack(source: String, kind: Kind) -> (Bytes, Bytes) {
    let raw = minify::minify(source.as_bytes(), kind).unwrap_or(source.into_bytes());
    let br = compress::brotli(&raw, compress::BEST);
    (raw.into(), br.into())
}

pub async fn serve(method: Method, h: HeaderMap, AxPath(file): AxPath<String>) -> Response {
    let Some(a) = all().files.get(&file) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut res = compress::respond(&method, &h, &a.raw, a.br.as_ref());
    let rh = res.headers_mut();
    set_admin_headers(rh);
    rh.insert(header::CONTENT_TYPE, HeaderValue::from_static(a.content_type));
    rh.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    res
}

#[cfg(test)]
mod tests {
    use super::SCRIPTS;

    const ADMIN: &str = include_str!("../assets/admin.html");

    fn admin_js() -> String {
        SCRIPTS.iter().find(|(n, _)| *n == "admin.js").unwrap().1.concat()
    }

    /// Morceaux de texte entre `start` et le guillemet suivant.
    fn quoted<'a>(text: &'a str, start: &str) -> Vec<&'a str> {
        text.split(start).skip(1).filter_map(|s| s.split('"').next()).collect()
    }

    /// Chaque icône demandée est dessinée dans la page, aucune n'est inutile, et aucun emoji
    /// ne sert d'icône (leur dessin change d'un appareil à l'autre).
    #[test]
    fn icones_dessinees() {
        let js = admin_js();
        let drawn = quoted(ADMIN, "<symbol id=\"i-");
        for name in quoted(&js, "icon(\"").into_iter().chain(quoted(ADMIN, "<use href=\"#i-")) {
            assert!(drawn.contains(&name), "icône absente : {name}");
        }
        for name in &drawn {
            let used = js.contains(&format!("\"{name}\"")) || ADMIN.contains(&format!("<use href=\"#i-{name}\""));
            assert!(used, "icône inutile : {name}");
        }
        let emoji = |c: &char| matches!(*c as u32, 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0xFE0F | 0xFF0B | 0x1F000..=0x1FAFF);
        for text in [js.as_str(), ADMIN] {
            let found: String = text.chars().filter(emoji).collect();
            assert!(found.is_empty(), "emoji : {found}");
        }
    }

    /// Chaque élément cherché par le script existe dans la page, une seule fois.
    #[test]
    fn elements_presents() {
        let ids = quoted(ADMIN, " id=\"");
        for id in quoted(&admin_js(), "$(\"") {
            assert_eq!(ids.iter().filter(|i| **i == id).count(), 1, "élément : {id}");
        }
    }
}

//! Minification à la volée (HTML, CSS, JS) avec cache mémoire.
//!
//! Le fichier d'origine n'est jamais modifié : l'admin édite son code lisible, les visiteurs
//! reçoivent la version minifiée. Le résultat est mis en cache et invalidé dès que le
//! fichier change (taille ou date de modification).
//! En cas d'erreur de syntaxe, le fichier est servi tel quel.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

use axum::body::Bytes;

/// Taille max d'un fichier à minifier (au-delà : servi tel quel).
const MAX_SOURCE: u64 = 8 * 1024 * 1024;
/// Taille totale max du cache.
const MAX_CACHE: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Html,
    Css,
    Js,
}

impl Kind {
    pub fn of(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        if name.ends_with(".min.js") || name.ends_with(".min.css") {
            return None; // déjà minifié
        }
        match name.rsplit_once('.')?.1 {
            "html" | "htm" => Some(Self::Html),
            "css" => Some(Self::Css),
            "js" | "mjs" => Some(Self::Js),
            _ => None,
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Html => "text/html; charset=utf-8",
            Self::Css => "text/css; charset=utf-8",
            Self::Js => "text/javascript; charset=utf-8",
        }
    }
}

#[derive(Clone)]
pub struct Entry {
    pub data: Bytes,
    pub modified: SystemTime,
    pub etag: String,
    len: u64,
}

#[derive(Default)]
pub struct Cache {
    map: Mutex<HashMap<PathBuf, Entry>>,
    size: Mutex<usize>,
}

impl Cache {
    /// Renvoie le contenu minifié (depuis le cache ou calculé), ou `None` s'il faut servir
    /// le fichier brut.
    pub async fn get(&self, path: &Path, kind: Kind) -> Option<Entry> {
        let meta = tokio::fs::metadata(path).await.ok()?;
        if meta.len() > MAX_SOURCE {
            return None;
        }
        let modified = meta.modified().ok()?;
        if let Some(e) = self.map.lock().unwrap().get(path) {
            if e.modified == modified && e.len == meta.len() {
                return Some(e.clone());
            }
        }
        let src = tokio::fs::read(path).await.ok()?;
        // Calcul CPU dans un thread dédié ; une éventuelle panique du minifieur est isolée.
        let out = tokio::task::spawn_blocking(move || minify(&src, kind).unwrap_or(src))
            .await
            .ok()?;
        let ts = modified
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let entry = Entry {
            etag: format!("\"m{:x}-{:x}\"", meta.len(), ts),
            data: Bytes::from(out),
            modified,
            len: meta.len(),
        };
        self.insert(path.to_path_buf(), entry.clone());
        Some(entry)
    }

    fn insert(&self, path: PathBuf, e: Entry) {
        let mut map = self.map.lock().unwrap();
        let mut size = self.size.lock().unwrap();
        if let Some(old) = map.remove(&path) {
            *size -= old.data.len();
        }
        if *size + e.data.len() > MAX_CACHE {
            map.clear(); // simple et suffisant : le cache se reconstruit à la demande
            *size = 0;
        }
        *size += e.data.len();
        map.insert(path, e);
    }

    /// Vide le cache (renommage/suppression de site, gros changements).
    pub fn clear(&self) {
        self.map.lock().unwrap().clear();
        *self.size.lock().unwrap() = 0;
    }
}

/// Minifie `src`. Renvoie `None` si le résultat n'est pas plus petit ou si le code
/// n'est pas analysable.
pub fn minify(src: &[u8], kind: Kind) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(src).ok()?;
    let out = match kind {
        Kind::Html => {
            let cfg = minify_html::Cfg {
                minify_css: true,
                minify_js: true,
                keep_closing_tags: true,
                keep_html_and_head_opening_tags: true,
                ..Default::default()
            };
            minify_html::minify(src, &cfg)
        }
        Kind::Css => css(text)?.into_bytes(),
        Kind::Js => js(text)?.into_bytes(),
    };
    (out.len() < src.len()).then_some(out)
}

fn css(code: &str) -> Option<String> {
    use lightningcss::stylesheet::{MinifyOptions, ParserOptions, PrinterOptions, StyleSheet};
    let mut sheet = StyleSheet::parse(code, ParserOptions::default()).ok()?;
    sheet.minify(MinifyOptions::default()).ok()?;
    let popt = PrinterOptions {
        minify: true,
        ..Default::default()
    };
    sheet.to_css(popt).ok().map(|r| r.code)
}

fn js(code: &str) -> Option<String> {
    use oxc_allocator::Allocator;
    use oxc_codegen::{Codegen, CodegenOptions};
    use oxc_minifier::{CompressOptions, MangleOptions, Minifier, MinifierOptions};
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    let allocator = Allocator::default();
    // Script classique d'abord (variables globales partagées entre fichiers conservées),
    // puis module ES si le fichier utilise import/export.
    let mut ret = Parser::new(&allocator, code, SourceType::cjs()).parse();
    if !ret.errors.is_empty() {
        ret = Parser::new(&allocator, code, SourceType::mjs()).parse();
    }
    if !ret.errors.is_empty() || ret.panicked {
        return None;
    }
    let mut program = ret.program;
    Minifier::new(MinifierOptions {
        // top_level: false → les noms globaux ne sont jamais renommés.
        mangle: Some(MangleOptions::default()),
        compress: Some(CompressOptions::safest()),
    })
    .minify(&allocator, &mut program);
    let opts = CodegenOptions {
        minify: true,
        ..CodegenOptions::default()
    };
    Some(Codegen::new().with_options(opts).build(&program).code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minifies() {
        let css = minify(b"body {\n  color: #ff0000;\n  margin: 0px;\n}\n", Kind::Css).unwrap();
        assert_eq!(String::from_utf8(css).unwrap(), "body{color:red;margin:0}");

        let js = String::from_utf8(
            minify(b"var globalCounter = 0;\nfunction increment(amount) {\n  var result = globalCounter + amount;\n  return result;\n}\n", Kind::Js).unwrap(),
        ).unwrap();
        assert!(
            js.contains("globalCounter") && js.contains("increment"),
            "{js}"
        );
        assert!(js.len() < 90, "{js}");

        let m = minify(
            b"import { a } from './a.js';\nexport const value = a + 1;\n",
            Kind::Js,
        )
        .unwrap();
        assert!(String::from_utf8(m).unwrap().contains("import"));

        let html = String::from_utf8(minify(
            b"<!doctype html>\n<html>\n  <head>\n    <style>\n      p { color: #ff0000; }\n    </style>\n  </head>\n  <body>\n    <!-- commentaire -->\n    <p>Bonjour   le monde</p>\n  </body>\n</html>\n",
            Kind::Html,
        ).unwrap()).unwrap();
        assert!(
            !html.contains("commentaire") && html.contains("p{color:red}"),
            "{html}"
        );

        // Code invalide : pas de minification (le fichier sera servi tel quel).
        assert!(minify(b"function ( {", Kind::Js).is_none());
        // HTML non UTF-8 : pas de panique.
        assert!(minify(b"<style>\xff</style>", Kind::Html).is_none());
    }
}

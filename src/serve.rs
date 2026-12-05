//! Service public des sites : `/nom/...` → `data/sites/nom/...`.

use axum::{
    body::Body,
    extract::{Request, State as AxState},
    http::{HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use std::net::SocketAddr;

use axum::extract::ConnectInfo;

use crate::{
    State, images, minify,
    sites::valid_name,
    stats,
    util::{client_ip, safe_rel},
};

/// Caractères à encoder dans un chemin d'URL de redirection.
const PATH_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'%')
    .add(b'\\');

const SANDBOX_CSP: &str = "sandbox allow-scripts allow-forms allow-popups \
allow-popups-to-escape-sandbox allow-modals allow-downloads";

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        "<!doctype html><meta charset=utf-8><title>404</title>\
         <body style=\"font-family:system-ui;display:grid;place-items:center;height:90vh;color:#555\">\
         <h1>404 — Page introuvable</h1></body>",
    )
        .into_response()
}

fn redirect(to: String) -> Response {
    Redirect::permanent(&to).into_response()
}

fn with_query(path: String, req: &Request) -> String {
    match req.uri().query() {
        Some(q) => format!("{path}?{q}"),
        None => path,
    }
}

pub async fn serve_site(
    AxState(st): AxState<State>,
    conn: ConnectInfo<SocketAddr>,
    req: Request,
) -> Response {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = req.uri().path().to_owned();
    let rest = path.strip_prefix('/').unwrap_or(&path);
    let (name, sub) = match rest.split_once('/') {
        Some((n, s)) => (n, Some(s)),
        None => (rest, None),
    };
    if !valid_name(name) {
        return not_found();
    }
    let Some(meta) = st.sites.get(name) else {
        return not_found();
    };
    let root = st.sites.dir(name);

    // `/nom` → `/nom/` : indispensable pour que les liens relatifs (css/, js/, img/...)
    // de chaque site se résolvent dans SON dossier, même si plusieurs sites ont des
    // fichiers portant le même nom.
    let Some(sub) = sub else {
        return redirect(with_query(format!("/{name}/"), &req));
    };

    let file = if sub.is_empty() {
        if meta.index.contains('/') {
            // Page par défaut dans un sous-dossier : on redirige pour que ses chemins
            // relatifs restent corrects.
            let enc = utf8_percent_encode(&meta.index, PATH_SET).to_string();
            return Redirect::temporary(&format!("/{name}/{enc}")).into_response();
        }
        root.join(&meta.index)
    } else {
        let Ok(decoded) = percent_decode_str(sub).decode_utf8() else {
            return not_found();
        };
        let Some(rel) = safe_rel(&decoded) else {
            return not_found();
        };
        // Fichiers cachés (.env, .git, .htaccess…) jamais servis, sauf .well-known.
        if rel.components().any(|c| {
            let s = c.as_os_str().to_string_lossy();
            s.starts_with('.') && s != ".well-known"
        }) {
            return not_found();
        }
        let p = root.join(rel);
        match tokio::fs::metadata(&p).await {
            Ok(m) if m.is_dir() => {
                if !sub.ends_with('/') {
                    return redirect(with_query(format!("{path}/"), &req));
                }
                p.join("index.html")
            }
            _ => p,
        }
    };

    if !tokio::fs::metadata(&file).await.is_ok_and(|m| m.is_file()) {
        // 404 personnalisée du site si elle existe.
        if let Ok(body) = tokio::fs::read(root.join("404.html")).await {
            return (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                body,
            )
                .into_response();
        }
        return not_found();
    }

    let is_html = file
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"));
    // Infos pour les statistiques, extraites avant que la requête soit consommée.
    let visit = (is_html && req.method() == Method::GET)
        .then(|| {
            let h = req.headers();
            let ua = h
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let prefetch = h.get("sec-purpose").or_else(|| h.get("purpose")).is_some();
            let skip = prefetch || stats::is_bot(&ua) || st.auth.is_admin(h, st.cfg.cookie_secure);
            let page = percent_decode_str(sub).decode_utf8_lossy().into_owned();
            // `/nom/` et `/nom/index.html` sont la même page.
            let page = if page == meta.index {
                String::new()
            } else {
                page
            };
            // Source : domaine du référent s'il est externe.
            let host = h
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let referrer = h
                .get(header::REFERER)
                .and_then(|v| v.to_str().ok())
                .and_then(|r| r.split_once("://"))
                .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""))
                .filter(|r| !r.is_empty() && !r.eq_ignore_ascii_case(host))
                .map(|r| {
                    let r = r
                        .rsplit_once('@')
                        .map_or(r, |(_, x)| x)
                        .to_ascii_lowercase();
                    r.strip_prefix("www.").map(str::to_string).unwrap_or(r)
                });
            let lang = h
                .get(header::ACCEPT_LANGUAGE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            (!skip).then(|| {
                (
                    format!("/{page}"),
                    client_ip(h, &conn, st.cfg.trust_proxy),
                    ua,
                    referrer,
                    lang,
                )
            })
        })
        .flatten();

    let webp = meta.images && images::is_convertible(&file);
    let accepts_webp = webp
        && req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("image/webp"));

    let mut res = if accepts_webp {
        let rel = file.strip_prefix(&root).unwrap_or(&file).to_path_buf();
        match st.images.variant(name, &rel, &file).await {
            Some(v) => serve_raw(&v, req).await,
            None => serve_raw(&file, req).await,
        }
    } else {
        match minify::Kind::of(&file).filter(|_| meta.minify) {
            Some(kind) => match st.minify.get(&file, kind).await {
                Some(entry) => minified_response(&req, kind, entry),
                None => serve_raw(&file, req).await,
            },
            None => serve_raw(&file, req).await,
        }
    };
    if webp {
        // Le contenu dépend de l'en-tête Accept (WebP ou original).
        res.headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Accept"));
    }
    if let Some((page, ip, ua, referrer, lang)) = visit {
        if matches!(res.status(), StatusCode::OK | StatusCode::NOT_MODIFIED) {
            st.stats.record(
                name,
                stats::Visit {
                    page: &page,
                    ip,
                    ua: &ua,
                    referrer,
                    accept_language: lang.as_deref(),
                },
            );
        }
    }
    let h = res.headers_mut();
    // Revalidation systématique (ETag/Last-Modified) : les mises à jour sont visibles
    // immédiatement, tout en répondant 304 sans renvoyer le contenu s'il n'a pas changé.
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if st.cfg.site_isolation {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(SANDBOX_CSP),
        );
        h.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
    }
    res
}

/// Fichier servi tel quel (streaming, Range, 304, fichiers .br/.gz pré-compressés).
async fn serve_raw(file: &std::path::Path, req: Request) -> Response {
    match ServeFile::new(file)
        .precompressed_br()
        .precompressed_gzip()
        .oneshot(req)
        .await
    {
        Ok(r) => r.map(Body::new),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Réponse depuis le cache de minification, avec gestion des requêtes conditionnelles.
fn minified_response(req: &Request, kind: minify::Kind, e: minify::Entry) -> Response {
    let h = req.headers();
    let not_modified = match h.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        Some(inm) => inm
            .split(',')
            .any(|t| t.trim() == e.etag || t.trim() == "*"),
        None => h
            .get(header::IF_MODIFIED_SINCE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| httpdate::parse_http_date(v).ok())
            .is_some_and(|since| {
                let secs = |t: std::time::SystemTime| {
                    t.duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                };
                secs(e.modified) <= secs(since)
            }),
    };
    let mut res = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else if req.method() == Method::HEAD {
        let mut r = StatusCode::OK.into_response();
        r.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(e.data.len()));
        r
    } else {
        Body::from(e.data).into_response()
    };
    let rh = res.headers_mut();
    rh.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(kind.content_type()),
    );
    if let Ok(v) = HeaderValue::from_str(&e.etag) {
        rh.insert(header::ETAG, v);
    }
    if let Ok(v) = HeaderValue::from_str(&httpdate::fmt_http_date(e.modified)) {
        rh.insert(header::LAST_MODIFIED, v);
    }
    res
}

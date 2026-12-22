//! Service public des sites : `/nom/...` → `data/sites/nom/...`.

use axum::{
    body::Body,
    extract::{Request, State as AxState},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use std::net::SocketAddr;

use axum::extract::ConnectInfo;

use crate::{
    State,
    cache::Entry,
    compress, images, minify, pages,
    sites::valid_name,
    stats,
    util::{add_vary, client_ip, not_modified, safe_rel},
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
    let Some(meta) = Some(name).filter(|n| valid_name(n)).and_then(|n| st.sites.get(n)) else {
        return pages::not_found(req.method(), req.headers(), None);
    };
    let root = st.sites.dir(name);
    // Page introuvable dans ce site : on propose son accueil, à condition qu'il existe.
    let not_found = async |method: &Method, h: &HeaderMap| {
        let home = tokio::fs::metadata(root.join(&meta.index)).await.is_ok_and(|m| m.is_file());
        pages::not_found(method, h, home.then_some(name))
    };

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
            return not_found(req.method(), req.headers()).await;
        };
        let Some(rel) = safe_rel(&decoded) else {
            return not_found(req.method(), req.headers()).await;
        };
        // Fichiers cachés (.env, .git, .htaccess…) jamais servis, sauf .well-known.
        if rel.components().any(|c| {
            let s = c.as_os_str().to_string_lossy();
            s.starts_with('.') && s != ".well-known"
        }) {
            return not_found(req.method(), req.headers()).await;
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
        // Page 404 du site s'il en a une.
        let page = root.join("404.html");
        let mut res = if let Some(e) = st.texts.get(&page, meta.minify).await {
            let mut res = compress::respond(req.method(), req.headers(), &e.raw, e.br.as_ref());
            res.headers_mut().insert(header::CONTENT_TYPE, e.content_type);
            res
        } else if let Ok(body) = tokio::fs::read(&page).await {
            ([(header::CONTENT_TYPE, "text/html")], body).into_response()
        } else {
            return not_found(req.method(), req.headers()).await;
        };
        *res.status_mut() = StatusCode::NOT_FOUND;
        site_headers(&st, &mut res);
        return res;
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

    // Reprise d'un téléchargement : depuis le disque, si le contenu y est identique.
    let partial = req.headers().contains_key(header::RANGE)
        && !(meta.minify && minify::Kind::of(&file).is_some());
    let mut res = if accepts_webp {
        let rel = file.strip_prefix(&root).unwrap_or(&file).to_path_buf();
        match st.images.variant(name, &rel, &file).await {
            Some(v) => serve_raw(&v, req).await,
            None => serve_raw(&file, req).await,
        }
    } else if !partial && let Some(e) = st.texts.get(&file, meta.minify).await {
        text_response(req.method(), req.headers(), &e)
    } else {
        serve_raw(&file, req).await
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
    site_headers(&st, &mut res);
    res
}

/// En-têtes communs à tout ce qu'un site envoie.
fn site_headers(st: &State, res: &mut Response) {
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

/// Réponse depuis la mémoire, ou « inchangé » si le navigateur a déjà cette version.
fn text_response(method: &Method, h: &HeaderMap, e: &Entry) -> Response {
    let mut res = if not_modified(h, &e.etag, Some(e.modified)) {
        let mut res = StatusCode::NOT_MODIFIED.into_response();
        add_vary(res.headers_mut(), "Accept-Encoding");
        res
    } else {
        compress::respond(method, h, &e.raw, e.br.as_ref())
    };
    let rh = res.headers_mut();
    rh.insert(header::CONTENT_TYPE, e.content_type.clone());
    rh.insert(header::ETAG, HeaderValue::from_str(&e.etag).unwrap());
    if let Ok(v) = HeaderValue::from_str(&httpdate::fmt_http_date(e.modified)) {
        rh.insert(header::LAST_MODIFIED, v);
    }
    res
}

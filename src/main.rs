mod auth;
mod files;
mod images;
mod minify;
mod preview;
mod serve;
mod sites;
mod stats;
mod util;

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post, put},
};
use tower_http::compression::{
    CompressionLayer,
    predicate::{DefaultPredicate, NotForContentType, Predicate},
};

pub struct Config {
    pub data_dir: PathBuf,
    pub sites_dir: PathBuf,
    pub tmp_dir: PathBuf,
    pub cookie_secure: bool,
    pub trust_proxy: bool,
    pub site_isolation: bool,
    pub max_upload: usize,
    pub max_unzip: u64,
}

pub struct AppState {
    pub cfg: Config,
    pub auth: auth::Auth,
    pub sites: sites::Sites,
    pub minify: minify::Cache,
    pub stats: stats::Stats,
    pub images: Arc<images::Images>,
    pub drafts: preview::Drafts,
}

pub type State = Arc<AppState>;

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

fn env_bool(key: &str, default: bool) -> bool {
    match std::env::var(key) {
        Ok(v) => matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"),
        Err(_) => default,
    }
}

fn main() {
    tracing_subscriber::fmt()
        .with_target(false)
        .with_max_level(tracing::Level::INFO)
        .init();

    let data_dir = PathBuf::from(env_or("DATA_DIR", "./data"));
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("reset-password") {
        if let Err(e) = auth::reset_password_cli(&data_dir) {
            eprintln!("Erreur : {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.len() > 1 {
        eprintln!("Usage : gestion-sites [reset-password]");
        std::process::exit(2);
    }

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(run(data_dir));
}

async fn run(data_dir: PathBuf) {
    let cfg = Config {
        sites_dir: data_dir.join("sites"),
        tmp_dir: data_dir.join("tmp"),
        data_dir,
        cookie_secure: env_bool("COOKIE_SECURE", true),
        trust_proxy: env_bool("TRUST_PROXY", false),
        site_isolation: env_bool("SITE_ISOLATION", false),
        max_upload: env_or("MAX_UPLOAD_MB", "1024")
            .parse::<usize>()
            .unwrap_or(1024)
            * 1024
            * 1024,
        max_unzip: env_or("MAX_UNZIP_MB", "4096")
            .parse::<u64>()
            .unwrap_or(4096)
            * 1024
            * 1024,
    };
    for d in [&cfg.data_dir, &cfg.sites_dir, &cfg.tmp_dir] {
        std::fs::create_dir_all(d).expect("impossible de créer le dossier de données");
    }
    // Nettoie les fichiers temporaires d'un éventuel arrêt brutal.
    if let Ok(rd) = std::fs::read_dir(&cfg.tmp_dir) {
        for e in rd.flatten() {
            let p = e.path();
            let _ = if p.is_dir() {
                std::fs::remove_dir_all(p)
            } else {
                std::fs::remove_file(p)
            };
        }
    }

    let auth = auth::Auth::load_or_init(&cfg.data_dir).expect("config admin");
    let sites = sites::Sites::load(&cfg.data_dir, &cfg.sites_dir).expect("sites.json");
    if !cfg.cookie_secure {
        tracing::warn!(
            "COOKIE_SECURE=0 : cookie de session envoyé aussi en HTTP (à n'utiliser qu'en local)"
        );
    }

    let state: State = Arc::new(AppState {
        stats: stats::Stats::load(&cfg.data_dir),
        images: Arc::new(images::Images::new(&cfg.data_dir)),
        drafts: preview::Drafts::default(),
        cfg,
        auth,
        sites,
        minify: minify::Cache::default(),
    });

    let max_upload = state.cfg.max_upload;
    let api = Router::new()
        .route("/me", get(auth::me))
        .route("/sites", get(sites::list).post(sites::create))
        .route("/sites/{name}", put(sites::update).delete(sites::remove))
        .route("/sites/{name}/rename-site", post(sites::rename))
        .route("/sites/{name}/stats", get(stats::get))
        .route("/sites/{name}/download", get(files::download))
        .route(
            "/sites/{name}/draft",
            put(preview::put_draft)
                .delete(preview::delete_draft)
                .layer(DefaultBodyLimit::max(files::MAX_EDIT + 1024)),
        )
        .route(
            "/sites/{name}/files",
            get(files::list).delete(files::remove),
        )
        .route(
            "/sites/{name}/content",
            get(files::read_content)
                .put(files::write_content)
                .layer(DefaultBodyLimit::max(files::MAX_EDIT + 1024)),
        )
        .route("/sites/{name}/mkdir", post(files::mkdir))
        .route("/sites/{name}/rename", post(files::rename))
        .route(
            "/sites/{name}/upload",
            post(files::upload).layer(DefaultBodyLimit::max(max_upload)),
        )
        .layer(axum::middleware::from_fn(util::admin_headers));

    let admin = Router::new()
        .route("/login", post(auth::login))
        .route("/logout", post(auth::logout))
        .route("/app.js", get(util::asset_js))
        .route("/lang.js", get(util::asset_lang_js))
        .route("/app.css", get(util::asset_css))
        .route("/fonts/{file}", get(util::asset_font))
        .route("/preview/{name}/", get(preview::preview_root))
        .route("/preview/{name}/{*path}", get(preview::preview))
        .nest("/api", api);

    let app = Router::new()
        .route("/", get(util::home))
        .route("/_admin", get(util::redirect_home))
        .route("/mentions-legales", get(util::mentions_legales))
        .route("/confidentialite", get(util::confidentialite))
        .route("/en", get(util::redirect_en))
        .route("/en/", get(util::home_en))
        .route("/en/legal-notice", get(util::legal_notice))
        .route("/en/privacy", get(util::privacy))
        .nest("/_admin", admin)
        .fallback(serve::serve_site)
        .layer(
            CompressionLayer::new().br(true).gzip(true).compress_when(
                DefaultPredicate::new()
                    .and(NotForContentType::const_new("video/"))
                    .and(NotForContentType::const_new("audio/"))
                    .and(NotForContentType::const_new("font/woff"))
                    .and(NotForContentType::const_new("application/zip"))
                    .and(NotForContentType::const_new("application/pdf")),
            ),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(state.clone());

    let bind = env_or("BIND", "127.0.0.1:8080");
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .unwrap_or_else(|e| panic!("bind {bind}: {e}"));
    tracing::info!("Serveur démarré sur http://{bind}");

    // Purge périodique des sessions expirées et des compteurs anti-bruteforce.
    let st = state.clone();
    tokio::spawn(async move {
        let mut t = tokio::time::interval(std::time::Duration::from_secs(300));
        loop {
            t.tick().await;
            st.auth.gc();
        }
    });
    // Sauvegarde des statistiques toutes les minutes.
    let st = state.clone();
    tokio::spawn(async move {
        let mut t = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            t.tick().await;
            st.stats.flush().await;
        }
    });

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .expect("serveur");
    state.stats.flush().await;
}

/// Arrêt propre sur Ctrl+C ou SIGTERM (`docker stop`).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("signal SIGTERM");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

mod assets;
mod auth;
mod cache;
mod compress;
mod files;
mod images;
mod minify;
mod overview;
mod pages;
mod preview;
mod search;
mod serve;
mod sites;
mod stats;
#[cfg(test)]
mod tests;
mod trash;
mod util;

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{delete, get, post, put},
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

/// Mémoire réservée aux fichiers texte des sites, prêts à partir.
const MAX_CACHE: usize = 128 * 1024 * 1024;

pub struct AppState {
    pub cfg: Config,
    pub auth: auth::Auth,
    pub sites: sites::Sites,
    pub texts: Arc<cache::TextCache>,
    pub stats: stats::Stats,
    pub images: Arc<images::Images>,
    pub drafts: preview::Drafts,
    pub trash: trash::Trash,
    /// Tenu pendant chaque modification des sites ou de la corbeille (voir `util::exclusive`).
    pub changes: tokio::sync::Mutex<()>,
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
    util::release_big_blocks();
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

impl Config {
    fn new(data_dir: PathBuf) -> Self {
        Self {
            sites_dir: data_dir.join("sites"),
            tmp_dir: data_dir.join("tmp"),
            data_dir,
            cookie_secure: true,
            trust_proxy: false,
            site_isolation: false,
            max_upload: 1024 * 1024 * 1024,
            max_unzip: 4096 * 1024 * 1024,
        }
    }

    fn from_env(data_dir: PathBuf) -> Self {
        let d = Self::new(data_dir);
        let mb = |key: &str| std::env::var(key).ok()?.parse::<u64>().ok();
        Self {
            cookie_secure: env_bool("COOKIE_SECURE", d.cookie_secure),
            trust_proxy: env_bool("TRUST_PROXY", d.trust_proxy),
            site_isolation: env_bool("SITE_ISOLATION", d.site_isolation),
            max_upload: mb("MAX_UPLOAD_MB").map_or(d.max_upload, |m| m as usize * 1024 * 1024),
            max_unzip: mb("MAX_UNZIP_MB").map_or(d.max_unzip, |m| m * 1024 * 1024),
            ..d
        }
    }
}

impl AppState {
    /// Prépare les dossiers et charge les données.
    fn open(cfg: Config) -> Result<State, String> {
        for d in [&cfg.data_dir, &cfg.sites_dir, &cfg.tmp_dir] {
            std::fs::create_dir_all(d).map_err(|e| format!("{} : {e}", d.display()))?;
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
        Ok(Arc::new(Self {
            auth: auth::Auth::load_or_init(&cfg.data_dir)?,
            sites: sites::Sites::load(&cfg.data_dir, &cfg.sites_dir)?,
            stats: stats::Stats::load(&cfg.data_dir),
            images: Arc::new(images::Images::new(&cfg.data_dir)),
            drafts: preview::Drafts::default(),
            trash: trash::Trash::load(&cfg.data_dir).map_err(|e| format!("corbeille : {e}"))?,
            changes: tokio::sync::Mutex::default(),
            texts: cache::TextCache::new(MAX_CACHE),
            cfg,
        }))
    }
}

/// Toutes les adresses du serveur.
fn app(state: State) -> Router {
    let max_upload = state.cfg.max_upload;
    let api = Router::new()
        .route("/me", get(auth::me))
        .route("/overview", get(overview::get))
        .route("/sites", get(sites::list).post(sites::create))
        .route("/sites/{name}", put(sites::update).delete(sites::remove))
        .route("/sites/{name}/rename-site", post(sites::rename))
        .route("/sites/{name}/stats", get(stats::get))
        .route("/sites/{name}/search", get(search::search))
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
        .route("/trash", get(trash::list).delete(trash::empty))
        .route("/trash/{id}", delete(trash::delete))
        .route("/trash/{id}/restore", post(trash::restore))
        .layer(axum::middleware::from_fn(util::admin_headers));

    let admin = Router::new()
        .route("/login", post(auth::login))
        .route("/logout", post(auth::logout))
        .route("/assets/{file}", get(assets::serve))
        .route("/preview/{name}/", get(preview::preview_root))
        .route("/preview/{name}/{*path}", get(preview::preview))
        .nest("/api", api);

    Router::new()
        .route("/", get(pages::home))
        .route("/_admin", get(pages::redirect_home))
        .route("/mentions-legales", get(pages::mentions_legales))
        .route("/confidentialite", get(pages::confidentialite))
        .route("/en", get(pages::redirect_en))
        .route("/en/", get(pages::home_en))
        .route("/en/legal-notice", get(pages::legal_notice))
        .route("/en/privacy", get(pages::privacy))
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
        .with_state(state)
}

async fn run(data_dir: PathBuf) {
    let state = AppState::open(Config::from_env(data_dir)).expect("données du serveur");
    pages::prepare();
    sites::refresh_all(&state);
    if !state.cfg.cookie_secure {
        tracing::warn!(
            "COOKIE_SECURE=0 : cookie de session envoyé aussi en HTTP (à n'utiliser qu'en local)"
        );
    }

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
            let st = st.clone();
            let _ = tokio::task::spawn_blocking(move || st.stats.flush()).await;
        }
    });
    // Corbeille : ce qui a plus de 30 jours s'efface, au démarrage puis toutes les heures.
    let st = state.clone();
    tokio::spawn(async move {
        let mut t = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            t.tick().await;
            let purged = util::exclusive(&st, |st| Ok(st.trash.purge(util::now()))).await;
            if let Ok(n @ 1..) = purged {
                tracing::info!("corbeille : {n} élément(s) de plus de 30 jours effacé(s)");
            }
        }
    });

    axum::serve(
        listener,
        app(state.clone()).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .expect("serveur");
    state.stats.flush();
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

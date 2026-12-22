//! Authentification de l'administrateur : mot de passe Argon2id, sessions côté serveur,
//! cookie HttpOnly/SameSite=Strict, jeton CSRF, vérification d'origine et anti-bruteforce.

use std::{
    collections::HashMap,
    io::Write,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    Json,
    extract::{ConnectInfo, FromRequestParts, State as AxState},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

use crate::{
    State,
    util::{ApiError, client_ip},
};

const IDLE_TIMEOUT: Duration = Duration::from_secs(2 * 3600);
const ABSOLUTE_TIMEOUT: Duration = Duration::from_secs(12 * 3600);
const MAX_SESSIONS: usize = 32;
const MAX_FAILS: u32 = 5;
const FAIL_WINDOW: Duration = Duration::from_secs(15 * 60);
const LOCK_TIME: Duration = Duration::from_secs(15 * 60);
const MIN_PASSWORD_LEN: usize = 12;

#[derive(Serialize, Deserialize)]
struct AdminFile {
    username: String,
    password_hash: String,
}

struct Session {
    csrf: String,
    created: Instant,
    last_seen: Instant,
}

#[derive(Default)]
struct Attempts {
    fails: u32,
    first_fail: Option<Instant>,
    locked_until: Option<Instant>,
}

pub struct Auth {
    username: String,
    password_hash: String,
    sessions: Mutex<HashMap<[u8; 32], Session>>,
    attempts: Mutex<HashMap<IpAddr, Attempts>>,
    /// Un seul calcul Argon2 à la fois : protège le processeur et la mémoire, et garantit
    /// qu'aucun échec n'est encore à noter quand le blocage est vérifié.
    hash_slot: Arc<Semaphore>,
    /// Hash factice pour garder un temps de réponse constant si l'utilisateur est inconnu.
    dummy_hash: String,
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    rand::fill(&mut b[..]);
    b
}

fn hex(bytes: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 15) as usize] as char);
    }
    s
}

fn token_key(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

fn hash_password(pw: &str) -> Result<String, String> {
    Argon2::default()
        .hash_password(pw.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

fn generate_password() -> String {
    // Alphabet sans caractères ambigus ; échantillonnage par rejet pour éviter tout biais.
    const A: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut out = String::new();
    while out.len() < 20 {
        for b in random_bytes::<32>() {
            if (b as usize) < 256 - 256 % A.len() && out.len() < 20 {
                out.push(A[b as usize % A.len()] as char);
            }
        }
    }
    out
}

fn admin_path(data_dir: &Path) -> PathBuf {
    data_dir.join("admin.json")
}

fn write_admin(data_dir: &Path, f: &AdminFile) -> std::io::Result<()> {
    let path = admin_path(data_dir);
    let tmp = path.with_extension("json.tmp");
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(serde_json::to_string_pretty(f).unwrap().as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(tmp, path)
}

/// Commande `gestion-sites reset-password` : définit identifiant + mot de passe.
pub fn reset_password_cli(data_dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    print!("Identifiant admin [admin] : ");
    std::io::stdout().flush().ok();
    let mut user = String::new();
    std::io::stdin()
        .read_line(&mut user)
        .map_err(|e| e.to_string())?;
    let user = match user.trim() {
        "" => "admin".to_string(),
        u => u.to_string(),
    };
    let pw = rpassword::prompt_password("Nouveau mot de passe : ").map_err(|e| e.to_string())?;
    if pw.chars().count() < MIN_PASSWORD_LEN {
        return Err(format!(
            "le mot de passe doit faire au moins {MIN_PASSWORD_LEN} caractères"
        ));
    }
    let pw2 = rpassword::prompt_password("Confirmer : ").map_err(|e| e.to_string())?;
    if pw != pw2 {
        return Err("les mots de passe ne correspondent pas".into());
    }
    let f = AdminFile {
        username: user,
        password_hash: hash_password(&pw)?,
    };
    write_admin(data_dir, &f).map_err(|e| e.to_string())?;
    println!("Mot de passe mis à jour. Redémarrez le serveur pour l'appliquer.");
    Ok(())
}

impl Auth {
    pub fn load_or_init(data_dir: &Path) -> Result<Self, String> {
        let path = admin_path(data_dir);
        let f: AdminFile = match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).map_err(|e| format!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let pw = generate_password();
                let f = AdminFile {
                    username: "admin".into(),
                    password_hash: hash_password(&pw)?,
                };
                write_admin(data_dir, &f).map_err(|e| e.to_string())?;
                eprintln!("\n=== Compte administrateur créé ===");
                eprintln!("  Identifiant  : admin");
                eprintln!("  Mot de passe : {pw}");
                eprintln!("  Notez-le ! Pour le changer : gestion-sites reset-password\n");
                f
            }
            Err(e) => return Err(e.to_string()),
        };
        PasswordHash::new(&f.password_hash).map_err(|e| format!("hash invalide : {e}"))?;
        Ok(Self {
            username: f.username,
            password_hash: f.password_hash,
            sessions: Mutex::new(HashMap::new()),
            attempts: Mutex::new(HashMap::new()),
            hash_slot: Arc::new(Semaphore::new(1)),
            dummy_hash: hash_password("dummy-password-for-timing")?,
        })
    }

    pub fn gc(&self) {
        let now = Instant::now();
        self.sessions.lock().unwrap().retain(|_, s| {
            now.duration_since(s.last_seen) < IDLE_TIMEOUT
                && now.duration_since(s.created) < ABSOLUTE_TIMEOUT
        });
        self.attempts.lock().unwrap().retain(|_, a| {
            a.locked_until.is_some_and(|t| t > now)
                || a.first_fail
                    .is_some_and(|t| now.duration_since(t) < FAIL_WINDOW)
        });
    }

    /// Renvoie le jeton CSRF si la session est valide (et la prolonge).
    fn check(&self, token: &str) -> Option<String> {
        let key = token_key(token);
        let mut map = self.sessions.lock().unwrap();
        let now = Instant::now();
        let s = map.get_mut(&key)?;
        if now.duration_since(s.last_seen) >= IDLE_TIMEOUT
            || now.duration_since(s.created) >= ABSOLUTE_TIMEOUT
        {
            map.remove(&key);
            return None;
        }
        s.last_seen = now;
        Some(s.csrf.clone())
    }

    /// Indique si la requête vient de l'admin connecté (sans prolonger la session).
    pub fn is_admin(&self, headers: &HeaderMap, secure: bool) -> bool {
        read_cookie(headers, cookie_name(secure))
            .is_some_and(|t| self.sessions.lock().unwrap().contains_key(&token_key(t)))
    }

    fn create_session(&self) -> String {
        let token = hex(&random_bytes::<32>());
        let csrf = hex(&random_bytes::<32>());
        let now = Instant::now();
        let mut map = self.sessions.lock().unwrap();
        if map.len() >= MAX_SESSIONS {
            if let Some(oldest) = map.iter().min_by_key(|(_, s)| s.last_seen).map(|(k, _)| *k) {
                map.remove(&oldest);
            }
        }
        map.insert(
            token_key(&token),
            Session {
                csrf,
                created: now,
                last_seen: now,
            },
        );
        token
    }

    fn destroy(&self, token: &str) {
        self.sessions.lock().unwrap().remove(&token_key(token));
    }

    /// Secondes restantes de blocage pour cette IP, s'il y en a.
    fn locked_for(&self, ip: IpAddr) -> Option<u64> {
        let map = self.attempts.lock().unwrap();
        let until = map.get(&ip)?.locked_until?;
        let now = Instant::now();
        (until > now).then(|| (until - now).as_secs() + 1)
    }

    fn record_fail(&self, ip: IpAddr) {
        let mut map = self.attempts.lock().unwrap();
        if map.len() > 50_000 {
            map.clear(); // borne mémoire en cas d'attaque distribuée
        }
        let now = Instant::now();
        let a = map.entry(ip).or_default();
        if a.first_fail
            .is_none_or(|t| now.duration_since(t) >= FAIL_WINDOW)
        {
            a.fails = 0;
            a.first_fail = Some(now);
        }
        a.fails += 1;
        if a.fails >= MAX_FAILS {
            a.locked_until = Some(now + LOCK_TIME);
            a.fails = 0;
            a.first_fail = None;
            tracing::warn!("trop d'échecs de connexion, IP {ip} bloquée 15 min");
        }
    }

    fn clear_fails(&self, ip: IpAddr) {
        self.attempts.lock().unwrap().remove(&ip);
    }
}

fn cookie_name(secure: bool) -> &'static str {
    if secure { "__Host-sid" } else { "sid" }
}

fn read_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Vérifie que la requête provient bien de notre propre page (défense CSRF en profondeur).
fn same_origin(headers: &HeaderMap) -> bool {
    if let Some(site) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        if site != "same-origin" && site != "none" {
            return false;
        }
    }
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true; // anciens navigateurs / outils : le jeton CSRF reste obligatoire
    };
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let origin_host = origin
        .to_str()
        .ok()
        .and_then(|o| o.split_once("://"))
        .map(|(_, h)| h);
    matches!((origin_host, host), (Some(o), Some(h)) if o.eq_ignore_ascii_case(h))
}

fn unauthorized() -> Response {
    ApiError(
        StatusCode::UNAUTHORIZED,
        "Session expirée, reconnectez-vous".into(),
    )
    .into_response()
}

/// Session facultative (utilisée par la page `/`).
pub struct MaybeSession(pub Option<String>);

impl FromRequestParts<State> for MaybeSession {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(parts: &mut Parts, st: &State) -> Result<Self, Self::Rejection> {
        let name = cookie_name(st.cfg.cookie_secure);
        Ok(Self(
            read_cookie(&parts.headers, name).and_then(|t| st.auth.check(t)),
        ))
    }
}

/// Session obligatoire. Pour toute méthode modifiante, exige aussi le bon jeton CSRF
/// dans l'en-tête `X-CSRF-Token` et une origine identique.
pub struct Admin {
    token: String,
    csrf: String,
}

impl FromRequestParts<State> for Admin {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, st: &State) -> Result<Self, Self::Rejection> {
        let name = cookie_name(st.cfg.cookie_secure);
        let token = read_cookie(&parts.headers, name).ok_or_else(unauthorized)?;
        let csrf = st.auth.check(token).ok_or_else(unauthorized)?;
        if !matches!(parts.method, Method::GET | Method::HEAD) {
            let given = parts
                .headers
                .get("x-csrf-token")
                .map(|v| v.as_bytes())
                .unwrap_or_default();
            if !bool::from(given.ct_eq(csrf.as_bytes())) || !same_origin(&parts.headers) {
                return Err(
                    ApiError(StatusCode::FORBIDDEN, "Requête refusée (CSRF)".into())
                        .into_response(),
                );
            }
        }
        Ok(Self {
            token: token.to_string(),
            csrf,
        })
    }
}

#[derive(Deserialize)]
pub struct LoginBody {
    username: String,
    password: String,
}

pub async fn login(
    AxState(st): AxState<State>,
    conn: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Response {
    if !same_origin(&headers) {
        return ApiError(StatusCode::FORBIDDEN, "Origine refusée".into()).into_response();
    }
    let ip = client_ip(&headers, &conn, st.cfg.trust_proxy);
    let locked = || {
        let secs = st.auth.locked_for(ip)?;
        let mut r = ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            format!(
                "Trop de tentatives. Réessayez dans {} min.",
                secs.div_ceil(60)
            ),
        )
        .into_response();
        r.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(secs));
        Some(r)
    };
    if let Some(r) = locked() {
        return r;
    }
    if body.username.len() > 128 || body.password.len() > 1024 {
        return ApiError::bad("Identifiants invalides").into_response();
    }

    let Ok(slot) = st.auth.hash_slot.clone().acquire_owned().await else {
        return ApiError::internal("semaphore").into_response();
    };
    // Des essais envoyés en même temps ont pu échouer pendant l'attente de la place.
    if let Some(r) = locked() {
        return r;
    }
    let st2 = st.clone();
    let ok = tokio::task::spawn_blocking(move || {
        // La place est gardée et l'échec noté ici : si le visiteur coupe la connexion,
        // rien de ce qui suit l'attente du calcul ne s'exécute.
        let _slot = slot;
        let a = &st2.auth;
        let user_ok: bool = body.username.as_bytes().ct_eq(a.username.as_bytes()).into();
        // Toujours calculer un hash, même si l'identifiant est faux (temps constant).
        let hash = if user_ok {
            &a.password_hash
        } else {
            &a.dummy_hash
        };
        let pw_ok = PasswordHash::new(hash)
            .map(|h| {
                Argon2::default()
                    .verify_password(body.password.as_bytes(), &h)
                    .is_ok()
            })
            .unwrap_or(false);
        let ok = user_ok && pw_ok;
        if !ok {
            a.record_fail(ip);
            tracing::warn!("échec de connexion depuis {ip}");
        }
        ok
    })
    .await
    .unwrap_or(false);

    if !ok {
        return ApiError(
            StatusCode::UNAUTHORIZED,
            "Identifiant ou mot de passe incorrect".into(),
        )
        .into_response();
    }

    st.auth.clear_fails(ip);
    // Anti-fixation : on détruit toute session existante et on en crée une neuve.
    let name = cookie_name(st.cfg.cookie_secure);
    if let Some(old) = read_cookie(&headers, name) {
        st.auth.destroy(old);
    }
    let token = st.auth.create_session();
    tracing::info!("connexion admin réussie depuis {ip}");
    let secure = if st.cfg.cookie_secure { "; Secure" } else { "" };
    let cookie = format!(
        "{name}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{secure}",
        ABSOLUTE_TIMEOUT.as_secs()
    );
    let mut res = Json(json!({ "ok": true })).into_response();
    res.headers_mut()
        .insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

pub async fn logout(AxState(st): AxState<State>, admin: Admin) -> Response {
    st.auth.destroy(&admin.token);
    let name = cookie_name(st.cfg.cookie_secure);
    let secure = if st.cfg.cookie_secure { "; Secure" } else { "" };
    let cookie = format!("{name}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{secure}");
    let mut res = Json(json!({ "ok": true })).into_response();
    res.headers_mut()
        .insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
    res
}

pub async fn me(AxState(st): AxState<State>, admin: Admin) -> Json<serde_json::Value> {
    Json(json!({ "username": st.auth.username, "csrf": admin.csrf }))
}

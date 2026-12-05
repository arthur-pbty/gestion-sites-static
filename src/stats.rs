//! Statistiques de visites par site, respectueuses de la vie privée :
//! - aucun cookie, aucune IP stockée ;
//! - un visiteur unique = empreinte SHA-256(sel du jour + site + IP + navigateur),
//!   le sel change chaque jour : impossible de suivre quelqu'un d'un jour à l'autre ;
//! - seules les pages HTML comptent (pas les images/CSS/JS), robots exclus,
//!   visites de l'admin connecté exclues.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json,
    extract::{Path as AxPath, Query, State as AxState},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{State, auth::Admin, util::ApiResult};

/// Durée de conservation des statistiques.
const RETENTION_DAYS: u32 = 3 * 365;
/// Nombre max de pages distinctes suivies par site et par jour.
const MAX_PAGES: usize = 300;
const OTHER: &str = "(autres pages)";

#[derive(Default, Serialize, Deserialize, Clone)]
struct Day {
    views: u64,
    visitors: u64,
    #[serde(default)]
    pages: HashMap<String, u64>,
}

#[derive(Default, Serialize, Deserialize)]
struct Inner {
    /// Jour courant (jours depuis 1970, UTC).
    day: u32,
    salt: String,
    /// Empreintes des visiteurs déjà vus aujourd'hui.
    seen: HashSet<u64>,
    sites: HashMap<String, BTreeMap<u32, Day>>,
    #[serde(skip)]
    dirty: bool,
}

pub struct Stats {
    inner: Mutex<Inner>,
    file: PathBuf,
}

/// Fuseau horaire des statistiques : variable `TZ` (ex. `Europe/Paris`), sinon celui du système.
fn tz() -> &'static jiff::tz::TimeZone {
    static TZ: std::sync::OnceLock<jiff::tz::TimeZone> = std::sync::OnceLock::new();
    TZ.get_or_init(|| {
        std::env::var("TZ")
            .ok()
            .and_then(|n| jiff::tz::TimeZone::get(n.trim_start_matches(':')).ok())
            .unwrap_or_else(jiff::tz::TimeZone::system)
    })
}

/// Jour courant (jours depuis 1970-01-01) dans le fuseau configuré.
fn today() -> u32 {
    let d = tz().to_datetime(jiff::Timestamp::now()).date();
    jiff::civil::date(1970, 1, 1)
        .until(d)
        .map(|s| s.get_days().max(0) as u32)
        .unwrap_or_else(|_| {
            (SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) / 86_400)
                as u32
        })
}

fn new_salt() -> String {
    let mut b = [0u8; 16];
    rand::fill(&mut b[..]);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Jours depuis 1970 → "AAAA-MM-JJ" (algorithme de H. Hinnant).
fn date_str(days: u32) -> String {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn is_bot(ua: &str) -> bool {
    if ua.is_empty() {
        return true;
    }
    let ua = ua.to_ascii_lowercase();
    [
        "bot", "crawl", "spider", "slurp", "curl", "wget", "python", "go-http", "java/",
        "headless", "lighthouse", "preview", "facebookexternalhit", "monitor", "uptime", "scan",
    ]
    .iter()
    .any(|k| ua.contains(k))
}

impl Inner {
    fn rotate(&mut self) {
        let t = today();
        if self.day != t || self.salt.is_empty() {
            self.day = t;
            self.salt = new_salt();
            self.seen.clear();
            let min = t.saturating_sub(RETENTION_DAYS);
            for days in self.sites.values_mut() {
                days.retain(|d, _| *d >= min);
            }
            self.dirty = true;
        }
    }
}

impl Stats {
    pub fn load(data_dir: &std::path::Path) -> Self {
        let file = data_dir.join("stats.json");
        let inner = std::fs::read_to_string(&file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self { inner: Mutex::new(inner), file }
    }

    /// Enregistre une vue de page HTML.
    pub fn record(&self, site: &str, page: &str, ip: std::net::IpAddr, ua: &str) {
        let mut g = self.inner.lock().unwrap();
        g.rotate();
        let mut h = Sha256::new();
        h.update(g.salt.as_bytes());
        h.update(site.as_bytes());
        h.update([0]);
        h.update(ip.to_string().as_bytes());
        h.update([0]);
        h.update(ua.as_bytes());
        let digest = h.finalize();
        let id = u64::from_le_bytes(digest[..8].try_into().unwrap());
        let new_visitor = g.seen.insert(id);
        let today = g.day;
        let day = g.sites.entry(site.to_string()).or_default().entry(today).or_default();
        day.views += 1;
        if new_visitor {
            day.visitors += 1;
        }
        let key = if day.pages.len() < MAX_PAGES || day.pages.contains_key(page) { page } else { OTHER };
        *day.pages.entry(key.to_string()).or_default() += 1;
        g.dirty = true;
    }

    pub fn rename(&self, from: &str, to: &str) {
        let mut g = self.inner.lock().unwrap();
        if let Some(v) = g.sites.remove(from) {
            g.sites.insert(to.to_string(), v);
            g.dirty = true;
        }
    }

    pub fn remove(&self, site: &str) {
        let mut g = self.inner.lock().unwrap();
        if g.sites.remove(site).is_some() {
            g.dirty = true;
        }
    }

    /// Sauvegarde sur disque si nécessaire (appelé périodiquement et à l'arrêt).
    pub async fn flush(&self) {
        let snapshot = {
            let mut g = self.inner.lock().unwrap();
            if !g.dirty {
                return;
            }
            g.dirty = false;
            serde_json::to_string(&*g).unwrap_or_default()
        };
        let tmp = self.file.with_extension("json.tmp");
        if tokio::fs::write(&tmp, snapshot).await.is_ok() {
            if let Err(e) = tokio::fs::rename(&tmp, &self.file).await {
                tracing::error!("sauvegarde des statistiques : {e}");
            }
        }
    }
}

#[derive(Deserialize)]
pub struct StatsQuery {
    #[serde(default = "default_days")]
    days: u32,
}

fn default_days() -> u32 {
    30
}

pub async fn get(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<StatsQuery>,
) -> ApiResult<Json<Value>> {
    st.sites.require(&name)?;
    let n = q.days.clamp(1, 366 * 3);
    let mut g = st.stats.inner.lock().unwrap();
    g.rotate();
    let t = g.day;
    let empty = BTreeMap::new();
    let site = g.sites.get(&name).unwrap_or(&empty);
    let start = t.saturating_sub(n - 1);
    let mut days = Vec::with_capacity(n as usize);
    let (mut views, mut visitors) = (0u64, 0u64);
    let mut pages: HashMap<&str, u64> = HashMap::new();
    for d in start..=t {
        let day = site.get(&d);
        let (v, u) = day.map(|x| (x.views, x.visitors)).unwrap_or((0, 0));
        views += v;
        visitors += u;
        if let Some(x) = day {
            for (p, c) in &x.pages {
                *pages.entry(p.as_str()).or_default() += c;
            }
        }
        days.push(json!({ "date": date_str(d), "views": v, "visitors": u }));
    }
    let mut top: Vec<(&str, u64)> = pages.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    top.truncate(10);
    let today = site.get(&t).cloned().unwrap_or_default();
    Ok(Json(json!({
        "days": days,
        "views": views,
        "visitors": visitors,
        "today": { "views": today.views, "visitors": today.visitors },
        "top": top.iter().map(|(p, c)| json!({ "path": p, "views": c })).collect::<Vec<_>>(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date_str(0), "1970-01-01");
        assert_eq!(date_str(20_454), "2026-01-01");
        assert_eq!(date_str(11_016), "2000-02-29");
    }

    #[test]
    fn bots() {
        assert!(is_bot("Googlebot/2.1"));
        assert!(is_bot("curl/8.0"));
        assert!(!is_bot("Mozilla/5.0 (X11; Linux x86_64) Firefox/140.0"));
    }
}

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
    /// Vues et visiteurs heure par heure (24 cases, heure locale).
    #[serde(default)]
    hours_views: Vec<u64>,
    #[serde(default)]
    hours_visitors: Vec<u64>,
    /// Répartition des visiteurs (comptés à leur première page du jour).
    #[serde(default)]
    sources: HashMap<String, u64>,
    #[serde(default)]
    devices: HashMap<String, u64>,
    #[serde(default)]
    browsers: HashMap<String, u64>,
    #[serde(default)]
    systems: HashMap<String, u64>,
    #[serde(default)]
    countries: HashMap<String, u64>,
}

/// Informations sur une visite, extraites des en-têtes HTTP.
pub struct Visit<'a> {
    pub page: &'a str,
    pub ip: std::net::IpAddr,
    pub ua: &'a str,
    /// Domaine du site d'où vient le visiteur (déjà filtré : externe uniquement).
    pub referrer: Option<String>,
    pub accept_language: Option<&'a str>,
}

fn bump(map: &mut HashMap<String, u64>, key: &str) {
    let key = if map.len() < MAX_PAGES || map.contains_key(key) {
        key
    } else {
        "Autres"
    };
    *map.entry(key.to_string()).or_default() += 1;
}

pub fn device(ua: &str) -> &'static str {
    if ua.contains("iPad")
        || ua.contains("Tablet")
        || (ua.contains("Android") && !ua.contains("Mobile"))
    {
        "Tablette"
    } else if ua.contains("Mobi") || ua.contains("iPhone") || ua.contains("Android") {
        "Mobile"
    } else {
        "Ordinateur"
    }
}

pub fn browser(ua: &str) -> &'static str {
    if ua.contains("Edg/") || ua.contains("EdgA/") || ua.contains("EdgiOS/") {
        "Edge"
    } else if ua.contains("OPR/") || ua.contains("Opera") {
        "Opera"
    } else if ua.contains("SamsungBrowser/") {
        "Samsung Internet"
    } else if ua.contains("Firefox/") || ua.contains("FxiOS/") {
        "Firefox"
    } else if ua.contains("Chrome/") || ua.contains("CriOS/") || ua.contains("Chromium/") {
        "Chrome"
    } else if ua.contains("Safari/") {
        "Safari"
    } else {
        "Autre"
    }
}

pub fn system(ua: &str) -> &'static str {
    if ua.contains("iPhone") || ua.contains("iPad") || ua.contains("iPod") {
        "iOS"
    } else if ua.contains("Android") {
        "Android"
    } else if ua.contains("Windows") {
        "Windows"
    } else if ua.contains("Mac OS X") || ua.contains("Macintosh") {
        "macOS"
    } else if ua.contains("CrOS") {
        "ChromeOS"
    } else if ua.contains("Linux") {
        "Linux"
    } else {
        "Autre"
    }
}

/// Pays déduit de la langue du navigateur (ex. `fr-FR` → `FR`). Sans base de géolocalisation
/// IP, c'est une approximation : un Belge francophone peut annoncer `fr-FR`.
pub fn country(accept_language: Option<&str>) -> String {
    accept_language
        .into_iter()
        .flat_map(|h| h.split(','))
        .filter_map(|part| part.split(';').next())
        .filter_map(|tag| tag.trim().split(['-', '_']).nth(1).map(str::to_string))
        .find(|r| r.len() == 2 && r.bytes().all(|b| b.is_ascii_alphabetic()))
        .map(|r| r.to_ascii_uppercase())
        .unwrap_or_else(|| "??".to_string())
}

#[derive(Default, Serialize, Deserialize)]
struct Inner {
    /// Jour courant (jours depuis 1970, UTC).
    day: u32,
    salt: String,
    /// Empreintes des visiteurs déjà vus aujourd'hui.
    seen: HashSet<u64>,
    /// Heure courante (jour * 24 + heure) et visiteurs vus pendant cette heure.
    #[serde(default)]
    hour: u32,
    #[serde(default)]
    seen_hour: HashSet<u64>,
    sites: HashMap<String, BTreeMap<u32, Day>>,
    #[serde(skip)]
    dirty: bool,
}

pub struct Stats {
    inner: Mutex<Inner>,
    file: PathBuf,
    /// Une seule écriture du fichier à la fois.
    saving: Mutex<()>,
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
    now_local().0
}

/// (jour, heure) locaux.
fn now_local() -> (u32, u32) {
    let dt = tz().to_datetime(jiff::Timestamp::now());
    (day_index(dt.date()), dt.hour().clamp(0, 23) as u32)
}

fn day_index(d: jiff::civil::Date) -> u32 {
    jiff::civil::date(1970, 1, 1)
        .until(d)
        .map(|s| s.get_days().max(0) as u32)
        .unwrap_or_else(|_| {
            (SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
                / 86_400) as u32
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
        "bot",
        "crawl",
        "spider",
        "slurp",
        "curl",
        "wget",
        "python",
        "go-http",
        "java/",
        "headless",
        "lighthouse",
        "preview",
        "facebookexternalhit",
        "monitor",
        "uptime",
        "scan",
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
        Self {
            inner: Mutex::new(inner),
            file,
            saving: Mutex::default(),
        }
    }

    /// Enregistre une vue de page HTML.
    pub fn record(&self, site: &str, v: Visit<'_>) {
        let (_, hour) = now_local();
        let mut g = self.inner.lock().unwrap();
        g.rotate();
        let mut h = Sha256::new();
        h.update(g.salt.as_bytes());
        h.update(site.as_bytes());
        h.update([0]);
        h.update(v.ip.to_string().as_bytes());
        h.update([0]);
        h.update(v.ua.as_bytes());
        let digest = h.finalize();
        let id = u64::from_le_bytes(digest[..8].try_into().unwrap());
        let new_visitor = g.seen.insert(id);
        let hour_key = g.day * 24 + hour;
        if g.hour != hour_key {
            g.hour = hour_key;
            g.seen_hour.clear();
        }
        let new_in_hour = g.seen_hour.insert(id);
        let today = g.day;
        let day = g
            .sites
            .entry(site.to_string())
            .or_default()
            .entry(today)
            .or_default();
        day.views += 1;
        if day.hours_views.len() != 24 {
            day.hours_views.resize(24, 0);
            day.hours_visitors.resize(24, 0);
        }
        day.hours_views[hour as usize] += 1;
        if new_in_hour {
            day.hours_visitors[hour as usize] += 1;
        }
        if new_visitor {
            day.visitors += 1;
            bump(
                &mut day.sources,
                v.referrer.as_deref().unwrap_or("Accès direct"),
            );
            bump(&mut day.devices, device(v.ua));
            bump(&mut day.browsers, browser(v.ua));
            bump(&mut day.systems, system(v.ua));
            bump(&mut day.countries, &country(v.accept_language));
        }
        let page = v.page;
        let key = if day.pages.len() < MAX_PAGES || day.pages.contains_key(page) {
            page
        } else {
            OTHER
        };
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

    /// Visiteurs des 7 derniers jours, aujourd'hui compris : les dates, puis chaque site.
    pub fn week(&self) -> ([String; 7], HashMap<String, [u64; 7]>) {
        let mut g = self.inner.lock().unwrap();
        g.rotate();
        let first = g.day.saturating_sub(6);
        let days = std::array::from_fn(|i| date_str(first + i as u32));
        let series = |d: &BTreeMap<u32, Day>| {
            std::array::from_fn(|i| d.get(&(first + i as u32)).map_or(0, |d| d.visitors))
        };
        (days, g.sites.iter().map(|(name, d)| (name.clone(), series(d))).collect())
    }

    /// Statistiques d'un site, à garder avec lui dans la corbeille.
    pub fn export(&self, site: &str) -> Value {
        let g = self.inner.lock().unwrap();
        g.sites.get(site).and_then(|d| serde_json::to_value(d).ok()).unwrap_or_default()
    }

    /// Remet les statistiques d'un site restauré.
    pub fn import(&self, site: &str, days: Value) {
        if let Ok(days) = serde_json::from_value::<BTreeMap<u32, Day>>(days) {
            let mut g = self.inner.lock().unwrap();
            g.sites.insert(site.to_string(), days);
            g.dirty = true;
        }
    }

    /// Sauvegarde sur disque si nécessaire (périodique, à l'arrêt et après une restauration).
    pub fn flush(&self) {
        let _turn = self.saving.lock().unwrap();
        let snapshot = {
            let mut g = self.inner.lock().unwrap();
            if !std::mem::take(&mut g.dirty) {
                return;
            }
            serde_json::to_vec(&*g)
        };
        let tmp = self.file.with_extension("json.tmp");
        let saved = snapshot
            .map_err(std::io::Error::from)
            .and_then(|s| std::fs::write(&tmp, s))
            .and_then(|()| std::fs::rename(&tmp, &self.file));
        if let Err(e) = saved {
            tracing::error!("sauvegarde des statistiques : {e}");
            self.inner.lock().unwrap().dirty = true; // nouvel essai à la prochaine sauvegarde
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

/// Les `n` premiers ; le reste est regroupé sous `other`, en dernier, pour que les parts affichées
/// totalisent toutes les visites.
fn top(mut map: HashMap<&str, u64>, n: usize, other: &'static str) -> Vec<Value> {
    let mut rest = map.remove(other).unwrap_or(0);
    let mut v: Vec<(&str, u64)> = map.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    if v.len() > n {
        rest += v.drain(n..).map(|(_, c)| c).sum::<u64>();
    }
    if rest > 0 {
        v.push((other, rest));
    }
    v.into_iter()
        .map(|(k, c)| json!({ "name": k, "count": c }))
        .collect()
}

/// `days=1` : vue des dernières 24 h heure par heure ; sinon jour par jour.
pub async fn get(
    AxState(st): AxState<State>,
    _a: Admin,
    AxPath(name): AxPath<String>,
    Query(q): Query<StatsQuery>,
) -> ApiResult<Json<Value>> {
    st.sites.require(&name)?;
    let n = q.days.clamp(1, 366 * 3);
    let (_, hour) = now_local();
    let mut g = st.stats.inner.lock().unwrap();
    g.rotate();
    let t = g.day;
    let empty = BTreeMap::new();
    let site = g.sites.get(&name).unwrap_or(&empty);

    let mut series = Vec::new();
    let (mut views, mut visitors) = (0u64, 0u64);
    // Jours couverts par la période (pour les répartitions).
    let covered: Vec<u32> = if n == 1 {
        vec![t.saturating_sub(1), t]
    } else {
        (t.saturating_sub(n - 1)..=t).collect()
    };

    if n == 1 {
        for i in 0..24u32 {
            // De (heure actuelle - 23) à l'heure actuelle.
            let abs = t * 24 + hour + 1 + i - 24;
            let (d, h) = (abs / 24, (abs % 24) as usize);
            let day = site.get(&d);
            let get = |v: Option<&Vec<u64>>| v.and_then(|x| x.get(h)).copied().unwrap_or(0);
            let v = get(day.map(|x| &x.hours_views));
            let u = get(day.map(|x| &x.hours_visitors));
            views += v;
            visitors += u;
            series.push(json!({ "date": date_str(d), "hour": h, "views": v, "visitors": u }));
        }
    } else {
        for &d in &covered {
            let (v, u) = site
                .get(&d)
                .map(|x| (x.views, x.visitors))
                .unwrap_or((0, 0));
            views += v;
            visitors += u;
            series.push(json!({ "date": date_str(d), "views": v, "visitors": u }));
        }
    }

    let mut pages: HashMap<&str, u64> = HashMap::new();
    let (mut sources, mut devices, mut browsers, mut systems, mut countries) = (
        HashMap::new(),
        HashMap::new(),
        HashMap::new(),
        HashMap::new(),
        HashMap::new(),
    );
    for d in &covered {
        let Some(x) = site.get(d) else { continue };
        for (map, src) in [
            (&mut pages, &x.pages),
            (&mut sources, &x.sources),
            (&mut devices, &x.devices),
            (&mut browsers, &x.browsers),
            (&mut systems, &x.systems),
            (&mut countries, &x.countries),
        ] {
            for (k, c) in src {
                *map.entry(k.as_str()).or_default() += c;
            }
        }
    }
    let today = site.get(&t).cloned().unwrap_or_default();
    Ok(Json(json!({
        "hourly": n == 1,
        "days": series,
        "views": views,
        "visitors": visitors,
        "today": { "views": today.views, "visitors": today.visitors },
        "top": top(pages, 10, OTHER).into_iter().map(|p| json!({ "path": p["name"], "views": p["count"] })).collect::<Vec<_>>(),
        "sources": top(sources, 8, "Autres"),
        "devices": top(devices, 5, "Autre"),
        "browsers": top(browsers, 6, "Autre"),
        "systems": top(systems, 6, "Autre"),
        "countries": top(countries, 8, "Autres"),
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
    fn parsing() {
        let iphone = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Version/18.0 Mobile/15E148 Safari/604.1";
        assert_eq!(
            (device(iphone), browser(iphone), system(iphone)),
            ("Mobile", "Safari", "iOS")
        );
        let win = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/140.0 Safari/537.36 Edg/140.0";
        assert_eq!(
            (device(win), browser(win), system(win)),
            ("Ordinateur", "Edge", "Windows")
        );
        let tab = "Mozilla/5.0 (Linux; Android 14; SM-X710) AppleWebKit/537.36 Chrome/140.0 Safari/537.36";
        assert_eq!((device(tab), system(tab)), ("Tablette", "Android"));
        assert_eq!(country(Some("fr,fr-FR;q=0.8,en-US;q=0.5")), "FR");
        assert_eq!(country(Some("de-ch")), "CH");
        assert_eq!(country(Some("fr")), "??");
        assert_eq!(country(None), "??");
    }

    #[test]
    fn bots() {
        assert!(is_bot("Googlebot/2.1"));
        assert!(is_bot("curl/8.0"));
        assert!(!is_bot("Mozilla/5.0 (X11; Linux x86_64) Firefox/140.0"));
    }
}

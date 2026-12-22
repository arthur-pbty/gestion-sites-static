/* Outils communs : éléments, icônes, appels au serveur, messages et formats. */
const $ = (id) => document.getElementById(id);
function build(e, props, kids) {
  for (const [k, v] of Object.entries(props)) {
    if (v == null || v === false) continue;
    if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v === true ? "" : v);
  }
  e.append(...kids.filter((k) => k != null && k !== false)); // append() insère du texte, jamais du HTML
  return e;
}
const el = (tag, props = {}, ...kids) => build(document.createElement(tag), props, kids);
const sv = (tag, props = {}, ...kids) => build(document.createElementNS("http://www.w3.org/2000/svg", tag), props, kids);
const icon = (name) => sv("svg", { class: "icon", "aria-hidden": "true" }, sv("use", { href: "#i-" + name }));

let csrf = "";
let sites = [];      // tous les sites, par ordre alphabétique
let cur = null;      // nom du site affiché
let curPath = "";    // dossier affiché, relatif au site
const site = () => sites.find((s) => s.name === cur);

/* ---------- Serveur ---------- */
async function readSession() {
  const r = await fetch("/_admin/api/me", { credentials: "same-origin" });
  if (!r.ok) throw expired();
  const me = await r.json();
  csrf = me.csrf;
  return me;
}
// Session terminée : retour à la connexion, qui garde l'adresse. Sauf si l'éditeur contient un
// texte non enregistré : il reste ouvert, et l'enregistrement suivant reprendra le nouveau jeton.
function expired() {
  if (!edDirty()) {
    location.reload();
    return new Error("Session expirée");
  }
  return Object.assign(new Error("Session expirée. Reconnectez-vous dans un autre onglet, puis enregistrez : votre texte est toujours là."), {
    action: { label: "Se reconnecter", run: () => open("/", "_blank", "noopener") },
  });
}

// `body` : un objet part en JSON, un texte part tel quel.
async function api(method, url, body) {
  const text = typeof body === "string";
  const send = () => fetch(url, {
    method,
    credentials: "same-origin",
    headers: { "X-CSRF-Token": csrf, ...(body !== undefined && { "Content-Type": text ? "text/plain; charset=utf-8" : "application/json" }) },
    body: text ? body : JSON.stringify(body),
  }).catch(() => { throw new Error("Serveur injoignable. Vérifiez la connexion, puis réessayez."); });
  if (method !== "GET") homeAt = 0; // les chiffres de l'accueil vont changer
  let r = await send();
  // Reconnecté dans un autre onglet : la session est bonne, seul le jeton a changé.
  if (r.status === 403) { await readSession(); r = await send(); }
  if (r.status === 401) throw expired();
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw Object.assign(new Error(j.error || `Erreur ${r.status}`), { status: r.status });
  return j;
}
const siteApi = (name, action = "", query) =>
  `/_admin/api/sites/${encodeURIComponent(name)}${action && "/" + action}${query ? "?" + new URLSearchParams(query) : ""}`;

/* ---------- Messages ---------- */
// Espaces insécables : ni « ? » ni « : » seul en début de ligne.
const tidy = (text) => text.replace(/ (?=[?!:;»%])/g, "\u00a0").replace(/« /g, "«\u00a0");
function toast(message, { error, action } = {}) {
  const t = el("div", { class: "toast" + (error ? " err" : ""), role: error && "alert" }, el("span", {}, tidy(message)));
  if (action) t.append(el("button", { onclick: () => { t.remove(); action.run(); } }, action.label));
  $("toasts").append(t);
  // Reste affiché tant qu'on le survole ou qu'on y est au clavier.
  let timer;
  const wait = () => { clearTimeout(timer); timer = setTimeout(() => t.remove(), error || action ? 9000 : 3500); };
  const hold = () => clearTimeout(timer);
  for (const [name, run] of [["pointerenter", hold], ["focusin", hold], ["pointerleave", wait], ["focusout", wait]]) t.addEventListener(name, run);
  wait();
}
const fail = (e) => toast(e.message || String(e), { error: true, action: e.action });

/* ---------- Formats ---------- */
const nf = new Intl.NumberFormat("fr-FR", { maximumFractionDigits: 1 });
const count = (n, one, many = one + "s") => `${nf.format(n)}\u00a0${n > 1 ? many : one}`;
const sum = (list) => list.reduce((a, b) => a + b, 0);
const pad = (n) => String(n).padStart(2, "0");
function fmtSize(n) {
  if (n < 1024) return `${n}\u00a0o`;
  let i = -1;
  do { n /= 1024; i++; } while (n >= 1024 && i < 3);
  return `${nf.format(n < 10 ? n : Math.round(n))}\u00a0${["Ko", "Mo", "Go", "To"][i]}`;
}
const premier = (text) => text.replace(/\b1 (?=[a-zéû])/, "1er "); // « 1er décembre »
const fmtDate = (s, options = { dateStyle: "medium", timeStyle: "short" }) => premier(new Date(s * 1000).toLocaleString("fr-FR", options));
const fmtDay = (iso, options) => premier(new Date(iso + "T00:00:00Z").toLocaleDateString("fr-FR", { ...options, timeZone: "UTC" }));
const relative = new Intl.RelativeTimeFormat("fr", { numeric: "auto" });
function ago(s) {
  const seconds = Date.now() / 1000 - s;
  if (seconds < 60) return "à l’instant";
  if (seconds < 3600) return relative.format(-Math.floor(seconds / 60), "minute");
  const midnight = (d) => new Date(d).setHours(0, 0, 0, 0);
  const days = Math.round((midnight(Date.now()) - midnight(s * 1000)) / 864e5);
  if (!days) return relative.format(-Math.floor(seconds / 3600), "hour");
  return days < 31 ? relative.format(-days, "day") : "le " + fmtDate(s, { dateStyle: "long" });
}

/* ---------- Chemins ---------- */
const enc = (path) => path.split("/").map(encodeURIComponent).join("/");
const join = (a, b) => (a ? a + "/" : "") + b;
const base = (path) => path.split("/").pop();
const parent = (path) => path.split("/").slice(0, -1).join("/");

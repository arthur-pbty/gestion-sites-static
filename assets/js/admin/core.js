const $ = (id) => document.getElementById(id);
const el = (tag, props = {}, ...kids) => {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k === "class") e.className = v;
    else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v);
  }
  for (const k of kids) e.append(k); // append() insère du texte, jamais du HTML
  return e;
};

/* ---------- Administration ---------- */
let csrf = "";
let sites = [];
let cur = null;      // nom du site affiché
let curPath = "";    // dossier courant (relatif au site)

async function api(method, url, body) {
  const opts = { method, headers: { "X-CSRF-Token": csrf }, credentials: "same-origin" };
  if (body !== undefined) {
    opts.headers["Content-Type"] = "application/json";
    opts.body = JSON.stringify(body);
  }
  const r = await fetch(url, opts);
  if (r.status === 401) { location.reload(); throw new Error("Session expirée"); }
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.error || `Erreur ${r.status}`);
  return j;
}

function toast(msg, isErr = false) {
  const t = el("div", { class: "toast" + (isErr ? " err" : "") }, msg);
  $("toasts").append(t);
  setTimeout(() => t.remove(), isErr ? 6000 : 3000);
}
const fail = (e) => toast(e.message || String(e), true);

const fmtSize = (n) => {
  if (n < 1024) return n + " o";
  const u = ["Ko", "Mo", "Go", "To"];
  let i = -1;
  do { n /= 1024; i++; } while (n >= 1024 && i < u.length - 1);
  return n.toFixed(n < 10 ? 1 : 0) + " " + u[i];
};
const fmtDate = (s) => s ? new Date(s * 1000).toLocaleString("fr-FR", { dateStyle: "short", timeStyle: "short" }) : "";
const enc = (p) => p.split("/").map(encodeURIComponent).join("/");
const join = (a, b) => (a ? a + "/" : "") + b;
const siteApi = (name) => `/_admin/api/sites/${encodeURIComponent(name)}`;

function icon(name, dir) {
  if (dir) return "📁";
  const ext = name.split(".").pop().toLowerCase();
  if (["html", "htm"].includes(ext)) return "🌐";
  if (["css", "scss"].includes(ext)) return "🎨";
  if (["js", "mjs", "json", "ts"].includes(ext)) return "⚙️";
  if (["png", "jpg", "jpeg", "gif", "webp", "svg", "avif", "ico"].includes(ext)) return "🖼️";
  if (["woff", "woff2", "ttf", "otf"].includes(ext)) return "🔤";
  if (["mp4", "webm", "mp3", "ogg", "wav"].includes(ext)) return "🎞️";
  if (ext === "zip") return "🗜️";
  return "📄";
}

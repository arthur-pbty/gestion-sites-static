"use strict";
/* ---------- Thème : automatique (selon l'appareil), clair ou sombre ---------- */
// Appliqué immédiatement (script non différé) pour éviter un flash de la mauvaise couleur.
const THEMES = { auto: "◐ Auto", light: "☀ Clair", dark: "☾ Sombre" };
function applyTheme(t) {
  if (t === "light" || t === "dark") document.documentElement.dataset.theme = t;
  else delete document.documentElement.dataset.theme;
}
applyTheme(localStorage.getItem("theme"));

function main() {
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

/* ---------- Connexion ---------- */
if (document.body.dataset.page === "login") {
  const form = $("login-form"), err = $("login-error");
  form.addEventListener("submit", async (ev) => {
    ev.preventDefault();
    err.hidden = true;
    const btn = form.querySelector("button");
    btn.disabled = true;
    try {
      const r = await fetch("/_admin/login", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ username: form.username.value, password: form.password.value }),
        credentials: "same-origin",
      });
      if (r.ok) { location.replace("/"); return; }
      const j = await r.json().catch(() => ({}));
      err.textContent = j.error || "Connexion impossible";
      err.hidden = false;
      form.password.value = "";
      form.password.focus();
    } catch {
      err.textContent = "Serveur injoignable";
      err.hidden = false;
    } finally {
      btn.disabled = false;
    }
  });
  return;
}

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

/* ---------- Dialogue générique (remplace prompt/confirm) ---------- */
function ask({ title, text = "", value, placeholder = "", ok = "OK", danger = false, validate }) {
  const dlg = $("dlg"), input = $("dlg-input"), hint = $("dlg-hint"), okBtn = $("dlg-ok");
  $("dlg-title").textContent = title;
  $("dlg-text").textContent = text;
  $("dlg-text").hidden = !text;
  input.hidden = value === undefined;
  input.value = value ?? "";
  input.placeholder = placeholder;
  hint.textContent = "";
  hint.className = "hint";
  hint.hidden = value === undefined;
  okBtn.textContent = ok;
  okBtn.className = "btn primary" + (danger ? " danger-bg" : "");
  return new Promise((resolve) => {
    const done = (v) => { cleanup(); dlg.close(); resolve(v); };
    const onSubmit = (ev) => {
      ev.preventDefault();
      if (value === undefined) return done(true);
      const v = input.value.trim();
      const msg = validate ? validate(v) : (v ? "" : "Champ requis");
      if (msg) { hint.textContent = msg; hint.className = "hint err"; input.focus(); return; }
      done(v);
    };
    const onCancel = () => done(null);
    const cleanup = () => {
      $("dlg-form").removeEventListener("submit", onSubmit);
      $("dlg-cancel").removeEventListener("click", onCancel);
      dlg.removeEventListener("cancel", onCancel);
    };
    $("dlg-form").addEventListener("submit", onSubmit);
    $("dlg-cancel").addEventListener("click", onCancel);
    dlg.addEventListener("cancel", onCancel);
    dlg.showModal();
    if (value !== undefined) { input.focus(); input.select(); } else okBtn.focus();
  });
}

/* ---------- Navigation (#site/chemin) ---------- */
function go(site, path = "") {
  const h = site ? "#" + enc(site) + (path ? "/" + enc(path) : "") : "#";
  if (location.hash !== h) location.hash = h; else route();
}
function route() {
  const raw = location.hash.slice(1);
  const parts = raw ? raw.split("/").map(decodeURIComponent) : [];
  const site = parts.shift() || null;
  if (!site || !sites.some((s) => s.name === site)) {
    cur = null;
    renderSites();
    $("site").hidden = true;
    $("empty").hidden = false;
    return;
  }
  cur = site;
  curPath = parts.filter(Boolean).join("/");
  renderSites();
  renderSite();
  loadFiles();
  if (tab === "stats") loadStats();
}

/* ---------- Sites ---------- */
async function loadSites() {
  sites = await api("GET", "/_admin/api/sites");
}
function renderSites() {
  const nav = $("site-list");
  nav.replaceChildren();
  if (!sites.length) nav.append(el("div", { class: "none muted" }, "Aucun site pour l'instant"));
  for (const s of sites) {
    nav.append(el("a", {
      href: "#" + enc(s.name),
      class: s.name === cur ? "active" : "",
    }, s.name));
  }
}
function renderSite() {
  const s = sites.find((x) => x.name === cur);
  $("empty").hidden = true;
  $("site").hidden = false;
  $("site-name").textContent = s.name;
  const link = $("site-link");
  link.href = `/${s.name}/`;
  link.textContent = `${location.host}/${s.name}/ ↗`;
  $("site-index").textContent = s.index;
  $("opt-minify").checked = s.minify !== false;
  document.title = `${s.name} — Gestion des sites`;
}

const NAME_RE = /^[a-z0-9][a-z0-9_-]{0,62}$/;
async function newSite() {
  const name = await ask({
    title: "Nouveau site",
    text: "Le site sera accessible à l'adresse /nom/",
    value: "", placeholder: "mon-site", ok: "Créer",
    validate: (v) => NAME_RE.test(v.toLowerCase()) ? "" : "Lettres minuscules, chiffres, - et _ uniquement",
  });
  if (!name) return;
  try {
    const s = await api("POST", "/_admin/api/sites", { name: name.toLowerCase() });
    await loadSites();
    toast(`Site « ${s.name} » créé`);
    go(s.name);
  } catch (e) { fail(e); }
}

async function setIndex(path) {
  try {
    await api("PUT", siteApi(cur), { index: path });
    await loadSites();
    renderSite();
    loadFiles();
    toast(`Page par défaut : ${path}`);
  } catch (e) { fail(e); }
}

async function editIndex() {
  const s = sites.find((x) => x.name === cur);
  const v = await ask({
    title: "Page par défaut",
    text: `Fichier affiché quand on visite /${s.name}/ (chemin relatif à la racine du site).`,
    value: s.index, placeholder: "index.html", ok: "Enregistrer",
  });
  if (v) setIndex(v.replace(/^\/+/, ""));
}

async function delSite() {
  const ok = await ask({
    title: `Supprimer « ${cur} » ?`,
    text: "Le site et tous ses fichiers seront définitivement supprimés.",
    ok: "Supprimer", danger: true,
  });
  if (!ok) return;
  try {
    await api("DELETE", siteApi(cur));
    toast(`Site « ${cur} » supprimé`);
    await loadSites();
    go(null);
  } catch (e) { fail(e); }
}

async function renameSite() {
  const to = await ask({
    title: "Renommer le site",
    text: "L'adresse du site deviendra /nouveau-nom/ (l'ancienne adresse ne fonctionnera plus).",
    value: cur, ok: "Renommer",
    validate: (v) => NAME_RE.test(v.toLowerCase()) ? "" : "Lettres minuscules, chiffres, - et _ uniquement",
  });
  if (!to || to.toLowerCase() === cur) return;
  try {
    const s = await api("POST", `${siteApi(cur)}/rename-site`, { to: to.toLowerCase() });
    await loadSites();
    toast(`Site renommé en « ${s.name} »`);
    go(s.name, curPath);
  } catch (e) { fail(e); }
}

async function toggleMinify(ev) {
  const on = ev.target.checked;
  try {
    await api("PUT", siteApi(cur), { minify: on });
    await loadSites();
    toast(on ? "Minification activée" : "Minification désactivée");
  } catch (e) { ev.target.checked = !on; fail(e); }
}

/* ---------- Fichiers ---------- */
let loadSeq = 0;
async function loadFiles() {
  const seq = ++loadSeq;
  renderCrumbs();
  let data;
  try {
    data = await api("GET", `${siteApi(cur)}/files?path=${encodeURIComponent(curPath)}`);
  } catch (e) {
    if (seq === loadSeq) { fail(e); if (curPath) go(cur); }
    return;
  }
  if (seq !== loadSeq) return;
  const s = sites.find((x) => x.name === cur);
  const tbody = $("file-rows");
  tbody.replaceChildren();
  $("files-empty").hidden = data.entries.length > 0;
  for (const f of data.entries) {
    const rel = join(curPath, f.name);
    const url = `/${cur}/${enc(rel)}${f.dir ? "/" : ""}`;
    const nameCell = el("div", { class: "name" }, el("span", { class: "ico" }, icon(f.name, f.dir)));
    if (f.dir) nameCell.append(el("a", { href: "#" + enc(cur) + "/" + enc(rel) }, f.name));
    else if (isText(f.name)) nameCell.append(el("a", { href: url, title: "Modifier", onclick: (ev) => { ev.preventDefault(); openEditor(rel); } }, f.name));
    else nameCell.append(el("a", { href: url, target: "_blank", rel: "noopener" }, f.name));
    if (!f.dir && rel === s.index) nameCell.append(el("span", { class: "badge" }, "page par défaut"));

    const acts = el("td", { class: "acts" });
    if (!f.dir && /\.html?$/i.test(f.name) && rel !== s.index) {
      acts.append(el("button", { class: "btn ghost small", title: "Afficher ce fichier à /" + cur + "/", onclick: () => setIndex(rel) }, "Définir par défaut"));
    }
    if (!f.dir && isText(f.name)) acts.append(el("button", { class: "btn ghost small", onclick: () => openEditor(rel) }, "Modifier"));
    acts.append(
      el("button", { class: "btn ghost small", onclick: () => renameEntry(rel, f.name) }, "Renommer"),
      el("button", { class: "btn ghost small danger", onclick: () => delEntry(rel, f.dir) }, "Supprimer"),
    );
    tbody.append(el("tr", {},
      el("td", {}, nameCell),
      el("td", { class: "num" }, f.dir ? "—" : fmtSize(f.size)),
      el("td", { class: "num" }, fmtDate(f.modified)),
      acts,
    ));
  }
}

function renderCrumbs() {
  const c = $("crumbs");
  c.replaceChildren(el("a", { href: "#" + enc(cur) }, cur));
  let acc = "";
  for (const p of curPath ? curPath.split("/") : []) {
    acc = join(acc, p);
    c.append(el("span", { class: "sep" }, "/"), el("a", { href: "#" + enc(cur) + "/" + enc(acc) }, p));
  }
}

async function mkdir() {
  const name = await ask({
    title: "Nouveau dossier", value: "", placeholder: "images", ok: "Créer",
    validate: (v) => !v ? "Champ requis" : /[\\]|^\.\.?$|(^|\/)\.\.(\/|$)/.test(v) ? "Nom invalide" : "",
  });
  if (!name) return;
  try {
    await api("POST", `${siteApi(cur)}/mkdir`, { path: join(curPath, name) });
    loadFiles();
  } catch (e) { fail(e); }
}

async function renameEntry(rel, oldName) {
  const name = await ask({
    title: "Renommer", value: oldName, ok: "Renommer",
    validate: (v) => !v ? "Champ requis" : v.includes("/") || v.includes("\\") || v === "." || v === ".." ? "Nom invalide" : "",
  });
  if (!name || name === oldName) return;
  try {
    await api("POST", `${siteApi(cur)}/rename`, { from: rel, to: join(curPath, name) });
    loadFiles();
  } catch (e) { fail(e); }
}

async function delEntry(rel, isDir) {
  const ok = await ask({
    title: `Supprimer « ${rel.split("/").pop()} » ?`,
    text: isDir ? "Le dossier et tout son contenu seront supprimés." : "Cette action est définitive.",
    ok: "Supprimer", danger: true,
  });
  if (!ok) return;
  try {
    await api("DELETE", `${siteApi(cur)}/files?path=${encodeURIComponent(rel)}`);
    loadFiles();
  } catch (e) { fail(e); }
}

/* ---------- Éditeur ---------- */
const TEXT_EXT = new Set(["html", "htm", "css", "js", "mjs", "json", "txt", "md", "svg", "xml", "csv",
  "webmanifest", "map", "ts", "scss", "less", "yml", "yaml", "toml", "ini", "htaccess", "gitignore", "env", "vue", "jsx", "tsx"]);
const isText = (name) => {
  const i = name.lastIndexOf(".");
  return i >= 0 ? TEXT_EXT.has(name.slice(i + 1).toLowerCase()) : !/\.[a-z0-9]+$/i.test(name);
};

const ed = { site: null, path: null, saved: "", busy: false };
const edText = () => $("ed-text");
const edDirty = () => ed.path !== null && edText().value !== ed.saved;

function edUpdate() {
  const t = edText();
  const n = t.value.split("\n").length;
  const lines = $("ed-lines");
  if (lines.dataset.n != n) {
    lines.textContent = Array.from({ length: n }, (_, i) => i + 1).join("\n");
    lines.dataset.n = n;
  }
  const st = $("ed-status");
  st.textContent = edDirty() ? "● modifié" : "";
  st.className = edDirty() ? "dirty" : "muted";
}

async function openEditor(rel) {
  let content;
  try {
    content = (await api("GET", `${siteApi(cur)}/content?path=${encodeURIComponent(rel)}`)).content;
  } catch (e) { return fail(e); }
  Object.assign(ed, { site: cur, path: rel, saved: content });
  $("ed-path").textContent = `${cur}/${rel}`;
  $("ed-open").href = `/${cur}/${enc(rel)}`;
  const t = edText();
  t.value = content;
  $("editor").hidden = false;
  t.setSelectionRange(0, 0);
  t.scrollTop = 0;
  edUpdate();
  t.focus();
}

async function putContent(site, path, content, create) {
  const r = await fetch(`${siteApi(site)}/content?path=${encodeURIComponent(path)}&create=${create ? 1 : 0}`, {
    method: "PUT",
    headers: { "X-CSRF-Token": csrf, "Content-Type": "text/plain; charset=utf-8" },
    body: content,
    credentials: "same-origin",
  });
  if (r.status === 401) { location.reload(); throw new Error("Session expirée"); }
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.error || `Erreur ${r.status}`);
  return j;
}

async function saveEditor() {
  if (ed.busy || ed.path === null) return;
  ed.busy = true;
  $("ed-save").disabled = true;
  const content = edText().value;
  try {
    await putContent(ed.site, ed.path, content, false);
    ed.saved = content;
    edUpdate();
    toast("Enregistré");
  } catch (e) { fail(e); }
  finally { ed.busy = false; $("ed-save").disabled = false; }
}

async function closeEditor() {
  if (edDirty()) {
    const ok = await ask({ title: "Fermer sans enregistrer ?", text: "Les modifications non enregistrées seront perdues.", ok: "Fermer", danger: true });
    if (!ok) return;
  }
  $("editor").hidden = true;
  ed.path = null;
  if (cur) loadFiles();
}

function setupEditor() {
  const t = edText();
  t.addEventListener("input", edUpdate);
  t.addEventListener("scroll", () => { $("ed-lines").scrollTop = t.scrollTop; });
  t.addEventListener("keydown", (e) => {
    if (e.key === "Tab" && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      const { selectionStart: a, selectionEnd: b, value: v } = t;
      if (e.shiftKey) {
        // Retire jusqu'à 2 espaces en début de ligne
        const ls = v.lastIndexOf("\n", a - 1) + 1;
        const rm = v.slice(ls, ls + 2).match(/^ {1,2}/)?.[0].length || 0;
        if (rm) { t.setRangeText("", ls, ls + rm, "preserve"); }
      } else {
        t.setRangeText("  ", a, b, "end");
      }
      edUpdate();
    } else if (e.key === "Enter" && !e.ctrlKey && !e.metaKey) {
      // Conserve l'indentation de la ligne courante
      const { selectionStart: a, selectionEnd: b, value: v } = t;
      const ls = v.lastIndexOf("\n", a - 1) + 1;
      const indent = v.slice(ls, a).match(/^[ \t]*/)[0];
      if (indent) {
        e.preventDefault();
        t.setRangeText("\n" + indent, a, b, "end");
        edUpdate();
      }
    }
  });
  document.addEventListener("keydown", (e) => {
    if ($("editor").hidden) return;
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") { e.preventDefault(); saveEditor(); }
    else if (e.key === "Escape" && !$("dlg").open) { e.preventDefault(); closeEditor(); }
  });
  $("ed-save").onclick = saveEditor;
  $("ed-close").onclick = closeEditor;
  window.addEventListener("beforeunload", (e) => { if (edDirty()) e.preventDefault(); });
}

async function newFile() {
  const name = await ask({
    title: "Nouveau fichier", value: "", placeholder: "page.html", ok: "Créer",
    validate: (v) => !v ? "Champ requis" : /\\|(^|\/)\.\.?(\/|$)/.test(v) ? "Nom invalide" : "",
  });
  if (!name) return;
  const rel = join(curPath, name.replace(/^\/+/, ""));
  try {
    await putContent(cur, rel, "", true);
    loadFiles();
    openEditor(rel);
  } catch (e) { fail(e); }
}

/* ---------- Onglets & statistiques ---------- */
let tab = "files", statDays = 30, statSeq = 0;

function showTab(t) {
  tab = t;
  for (const b of document.querySelectorAll(".tab")) b.classList.toggle("active", b.dataset.tab === t);
  $("tab-files").hidden = t !== "files";
  $("tab-stats").hidden = t !== "stats";
  if (t === "stats") loadStats();
}

const nf = new Intl.NumberFormat("fr-FR");
const fmtDay = (iso, long) => new Date(iso + "T00:00:00Z").toLocaleDateString("fr-FR",
  long ? { weekday: "short", day: "numeric", month: "long", timeZone: "UTC" } : { day: "numeric", month: "short", timeZone: "UTC" });

async function loadStats() {
  if (!cur) return;
  const seq = ++statSeq, site = cur;
  let d;
  try { d = await api("GET", `${siteApi(site)}/stats?days=${statDays}`); }
  catch (e) { return fail(e); }
  if (seq !== statSeq || site !== cur) return;
  $("st-visitors").textContent = nf.format(d.visitors);
  $("st-views").textContent = nf.format(d.views);
  $("st-today").textContent = nf.format(d.today.visitors);
  drawChart(d.days);
  const tb = $("top-pages");
  tb.replaceChildren();
  if (!d.top.length) tb.append(el("tr", {}, el("td", { class: "muted" }, "Aucune visite sur cette période.")));
  const max = d.top[0]?.views || 1;
  for (const p of d.top) {
    const bar = el("div", { class: "hbar" });
    bar.style.width = (p.views / max * 100).toFixed(1) + "%";
    const link = p.path.startsWith("(") ? el("span", { class: "muted" }, p.path)
      : el("a", { href: `/${site}${p.path.split("/").map(encodeURIComponent).join("/")}`, target: "_blank", rel: "noopener" }, p.path);
    tb.append(el("tr", {},
      el("td", {}, link),
      el("td", { class: "bar-cell" }, bar),
      el("td", { class: "num" }, nf.format(p.views)),
    ));
  }
}

const SVG = "http://www.w3.org/2000/svg";
const sv = (tag, attrs = {}, text) => {
  const e = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
  if (text !== undefined) e.textContent = text;
  return e;
};

function niceMax(v) {
  if (v <= 4) return 4;
  const p = 10 ** Math.floor(Math.log10(v));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * p >= v) return m * p;
  return 10 * p;
}

function drawChart(days) {
  const box = $("chart"), tip = $("chart-tip");
  const W = Math.max(box.clientWidth, 300), H = 240, L = 40, R = 8, T = 8, B = 24;
  const cw = W - L - R, ch = H - T - B;
  const max = niceMax(Math.max(...days.map((d) => d.views), 1));
  const svg = sv("svg", { viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": "Visites par jour" });
  for (let i = 0; i <= 4; i++) {
    const y = T + ch - (ch * i) / 4;
    svg.append(sv("line", { class: "grid", x1: L, x2: W - R, y1: y, y2: y }));
    svg.append(sv("text", { class: "axis", x: L - 6, y: y + 4, "text-anchor": "end" }, nf.format(Math.round((max * i) / 4))));
  }
  const step = cw / days.length, bw = Math.max(1, step * 0.72);
  const hover = sv("rect", { class: "hover", y: T, height: ch, width: step, x: -1000 });
  svg.append(hover);
  days.forEach((d, i) => {
    const x = L + i * step + (step - bw) / 2;
    const hv = (d.views / max) * ch, hu = (d.visitors / max) * ch;
    if (hv > 0) svg.append(sv("rect", { class: "b-views", x, width: bw, y: T + ch - hv, height: hv, rx: Math.min(3, bw / 3) }));
    if (hu > 0) svg.append(sv("rect", { class: "b-vis", x, width: bw, y: T + ch - hu, height: hu, rx: Math.min(3, bw / 3) }));
  });
  const ticks = days.length <= 7 ? days.map((_, i) => i) : [0, Math.floor((days.length - 1) / 2), days.length - 1];
  for (const i of ticks) {
    const anchor = i === 0 && days.length > 7 ? "start" : i === days.length - 1 && days.length > 7 ? "end" : "middle";
    const x = anchor === "start" ? L : anchor === "end" ? W - R : L + i * step + step / 2;
    svg.append(sv("text", { class: "axis", x, y: H - 6, "text-anchor": anchor }, fmtDay(days[i].date)));
  }
  svg.addEventListener("mousemove", (e) => {
    const r = svg.getBoundingClientRect();
    const px = ((e.clientX - r.left) / r.width) * W;
    const i = Math.floor((px - L) / step);
    if (i < 0 || i >= days.length) { tip.hidden = true; hover.setAttribute("x", -1000); return; }
    const d = days[i];
    hover.setAttribute("x", L + i * step);
    tip.textContent = `${fmtDay(d.date, true)} · ${nf.format(d.visitors)} visiteur${d.visitors > 1 ? "s" : ""} · ${nf.format(d.views)} vue${d.views > 1 ? "s" : ""}`;
    tip.hidden = false;
    const pr = box.parentElement.getBoundingClientRect();
    tip.style.left = Math.min(Math.max(e.clientX - pr.left, 90), pr.width - 90) + "px";
    tip.style.top = (e.clientY - pr.top) + "px";
  });
  svg.addEventListener("mouseleave", () => { tip.hidden = true; hover.setAttribute("x", -1000); });
  box.replaceChildren(svg);
}

/* ---------- Import ---------- */
const BATCH_BYTES = 256 * 1024 * 1024, BATCH_FILES = 500;
let uploading = false;

function sendBatch(site, path, batch, unzip, onProgress) {
  return new Promise((resolve, reject) => {
    const fd = new FormData();
    for (const { file, rel } of batch) { fd.append("rel", rel); fd.append("file", file, file.name); }
    const xhr = new XMLHttpRequest();
    xhr.open("POST", `${siteApi(site)}/upload?path=${encodeURIComponent(path)}&unzip=${unzip ? 1 : 0}`);
    xhr.setRequestHeader("X-CSRF-Token", csrf);
    xhr.upload.onprogress = (e) => e.lengthComputable && onProgress(e.loaded);
    xhr.onload = () => {
      let j = {};
      try { j = JSON.parse(xhr.responseText); } catch {}
      if (xhr.status === 401) location.reload();
      if (xhr.status >= 200 && xhr.status < 300) resolve(j);
      else reject(new Error(j.error || (xhr.status === 413 ? "Fichier trop volumineux" : `Erreur ${xhr.status}`)));
    };
    xhr.onerror = () => reject(new Error("Connexion interrompue"));
    xhr.send(fd);
  });
}

async function upload(items) {
  if (!items.length || !cur) return;
  if (uploading) return toast("Un import est déjà en cours", true);
  uploading = true;
  const site = cur, path = curPath, unzip = $("opt-unzip").checked;
  const total = items.reduce((a, i) => a + i.file.size, 0) || 1;
  const batches = [];
  let b = [], bytes = 0;
  for (const it of items) {
    if (b.length && (b.length >= BATCH_FILES || bytes + it.file.size > BATCH_BYTES)) { batches.push(b); b = []; bytes = 0; }
    b.push(it); bytes += it.file.size;
  }
  if (b.length) batches.push(b);

  const bar = $("progress"), fill = $("progress-fill"), label = $("progress-label");
  bar.hidden = false;
  let done = 0, files = 0, extracted = 0;
  try {
    for (const batch of batches) {
      const size = batch.reduce((a, i) => a + i.file.size, 0);
      const r = await sendBatch(site, path, batch, unzip, (loaded) => {
        const pct = Math.min(100, ((done + loaded) / total) * 100);
        fill.style.width = pct + "%";
        label.textContent = pct >= 100 ? "Traitement…" : `Import de ${items.length} fichier(s)… ${pct.toFixed(0)} %`;
      });
      done += size;
      files += r.files || 0;
      extracted += r.extracted || 0;
    }
    toast(extracted ? `${files} fichier(s) importé(s), ${extracted} extrait(s) des archives` : `${files} fichier(s) importé(s)`);
  } catch (e) { fail(e); }
  finally {
    uploading = false;
    bar.hidden = true;
    fill.style.width = "0";
    if (cur === site) loadFiles();
  }
}

// Parcours récursif d'un dossier déposé par glisser-déposer.
async function walkEntry(entry, prefix, out) {
  if (entry.isFile) {
    const file = await new Promise((res, rej) => entry.file(res, rej));
    out.push({ file, rel: prefix + file.name });
  } else if (entry.isDirectory) {
    const reader = entry.createReader();
    for (;;) {
      const batch = await new Promise((res, rej) => reader.readEntries(res, rej));
      if (!batch.length) break;
      for (const e of batch) await walkEntry(e, prefix + entry.name + "/", out);
    }
  }
}

function setupDrop() {
  const zone = $("main"), drop = $("drop");
  let depth = 0;
  const hasFiles = (e) => e.dataTransfer && [...e.dataTransfer.types].includes("Files");
  zone.addEventListener("dragenter", (e) => { if (!cur || !hasFiles(e)) return; e.preventDefault(); depth++; drop.classList.add("over"); });
  zone.addEventListener("dragover", (e) => { if (cur && hasFiles(e)) e.preventDefault(); });
  zone.addEventListener("dragleave", () => { if (--depth <= 0) { depth = 0; drop.classList.remove("over"); } });
  zone.addEventListener("drop", async (e) => {
    if (!cur || !hasFiles(e)) return;
    e.preventDefault();
    depth = 0;
    drop.classList.remove("over");
    const entries = [...e.dataTransfer.items].map((i) => i.webkitGetAsEntry && i.webkitGetAsEntry()).filter(Boolean);
    const out = [];
    try {
      if (entries.length) for (const en of entries) await walkEntry(en, "", out);
      else for (const f of e.dataTransfer.files) out.push({ file: f, rel: f.name });
    } catch (err) { return fail(err); }
    upload(out);
  });
}

/* ---------- Démarrage ---------- */
async function init() {
  try {
    const me = await api("GET", "/_admin/api/me");
    csrf = me.csrf;
    $("whoami").textContent = me.username;
    await loadSites();
  } catch (e) { return fail(e); }

  $("btn-new-site").onclick = newSite;
  $("btn-index").onclick = editIndex;
  $("btn-del-site").onclick = delSite;
  $("btn-mkdir").onclick = mkdir;
  $("btn-newfile").onclick = newFile;
  $("btn-rename-site").onclick = renameSite;
  $("opt-minify").onchange = toggleMinify;
  setupEditor();
  for (const b of document.querySelectorAll(".tab")) b.onclick = () => showTab(b.dataset.tab);
  for (const b of document.querySelectorAll("#period button")) b.onclick = () => {
    statDays = +b.dataset.days;
    for (const x of document.querySelectorAll("#period button")) x.classList.toggle("active", x === b);
    loadStats();
  };
  let rt;
  window.addEventListener("resize", () => { clearTimeout(rt); rt = setTimeout(() => tab === "stats" && loadStats(), 200); });
  const themeBtn = $("btn-theme");
  const showTheme = () => { themeBtn.textContent = THEMES[localStorage.getItem("theme") || "auto"] || THEMES.auto; };
  themeBtn.onclick = () => {
    const order = ["auto", "light", "dark"];
    const next = order[(order.indexOf(localStorage.getItem("theme") || "auto") + 1) % 3];
    if (next === "auto") localStorage.removeItem("theme"); else localStorage.setItem("theme", next);
    applyTheme(next);
    showTheme();
  };
  showTheme();
  $("btn-up-files").onclick = () => $("in-files").click();
  $("btn-up-dir").onclick = () => $("in-dir").click();
  $("in-files").onchange = (e) => { upload([...e.target.files].map((f) => ({ file: f, rel: f.name }))); e.target.value = ""; };
  $("in-dir").onchange = (e) => { upload([...e.target.files].map((f) => ({ file: f, rel: f.webkitRelativePath || f.name }))); e.target.value = ""; };
  $("btn-logout").onclick = async () => {
    try { await api("POST", "/_admin/logout"); } catch {}
    location.replace("/");
  };
  const unzip = $("opt-unzip");
  unzip.checked = localStorage.getItem("unzip") !== "0";
  unzip.onchange = () => localStorage.setItem("unzip", unzip.checked ? "1" : "0");

  setupDrop();
  window.addEventListener("hashchange", route);
  route();
}
init();
}
if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", main);
else main();

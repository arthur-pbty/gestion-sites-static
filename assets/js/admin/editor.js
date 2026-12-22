/* ---------- Éditeur ---------- */
const TEXT_EXT = new Set(["html", "htm", "css", "js", "mjs", "json", "txt", "md", "svg", "xml", "csv",
  "webmanifest", "map", "ts", "scss", "less", "yml", "yaml", "toml", "ini", "htaccess", "gitignore", "env", "vue", "jsx", "tsx"]);
const isText = (name) => {
  const i = name.lastIndexOf(".");
  return i >= 0 ? TEXT_EXT.has(name.slice(i + 1).toLowerCase()) : !/\.[a-z0-9]+$/i.test(name);
};

const ed = { site: null, path: null, saved: "", busy: false, lang: null, preview: localStorage.getItem("preview") === "1", draftTimer: 0, hlFrame: 0, hasDraft: false };
const edText = () => $("ed-text");
const edDirty = () => ed.path !== null && edText().value !== ed.saved;

function edHighlight() {
  ed.hlFrame = 0;
  const v = edText().value;
  const code = $("ed-hl");
  if (!ed.lang || v.length > HL_MAX) { code.textContent = v + "\n"; return; }
  code.innerHTML = HL[ed.lang](v) + "\n"; // contenu échappé par le surligneur
}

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
  if (!ed.hlFrame) ed.hlFrame = requestAnimationFrame(edHighlight);
}

function edSyncScroll() {
  const t = edText(), pre = $("ed-hl").parentElement;
  pre.scrollTop = t.scrollTop;
  pre.scrollLeft = t.scrollLeft;
  $("ed-lines").scrollTop = t.scrollTop;
}

/* Aperçu : page HTML éditée, ou page d'accueil du site pour un CSS/JS. */
function previewUrl() {
  const isPage = /\.html?$/i.test(ed.path);
  return `/_admin/preview/${encodeURIComponent(ed.site)}/${isPage ? enc(ed.path) : ""}`;
}

function reloadPreview() {
  const f = $("ed-frame");
  if (!ed.preview || ed.path === null) return;
  let y = 0;
  try { y = f.contentWindow.scrollY || 0; } catch {}
  f.onload = () => { try { f.contentWindow.scrollTo(0, y); } catch {} };
  const url = previewUrl();
  if (f.dataset.url === url) {
    try { f.contentWindow.location.reload(); return; } catch {}
  }
  f.dataset.url = url;
  f.src = url;
}

function setPreview(on) {
  ed.preview = on;
  localStorage.setItem("preview", on ? "1" : "0");
  $("ed-preview").classList.toggle("active", on);
  $("editor").classList.toggle("with-preview", on);
  if (on) { sendDraft(); }
  else { const f = $("ed-frame"); f.src = "about:blank"; delete f.dataset.url; }
}

// Envoie le contenu non enregistré au serveur puis rafraîchit l'aperçu.
async function sendDraft() {
  clearTimeout(ed.draftTimer);
  if (!ed.preview || ed.path === null) return;
  const site = ed.site, path = ed.path;
  try {
    if (edDirty()) {
      const r = await fetch(`${siteApi(site)}/draft?path=${encodeURIComponent(path)}`, {
        method: "PUT",
        headers: { "X-CSRF-Token": csrf, "Content-Type": "text/plain; charset=utf-8" },
        body: edText().value,
        credentials: "same-origin",
      });
      if (!r.ok) return;
      ed.hasDraft = true;
    } else if (ed.hasDraft) {
      await dropDraft();
    }
  } catch { return; }
  if (ed.site === site && ed.path === path) reloadPreview();
}

async function dropDraft() {
  if (!ed.hasDraft || ed.path === null) return;
  ed.hasDraft = false;
  try { await api("DELETE", `${siteApi(ed.site)}/draft?path=${encodeURIComponent(ed.path)}`); } catch {}
}

async function openEditor(rel) {
  let content;
  try {
    content = (await api("GET", `${siteApi(cur)}/content?path=${encodeURIComponent(rel)}`)).content;
  } catch (e) { return fail(e); }
  Object.assign(ed, { site: cur, path: rel, saved: content, lang: langOf(rel), hasDraft: false });
  $("ed-path").textContent = `${cur}/${rel}`;
  $("ed-open").href = `/${cur}/${enc(rel)}`;
  const t = edText();
  t.value = content;
  $("editor").hidden = false;
  t.setSelectionRange(0, 0);
  t.scrollTop = 0;
  edUpdate();
  edHighlight();
  edSyncScroll();
  setPreview(ed.preview);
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
    ed.hasDraft = false; // le serveur supprime le brouillon à l'enregistrement
    edUpdate();
    reloadPreview();
    toast("Enregistré");
  } catch (e) { fail(e); }
  finally { ed.busy = false; $("ed-save").disabled = false; }
}

async function closeEditor() {
  if (edDirty()) {
    const ok = await ask({ title: "Fermer sans enregistrer ?", text: "Les modifications non enregistrées seront perdues.", ok: "Fermer", danger: true });
    if (!ok) return;
  }
  clearTimeout(ed.draftTimer);
  await dropDraft();
  $("editor").hidden = true;
  const f = $("ed-frame"); f.src = "about:blank"; delete f.dataset.url;
  ed.path = null;
  if (cur) loadFiles();
}

function setupEditor() {
  const t = edText();
  t.addEventListener("input", () => {
    edUpdate();
    clearTimeout(ed.draftTimer);
    if (ed.preview) ed.draftTimer = setTimeout(sendDraft, 450);
  });
  t.addEventListener("scroll", edSyncScroll);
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
      t.dispatchEvent(new Event("input"));
    } else if (e.key === "Enter" && !e.ctrlKey && !e.metaKey) {
      // Conserve l'indentation de la ligne courante
      const { selectionStart: a, selectionEnd: b, value: v } = t;
      const ls = v.lastIndexOf("\n", a - 1) + 1;
      const indent = v.slice(ls, a).match(/^[ \t]*/)[0];
      if (indent) {
        e.preventDefault();
        t.setRangeText("\n" + indent, a, b, "end");
        t.dispatchEvent(new Event("input"));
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
  $("ed-preview").onclick = () => setPreview(!ed.preview);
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

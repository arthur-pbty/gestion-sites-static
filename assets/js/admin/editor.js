/* ---------- Éditeur ---------- */
const TEXT_EXT = new Set(["html", "htm", "css", "js", "mjs", "json", "txt", "md", "svg", "xml", "csv",
  "webmanifest", "map", "ts", "scss", "less", "yml", "yaml", "toml", "ini", "htaccess", "gitignore", "env", "vue", "jsx", "tsx"]);
const isText = (name) => {
  const i = name.lastIndexOf(".");
  return i >= 0 ? TEXT_EXT.has(name.slice(i + 1).toLowerCase()) : !/\.[a-z0-9]+$/i.test(name);
};

const ed = { site: null, path: null, left: null, saved: "", busy: false, lang: null, preview: localStorage.getItem("preview") === "1", draftTimer: 0, hlFrame: 0, hasDraft: false };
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
  const status = edDirty() ? "Modifications non enregistrées" : "";
  if ($("ed-status").textContent !== status) $("ed-status").textContent = status;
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
  showFrame(url);
}
// Sans laisser de trace dans l'historique : « retour » doit fermer l'éditeur.
const showFrame = (url) => $("ed-frame").contentWindow.location.replace(url);
function emptyFrame() {
  if ($("ed-frame").dataset.url) showFrame("about:blank");
  delete $("ed-frame").dataset.url;
}

function setPreview(on) {
  ed.preview = on;
  localStorage.setItem("preview", on ? "1" : "0");
  $("ed-preview").setAttribute("aria-pressed", String(on));
  $("editor").classList.toggle("with-preview", on);
  if (on) sendDraft(); else emptyFrame();
}

// Envoie le contenu non enregistré au serveur puis rafraîchit l'aperçu.
async function sendDraft() {
  clearTimeout(ed.draftTimer);
  if (!ed.preview || ed.path === null) return;
  const site = ed.site, path = ed.path;
  try {
    if (edDirty()) {
      await api("PUT", siteApi(site, "draft", { path }), edText().value);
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
  try { await api("DELETE", siteApi(ed.site, "draft", { path: ed.path })); } catch {}
}

async function openEditor(rel) {
  const turn = turns;
  let content;
  try {
    content = (await api("GET", siteApi(cur, "content", { path: rel }))).content;
  } catch (e) {
    fail(e);
    history.replaceState(null, "", address(cur, parent(rel)));
    return route();
  }
  if (turn !== turns) return; // déjà parti ailleurs
  Object.assign(ed, { site: cur, path: rel, saved: content, lang: langOf(rel), hasDraft: false });
  $("ed-path").textContent = `${cur}/${rel}`;
  $("ed-open").href = `/${cur}/${enc(rel)}`;
  const t = edText();
  t.value = content;
  showEditor(true);
  t.setSelectionRange(0, 0);
  t.scrollTop = 0;
  edUpdate();
  edHighlight();
  edSyncScroll();
  setPreview(ed.preview);
  t.focus();
}

// L'éditeur couvre la page : ce qui est dessous n'est plus accessible au clavier.
function showEditor(on) {
  $("editor").hidden = !on;
  for (const e of document.querySelectorAll("#skip, #topbar, #main, footer")) e.inert = on;
}

async function saveEditor() {
  if (ed.busy || ed.path === null) return;
  ed.busy = true;
  $("ed-save").disabled = true;
  const content = edText().value;
  try {
    await api("PUT", siteApi(ed.site, "content", { path: ed.path }), content);
    ed.saved = content;
    ed.hasDraft = false; // le serveur supprime le brouillon à l'enregistrement
    edUpdate();
    reloadPreview();
    toast("Enregistré");
  } catch (e) { fail(e); }
  finally { ed.busy = false; $("ed-save").disabled = false; }
}

// Ferme l'éditeur. Faux si son texte n'est pas enregistré et qu'on choisit d'y rester.
async function leaveEditor() {
  if (ed.path === null) return true;
  if (edDirty() && !await ask({ title: "Fermer sans enregistrer ?", text: "Les modifications non enregistrées seront perdues.", ok: "Fermer", danger: true })) return false;
  clearTimeout(ed.draftTimer);
  dropDraft();
  emptyFrame();
  showEditor(false);
  [ed.left, ed.path] = [ed.path, null];
  return true;
}

// « Fermer » revient à la page d'avant, ou au dossier du fichier s'il a été ouvert directement.
function closeEditor() {
  if (moved) return history.back();
  moved = true;
  history.replaceState(null, "", address(ed.site, parent(ed.path)));
  route();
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
      const { selectionStart: a, selectionEnd: b, value: v } = t;
      if (e.shiftKey) {
        // Retire jusqu'à 2 espaces en début de ligne ; s'il n'y en a pas, sort du texte.
        const ls = v.lastIndexOf("\n", a - 1) + 1;
        const rm = v.slice(ls, ls + 2).match(/^ {1,2}/)?.[0].length || 0;
        if (!rm) return;
        t.setRangeText("", ls, ls + rm, "preserve");
      } else {
        t.setRangeText("  ", a, b, "end");
      }
      e.preventDefault();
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

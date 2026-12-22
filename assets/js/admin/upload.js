/* ---------- Import : envoi par lots, avec progression ---------- */
// Un élément : { file, rel, zip }. `zip` : archive déposée seule, donc à décompresser ;
// une archive rangée dans un dossier fait partie du site et reste entière.
const BATCH_BYTES = 256 * 1024 * 1024, BATCH_FILES = 500;
const JUNK = /^(\.git|\.DS_Store|Thumbs\.db|desktop\.ini|__MACOSX)$/;
const loose = (file) => ({ file, rel: file.name, zip: /\.zip$/i.test(file.name) });
const inFolder = (file) => ({ file, rel: file.webkitRelativePath || file.name });
const wanted = (items) => items.filter((i) => !i.rel.split("/").some((part) => JUNK.test(part)));

let sending = null; // requête en cours, pour pouvoir l'annuler

function showProgress(label, done) {
  $("progress").hidden = label == null;
  if (label == null) return;
  $("progress-label").textContent = label;
  $("progress-fill").style.width = done * 100 + "%";
  $("progress-track").setAttribute("aria-valuenow", Math.round(done * 100));
}

function sendBatch(url, batch, onProgress) {
  return new Promise((resolve, reject) => {
    const form = new FormData(), xhr = new XMLHttpRequest();
    for (const { file, rel } of batch) { form.append("rel", rel); form.append("file", file, file.name); }
    xhr.open("POST", url);
    xhr.setRequestHeader("X-CSRF-Token", csrf);
    xhr.upload.onprogress = (e) => onProgress(e.loaded);
    xhr.onload = () => {
      let j = {};
      try { j = JSON.parse(xhr.responseText); } catch { /* réponse d'un intermédiaire, sans détail */ }
      if (xhr.status === 200) resolve(j);
      else reject(xhr.status === 401 ? expired() : new Error(j.error || (xhr.status === 413 ? "Fichier trop volumineux" : `Erreur ${xhr.status}`)));
    };
    xhr.onerror = () => reject(new Error("Connexion interrompue pendant l’import"));
    xhr.onabort = () => reject(new Error("Import annulé"));
    sending = xhr;
    xhr.send(form);
  });
}

// Envoie tout, puis résume : { files, replaced, unchanged, trash }. `create` : nouveau site.
async function upload(items, { to, path = "", create = false }) {
  if (sending) throw new Error("Un import est déjà en cours");
  sending = {};
  const total = sum(items.map((i) => i.file.size)) || 1, label = `Import de ${count(items.length, "fichier")}`;
  const unzip = create || localStorage.getItem("unzip") !== "0";
  // Les archives à décompresser partent à part : l'option vaut pour tout un envoi.
  const batches = [];
  for (const zips of [false, true]) {
    let batch = null, bytes = 0;
    for (const it of items.filter((i) => !!(unzip && i.zip) === zips)) {
      if (!batch || batch.items.length >= BATCH_FILES || bytes + it.file.size > BATCH_BYTES) {
        batches.push(batch = { items: [], zips });
        bytes = 0;
      }
      batch.items.push(it);
      bytes += it.file.size;
    }
  }
  const all = { files: 0, replaced: 0, unchanged: 0, trash: null };
  let sent = 0;
  try {
    showProgress(label, 0);
    await readSession(); // jeton à jour avant un long envoi
    for (const [i, { items, zips }] of batches.entries()) {
      const query = { path, unzip: +zips, create: +(create && !i) };
      if (all.trash) query.trash = all.trash;
      const r = await sendBatch(siteApi(to, "upload", query), items, (loaded) => {
        const done = Math.min(1, (sent + loaded) / total);
        showProgress(done < 1 ? label : "Mise en place…", done);
      });
      sent += sum(items.map((i) => i.file.size));
      all.files += zips ? r.extracted : r.files;
      all.replaced += r.replaced;
      all.unchanged += r.unchanged;
      all.trash = r.trash || all.trash;
    }
    return all;
  } catch (e) {
    if (all.files) e.message += `. ${count(all.files, "fichier était déjà", "fichiers étaient déjà")} en place.`;
    throw e;
  } finally {
    sending = null;
    homeAt = 0;
    showProgress(null);
  }
}

// Import dans le dossier affiché.
async function importHere(items) {
  items = wanted(items);
  if (!items.length) return;
  const [to, path] = [cur, curPath];
  try {
    const r = await upload(items, { to, path });
    if (r.files && r.unchanged === r.files) toast("Rien n’a changé : tout était déjà à jour");
    else toast(count(r.files, "fichier importé", "fichiers importés") + (r.replaced ? `, dont ${count(r.replaced, "remplacé")}` : ""),
      { action: r.trash && { label: "Corbeille", run: () => go(null, "", "corbeille") } });
  } catch (e) { fail(e); }
  if (cur === to) loadFiles();
}

/* ---------- Glisser-déposer ---------- */
async function readEntry(entry, prefix, out) {
  if (JUNK.test(entry.name)) return;
  if (entry.isFile) {
    const file = await new Promise((ok, ko) => entry.file(ok, ko));
    out.push(prefix ? { file, rel: prefix + file.name } : loose(file));
    return;
  }
  const reader = entry.createReader();
  for (;;) {
    const some = await new Promise((ok, ko) => reader.readEntries(ok, ko));
    if (!some.length) return;
    for (const e of some) await readEntry(e, prefix + entry.name + "/", out);
  }
}

// Toute la fenêtre reçoit les dépôts : sur l'accueil, un nouveau site ; dans un site, un import.
function setupDrop() {
  const hint = $("drop-hint");
  let depth = 0;
  const target = () => {
    if ($("dlg").open || !$("editor").hidden) return null;
    if (view === "home") return { label: "Déposez pour créer un site", run: newSiteFrom };
    if (view === "files") return { label: `Déposez dans ${base(curPath) || cur}`, run: importHere };
    return null;
  };
  const on = (name, run) => addEventListener(name, (e) => {
    if (!e.dataTransfer?.types.includes("Files")) return;
    e.preventDefault(); // sinon le navigateur ouvrirait le fichier à la place de la page
    run(e);
  });
  const leave = () => { depth = 0; hint.hidden = true; };
  on("dragenter", () => {
    const t = target();
    if (++depth === 1 && t) { hint.textContent = t.label; hint.hidden = false; }
  });
  on("dragover", (e) => { e.dataTransfer.dropEffect = target() ? "copy" : "none"; });
  on("dragleave", () => { if (--depth <= 0) leave(); });
  on("drop", async (e) => {
    const t = target(), out = [];
    leave();
    if (!t) return;
    // À lire tout de suite : la liste est vidée dès que l'événement est terminé.
    const entries = [...e.dataTransfer.items].map((i) => i.webkitGetAsEntry?.()).filter(Boolean);
    const files = [...e.dataTransfer.files];
    try {
      if (entries.length) for (const entry of entries) await readEntry(entry, "", out);
      else out.push(...files.map(loose));
      if (out.length) await t.run(out);
      else toast("Il n’y a rien à importer là-dedans", { error: true });
    } catch (err) { fail(err); }
  });
}

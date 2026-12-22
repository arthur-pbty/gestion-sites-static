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

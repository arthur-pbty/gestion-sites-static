/* ---------- Fichiers d'un site ---------- */
const KINDS = [ // icône, extensions
  ["html", "html htm xhtml vue"], ["css", "css scss less"], ["script", "js mjs ts jsx tsx json webmanifest map"],
  ["image", "png jpg jpeg gif webp svg avif ico"], ["police", "woff woff2 ttf otf"],
  ["media", "mp4 webm mov mp3 ogg wav"], ["zip", "zip gz tar 7z"],
];
const extension = (name) => name.slice(name.lastIndexOf(".") + 1).toLowerCase();
const kindOf = (name) => KINDS.find(([, list]) => list.split(" ").includes(extension(name)))?.[0] || "fichier";
const isPage = (name) => /\.x?html?$/i.test(name);

let listSeq = 0;

async function loadFiles() {
  const seq = ++listSeq, q = $("search").value.trim();
  renderCrumbs();
  let r;
  try {
    r = q ? await api("GET", siteApi(cur, "search", { q })) : await api("GET", siteApi(cur, "files", { path: curPath }));
  } catch (e) {
    if (seq !== listSeq) return;
    fail(e);
    if (curPath) go(cur);
    return;
  }
  if (seq !== listSeq) return;
  const entries = q
    ? r.results.map((f) => ({ ...f, rel: f.path, name: base(f.path), where: parent(f.path) }))
    : r.entries.map((f) => ({ ...f, rel: join(curPath, f.name) }));
  $("file-rows").replaceChildren(...entries.map(fileRow));
  $("file-list").hidden = !entries.length;
  const none = $("files-empty");
  none.hidden = entries.length > 0 && !r.more;
  none.textContent = tidy(r.more ? "Il y a d’autres résultats : précisez la recherche."
    : q ? `Aucun fichier ne correspond à « ${q} ».`
    : curPath ? "Ce dossier est vide." : "Ce site est vide. Déposez ses fichiers ici, ou un dossier entier.");
  if (!q) {
    $("index-missing").hidden = r.index_ok || (!curPath && !entries.length);
    $("index-missing-name").textContent = site().index;
  }
  // La ligne qui avait le focus n'existe plus : on repart du fichier quitté, ou du dossier affiché.
  if (document.activeElement === document.body && moved) {
    const edited = [...$("file-rows").querySelectorAll("a")].find((a) => a.dataset.rel === ed.left);
    (edited || $("crumbs").lastChild).focus({ preventScroll: !edited });
  }
  ed.left = null;
}

function renderCrumbs() {
  const parts = curPath ? curPath.split("/") : [], c = $("crumbs");
  c.replaceChildren(el("a", { href: address(cur) }, cur));
  parts.forEach((p, i) => c.append(el("span", { "aria-hidden": "true" }, "/"), el("a", { href: address(cur, parts.slice(0, i + 1).join("/")) }, p)));
  c.lastChild.setAttribute("aria-current", "page");
}

function fileRow(f) {
  const { rel, name, dir } = f, s = site(), url = `/${cur}/${enc(rel)}${dir ? "/" : ""}`, text = !dir && isText(name);
  const inside = dir ? address(cur, rel) : text && address(cur, rel, "modifier");
  const link = el("a", inside ? { href: inside, "data-rel": rel } : { href: url, target: "_blank", rel: "noopener" }, name);
  const more = el("button", { class: "more", "aria-label": `Actions pour ${name}`, "aria-haspopup": "menu", "aria-expanded": "false" }, icon("actions"));
  more.onclick = () => openMenu(more, [
    inside && { label: dir ? "Ouvrir" : "Modifier", href: inside },
    !dir && { label: "Voir en ligne", href: url, blank: true },
    { label: dir ? "Télécharger en .zip" : "Télécharger", href: siteApi(cur, "download", { path: rel }), download: true },
    { label: "Renommer", run: () => renameEntry(rel) },
    !dir && isPage(name) && rel !== s.index && { label: "Choisir comme page d’accueil", run: () => setIndex(rel) },
    null,
    { label: "Supprimer", danger: true, run: () => delEntry(rel, dir) },
  ].filter((x) => x !== false));
  return el("tr", {},
    el("td", {}, el("div", { class: "name" }, icon(dir ? "dossier" : kindOf(name)), el("div", {},
      link,
      rel === s.index && el("span", { class: "tag" }, "Page d’accueil"),
      f.where && el("small", {}, "dans " + f.where),
      el("small", { class: "size" }, dir ? "Dossier" : `${fmtSize(f.size)} / ${ago(f.modified)}`)))),
    el("td", { class: "num" }, dir ? "" : fmtSize(f.size)),
    el("td", { class: "num", title: fmtDate(f.modified) }, ago(f.modified)),
    el("td", {}, more));
}

const badName = (v) => /[\\/]|^\.\.?$/.test(v) ? "Ce nom contient un caractère interdit" : "";
const badPath = (v) => /\\|(^|\/)\.\.?(\/|$)/.test(v) ? "Ce chemin n’est pas valable" : "";
const inHere = (v) => join(curPath, v.replace(/^\/+|\/+$/g, ""));

async function mkdir() {
  const name = await ask({ title: "Nouveau dossier", value: "", placeholder: "images", ok: "Créer", validate: badPath });
  if (!name) return;
  try {
    await api("POST", siteApi(cur, "mkdir"), { path: inHere(name) });
    loadFiles();
  } catch (e) { fail(e); }
}

async function newFile() {
  const name = await ask({ title: "Nouveau fichier", value: "", placeholder: "page.html", ok: "Créer", validate: badPath });
  if (!name) return;
  try {
    await api("PUT", siteApi(cur, "content", { path: inHere(name), create: 1 }), "");
    go(cur, inHere(name), "modifier");
  } catch (e) { fail(e); }
}

async function renameEntry(rel) {
  const name = await ask({ title: "Renommer", value: base(rel), ok: "Renommer", validate: badName });
  if (!name || name === base(rel)) return;
  try {
    await api("POST", siteApi(cur, "rename"), { from: rel, to: join(parent(rel), name) });
    loadFiles();
  } catch (e) { fail(e); }
}

async function delEntry(rel, dir) {
  const ok = await ask({
    title: `Supprimer « ${base(rel)} » ?`,
    text: `${dir ? "Le dossier part à la corbeille avec tout son contenu." : "Le fichier part à la corbeille."} Vous avez 30 jours pour le récupérer.`,
    ok: "Supprimer", danger: true,
  });
  if (!ok) return;
  try {
    const { trash } = await api("DELETE", siteApi(cur, "files", { path: rel }));
    toast(`« ${base(rel)} » est à la corbeille`, { action: { label: "Annuler", run: () => undo(trash) } });
    loadFiles();
  } catch (e) { fail(e); }
}

// Remet en place ce qu'une suppression vient d'envoyer à la corbeille.
async function undo(id) {
  try {
    const r = await api("POST", `/_admin/api/trash/${id}/restore`, {});
    await loadSites();
    toast("Tout est revenu à sa place");
    if (view === "home" || r.site !== cur) go(r.site);
    else route();
  } catch (e) { fail(e); }
}

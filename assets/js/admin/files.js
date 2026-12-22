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
    let link;
    if (f.dir) link = el("a", { href: "#" + enc(cur) + "/" + enc(rel) }, f.name);
    else if (isText(f.name)) link = el("a", { href: url, title: "Modifier", onclick: (ev) => { ev.preventDefault(); openEditor(rel); } }, f.name);
    else link = el("a", { href: url, target: "_blank", rel: "noopener" }, f.name);
    const nameText = el("div", { class: "name-text" }, link);
    if (!f.dir && rel === s.index) nameText.append(el("span", { class: "badge" }, "page par défaut"));
    // Taille et date sous le nom (affichées seulement sur petit écran).
    nameText.append(el("span", { class: "sub" }, f.dir ? "Dossier" : `${fmtSize(f.size)} · ${fmtDate(f.modified)}`));
    const nameCell = el("div", { class: "name" }, el("span", { class: "ico" }, icon(f.name, f.dir)), nameText);

    // Liste unique des actions : boutons sur grand écran, menu « ⋯ » sur petit écran / tactile.
    const actions = [];
    if (!f.dir && isText(f.name)) actions.push({ label: "Modifier", run: () => openEditor(rel) });
    if (!f.dir && /\.html?$/i.test(f.name) && rel !== s.index) actions.push({ label: "Définir par défaut", title: "Afficher ce fichier à /" + cur + "/", run: () => setIndex(rel) });
    if (!f.dir && !isText(f.name)) actions.push({ label: "Ouvrir", run: () => window.open(url, "_blank", "noopener"), menuOnly: true });
    if (f.dir) actions.push({ label: "Télécharger (.zip)", href: `${siteApi(cur)}/download?path=${encodeURIComponent(rel)}` });
    actions.push({ label: "Renommer", run: () => renameEntry(rel, f.name) });
    actions.push({ label: "Supprimer", danger: true, run: () => delEntry(rel, f.dir) });

    const inline = el("span", { class: "acts-inline" });
    for (const a of actions) {
      if (a.menuOnly) continue;
      const cls = "btn ghost small" + (a.danger ? " danger" : "");
      inline.append(a.href
        ? el("a", { class: cls, href: a.href, download: "" }, a.label.replace(" (.zip)", ""))
        : el("button", { class: cls, title: a.title || a.label, onclick: a.run }, a.label));
    }
    const more = el("button", { class: "btn ghost small icon acts-more", "aria-label": `Actions pour ${f.name}`, "aria-haspopup": "menu" }, "⋯");
    more.onclick = () => openMenu(more, actions);
    const acts = el("td", { class: "acts" }, inline, more);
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
  c.classList.toggle("at-root", !curPath);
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

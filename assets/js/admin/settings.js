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

async function toggleImages(ev) {
  const on = ev.target.checked;
  try {
    await api("PUT", siteApi(cur), { images: on });
    await loadSites();
    toast(on ? "Optimisation des images activée" : "Optimisation des images désactivée");
  } catch (e) { ev.target.checked = !on; fail(e); }
}

async function toggleMinify(ev) {
  const on = ev.target.checked;
  try {
    await api("PUT", siteApi(cur), { minify: on });
    await loadSites();
    toast(on ? "Minification activée" : "Minification désactivée");
  } catch (e) { ev.target.checked = !on; fail(e); }
}

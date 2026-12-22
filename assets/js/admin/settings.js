/* ---------- Réglages d'un site ---------- */
function renderSettings() {
  const s = site();
  $("set-index").textContent = s.index;
  $("opt-minify").checked = s.minify;
  $("opt-images").checked = s.images;
  $("btn-download").href = siteApi(cur, "download");
}

async function setOption(change, message) {
  try {
    await api("PUT", siteApi(cur), change);
    await loadSites();
    toast(message);
  } catch (e) { fail(e); }
  route(); // en cas d'échec, l'interrupteur revient à sa place
}

const setIndex = (path) => setOption({ index: path }, `Page d’accueil : ${path}`);

async function chooseIndex() {
  let r;
  try { r = await api("GET", siteApi(cur, "search", { q: "htm" })); } catch (e) { return fail(e); }
  const depth = (p) => p.split("/").length, now = site().index;
  const pages = r.results.filter((f) => !f.dir && isPage(f.path)).map((f) => f.path)
    .sort((a, b) => depth(a) - depth(b) || a.localeCompare(b, "fr"));
  if (!pages.length) return toast("Ce site ne contient encore aucune page .html", { error: true });
  const v = await ask({
    title: "Page d’accueil",
    text: `Elle s’affiche quand on visite ${location.host}/${cur}/`,
    options: pages,
    value: pages.includes(now) ? now : pages.find((p) => /^index\./i.test(base(p))) || pages[0],
    hint: () => r.more ? "Il y a trop de pages pour les lister toutes. Pour une autre, utilisez le menu du fichier." : `${count(pages.length, "page")} dans ce site`,
    ok: "Enregistrer",
  });
  if (v && v !== now) setIndex(v);
}

async function renameSite() {
  const to = await askName({ title: "Renommer le site", text: "L’adresse actuelle ne fonctionnera plus.", value: cur, ok: "Renommer" }, cur);
  if (!to || to === cur) return;
  try {
    await api("POST", siteApi(cur, "rename-site"), { to });
    await loadSites();
    toast(`Le site s’appelle maintenant « ${to} »`);
    go(to, "", "reglages");
  } catch (e) { fail(e); }
}

async function delSite() {
  const name = cur;
  const ok = await ask({
    title: `Supprimer « ${name} » ?`,
    text: "Le site n’est plus en ligne et part à la corbeille avec ses réglages et ses statistiques. Vous avez 30 jours pour le récupérer.",
    ok: "Supprimer", danger: true,
  });
  if (!ok) return;
  try {
    const { trash } = await api("DELETE", siteApi(name));
    toast(`« ${name} » est à la corbeille`, { action: { label: "Annuler", run: () => undo(trash) } });
    go(null);
  } catch (e) { fail(e); }
}

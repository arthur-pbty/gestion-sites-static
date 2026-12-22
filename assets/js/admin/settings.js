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
    toast(message);
  } catch (e) { fail(e); }
  await loadSites();
  route();
}

const setIndex = (path) => setOption({ index: path }, `Page d’accueil : ${path}`);

async function chooseIndex() {
  let pages, more;
  try {
    const r = await api("GET", siteApi(cur, "search", { q: "htm" }));
    pages = r.results.filter((f) => !f.dir && isPage(f.path)).map((f) => f.path);
    more = r.more;
  } catch (e) { return fail(e); }
  const s = site();
  if (!pages.length) return toast("Ce site ne contient encore aucune page .html", { error: true });
  const v = await ask({
    title: "Page d’accueil",
    text: `Elle s’affiche quand on visite ${location.host}/${cur}/`,
    value: pages.includes(s.index) ? s.index : pages.length === 1 ? pages[0] : "",
    placeholder: pages[0], list: pages, ok: "Enregistrer",
    hint: () => `${count(pages.length, "page")} dans ce site`,
    validate: (v) => more || pages.includes(v) ? "" : "Aucune page ne porte ce nom",
  });
  if (v && v !== s.index) setIndex(v);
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

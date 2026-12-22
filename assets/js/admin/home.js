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
  $("opt-images").checked = s.images !== false;
  $("btn-download").href = `${siteApi(s.name)}/download`;
  document.title = `${s.name} — Gestion des sites`;
  $("mb-title").textContent = s.name;
  setNav(false);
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

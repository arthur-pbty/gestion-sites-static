/* ---------- Navigation ---------- */
// #                 accueil
// #nom/chemin       fichiers
// #nom?stats        statistiques
// #nom?reglages     réglages
let view = "";       // home, files, stats ou reglages
let moved = false;   // vrai dès le premier changement de page demandé par l'utilisateur
let turns = 0;

function go(name, path = "", what = "") {
  const hash = name ? "#" + name + (path && "/" + enc(path)) + (what && "?" + what) : "#";
  if (location.hash === hash || (!name && !location.hash)) route();
  else location.hash = hash;
}

function readAddress() {
  const [path, what = ""] = location.hash.slice(1).split("?");
  try {
    const [name, ...parts] = path.split("/").filter(Boolean).map(decodeURIComponent);
    return { name, path: parts.join("/"), what };
  } catch {
    return {}; // adresse abîmée : accueil
  }
}

async function route() {
  if ($("dlg").open) $("dlg-cancel").click();
  closeMenu();
  const { name, path, what } = readAddress();
  if (name && !sites.some((s) => s.name === name)) {
    toast(`Aucun site ne s’appelle « ${name} »`, { error: true });
    history.replaceState(null, "", "/");
    return route();
  }
  const before = `${view} ${cur}`, turn = ++turns;
  cur = name || null;
  view = !cur ? "home" : what === "stats" || what === "reglages" ? what : "files";
  const changed = before !== `${view} ${cur}`;
  if (changed || curPath !== path) $("search").value = "";
  curPath = path || "";
  document.title = (cur ? cur + " — " : "") + "Gestion des sites";
  try {
    if (cur) renderSite();
    else if (!home) await loadHome();
    else {
      renderHome(); // tout de suite, avec les derniers chiffres connus
      if (Date.now() - homeAt > 3000) loadHome().catch(fail);
    }
  } catch (e) { return fail(e); }
  if (turn !== turns) return; // déjà parti ailleurs
  $("view-home").hidden = view !== "home";
  $("view-site").hidden = !cur;
  // Une nouvelle page se lit depuis son titre, au clavier comme à l'écran.
  if (changed && moved) {
    scrollTo(0, 0);
    $(cur ? "site-name" : "home-title").focus({ preventScroll: true });
  }
}

function renderSite() {
  const s = site(), address = `${location.host}/${cur}/`;
  $("site-name").replaceChildren(cur, el("i", {}, "."));
  $("site-link").href = `/${cur}/`;
  $("site-link").textContent = address;
  $("site-date").textContent = s.created ? `/ depuis le ${fmtDate(s.created, { dateStyle: "long" })}` : "";
  $("site-num").textContent = `A/P — ${pad(sites.indexOf(s) + 1)}`;
  $("site-meta").textContent = address;
  for (const a of $("tabs").children) {
    const what = a.dataset.view;
    a.href = "#" + cur + (what && "?" + what);
    if ((what || "files") === view) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  }
  $("view-files").hidden = view !== "files";
  $("view-stats").hidden = view !== "stats";
  $("view-settings").hidden = view !== "reglages";
  if (view === "files") loadFiles();
  else if (view === "stats") loadStats();
  else renderSettings();
}

/* ---------- Menus ---------- */
const siteItems = () => [
  ...sites.map((s) => ({ label: s.name, href: "#" + s.name, current: s.name === cur })),
  sites.length && null,
  { label: "Tous les sites", href: "#", current: !cur },
  { label: "Nouveau site", run: () => createSite() },
].filter((x) => x !== 0);

const importItems = () => {
  const unzip = localStorage.getItem("unzip") !== "0";
  return [
    { label: "Des fichiers", run: () => $("in-files").click() },
    { label: "Un dossier", run: () => $("in-dir").click() },
    null,
    { label: "Décompresser les .zip", checked: unzip, run: () => localStorage.setItem("unzip", unzip ? "0" : "1") },
  ];
};

async function logout() {
  try { await api("POST", "/_admin/logout"); } catch { /* déjà déconnecté */ }
  location.replace("/");
}

/* ---------- Démarrage ---------- */
function setup() {
  const menu = (id, items) => { $(id).onclick = () => openMenu($(id), items()); };
  menu("btn-sites", siteItems);
  menu("btn-menu", () => [...siteItems(), null, { label: "← arthurp.fr", href: "https://arthurp.fr" }, { label: "Déconnexion", run: logout }]);
  menu("btn-new", () => [{ label: "Un fichier", run: newFile }, { label: "Un dossier", run: mkdir }]);
  menu("btn-import", importItems);
  $("btn-logout").onclick = logout;
  $("skip").onclick = (e) => { e.preventDefault(); $(cur ? "site-name" : "home-title").focus(); };

  const pick = (button, input, run) => {
    if (button) $(button).onclick = () => $(input).click();
    $(input).onchange = (e) => { const files = [...e.target.files]; e.target.value = ""; run(files); };
  };
  pick("btn-new-dir", "in-new-dir", (files) => newSiteFrom(files.map(inFolder)));
  pick("btn-new-zip", "in-new-zip", (files) => newSiteFrom(files.map(loose)));
  pick(null, "in-files", (files) => importHere(files.map(loose)));
  pick(null, "in-dir", (files) => importHere(files.map(inFolder)));
  $("btn-new-empty").onclick = () => createSite();
  $("btn-cancel").onclick = () => sending?.abort?.();

  let typing;
  $("search").oninput = () => { clearTimeout(typing); typing = setTimeout(loadFiles, 150); };
  $("btn-fix-index").onclick = $("btn-index").onclick = chooseIndex;
  $("btn-rename-site").onclick = renameSite;
  $("btn-del-site").onclick = delSite;
  $("opt-minify").onchange = (e) => setOption({ minify: e.target.checked }, e.target.checked ? "Le code est allégé" : "Le code part tel quel");
  $("opt-images").onchange = (e) => setOption({ images: e.target.checked }, e.target.checked ? "Les images sont allégées" : "Les images partent telles quelles");

  setupMenu();
  setupDrop();
  setupStats();
  setupEditor();
  addEventListener("hashchange", () => { moved = true; route(); });
}

(async () => {
  try {
    const [me] = await Promise.all([readSession(), readAddress().name ? loadSites() : loadHome()]);
    $("whoami").textContent = me.username;
    setup();
    await route();
  } catch (e) { fail(e); }
})();

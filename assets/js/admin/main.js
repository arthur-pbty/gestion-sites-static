/* ---------- Navigation (#site/chemin) ---------- */
function go(site, path = "") {
  const h = site ? "#" + enc(site) + (path ? "/" + enc(path) : "") : "#";
  if (location.hash !== h) location.hash = h; else route();
}
function route() {
  const raw = location.hash.slice(1);
  const parts = raw ? raw.split("/").map(decodeURIComponent) : [];
  const site = parts.shift() || null;
  if (!site || !sites.some((s) => s.name === site)) {
    cur = null;
    renderSites();
    $("site").hidden = true;
    $("empty").hidden = false;
    $("mb-title").textContent = "Sites";
    setNav(false);
    return;
  }
  cur = site;
  curPath = parts.filter(Boolean).join("/");
  renderSites();
  renderSite();
  loadFiles();
  if (tab === "stats") loadStats();
}

/* ---------- Tiroir (téléphone) ---------- */
function setNav(open) {
  document.body.classList.toggle("nav-open", open);
  $("scrim").hidden = !open;
  $("btn-menu").setAttribute("aria-expanded", String(open));
  if (open) $("sidebar").querySelector(".site-list a.active, .site-list a, button")?.focus({ preventScroll: true });
}

function siteMenuItems() {
  const s = sites.find((x) => x.name === cur);
  return [
    { label: "Minifier le code", checked: s.minify !== false, run: () => { $("opt-minify").checked = !(s.minify !== false); toggleMinify({ target: $("opt-minify") }); } },
    { label: "Optimiser les images", checked: s.images !== false, run: () => { $("opt-images").checked = !(s.images !== false); toggleImages({ target: $("opt-images") }); } },
    { sep: true },
    { label: `Page par défaut : ${s.index}`, run: editIndex },
    { label: "Télécharger (.zip)", href: `${siteApi(s.name)}/download` },
    { label: "Renommer le site", run: renameSite },
    { sep: true },
    { label: "Supprimer le site", danger: true, run: delSite },
  ];
}

function addMenuItems() {
  return [
    { label: "Importer des fichiers", run: () => $("in-files").click() },
    { label: "Importer un dossier", run: () => $("in-dir").click() },
    { sep: true },
    { label: "Nouveau fichier", run: newFile },
    { label: "Nouveau dossier", run: mkdir },
  ];
}

/* ---------- Démarrage ---------- */
async function init() {
  try {
    const me = await api("GET", "/_admin/api/me");
    csrf = me.csrf;
    $("whoami").textContent = me.username;
    await loadSites();
  } catch (e) { return fail(e); }

  $("btn-new-site").onclick = newSite;
  $("btn-index").onclick = editIndex;
  $("btn-del-site").onclick = delSite;
  $("btn-mkdir").onclick = mkdir;
  $("btn-newfile").onclick = newFile;
  $("btn-rename-site").onclick = renameSite;
  $("opt-minify").onchange = toggleMinify;
  $("opt-images").onchange = toggleImages;
  setupEditor();
  for (const b of document.querySelectorAll(".tab")) b.onclick = () => showTab(b.dataset.tab);
  for (const b of document.querySelectorAll("#period button")) b.onclick = () => {
    statDays = +b.dataset.days;
    for (const x of document.querySelectorAll("#period button")) x.classList.toggle("active", x === b);
    loadStats();
  };
  let rt;
  window.addEventListener("resize", () => { clearTimeout(rt); rt = setTimeout(() => tab === "stats" && loadStats(), 200); });
  $("btn-up-files").onclick = () => $("in-files").click();
  $("btn-up-dir").onclick = () => $("in-dir").click();
  $("in-files").onchange = (e) => { upload([...e.target.files].map((f) => ({ file: f, rel: f.name }))); e.target.value = ""; };
  $("in-dir").onchange = (e) => { upload([...e.target.files].map((f) => ({ file: f, rel: f.webkitRelativePath || f.name }))); e.target.value = ""; };
  $("btn-logout").onclick = async () => {
    try { await api("POST", "/_admin/logout"); } catch {}
    location.replace("/");
  };
  const unzip = $("opt-unzip");
  unzip.checked = localStorage.getItem("unzip") !== "0";
  unzip.onchange = () => localStorage.setItem("unzip", unzip.checked ? "1" : "0");

  setupDrop();
  setupMenu();
  $("btn-menu").onclick = () => setNav(!document.body.classList.contains("nav-open"));
  $("scrim").onclick = () => setNav(false);
  $("btn-new-site-m").onclick = newSite;
  $("btn-site-menu").onclick = () => openMenu($("btn-site-menu"), siteMenuItems());
  $("btn-add").onclick = () => openMenu($("btn-add"), addMenuItems());
  document.addEventListener("keydown", (e) => { if (e.key === "Escape" && document.body.classList.contains("nav-open")) setNav(false); });
  // Revenir sur grand écran (rotation, pliant déplié) ferme le tiroir.
  matchMedia("(min-width: 761px)").addEventListener("change", (e) => { if (e.matches) setNav(false); });
  window.addEventListener("hashchange", route);
  route();
}
init();

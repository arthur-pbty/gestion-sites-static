/* ---------- Accueil : une carte par site ---------- */
let home = null;     // dernière réponse du serveur
let homeAt = 0;      // son heure ; 0 dès qu'une action a pu la changer
let homeSeq = 0;

async function loadSites() {
  sites = await api("GET", "/_admin/api/sites");
}

async function loadHome() {
  const seq = ++homeSeq, at = Date.now(), fresh = await api("GET", "/_admin/api/overview");
  if (seq !== homeSeq) return;
  [home, homeAt, sites] = [fresh, at, fresh.sites];
  renderHome();
}

function renderHome() {
  const weeks = home.sites.map((s) => sum(s.visitors)), total = sum(weeks), best = Math.max(...weeks);
  $("home-lead").replaceChildren(...(
    !home.sites.length ? ["Rien en ligne pour l’instant. ", el("em", {}, "Le premier site n’attend qu’un dossier.")]
    : !total ? ["Aucun visiteur ces sept derniers jours."]
    : [`${count(total, "visiteur")} ces sept derniers jours`, best < total ? el("em", {}, `, dont ${nf.format(best)} sur ${home.sites[weeks.indexOf(best)].name}.`) : "."]
  ));
  $("site-grid").replaceChildren(...home.sites.map(siteCard), $("new-site"));
  $("new-num").textContent = pad(home.sites.length + 1);
  $("home-meta").replaceChildren(`${count(home.sites.length, "site")} / ${fmtSize(sum(home.sites.map((s) => s.bytes)))}`,
    ...(home.trash.count ? [" / ", el("a", { href: address(null, "", "corbeille") }, `Corbeille ${fmtSize(home.trash.bytes)}`)] : []));
}

function siteCard(s, i) {
  return el("article", { class: "site-card" },
    el("p", { class: "id" }, `${pad(i + 1)} / ${s.modified ? "Modifié " + ago(s.modified) : "Vide"}`),
    el("a", { class: "arrow", href: `/${s.name}/`, target: "_blank", rel: "noopener", title: "Voir le site en ligne", "aria-label": `Voir ${s.name} en ligne` }, icon("lien")),
    el("h2", {}, el("a", { href: "#" + s.name }, s.name)),
    !s.index_ok && el("p", { class: "warn" }, icon("alerte"),
      tidy(s.files ? `${s.index} n’existe pas : les visiteurs voient une erreur.` : "Aucun fichier : les visiteurs voient une erreur.")),
    weekChart(s),
    el("p", { class: "facts" }, `${count(s.files, "fichier")} / ${fmtSize(s.bytes)}`));
}

// Sept barres, la dernière pour aujourd'hui. Survoler ou toucher une barre affiche son jour.
function weekChart(s) {
  const total = sum(s.visitors), max = Math.max(4, ...s.visitors), STEP = 20, H = 50;
  const day = (i) => fmtDay(home.days[i], { weekday: "long", day: "numeric", month: "long" });
  const value = el("b"), unit = el("span"), when = el("span");
  const show = (i) => {
    const n = i < 0 ? total : s.visitors[i];
    value.textContent = nf.format(n);
    unit.textContent = n > 1 ? "visiteurs" : "visiteur";
    when.textContent = i < 0 ? "en 7 jours" : fmtDay(home.days[i], { weekday: "long", day: "numeric" });
    bars.forEach((b, j) => b.classList.toggle("on", i === j));
  };
  const bars = s.visitors.map((n, i) => {
    const h = Math.max(2, Math.round(n / max * H));
    return sv("rect", { x: i * STEP, y: H - h, width: 14, height: h });
  });
  const svg = sv("svg", {
    viewBox: `0 0 134 ${H}`, role: "img",
    "aria-label": "Visiteurs par jour. " + s.visitors.map((n, i) => `${day(i)} : ${n}`).join(", "),
    onpointermove: (e) => show(Math.min(6, Math.max(0, Math.floor((e.clientX - svg.getBoundingClientRect().left) / STEP)))),
    onpointerleave: () => show(-1),
    onclick: () => go(s.name, "", "stats"),
  }, ...bars);
  show(-1);
  return el("figure", { class: "week" }, svg, el("figcaption", {}, value, unit, when));
}

/* ---------- Nouveau site ---------- */
const slug = (text) => text.toLowerCase().replaceAll("œ", "oe").replaceAll("æ", "ae")
  .normalize("NFD").replace(/[̀-ͯ]/g, "")
  .replace(/[^a-z0-9_-]+/g, "-").replace(/^[-_]+/, "").slice(0, 63).replace(/-+$/, "");

// Ce qui empêche de prendre ce nom, ou "" s'il est libre.
function nameProblem(name, except) {
  if (!name) return "Il faut au moins une lettre ou un chiffre";
  if (name === "en") return "Le nom « en » est réservé à l’outil";
  return name !== except && sites.some((s) => s.name === name) ? `Un site s’appelle déjà « ${name} »` : "";
}

function freeName(name) {
  let n = 2;
  while (nameProblem(`${name}-${n}`)) n++;
  return `${name}-${n}`;
}

const askName = async (question, except) => {
  const v = await ask({
    placeholder: "mon-site",
    hint: (text) => `Adresse : ${location.host}/${slug(text) || "…"}/`,
    validate: (text) => nameProblem(slug(text), except),
    ...question,
  });
  return v && slug(v);
};

// Crée un site, avec ses fichiers s'il y en a. Le nom n'est demandé que s'il le faut.
async function createSite(suggested = "", items = []) {
  let name = slug(suggested);
  const problem = name && nameProblem(name);
  if (!name || problem) {
    name = await askName({
      title: problem ? "Quel autre nom ?" : items.length ? "Quel nom pour ce site ?" : "Nouveau site",
      text: problem ? `${problem}. Pour le mettre à jour, annulez, ouvrez-le et déposez le dossier dedans.` : "Il donne son adresse au site.",
      value: problem ? freeName(name) : "",
      ok: "Créer le site",
    });
    if (!name) return;
  }
  try {
    if (items.length) await upload(items, { to: name, create: true });
    else await api("POST", "/_admin/api/sites", { name });
    if (items.length) toast(`« ${name} » est en ligne`, { action: { label: "Voir", run: () => open(`/${name}/`, "_blank", "noopener") } });
    else toast(`« ${name} » est créé, il attend ses fichiers`);
  } catch (e) { fail(e); }
  // Un gros import interrompu en route a pu créer le site : on l'ouvre s'il existe.
  try { await loadSites(); } catch { return; }
  if (sites.some((s) => s.name === name)) go(name);
}

// Un seul dossier ou une seule archive : le site prend son nom. Fichiers en vrac : on demande.
function newSiteFrom(items) {
  items = wanted(items);
  if (!items.length) return;
  const roots = new Set(items.map((i) => i.rel.split("/")[0])), [root] = roots;
  if (roots.size > 1) return createSite("", items);
  if (items[0].rel === root) return createSite(items[0].zip ? root.slice(0, -4) : "", items);
  return createSite(root, items.map((i) => ({ ...i, rel: i.rel.slice(root.length + 1) })));
}

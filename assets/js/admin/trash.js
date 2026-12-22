/* ---------- Corbeille ---------- */
const TRASH = "/_admin/api/trash";
let trashSeq = 0;

async function loadTrash() {
  const seq = ++trashSeq, r = await api("GET", TRASH);
  if (seq === trashSeq) renderTrash(r.items, r.bytes);
}

function renderTrash(items, bytes) {
  const list = $("trash-list"), lines = () => [...list.querySelectorAll("li")];
  const at = lines().indexOf(document.activeElement.closest("li"));
  const opened = [...list.querySelectorAll("[open]")].map((d) => d.dataset.key);
  // Les versions successives d'un même fichier tiennent sur une ligne.
  const groups = new Map();
  for (const t of items) {
    const key = t.kind === "edit" ? `${t.site}/${t.path}` : t.id;
    groups.set(key, [...(groups.get(key) || []), t]);
  }
  $("trash-lead").replaceChildren(
    groups.size ? `${count(groups.size, "élément")}, ${fmtSize(bytes)}. ` : "Rien à récupérer. ",
    el("em", {}, groups.size ? "Chacun s’efface tout seul au bout de 30 jours." : "Ce que vous supprimez ou remplacez reste ici 30 jours."));
  $("trash-tools").hidden = !groups.size;
  list.replaceChildren(...[...groups].map(([key, versions]) => {
    const [t] = versions, lost = t.kind !== "site" && !t.site_exists;
    const why = lost && `Le site « ${t.site} » n’existe plus : ${items.some((x) => x.kind === "site" && x.site === t.site) ? "restaurez" : "recréez"}-le d’abord.`;
    if (versions.length === 1) return el("li", { class: "kept" }, ...keptText(versions, why), keptActions(t, lost));
    const choose = el("span", { class: "acts" }, el("span", { class: "btn ghost" }, "Versions", icon("bas")));
    return el("li", {}, el("details", { "data-key": key, open: opened.includes(key) },
      el("summary", { class: "kept" }, ...keptText(versions, why), choose),
      el("ul", {}, ...versions.map((v) => el("li", { class: "kept" },
        el("div", { class: "what" }, el("b", {}, fmtDate(v.at, { dateStyle: "medium", timeStyle: "medium" })), el("small", {}, keptFacts([v]))), keptActions(v, lost))))));
  }));
  // La ligne qui avait le focus a disparu : la suivante le prend.
  if (at < 0) return;
  const next = lines()[Math.min(at, lines().length - 1)]?.querySelector("button:enabled, summary");
  (next || $("trash-title")).focus();
}

const keptFolder = (t) => t.dir && t.kind !== "delete" ? t.path : parent(t.path);
const keptPlace = (t) => [t.site, keptFolder(t)].filter(Boolean).join("/");
const keptName = (t) => t.kind === "site" ? t.site
  : t.kind === "delete" || t.kind === "edit" ? base(t.path)
  : t.names.map(base).join(", ") + (t.files > t.names.length ? ` et ${count(t.files - t.names.length, "autre")}` : "");
const keptFacts = (versions) => [
  ago(versions[0].at),
  versions[0].days_left > 1 ? `encore ${versions[0].days_left} jours` : "dernier jour",
  fmtSize(sum(versions.map((v) => v.bytes))),
].join(" / ");

function keptText(versions, why) {
  const [t] = versions, place = keptPlace(t), many = t.files > 1 ? "s" : "", inside = `, ${count(t.files, "fichier")}`;
  const what = {
    site: "Site supprimé" + inside,
    delete: t.dir ? `Dossier supprimé de ${place}${inside}` : `Fichier supprimé de ${place}`,
    edit: `${versions.length > 1 ? versions.length + " versions précédentes" : "Version précédente"}, dans ${place}`,
    replace: `Remplacé${many} par un import dans ${place}`,
    restore: `Remplacé${many} par une restauration dans ${place}`,
  }[t.kind];
  return [
    icon(t.kind === "site" ? "site" : t.kind === "delete" && t.dir ? "dossier" : kindOf(t.names[0] || t.path)),
    el("div", { class: "what" }, el("b", {}, keptName(t)), el("small", {}, what), why && el("small", { class: "why" }, tidy(why))),
    el("small", { class: "when", title: fmtDate(t.at) }, keptFacts(versions)),
  ];
}

function keptActions(t, lost) {
  const name = keptName(t) + (t.kind === "edit" ? `, version du ${fmtDate(t.at)}` : "");
  return el("div", { class: "acts" },
    el("button", { class: "btn ghost", disabled: lost, "aria-label": `Restaurer ${name}`, onclick: () => restore(t) }, "Restaurer"),
    el("button", { class: "more", title: "Supprimer définitivement", "aria-label": `Supprimer définitivement ${name}`, onclick: () => erase(t, name) }, icon("fermer")));
}

async function putBack(id, to) {
  const r = await api("POST", `${TRASH}/${id}/restore`, { to });
  await loadSites();
  return r;
}

async function restore(t) {
  const problem = t.kind === "site" && nameProblem(t.site);
  const to = problem ? await askName({ title: "Quel autre nom ?", text: `${problem}. Celui de la corbeille peut revenir à côté, sous un autre nom.`, value: freeName(t.site), ok: "Restaurer" }) : undefined;
  if (to === null) return;
  try {
    const r = await putBack(t.id, to);
    toast(t.kind === "site" ? `« ${r.site} » est de nouveau en ligne` : `De retour dans ${keptPlace(t)} : ${keptName(t)}`,
      { action: { label: "Ouvrir", run: () => go(r.site, keptFolder(t)) } });
  } catch (e) { fail(e); }
  loadTrash().catch(fail);
}

async function erase(t, name) {
  if (!await ask({ title: "Supprimer définitivement ?", text: `${name} : plus aucun moyen de revenir en arrière.`, ok: "Supprimer", danger: true, careful: true })) return;
  try {
    await api("DELETE", `${TRASH}/${t.id}`);
    toast("Supprimé définitivement");
  } catch (e) { fail(e); }
  loadTrash().catch(fail);
}

async function emptyTrash() {
  if (!await ask({ title: "Vider la corbeille ?", text: "Tout ce qu’elle contient est effacé, sans aucun moyen de revenir en arrière.", ok: "Vider", danger: true, careful: true })) return;
  try {
    await api("DELETE", TRASH);
    toast("La corbeille est vide");
    await loadTrash();
    $("trash-title").focus();
  } catch (e) { fail(e); }
}

// « Annuler » juste après une suppression.
async function undo(id) {
  try {
    const { site: name } = await putBack(id);
    toast("Tout est revenu à sa place");
    if (name === cur) route(); else go(name);
  } catch (e) { fail(e); }
}

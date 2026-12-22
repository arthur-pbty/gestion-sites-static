/* ---------- Dialogue : question, ou confirmation si `value` est absent ---------- */
// options         : choix dans une liste, au lieu d'un texte à taper
// hint(texte)     : aide affichée sous le champ pendant la frappe
// validate(texte) : explication de ce qui ne va pas, "" si tout va bien
// careful         : le bouton « Annuler » est présélectionné
function ask({ title, text = "", value, placeholder = "", options, ok = "OK", danger = false, careful = false, hint, validate }) {
  const dlg = $("dlg"), help = $("dlg-hint"), question = value !== undefined, input = $(options ? "dlg-select" : "dlg-input");
  $("dlg-title").textContent = tidy(title);
  $("dlg-text").textContent = tidy(text);
  $("dlg-text").hidden = !text;
  $("dlg-select").replaceChildren(...(options || []).map((v) => el("option", {}, v)));
  $("dlg-ok").textContent = ok;
  $("dlg-ok").classList.toggle("danger", danger);
  dlg.classList.toggle("red", danger);
  $("dlg-input").hidden = $("dlg-select").hidden = true;
  input.hidden = help.hidden = !question;
  input.value = value ?? "";
  input.placeholder = placeholder;
  const explain = (problem = "") => {
    help.textContent = tidy(problem || (hint ? hint(input.value.trim()) : ""));
    help.classList.toggle("err", !!problem);
  };
  explain();
  return new Promise((resolve) => {
    const stop = new AbortController(), on = (target, name, run) => target.addEventListener(name, run, { signal: stop.signal });
    const done = (v) => { stop.abort(); dlg.close(); resolve(v); };
    on(input, "input", () => explain());
    on($("dlg-form"), "submit", (e) => {
      e.preventDefault();
      if (!question) return done(true);
      const v = input.value.trim(), problem = v ? validate?.(v) : "Ce champ est vide";
      if (!problem) return done(v);
      explain(problem);
      input.focus();
    });
    on($("dlg-cancel"), "click", () => done(null));
    on(dlg, "cancel", (e) => { e.preventDefault(); done(null); });
    dlg.showModal();
    if (question) { input.focus(); input.select?.(); } else $(careful ? "dlg-cancel" : "dlg-ok").focus();
  });
}

/* ---------- Menu ---------- */
// Éléments : { label, run | href, download, blank, current, checked, danger }, ou null pour un trait.
let menuAnchor = null;
function closeMenu() {
  if (!menuAnchor) return;
  const anchor = menuAnchor;
  menuAnchor = null;
  $("menu").hidden = true;
  anchor.setAttribute("aria-expanded", "false");
  anchor.focus({ preventScroll: true });
}
function openMenu(anchor, items) {
  const again = menuAnchor === anchor;
  closeMenu();
  if (again) return;
  const m = $("menu");
  m.replaceChildren(...items.map((it) => {
    if (!it) return el("hr");
    const toggle = it.checked !== undefined;
    return el(it.href ? "a" : "button", {
      role: toggle ? "menuitemcheckbox" : "menuitem",
      "aria-checked": toggle && String(it.checked),
      "aria-current": it.current && "true",
      class: it.danger && "danger",
      href: it.href,
      download: it.download,
      target: it.blank && "_blank",
      rel: it.blank && "noopener",
      onclick: () => { closeMenu(); it.run?.(); },
    }, toggle && el("span", { class: "box" }, it.checked ? icon("coche") : ""), it.label);
  }));
  m.hidden = false;
  // Sous le bouton, sans sortir de l'écran.
  const r = anchor.getBoundingClientRect(), wide = document.documentElement.clientWidth;
  const below = r.bottom + 6, fits = below + m.offsetHeight <= innerHeight - 8;
  m.style.left = Math.min(Math.max(8, r.right - m.offsetWidth), wide - m.offsetWidth - 8) + "px";
  m.style.top = (fits ? below : Math.max(8, r.top - m.offsetHeight - 6)) + "px";
  menuAnchor = anchor;
  anchor.setAttribute("aria-expanded", "true");
  m.querySelector("a, button").focus({ preventScroll: true });
}
function setupMenu() {
  const m = $("menu");
  document.addEventListener("pointerdown", (e) => {
    if (menuAnchor && !m.contains(e.target) && !menuAnchor.contains(e.target)) closeMenu();
  });
  document.addEventListener("keydown", (e) => {
    if (!menuAnchor) return;
    const items = [...m.querySelectorAll("a, button")], i = items.indexOf(document.activeElement);
    const to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: -1 }[e.key];
    if (to !== undefined) items.at(to % items.length).focus();
    else if (e.key === "Escape" || e.key === "Tab") closeMenu();
    else return;
    e.preventDefault();
    e.stopPropagation();
  }, true);
  for (const name of ["resize", "scroll"]) addEventListener(name, closeMenu, { passive: true });
}

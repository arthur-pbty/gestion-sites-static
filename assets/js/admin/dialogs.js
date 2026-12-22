/* ---------- Dialogue générique (remplace prompt/confirm) ---------- */
function ask({ title, text = "", value, placeholder = "", ok = "OK", danger = false, validate }) {
  const dlg = $("dlg"), input = $("dlg-input"), hint = $("dlg-hint"), okBtn = $("dlg-ok");
  $("dlg-title").textContent = title;
  $("dlg-text").textContent = text;
  $("dlg-text").hidden = !text;
  input.hidden = value === undefined;
  input.value = value ?? "";
  input.placeholder = placeholder;
  hint.textContent = "";
  hint.className = "hint";
  hint.hidden = value === undefined;
  okBtn.textContent = ok;
  okBtn.className = "btn primary" + (danger ? " danger-bg" : "");
  return new Promise((resolve) => {
    const done = (v) => { cleanup(); dlg.close(); resolve(v); };
    const onSubmit = (ev) => {
      ev.preventDefault();
      if (value === undefined) return done(true);
      const v = input.value.trim();
      const msg = validate ? validate(v) : (v ? "" : "Champ requis");
      if (msg) { hint.textContent = msg; hint.className = "hint err"; input.focus(); return; }
      done(v);
    };
    const onCancel = () => done(null);
    const cleanup = () => {
      $("dlg-form").removeEventListener("submit", onSubmit);
      $("dlg-cancel").removeEventListener("click", onCancel);
      dlg.removeEventListener("cancel", onCancel);
    };
    $("dlg-form").addEventListener("submit", onSubmit);
    $("dlg-cancel").addEventListener("click", onCancel);
    dlg.addEventListener("cancel", onCancel);
    dlg.showModal();
    if (value !== undefined) { input.focus(); input.select(); } else okBtn.focus();
  });
}

/* ---------- Menu contextuel ---------- */
// items : { label, run?, href?, danger?, checked?, sep? }
let menuAnchor = null;
function closeMenu() {
  const m = $("menu");
  if (m.hidden) return;
  m.hidden = true;
  menuAnchor?.setAttribute("aria-expanded", "false");
  menuAnchor?.focus({ preventScroll: true });
  menuAnchor = null;
}
function openMenu(anchor, items) {
  const m = $("menu");
  if (!m.hidden && menuAnchor === anchor) return closeMenu();
  closeMenu();
  m.replaceChildren();
  for (const it of items) {
    if (it.sep) { m.append(el("hr")); continue; }
    const b = el("button", { role: it.checked === undefined ? "menuitem" : "menuitemcheckbox", class: it.danger ? "danger" : "" });
    if (it.checked !== undefined) {
      b.setAttribute("aria-checked", String(it.checked));
      b.append(el("span", { class: "check-mark" }, it.checked ? "✓" : ""));
    }
    b.append(it.label);
    b.onclick = () => {
      closeMenu();
      if (it.href) { const a = el("a", { href: it.href, download: "" }); document.body.append(a); a.click(); a.remove(); }
      else it.run?.();
    };
    m.append(b);
  }
  m.hidden = false;
  // Positionnement sous le bouton, en restant dans l'écran (pliants, petits téléphones).
  const r = anchor.getBoundingClientRect(), mw = m.offsetWidth, mh = m.offsetHeight;
  const vw = document.documentElement.clientWidth, vh = window.innerHeight;
  let left = Math.min(Math.max(8, r.right - mw), vw - mw - 8);
  let top = r.bottom + 6;
  if (top + mh > vh - 8) top = Math.max(8, r.top - mh - 6);
  m.style.left = left + "px";
  m.style.top = top + "px";
  menuAnchor = anchor;
  anchor.setAttribute("aria-expanded", "true");
  m.querySelector("button")?.focus({ preventScroll: true });
}
function setupMenu() {
  document.addEventListener("pointerdown", (e) => {
    if (!$("menu").hidden && !$("menu").contains(e.target) && e.target !== menuAnchor && !menuAnchor?.contains(e.target)) closeMenu();
  });
  document.addEventListener("keydown", (e) => {
    const m = $("menu");
    if (m.hidden) return;
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); closeMenu(); return; }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const items = [...m.querySelectorAll("button")];
      const i = items.indexOf(document.activeElement);
      items[(i + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length]?.focus();
    }
  }, true);
  window.addEventListener("resize", closeMenu);
  $("main").addEventListener("scroll", closeMenu, { passive: true });
  window.addEventListener("scroll", closeMenu, { passive: true });
}

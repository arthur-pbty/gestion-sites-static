// Bandeau qui propose l'autre langue (fermeture gardée dans localStorage, clé lang-hint-dismissed).
(() => {
  const hint = document.querySelector("[data-lang-hint]"), KEY = "lang-hint-dismissed";
  const french = (navigator.language || "fr").toLowerCase().startsWith("fr");
  let dismissed = false;
  try { dismissed = localStorage.getItem(KEY) === "1"; } catch { /* stockage indisponible */ }
  if (dismissed || french !== (hint.dataset.langHint === "fr")) return;
  hint.hidden = false;
  hint.querySelector("button").addEventListener("click", () => {
    hint.hidden = true;
    try { localStorage.setItem(KEY, "1"); } catch { /* stockage indisponible */ }
  });
})();

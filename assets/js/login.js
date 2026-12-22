/* Connexion. Sous /en/, les messages du serveur sont traduits. */
const form = document.getElementById("login-form"), err = document.getElementById("login-error");
const en = document.documentElement.lang === "en";
const tr = (m) => {
  if (!en) return m;
  if (m === "Identifiants invalides") return "Invalid username or password";
  const t = /^Trop de tentatives\. Réessayez dans (\d+) min\.$/.exec(m);
  return t ? `Too many attempts. Try again in ${t[1]} min.` : m;
};
form.addEventListener("submit", async (ev) => {
  ev.preventDefault();
  err.hidden = true;
  const btn = form.querySelector("button");
  btn.disabled = true;
  try {
    const r = await fetch("/_admin/login", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ username: form.username.value, password: form.password.value }),
      credentials: "same-origin",
    });
    if (r.ok) { location.replace("/"); return; }
    const j = await r.json().catch(() => ({}));
    err.textContent = (j.error && tr(j.error)) || (en ? "Sign-in failed" : "Connexion impossible");
    err.hidden = false;
    form.password.value = "";
    form.password.focus();
  } catch {
    err.textContent = en ? "Server unreachable" : "Serveur injoignable";
    err.hidden = false;
  } finally {
    btn.disabled = false;
  }
});

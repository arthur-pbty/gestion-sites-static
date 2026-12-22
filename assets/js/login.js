/* Connexion. Le serveur répond en français : sous /en/, le message vient du code de la réponse. */
const form = document.getElementById("login-form"), err = document.getElementById("login-error");
const en = document.documentElement.lang === "en";
const explain = (status, text) =>
  !en ? text || "Connexion impossible"
  : status === 401 ? "Wrong username or password"
  : status === 429 ? `Too many attempts. Try again in ${/\d+/.exec(text)} min.`
  : "Sign-in failed";
form.addEventListener("submit", async (ev) => {
  ev.preventDefault();
  err.textContent = "";
  const btn = form.querySelector("button");
  btn.disabled = true;
  try {
    const r = await fetch("/_admin/login", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ username: form.username.value, password: form.password.value }),
    });
    if (r.ok) {
      // Garde la page demandée (#site…) si la session avait expiré.
      history.replaceState(null, "", "/" + location.hash);
      location.reload();
      return;
    }
    err.textContent = explain(r.status, (await r.json().catch(() => ({}))).error);
    form.password.value = "";
    form.password.focus();
  } catch {
    err.textContent = en ? "Server unreachable" : "Serveur injoignable";
  } finally {
    btn.disabled = false;
  }
});

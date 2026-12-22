/* ---------- Onglets & statistiques ---------- */
let tab = "files", statDays = 30, statSeq = 0;

function showTab(t) {
  tab = t;
  for (const b of document.querySelectorAll(".tab")) b.classList.toggle("active", b.dataset.tab === t);
  $("tab-files").hidden = t !== "files";
  $("tab-stats").hidden = t !== "stats";
  if (t === "stats") loadStats();
}

const nf = new Intl.NumberFormat("fr-FR");
const fmtDay = (iso, long) => new Date(iso + "T00:00:00Z").toLocaleDateString("fr-FR",
  long ? { weekday: "short", day: "numeric", month: "long", timeZone: "UTC" } : { day: "numeric", month: "short", timeZone: "UTC" });

async function loadStats() {
  if (!cur) return;
  const seq = ++statSeq, site = cur;
  let d;
  try { d = await api("GET", `${siteApi(site)}/stats?days=${statDays}`); }
  catch (e) { return fail(e); }
  if (seq !== statSeq || site !== cur) return;
  $("st-visitors").textContent = nf.format(d.visitors);
  $("st-views").textContent = nf.format(d.views);
  $("st-today").textContent = nf.format(d.today.visitors);
  $("st-today").parentElement.hidden = d.hourly;
  drawChart(d.days, d.hourly);
  renderBreakdown("bd-sources", d.sources, (n) => n === "Accès direct" ? el("span", { class: "muted" }, n)
    : el("a", { href: "https://" + n, target: "_blank", rel: "noopener noreferrer" }, n));
  renderBreakdown("bd-countries", d.countries, (code) => {
    if (code === "??") return el("span", { class: "muted" }, "Inconnu");
    const flag = String.fromCodePoint(...[...code].map((c) => 0x1f1a5 + c.charCodeAt(0)));
    let label = code;
    try { label = regionNames.of(code) || code; } catch {}
    return el("span", { class: "bd-name" }, flag + " " + label);
  });
  renderBreakdown("bd-devices", d.devices);
  renderBreakdown("bd-browsers", d.browsers);
  renderBreakdown("bd-systems", d.systems);
  const tb = $("top-pages");
  tb.replaceChildren();
  if (!d.top.length) tb.append(el("tr", {}, el("td", { class: "muted" }, "Aucune visite sur cette période.")));
  const max = d.top[0]?.views || 1;
  for (const p of d.top) {
    const bar = el("div", { class: "hbar" });
    bar.style.width = (p.views / max * 100).toFixed(1) + "%";
    const link = p.path.startsWith("(") ? el("span", { class: "muted" }, p.path)
      : el("a", { href: `/${site}${p.path.split("/").map(encodeURIComponent).join("/")}`, target: "_blank", rel: "noopener" }, p.path);
    tb.append(el("tr", {},
      el("td", {}, link),
      el("td", { class: "bar-cell" }, bar),
      el("td", { class: "num" }, nf.format(p.views)),
    ));
  }
}

const regionNames = new Intl.DisplayNames(["fr"], { type: "region" });

// Liste « nom — barre — nombre (pourcentage) ».
function renderBreakdown(id, items, label) {
  const tb = $(id);
  tb.replaceChildren();
  if (!items.length) { tb.append(el("tr", {}, el("td", { class: "muted" }, "Aucune donnée."))); return; }
  const total = items.reduce((a, x) => a + x.count, 0) || 1, max = items[0].count || 1;
  for (const it of items) {
    const bar = el("div", { class: "hbar" });
    bar.style.width = (it.count / max * 100).toFixed(1) + "%";
    tb.append(el("tr", {},
      el("td", {}, label ? label(it.name) : el("span", { class: "bd-name" }, it.name)),
      el("td", { class: "bar-cell" }, bar),
      el("td", { class: "num" }, `${nf.format(it.count)} · ${Math.round(it.count / total * 100)} %`),
    ));
  }
}

const SVG = "http://www.w3.org/2000/svg";
const sv = (tag, attrs = {}, text) => {
  const e = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
  if (text !== undefined) e.textContent = text;
  return e;
};

function niceMax(v) {
  if (v <= 4) return 4;
  const p = 10 ** Math.floor(Math.log10(v));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * p >= v) return m * p;
  return 10 * p;
}

function drawChart(days, hourly = false) {
  const lbl = (d, long) => hourly ? (long ? `${fmtDay(d.date, true)}, ${d.hour} h – ${d.hour + 1} h` : `${d.hour} h`) : fmtDay(d.date, long);
  const box = $("chart"), tip = $("chart-tip");
  const W = Math.max(box.clientWidth, 240), H = W < 520 ? 190 : 240, L = W < 400 ? 32 : 40, R = 8, T = 8, B = 24;
  const cw = W - L - R, ch = H - T - B;
  const max = niceMax(Math.max(...days.map((d) => d.views), 1));
  const svg = sv("svg", { viewBox: `0 0 ${W} ${H}`, height: H, role: "img", "aria-label": hourly ? "Visites par heure" : "Visites par jour" });
  for (let i = 0; i <= 4; i++) {
    const y = T + ch - (ch * i) / 4;
    svg.append(sv("line", { class: "grid", x1: L, x2: W - R, y1: y, y2: y }));
    svg.append(sv("text", { class: "axis", x: L - 6, y: y + 4, "text-anchor": "end" }, nf.format(Math.round((max * i) / 4))));
  }
  const step = cw / days.length, bw = Math.max(1, step * 0.72);
  const hover = sv("rect", { class: "hover", y: T, height: ch, width: step, x: -1000 });
  svg.append(hover);
  days.forEach((d, i) => {
    const x = L + i * step + (step - bw) / 2;
    const hv = (d.views / max) * ch, hu = (d.visitors / max) * ch;
    if (hv > 0) svg.append(sv("rect", { class: "b-views", x, width: bw, y: T + ch - hv, height: hv, rx: Math.min(3, bw / 3) }));
    if (hu > 0) svg.append(sv("rect", { class: "b-vis", x, width: bw, y: T + ch - hu, height: hu, rx: Math.min(3, bw / 3) }));
  });
  const ticks = hourly ? days.map((_, i) => i).filter((i) => i % 4 === 3 || i === days.length - 1)
    : days.length <= 7 ? days.map((_, i) => i) : [0, Math.floor((days.length - 1) / 2), days.length - 1];
  for (const i of ticks) {
    const edge = !hourly && days.length > 7;
    const anchor = i === 0 && edge ? "start" : i === days.length - 1 && edge ? "end" : "middle";
    const x = anchor === "start" ? L : anchor === "end" ? W - R : L + i * step + step / 2;
    svg.append(sv("text", { class: "axis", x, y: H - 6, "text-anchor": anchor }, lbl(days[i])));
  }
  const onMove = (e) => {
    const r = svg.getBoundingClientRect();
    const px = ((e.clientX - r.left) / r.width) * W;
    const i = Math.floor((px - L) / step);
    if (i < 0 || i >= days.length) { tip.hidden = true; hover.setAttribute("x", -1000); return; }
    const d = days[i];
    hover.setAttribute("x", L + i * step);
    tip.textContent = `${lbl(d, true)} · ${nf.format(d.visitors)} visiteur${d.visitors > 1 ? "s" : ""} · ${nf.format(d.views)} vue${d.views > 1 ? "s" : ""}`;
    tip.hidden = false;
    const pr = box.parentElement.getBoundingClientRect();
    tip.style.left = Math.min(Math.max(e.clientX - pr.left, 90), pr.width - 90) + "px";
    tip.style.top = (e.clientY - pr.top) + "px";
  };
  // Souris (survol) et tactile (appui ou glissé du doigt).
  svg.addEventListener("pointermove", onMove);
  svg.addEventListener("pointerdown", onMove);
  svg.addEventListener("pointerleave", (e) => { if (e.pointerType === "mouse") { tip.hidden = true; hover.setAttribute("x", -1000); } });
  box.replaceChildren(svg);
}

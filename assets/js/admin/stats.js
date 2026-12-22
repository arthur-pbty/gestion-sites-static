/* ---------- Statistiques ---------- */
let statDays = +localStorage.getItem("period") || 30, statSeq = 0;

function setupStats() {
  $("period").onclick = (e) => {
    const days = +e.target.dataset.days;
    if (!days) return;
    localStorage.setItem("period", statDays = days);
    loadStats();
  };
  let timer;
  addEventListener("resize", () => { clearTimeout(timer); timer = setTimeout(() => view === "stats" && loadStats(), 200); });
}

async function loadStats() {
  for (const b of $("period").children) b.setAttribute("aria-pressed", String(+b.dataset.days === statDays));
  const seq = ++statSeq;
  let d;
  try { d = await api("GET", siteApi(cur, "stats", { days: statDays })); }
  catch (e) { return fail(e); }
  if (seq !== statSeq || view !== "stats") return;
  $("st-visitors").textContent = nf.format(d.visitors);
  $("st-views").textContent = nf.format(d.views);
  $("st-today").textContent = nf.format(d.today.visitors);
  $("st-today").parentElement.hidden = d.hourly;
  drawChart(d.days, d.hourly);
  const outside = (href, text) => el("a", { href, target: "_blank", rel: "noopener noreferrer" }, text);
  renderBars("top-pages", d.top.map((p) => ({ name: p.path, count: p.views })), (path) =>
    path.startsWith("(") ? el("span", { class: "muted" }, path) : outside(`/${cur}${enc(path)}`, path));
  renderBars("bd-sources", d.sources, (n) => n === "Accès direct" ? n : outside("https://" + n, n));
  renderBars("bd-countries", d.countries, (code) => code === "??" ? "Inconnu" : countryName(code));
  renderBars("bd-devices", d.devices);
  renderBars("bd-browsers", d.browsers);
  renderBars("bd-systems", d.systems);
}

const regions = new Intl.DisplayNames(["fr"], { type: "region" });
function countryName(code) {
  try { return regions.of(code); } catch { return code; }
}

// Liste « nom, barre, nombre et part ».
function renderBars(id, items, label = (n) => n) {
  const total = sum(items.map((x) => x.count)) || 1, max = items[0]?.count || 1;
  $(id).replaceChildren(...items.map((it) => {
    const bar = el("div", { class: "hbar" });
    bar.style.width = it.count / max * 100 + "%";
    return el("tr", {},
      el("td", {}, label(it.name)),
      el("td", { class: "bar-cell" }, bar),
      el("td", { class: "num" }, `${nf.format(it.count)} / ${Math.round(it.count / total * 100)} %`));
  }));
  if (!items.length) $(id).append(el("tr", {}, el("td", { class: "muted" }, "Aucune visite sur cette période.")));
}

function niceMax(v) {
  if (v <= 4) return 4;
  const p = 10 ** Math.floor(Math.log10(v));
  return p * [1, 2, 2.5, 5, 10].find((m) => m * p >= v);
}

function drawChart(days, hourly) {
  const name = (d, long) => hourly ? `${long ? fmtDay(d.date, { weekday: "long", day: "numeric", month: "long" }) + ", " : ""}${d.hour} h${long ? ` à ${d.hour + 1} h` : ""}`
    : fmtDay(d.date, long ? { weekday: "long", day: "numeric", month: "long" } : { day: "numeric", month: "short" });
  const box = $("chart"), tip = $("chart-tip");
  const W = Math.max(box.clientWidth, 240), H = W < 520 ? 190 : 250, L = W < 400 ? 32 : 44, R = 4, T = 8, B = 26;
  const cw = W - L - R, ch = H - T - B, step = cw / days.length, bw = Math.max(1, step * 0.72);
  const max = niceMax(Math.max(...days.map((d) => d.views), 1));
  const svg = sv("svg", { viewBox: `0 0 ${W} ${H}`, height: H, role: "img", "aria-label": hourly ? "Visites par heure" : "Visites par jour" });
  for (let i = 0; i <= 4; i++) {
    const y = T + ch - ch * i / 4;
    svg.append(sv("line", { class: "grid", x1: L, x2: W - R, y1: y, y2: y }), sv("text", { class: "axis", x: L - 8, y: y + 4, "text-anchor": "end" }, nf.format(max * i / 4)));
  }
  const hover = sv("rect", { class: "hover", y: T, height: ch, width: step, x: -1000 });
  svg.append(hover);
  days.forEach((d, i) => {
    for (const [cls, n] of [["b-views", d.views], ["b-vis", d.visitors]]) {
      const h = n / max * ch;
      if (h) svg.append(sv("rect", { class: cls, x: L + i * step + (step - bw) / 2, width: bw, y: T + ch - h, height: h }));
    }
  });
  const last = days.length - 1, few = days.length <= 7;
  const ticks = hourly ? days.map((_, i) => i).filter((i) => i % 4 === 3) : few ? days.map((_, i) => i) : [0, Math.floor(last / 2), last];
  for (const i of ticks) {
    const edge = hourly || few ? "" : i === 0 ? "start" : i === last ? "end" : "";
    svg.append(sv("text", { class: "axis", x: edge === "start" ? L : edge === "end" ? W - R : L + (i + .5) * step, y: H - 6, "text-anchor": edge || "middle" }, name(days[i])));
  }
  const hide = () => { tip.hidden = true; hover.setAttribute("x", -1000); };
  const show = (e) => {
    const r = svg.getBoundingClientRect(), i = Math.floor(((e.clientX - r.left) / r.width * W - L) / step), d = days[i];
    if (!d) return hide();
    hover.setAttribute("x", L + i * step);
    tip.textContent = `${name(d, true)} : ${count(d.visitors, "visiteur")}, ${count(d.views, "vue")}`;
    tip.hidden = false;
    const around = box.parentElement.getBoundingClientRect(), half = tip.offsetWidth / 2 + 4;
    tip.style.left = Math.min(Math.max(e.clientX - around.left, half), around.width - half) + "px";
    tip.style.top = e.clientY - around.top + "px";
  };
  // Souris (survol) et tactile (appui ou glissé du doigt).
  svg.addEventListener("pointermove", show);
  svg.addEventListener("pointerdown", show);
  svg.addEventListener("pointerleave", (e) => { if (e.pointerType === "mouse") hide(); });
  hide();
  box.replaceChildren(svg);
}

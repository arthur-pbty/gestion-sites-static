/* ---------- Statistiques ---------- */
const PERIODS = [1, 7, 30, 90, 364];
let statDays = +localStorage.getItem("period"), statSeq = 0;

function setupStats() {
  if (!PERIODS.includes(statDays)) statDays = 30;
  $("period").onclick = (e) => {
    const days = +e.target.closest("button")?.dataset.days;
    if (!days) return;
    localStorage.setItem("period", statDays = days);
    loadStats();
  };
  let timer, wide = innerWidth;
  addEventListener("resize", () => {
    if (wide === innerWidth) return; // sur téléphone, la barre d'adresse change la hauteur seule
    wide = innerWidth;
    clearTimeout(timer);
    timer = setTimeout(() => view === "stats" && loadStats(), 200);
  });
}

async function loadStats() {
  for (const b of $("period").children) b.setAttribute("aria-pressed", String(+b.dataset.days === statDays));
  const seq = ++statSeq;
  let d;
  try { d = await api("GET", siteApi(cur, "stats", { days: statDays })); } catch (e) { return fail(e); }
  if (seq !== statSeq || view !== "stats") return;
  $("st-visitors").textContent = nf.format(d.visitors);
  $("st-views").textContent = nf.format(d.views);
  $("st-today").textContent = nf.format(d.today.visitors);
  drawChart(chartBars(d), d);
  $("parts").hidden = !d.top.length;
  $("parts-note").hidden = !d.hourly || !d.top.length;
  const outside = (href, text) => el("a", { href, target: "_blank", rel: "noopener noreferrer" }, text);
  renderParts("top-pages", d.top.map((p) => ({ name: p.path, count: p.views })), (path) =>
    path.startsWith("(") ? "Autres pages" : outside(`/${cur}${enc(path)}`, path));
  renderParts("bd-sources", d.sources, (n) => n.includes(".") ? outside("https://" + n, n) : n);
  renderParts("bd-countries", d.countries, (code) => code === "??" ? "Inconnu" : code.length === 2 ? regions.of(code) : code);
  renderParts("bd-devices", d.devices);
  renderParts("bd-browsers", d.browsers);
  renderParts("bd-systems", d.systems);
}
const regions = new Intl.DisplayNames(["fr"], { type: "region" });

// Une ligne par élément : nom, nombre et part, soulignés par une barre à l'échelle.
function renderParts(id, items, label = (n) => n) {
  const counts = items.map((x) => x.count), total = sum(counts), max = Math.max(...counts);
  $(id).replaceChildren(...items.map(({ name, count }) => {
    const bar = el("div", { class: "hbar" });
    bar.style.width = count / max * 100 + "%";
    return el("li", {}, el("span", {}, label(name)), el("b", {}, tidy(`${nf.format(count)} / ${Math.round(count / total * 100)} %`)), bar);
  }));
}

// Une barre par heure, par jour, ou par semaine sur un an : { visitors, views, name, tick }.
function chartBars({ days, hourly }) {
  const long = { weekday: "long", day: "numeric", month: "long" }, short = { day: "numeric", month: "short" };
  if (hourly) return days.map((d) => ({
    ...d,
    name: `${fmtDay(d.date, long)}, de ${d.hour} h à ${d.hour + 1} h`,
    tick: d.hour % 3 ? "" : `${d.hour} h`,
  }));
  if (days.length <= 90) return days.map((d) => ({
    ...d,
    name: fmtDay(d.date, long),
    tick: fmtDay(d.date, days.length > 7 ? short : { weekday: "short" }),
  }));
  let month = "";
  return Array.from({ length: days.length / 7 }, (_, i) => {
    const week = days.slice(i * 7, i * 7 + 7), first = fmtDay(week[0].date, { month: "short" }), tick = first === month ? "" : first;
    month = first;
    return {
      visitors: sum(week.map((d) => d.visitors)),
      views: sum(week.map((d) => d.views)),
      name: `du ${fmtDay(week[0].date, { day: "numeric", month: "long" })} au ${fmtDay(week[6].date, { day: "numeric", month: "long" })}`,
      tick,
    };
  });
}

// Haut de l'axe : quatre graduations rondes et entières.
function niceMax(v) {
  const step = v / 4, p = 10 ** Math.max(0, Math.floor(Math.log10(step)));
  return 4 * p * [1, 2, 3, 4, 5, 6, 8, 10].find((m) => m * p >= step);
}

function drawChart(bars, { hourly, views, visitors }) {
  const box = $("chart"), tip = $("chart-tip"), unit = hourly ? "heure" : bars.length === PERIODS.at(-1) / 7 ? "semaine" : "jour";
  tip.hidden = true;
  $("chart-unit").textContent = "Par " + unit;
  if (!views) {
    box.removeAttribute("tabindex");
    box.setAttribute("aria-label", "Graphique vide");
    box.replaceChildren(el("p", { class: "empty" }, "Aucune visite sur cette période."));
    return;
  }
  const best = bars.reduce((a, b) => b.visitors > a.visitors ? b : a);
  box.tabIndex = 0;
  box.setAttribute("aria-label", `Visites par ${unit} : ${count(visitors, "visiteur")}, ${count(views, "page vue", "pages vues")}. `
    + `Le plus de visiteurs : ${nf.format(best.visitors)}, ${best.name}. Flèches gauche et droite pour lire chaque ${unit}.`);

  const W = Math.max(box.clientWidth, 240), H = W < 520 ? 190 : 250, L = W < 400 ? 34 : 46, T = 8, B = 26;
  const step = (W - L) / bars.length, wide = Math.min(24, Math.max(1, step - 2, step * .7)), ch = H - T - B;
  const max = niceMax(Math.max(...bars.map((b) => b.views))), middle = (i) => L + (i + .5) * step;
  const svg = sv("svg", { viewBox: `0 0 ${W} ${H}`, "aria-hidden": "true" });
  for (let i = 0; i <= 4; i++) {
    const y = T + ch - ch * i / 4;
    svg.append(
      sv("line", { class: "grid", x1: L, x2: W, y1: y, y2: y }),
      sv("text", { class: "axis", x: L - 9, y: y + 4, "text-anchor": "end" }, nf.format(max * i / 4)));
  }
  const hover = sv("rect", { class: "hover", y: T, height: ch, width: step, x: -W });
  svg.append(hover);
  bars.forEach((b, i) => {
    for (const [name, n] of [["b-views", b.views], ["b-vis", b.visitors]]) {
      const h = n && Math.max(1, n / max * ch);
      if (h) svg.append(sv("rect", { class: name, x: middle(i) - wide / 2, width: wide, y: T + ch - h, height: h }));
    }
  });
  // Repères du bas, en partant du plus récent, tant qu'il reste de la place.
  const last = bars.length - 1, gap = last > 6 ? 26 : 4;
  let free = W, pace = 0; // écart constant entre deux dates
  for (let i = last; i >= 0; i--) {
    if (pace && (last - i) % pace) continue;
    const half = bars[i].tick.length * 3.4, x = Math.min(middle(i), W - half);
    if (!half || x + half > free || x - half < 0) continue;
    svg.append(sv("text", { class: "axis", x, y: H - 6, "text-anchor": "middle" }, bars[i].tick));
    free = x - half - gap;
    if (unit === "jour" && i < last) pace ||= last - i;
  }

  let at = -1;
  const show = (i) => {
    at = i;
    const b = bars[i];
    hover.setAttribute("x", b ? L + i * step : -W);
    tip.hidden = !b;
    if (!b) return;
    tip.textContent = tidy(`${b.name[0].toUpperCase()}${b.name.slice(1)} : ${count(b.visitors, "visiteur")}, ${count(b.views, "page vue", "pages vues")}`);
    const half = tip.offsetWidth / 2, x = box.offsetLeft + middle(i);
    tip.style.left = Math.min(Math.max(x, half + 4), box.parentElement.clientWidth - half - 4) + "px";
    tip.style.top = box.offsetTop + T + ch - b.views / max * ch - 8 + "px";
  };
  // Souris, doigt ou flèches du clavier.
  const point = (e) => show(Math.floor((e.clientX - svg.getBoundingClientRect().left - L) / step));
  svg.addEventListener("pointermove", point);
  svg.addEventListener("pointerdown", point);
  svg.addEventListener("pointerleave", (e) => { if (e.pointerType === "mouse") show(-1); });
  box.onblur = () => show(-1);
  box.onkeydown = (e) => {
    const to = { ArrowLeft: at < 0 ? bars.length - 1 : at - 1, ArrowRight: at + 1, Home: 0, End: bars.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    show(Math.min(Math.max(to, 0), bars.length - 1));
  };
  box.replaceChildren(svg);
}

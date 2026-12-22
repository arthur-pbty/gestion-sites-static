/* Coloration syntaxique légère (HTML, CSS, JS/JSON), sans dépendance externe. */
const escH = (s) => s.replace(/[&<>]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;" })[c]);
const span = (cls, s) => `<span class="t-${cls}">${escH(s)}</span>`;

const JS_KW = new Set(("break case catch class const continue debugger default delete do else export extends finally for function if import in instanceof let new return super switch this throw try typeof var void while with yield async await of static get set from as").split(" "));
const JS_LIT = new Set(["true", "false", "null", "undefined", "NaN", "Infinity"]);
const JS_RE = /(\/\/[^\n]*|\/\*[\s\S]*?(?:\*\/|$))|("(?:\\[\s\S]|[^"\\\n])*"?|'(?:\\[\s\S]|[^'\\\n])*'?|`(?:\\[\s\S]|[^`\\])*`?)|(\b(?:0[xX][\da-fA-F_]+|\d[\d_]*\.?\d*(?:[eE][+-]?\d+)?n?)\b)|([A-Za-z_$][\w$]*)(\s*\()?/g;
function hlJS(src) {
  let out = "", last = 0;
  for (const m of src.matchAll(JS_RE)) {
    out += escH(src.slice(last, m.index));
    last = m.index + m[0].length;
    if (m[1]) out += span("com", m[1]);
    else if (m[2]) out += span("str", m[2]);
    else if (m[3]) out += span("num", m[3]);
    else {
      const w = m[4], paren = m[5] || "";
      if (JS_KW.has(w)) out += span("kw", w) + escH(paren);
      else if (JS_LIT.has(w)) out += span("num", w) + escH(paren);
      else if (paren) out += span("fn", w) + escH(paren);
      else out += escH(w);
    }
  }
  return out + escH(src.slice(last));
}

const CSS_RE = /(\/\*[\s\S]*?(?:\*\/|$))|("(?:\\.|[^"\\\n])*"?|'(?:\\.|[^'\\\n])*'?)|(@[\w-]+)|(#[\da-fA-F]{3,8}\b|-?\d*\.?\d+(?:%|[a-zA-Z]+)?)|([\w-]+)(?=\s*:(?!:)[^;{}]*[;}])|([{};:,()>+~])/g;
function hlCSS(src) {
  let out = "", last = 0;
  for (const m of src.matchAll(CSS_RE)) {
    out += escH(src.slice(last, m.index));
    last = m.index + m[0].length;
    if (m[1]) out += span("com", m[1]);
    else if (m[2]) out += span("str", m[2]);
    else if (m[3]) out += span("kw", m[3]);
    else if (m[4]) out += span("num", m[4]);
    else if (m[5]) out += span("prop", m[5]);
    else out += span("punct", m[6]);
  }
  return out + escH(src.slice(last));
}

function hlTag(tag) {
  // tag = "<name attr=val ...>" (ou partiel)
  const m = tag.match(/^(<\/?)([\w:-]*)([\s\S]*?)(\/?>)?$/);
  if (!m) return escH(tag);
  let attrs = "";
  let last = 0;
  const ATTR = /([^\s=<>"'\/]+)(\s*=\s*)?("[^"]*"?|'[^']*'?|[^\s>"']+)?/g;
  for (const a of m[3].matchAll(ATTR)) {
    attrs += escH(m[3].slice(last, a.index));
    last = a.index + a[0].length;
    attrs += span("attr", a[1]) + (a[2] ? escH(a[2]) : "") + (a[3] ? span("str", a[3]) : "");
  }
  attrs += escH(m[3].slice(last));
  return span("punct", m[1]) + span("tag", m[2]) + attrs + (m[4] ? span("punct", m[4]) : "");
}

function hlHTML(src) {
  let out = "", i = 0;
  const RE = /<!--[\s\S]*?(?:-->|$)|<![^>]*>?|<\/?[\w:-]+(?:"[^"]*"|'[^']*'|[^'">])*>?/g;
  let m;
  while ((m = RE.exec(src))) {
    out += escH(src.slice(i, m.index));
    const t = m[0];
    i = m.index + t.length;
    if (t.startsWith("<!--")) { out += span("com", t); continue; }
    if (t.startsWith("<!")) { out += span("kw", t); continue; }
    out += hlTag(t);
    // Contenu des balises <style> et <script> coloré avec le bon langage.
    const open = t.match(/^<(style|script)\b/i);
    if (open && !t.endsWith("/>")) {
      const end = src.slice(i).search(new RegExp(`</${open[1]}\\s*>`, "i"));
      const body = end < 0 ? src.slice(i) : src.slice(i, i + end);
      out += open[1].toLowerCase() === "style" ? hlCSS(body) : hlJS(body);
      i += body.length;
      RE.lastIndex = i;
    }
  }
  return out + escH(src.slice(i));
}

function langOf(path) {
  const ext = (path.split(".").pop() || "").toLowerCase();
  if (["html", "htm", "svg", "xml", "vue"].includes(ext)) return "html";
  if (["css", "scss", "less"].includes(ext)) return "css";
  if (["js", "mjs", "json", "ts", "jsx", "tsx", "webmanifest", "map"].includes(ext)) return "js";
  return null;
}
const HL = { html: hlHTML, css: hlCSS, js: hlJS };
const HL_MAX = 300 * 1024; // au-delà, coloration désactivée (fluidité)

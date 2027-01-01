// The pages of a demo video that aren't the app: a text editor and the end card.

const PAGE_STYLE = `
html,body{margin:0;height:100%;background:#0d1117;color:#e6edf3;}
body{font:22px/1.55 ui-monospace,SFMono-Regular,Menlo,monospace;}
`;

/** A minimal dark editor showing `tail`, with `typeLine` / `saved` hooks for the spec. */
export function editorHtml(tail: ReadonlyArray<string>, totalLines: number, path = "~/finance/sample.journal", kind: "journal" | "note" = "journal"): string {
    return `<!doctype html><html><head><meta charset="utf-8"><style>${PAGE_STYLE}
.win{position:absolute;inset:48px 64px 96px 64px;border:1px solid #30363d;border-radius:14px;overflow:hidden;background:#0d1117;box-shadow:0 20px 60px rgba(0,0,0,.6)}
.bar{display:flex;align-items:center;gap:10px;padding:12px 18px;background:#161b22;border-bottom:1px solid #30363d;font:600 17px/1 ui-sans-serif,system-ui,sans-serif;color:#8b949e}
.dot{width:13px;height:13px;border-radius:50%}
pre{margin:0;padding:18px 26px;font:inherit;white-space:pre}
.ln{color:#484f58;display:inline-block;width:3.2em;user-select:none}
.d{color:#79c0ff}.p{color:#e6edf3;font-weight:600}.a{color:#d2a8ff}.m{color:#7ee787}.c{color:#8b949e}.x{color:#ffa657}
.caret{display:inline-block;width:.6em;height:1.1em;vertical-align:-.15em;background:#e6edf3;animation:blink 1s steps(1) infinite}
@keyframes blink{50%{opacity:0}}
.status{position:absolute;left:0;right:0;bottom:0;padding:8px 18px;background:#161b22;border-top:1px solid #30363d;font-size:17px;color:#8b949e;min-height:1.4em}
</style></head><body>
<div class="win"><div class="bar"><span class="dot" style="background:#ff5f57"></span><span class="dot" style="background:#febc2e"></span><span class="dot" style="background:#28c840"></span><span style="margin-left:12px">${path}</span></div>
<pre id="text"></pre><div class="status" id="status"></div></div>
<script>(() => { // its own scope: a page can be set twice
const esc = (s) => s.replace(/&/g,"&amp;").replace(/</g,"&lt;");
const noteLine = (line) => {
  let m;
  if (/^(---|\`\`\`)/.test(line)) return '<span class="c">'+esc(line)+'</span>';
  if ((m = line.match(/^([a-z-]+:)( .*)?$/))) return '<span class="d">'+m[1]+'</span>'+esc(m[2]||'');
  if (/^\\s*[A-Z][A-Za-z]+$/.test(line)) return '<span class="x">'+esc(line)+'</span>';
  if ((m = line.match(/^(\\s+[a-z-]+=)(.*)$/))) return '<span class="a">'+esc(m[1])+'</span><span class="m">'+esc(m[2])+'</span>';
  return esc(line);
};
const note = ${kind === "note"};
const hl = (line) => {
  let m;
  if (note) return noteLine(line);
  if ((m = line.match(/^(|.*?\\s)(;.*)$/))) return (m[1].trim()?hl(m[1]):m[1])+'<span class="c">'+esc(m[2])+'</span>';
  if ((m = line.match(/^(\\d{4}-\\d{2}-\\d{2})( [!*])?( .*)?$/))) return '<span class="d">'+m[1]+'</span>'+(m[2]?'<span class="x">'+m[2]+'</span>':'')+'<span class="p">'+esc(m[3]||'')+'</span>';
  if ((m = line.match(/^(\\s+)(\\S.*?)(\\s{2,}.*)?$/))) return m[1]+'<span class="a">'+esc(m[2])+'</span>'+(m[3]?'<span class="m">'+esc(m[3])+'</span>':'');
  return esc(line);
};
const lines = ${JSON.stringify(tail)};
const first = ${totalLines} - lines.length + 1;
let typing = null;
const render = () => {
  const all = typing === null ? lines : [...lines, typing];
  document.getElementById("text").innerHTML = all.map((l,i) => '<span class="ln">'+(first+i)+'</span>'+hl(l)+(i===all.length-1?'<span class="caret"></span>':'')).join("\\n");
};
window.typeLine = async (text) => {
  typing = "";
  render();
  for (const ch of text) { typing += ch; render(); await new Promise(r => setTimeout(r, ch === " " ? 18 : 30)); }
  lines.push(typing); typing = null; render();
  await new Promise(r => setTimeout(r, 160));
};
window.saved = () => { document.getElementById("status").textContent = '"${path.split("/").at(-1)}" ' + (first + lines.length - 1) + 'L written'; };
render();
})();</script></body></html>`;
}

export type EndCard = Readonly<{icon: string; name: string; tagline: string}>;

export function endCardHtml({icon, name, tagline}: EndCard): string {
    return `<!doctype html><html><head><meta charset="utf-8"><style>${PAGE_STYLE}
body{display:flex;align-items:center;justify-content:center;flex-direction:column;gap:28px;font-family:ui-sans-serif,system-ui,-apple-system,sans-serif}
.wrap{display:flex;flex-direction:column;align-items:center;gap:22px;opacity:0;transform:translateY(12px);transition:opacity .6s ease,transform .6s ease}
.in .wrap{opacity:1;transform:none}
.logo{width:150px;height:150px;border-radius:34px;overflow:hidden;box-shadow:0 12px 40px rgba(0,0,0,.5)}
.logo svg{display:block;width:100%;height:100%}
h1{margin:0;font-size:64px;letter-spacing:-.02em}
p{margin:0;font-size:28px;color:#8b949e}
</style></head><body><div class="wrap"><div class="logo">${icon}</div><h1>${name}</h1><p>${tagline}</p></div></body></html>`;
}

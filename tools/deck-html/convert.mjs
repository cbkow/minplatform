// A deck (PPTX) written out as a folder of plain HTML that shows its slides from disk with no script and no network,
// its animated pictures moving (canon row 651; the method is spike S29's).
//   node convert.mjs <deck.pptx> <out dir>
// Writes <out>/index.html, slides/NN.html, media/, fonts/, stills/NN.jpg (each slide as a picture) and deck.json:
// the slides with their text, what was done about each typeface, and anything that went wrong.
// Needs Chrome and the packages of package.json: DECK_TOOLS names the folder holding their node_modules (default
// ~/.cache/minnotes-import/deck-tools), DECK_CHROME the browser. DECK_NO_NET=1 asks no font service.
import fs from 'node:fs'; import path from 'node:path'; import http from 'node:http'; import os from 'node:os'; import crypto from 'node:crypto';
import { createRequire } from 'node:module'; import { pathToFileURL } from 'node:url';

const [deck, out] = process.argv.slice(2);
if (!deck || !out) { console.error('node convert.mjs <deck.pptx> <out dir>'); process.exit(2); }
const tools = process.env.DECK_TOOLS || path.join(os.homedir(), '.cache', 'minnotes-import', 'deck-tools');
if (!fs.existsSync(path.join(tools, 'node_modules'))) { console.error(`the converter's packages are not installed in ${tools}`); process.exit(3); }
const chrome = process.env.DECK_CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
if (!fs.existsSync(chrome)) { console.error(`Chrome was not found at ${chrome}`); process.exit(3); }
const req = createRequire(path.resolve(tools, 'package.json'));
const puppeteer = req('puppeteer-core'), esbuild = req('esbuild'), JSZip = req('jszip');
const pad = n => String(n).padStart(2, '0'), sha = b => crypto.createHash('sha1').update(b).digest('hex');
const dir = Object.fromEntries(['slides', 'media', 'fonts', 'stills'].map(d => [d, path.join(out, d)]));
fs.rmSync(out, { recursive: true, force: true }); for (const d of Object.values(dir)) fs.mkdirSync(d, { recursive: true });
const report = { title: path.basename(deck).replace(/\.pptx$/i, ''), slides: [], fonts: { web: [], file: [], not_found: [] }, errors: [] };

// ---- the file: its size, its media by content, the typefaces it names, the fonts it carries --------------------
const zip = await JSZip.loadAsync(fs.readFileSync(deck));
const text = async n => zip.file(n) ? await zip.file(n).async('string') : '';
const pres = await text('ppt/presentation.xml');
const size = pres.match(/<p:sldSz[^>]*>/)?.[0] || ''; const emu = k => +(size.match(new RegExp(`\\b${k}="(\\d+)"`))?.[1] || 0);
const BW = (emu('cx') || 9144000) / 9525, BH = (emu('cy') || 5143500) / 9525, K = 2, W = Math.round(BW * K), H = Math.round(BH * K);
const media = new Map();   // sha1 -> { name, bytes }
for (const n of Object.keys(zip.files)) if (n.startsWith('ppt/media/')) { const b = await zip.file(n).async('nodebuffer'); media.set(sha(b), { name: path.basename(n), bytes: b }); }
const faces = new Set();
for (const n of Object.keys(zip.files)) if (/^ppt\/(slides|slideLayouts|slideMasters|theme)\/[^/]+\.xml$/.test(n)) for (const m of (await text(n)).matchAll(/<a:(?:latin|ea|cs)\b[^>]*typeface="([^"+][^"]*)"/g)) faces.add(m[1]);

// ---- fonts: the true faces from the font service, else the file's own, else the browser's ----------------------
// A Slides export names a weight as a family ("Nunito ExtraLight") and carries substituted weights: the service's are true.
const WEIGHTS = [['Thin', 100], ['ExtraLight', 200], ['Extra Light', 200], ['Light', 300], ['Regular', 400], ['Medium', 500], ['SemiBold', 600], ['Semi Bold', 600], ['ExtraBold', 800], ['Extra Bold', 800], ['Bold', 700], ['Black', 900]];
const ua = { 'User-Agent': 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36' };
const got = {}; let css = '';
async function web_face(fam, w, ital) {
  const key = `${fam}-${w}${ital ? 'i' : ''}`.replace(/[^A-Za-z0-9-]/g, ''); if (key in got) return got[key];
  got[key] = null;
  try {
    const r = await fetch(`https://fonts.googleapis.com/css2?family=${encodeURIComponent(fam)}:ital,wght@${ital ? 1 : 0},${w}`, { headers: ua, signal: AbortSignal.timeout(20000) }); if (!r.ok) return null;
    const m = (await r.text()).match(/\/\* latin \*\/[^}]*url\((https:[^)]+)\)/); if (!m) return null;
    fs.writeFileSync(path.join(dir.fonts, key + '.woff2'), Buffer.from(await (await fetch(m[1], { signal: AbortSignal.timeout(30000) })).arrayBuffer())); got[key] = key + '.woff2';
  } catch (e) { /* no network, or the service does not have it */ }
  return got[key];
}
const rule = (alias, file, weight, ital) => `@font-face{font-family:"${alias}";src:url("${file}");font-weight:${weight};font-style:${ital ? 'italic' : 'normal'}}\n`;
async function from_web(alias) {
  if (process.env.DECK_NO_NET) return false;
  const tries = [[alias, 400]]; for (const [word, w] of WEIGHTS) if (alias.endsWith(' ' + word)) { tries.push([alias.slice(0, -word.length - 1), w]); break; }
  for (const [fam, w] of tries) {
    if (!await web_face(fam, w, 0)) continue; let n = 0;
    for (const [cw, real] of [[400, w], [700, Math.max(700, w)]]) for (const ital of [0, 1]) { const f = await web_face(fam, real, ital); if (f) { css += rule(alias, f, cw, ital); n++; } }
    report.fonts.web.push(fam === alias ? alias : `${alias} (${fam} ${w})`); return n > 0;
  }
  return false;
}
// The file's own fonts are in the embedded-font wrapper browsers do not read: the font inside is taken out when it is
// neither compressed nor of an unknown version.
function unwrap(b) {
  if (b.length < 36) return null; const data = b.readUInt32LE(4), flags = b.readUInt32LE(12); if (!data || data > b.length || (flags & 0x4)) return null;
  const f = Buffer.from(b.subarray(b.length - data)); if (flags & 0x10000000) for (let i = 0; i < f.length; i++) f[i] ^= 0x50;
  const magic = f.readUInt32BE(0); return magic === 0x00010000 || magic === 0x4f54544f || magic === 0x74727565 ? f : null;
}
const rels = Object.fromEntries([...(await text('ppt/_rels/presentation.xml.rels')).matchAll(/<Relationship\b[^>]*>/g)].map(m => [m[0].match(/\bId="([^"]+)"/)?.[1], m[0].match(/\bTarget="([^"]+)"/)?.[1]]));
const carried = new Map();
for (const m of pres.matchAll(/<p:embeddedFont>(.*?)<\/p:embeddedFont>/gs)) { const name = m[1].match(/typeface="([^"]+)"/)?.[1]; if (name) carried.set(name, Object.fromEntries([...m[1].matchAll(/<p:(regular|bold|italic|boldItalic)\b[^>]*r:id="([^"]+)"/g)].map(x => [x[1], rels[x[2]]]))); }
async function from_file(alias) {
  const set = carried.get(alias); if (!set) return false; let n = 0;
  for (const [kind, cw, ital] of [['regular', 400, 0], ['bold', 700, 0], ['italic', 400, 1], ['boldItalic', 700, 1]]) {
    const f = set[kind] && zip.file('ppt/' + set[kind]); if (!f) continue; const font = unwrap(await f.async('nodebuffer')); if (!font) continue;
    const name = `${alias}-${kind}`.replace(/[^A-Za-z0-9-]/g, '') + '.ttf'; fs.writeFileSync(path.join(dir.fonts, name), font); css += rule(alias, name, cw, ital); n++;
  }
  if (n) report.fonts.file.push(alias); return n > 0;
}
for (const alias of [...faces].sort()) if (!await from_web(alias) && !await from_file(alias)) report.fonts.not_found.push(alias);
fs.writeFileSync(path.join(dir.fonts, 'fonts.css'), css);

// ---- the live page: the renderer at work on the deck, one slide at a time --------------------------------------
const adapter = `import { PptxViewer, RECOMMENDED_ZIP_LIMITS } from '@aiden0z/pptx-renderer';
let v, h;
window.DECK = {
  async open(buf, bw, bh) {
    const side = document.createElement('div'); side.style.cssText = 'position:absolute;left:-9999px;top:0;width:' + bw + 'px;height:' + bh + 'px;overflow:hidden'; document.body.appendChild(side);
    const big = {}; for (const k of Object.keys(RECOMMENDED_ZIP_LIMITS || {})) big[k] = Number.MAX_SAFE_INTEGER;
    v = await PptxViewer.open(buf, side, { embeddedFontLimits: { maxFaces: 0 }, zipLimits: big, lazySlides: true, lazyMedia: true, listOptions: { windowed: true, initialSlides: 1, batchSize: 1 } });
    return v.slideCount;
  },
  async show(i, stage, bw) { if (h && h.dispose) h.dispose(); stage.innerHTML = ''; h = v.renderSlideToContainer(i, stage, stage.clientWidth / bw); if (h && h.ready) await h.ready; },
};`;
const built = await esbuild.build({ stdin: { contents: adapter, resolveDir: tools, loader: 'js' }, bundle: true, format: 'esm', write: false, nodePaths: [path.join(tools, 'node_modules')], platform: 'browser', logLevel: 'silent', define: { 'process.env.NODE_ENV': '"production"' } });
const base_css = `html,body{margin:0;background:#888}#stage{position:absolute;left:0;top:0;width:${W}px;height:${H}px;overflow:hidden;background:#fff}`;
const live_html = `<!doctype html><meta charset=utf-8><link rel=stylesheet href="/fonts/fonts.css"><style id=deckbase>${base_css}</style><div id=stage></div><script type=module src="/a.js"></script>`;
const types = { '.woff2': 'font/woff2', '.ttf': 'font/ttf', '.css': 'text/css' };
const server = http.createServer((q, s) => {
  const u = decodeURIComponent(new URL(q.url, 'http://x').pathname);
  const send = f => { if (!fs.existsSync(f)) { s.writeHead(404); return s.end(); } s.writeHead(200, { 'Content-Type': types[path.extname(f)] || 'application/octet-stream', 'Content-Length': fs.statSync(f).size }); fs.createReadStream(f).pipe(s); };
  if (u === '/deck.pptx') return send(deck);
  if (u === '/p') { s.writeHead(200, { 'Content-Type': 'text/html' }); return s.end(live_html); }
  if (u === '/a.js') { s.writeHead(200, { 'Content-Type': 'text/javascript' }); return s.end(built.outputFiles[0].text); }
  if (u.startsWith('/fonts/')) return send(path.join(dir.fonts, path.basename(u)));
  s.writeHead(404); s.end();
});
await new Promise(r => server.listen(0, '127.0.0.1', r)); const base = `http://127.0.0.1:${server.address().port}`;

// in the live page: the stage's markup, every in-memory picture named by its content
const capture = async () => {
  const stage = document.getElementById('stage'); const b64 = buf => { let s = ''; const a = new Uint8Array(buf); for (let i = 0; i < a.length; i += 32768) s += String.fromCharCode.apply(null, a.subarray(i, i + 32768)); return btoa(s); };
  for (const el of stage.querySelectorAll('canvas')) { const im = document.createElement('img'); im.src = el.toDataURL('image/png'); im.style.cssText = el.style.cssText; im.width = el.width; im.height = el.height; im.className = el.className; el.replaceWith(im); }
  for (const el of stage.querySelectorAll('script')) el.remove();
  for (const el of stage.querySelectorAll('*')) for (const a of [...el.attributes]) if (/^on/i.test(a.name)) el.removeAttribute(a.name);
  const html = stage.innerHTML;
  const styles = [...document.querySelectorAll('style')].filter(s => s.id !== 'deckbase' && !stage.contains(s)).map(s => s.textContent).join('\n') + [...(document.adoptedStyleSheets || [])].map(s => [...s.cssRules].map(r => r.cssText).join('\n')).join('\n');
  const blobs = [];
  for (const u of new Set((html + styles).match(/blob:[^"')\s&]+/g) || [])) { try { const bl = await (await fetch(u)).blob(); const buf = await bl.arrayBuffer(); const d = await crypto.subtle.digest('SHA-1', buf); blobs.push({ u, h: [...new Uint8Array(d)].map(x => x.toString(16).padStart(2, '0')).join(''), type: bl.type }); } catch (e) { blobs.push({ u, error: String(e) }); } }
  window.__deck = async u => b64(await (await fetch(u)).arrayBuffer());   // for a picture the file does not hold as such
  return { html, styles, blobs };
};
// in either page: the text, a paragraph a line, in reading order (shapes from the top, then from the left)
const words = () => {
  const stage = document.getElementById('stage'), out = [];
  for (const el of stage.querySelectorAll('div')) {
    if (el.querySelector('div,table') || !el.querySelector('span')) continue;
    const t = (el.innerText || '').replace(/[​­]/g, '').replace(/\s+/g, ' ').trim(); if (!t) continue;
    const r = el.getBoundingClientRect(); if (r.right < 0 || r.bottom < 0 || r.x > stage.clientWidth || r.y > stage.clientHeight) continue;
    out.push({ t, x: r.x, y: r.y, size: parseFloat(getComputedStyle(el.querySelector('span')).fontSize) || 0 });
  }
  const band = stage.clientHeight / 40; out.sort((a, b) => Math.round(a.y / band) - Math.round(b.y / band) || a.x - b.x);
  return out.map(o => ({ text: o.t, size: Math.round(o.size) }));
};
const gifs = async () => { let n = 0; for (const el of document.querySelectorAll('#stage img')) if (/\.gif$/i.test(el.currentSrc || el.src)) n++; return n; };

const launch = () => puppeteer.launch({ executablePath: chrome, headless: true, protocolTimeout: 900000, args: ['--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1', '--js-flags=--max-old-space-size=12000', `--window-size=${W},${H}`, '--hide-scrollbars', '--allow-file-access-from-files'] });
const settle = `(async()=>{await document.fonts.ready;await Promise.all([...document.images].map(im=>im.complete?0:new Promise(r=>{im.onload=im.onerror=r;setTimeout(r,15000)})));await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))})()`;
// what is written asks nothing of the network, and says so: a page's own policy line holds it to its folder wherever it is opened
const CSP = `<meta http-equiv="Content-Security-Policy" content="default-src 'self' file: data: blob: 'unsafe-inline'">`;
const slide_page = (n, body, styles) => `<!doctype html>\n<html lang="en"><head><meta charset="utf-8">${CSP}<title>${report.title.replace(/[<&]/g, '')} – ${n}</title>\n<link rel="stylesheet" href="../fonts/fonts.css">\n<style>${base_css}\n${styles}</style></head>\n<body><div id="stage">${body}</div></body></html>\n`;

// ---- pass 1: draw live, write the slide out ---------------------------------------------------------------------
let browser = await launch(); const written = new Set(); let count = 0;
try {
  const page = await browser.newPage(); await page.setViewport({ width: W, height: H, deviceScaleFactor: 1 });
  await page.setRequestInterception(true);
  page.on('request', r => { const u = r.url(); if (u.startsWith(base) || u.startsWith('blob:') || u.startsWith('data:')) r.continue(); else r.abort(); });
  page.on('pageerror', e => report.errors.push('drawing: ' + String(e.message || e).slice(0, 300)));
  await page.goto(`${base}/p`, { waitUntil: 'load' }); await page.waitForFunction('window.DECK', { timeout: 60000 });
  count = await page.evaluate(async (bw, bh) => await window.DECK.open(await (await fetch('/deck.pptx')).arrayBuffer(), bw, bh), BW, BH);
  for (let i = 0; i < count; i++) {
    const s = { n: i + 1, html: `slides/${pad(i + 1)}.html`, still: `stills/${pad(i + 1)}.jpg`, text: [], gifs: 0 };
    try {
      await page.evaluate(async (i, bw) => { await window.DECK.show(i, document.getElementById('stage'), bw); }, i, BW); await page.evaluate(settle);
      s.text = await page.evaluate(words);
      const c = await page.evaluate(capture); let { html, styles } = c;
      for (const bl of c.blobs) {
        if (bl.error) { report.errors.push(`slide ${i + 1}: ${bl.error}`); continue; }
        let m = media.get(bl.h);
        if (!m) { const ext = (bl.type.split('/')[1] || 'bin').replace('jpeg', 'jpg').replace('svg+xml', 'svg'); m = { name: `made-${bl.h.slice(0, 12)}.${ext}`, bytes: Buffer.from(await page.evaluate(u => window.__deck(u), bl.u), 'base64') }; media.set(bl.h, m); }
        if (!written.has(m.name)) { fs.writeFileSync(path.join(dir.media, m.name), m.bytes); written.add(m.name); }
        html = html.replaceAll(bl.u, '../media/' + m.name); styles = styles.replaceAll(bl.u, '../media/' + m.name);
      }
      fs.writeFileSync(path.join(out, s.html), slide_page(i + 1, html, styles));
    } catch (e) { s.error = String(e.message || e).slice(0, 300); report.errors.push(`slide ${i + 1}: ${s.error}`); }
    report.slides.push(s);
  }
} catch (e) { report.errors.push('drawing: ' + String(e.message || e).slice(0, 400)); }
await browser.close().catch(() => {}); server.close();

// ---- pass 2: each written file, from disk with nothing but files allowed: its picture, and that its text is there -
browser = await launch();
try {
  const page = await browser.newPage(); await page.setViewport({ width: W, height: H, deviceScaleFactor: 1 });
  await page.setRequestInterception(true);
  page.on('request', r => { const u = r.url(); if (u.startsWith('file:') || u.startsWith('data:')) r.continue(); else { report.errors.push('a written slide asks for ' + u.slice(0, 100)); r.abort(); } });
  page.on('requestfailed', r => { if (r.url().startsWith('file:')) report.errors.push('missing: ' + decodeURIComponent(r.url()).slice(-60)); });
  for (const s of report.slides) {
    if (s.error) continue;
    try {
      await page.goto(pathToFileURL(path.join(out, s.html)).href, { waitUntil: 'load' }); await page.evaluate(settle);
      fs.writeFileSync(path.join(out, s.still), await page.screenshot({ clip: { x: 0, y: 0, width: W, height: H }, type: 'jpeg', quality: 88 }));
      s.gifs = await page.evaluate(gifs);
      if (JSON.stringify(await page.evaluate(words)) !== JSON.stringify(s.text)) report.errors.push(`slide ${s.n}: the written file sets its text differently from the drawing`);
    } catch (e) { s.error = String(e.message || e).slice(0, 300); report.errors.push(`slide ${s.n}: ${s.error}`); }
  }
} catch (e) { report.errors.push('checking: ' + String(e.message || e).slice(0, 400)); }
await browser.close().catch(() => {});

const ok = report.slides.filter(s => !s.error);
fs.writeFileSync(path.join(out, 'index.html'), `<!doctype html>\n<html lang="en"><head><meta charset="utf-8">${CSP}<title>${report.title.replace(/[<&]/g, '')}</title>\n<style>html,body{margin:0;background:#222;overflow-x:hidden}main{width:min(100vw,${W}px);margin:0 auto}.s{display:block;width:100%;aspect-ratio:${W}/${H};margin:0 0 12px;overflow:hidden;position:relative}iframe{border:0;width:${W}px;height:${H}px;transform-origin:0 0;position:absolute;left:0;top:0;scale:calc(min(100vw,${W}px)/${W}px)}</style></head>\n<body><main>\n${ok.map(s => `<div class="s" id="s${s.n}"><iframe loading="lazy" src="${s.html}" title="Slide ${s.n}"></iframe></div>`).join('\n')}\n</main></body></html>\n`);
report.size = { width: W, height: H }; report.media_bytes = [...written].reduce((a, n) => a + fs.statSync(path.join(dir.media, n)).size, 0);
fs.writeFileSync(path.join(out, 'deck.json'), JSON.stringify(report, null, 1));
console.log(JSON.stringify({ slides: count, written: ok.length, gifs: ok.reduce((a, s) => a + s.gifs, 0), fonts: report.fonts, media_mb: +(report.media_bytes / 1e6).toFixed(1), errors: report.errors }, null, 1));
process.exit(ok.length === count && count > 0 ? 0 : 1);

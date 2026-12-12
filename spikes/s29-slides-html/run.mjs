// S29: a deck written out as a folder of plain HTML, then opened again from disk with no script and no network.
//   node run.mjs <deck.pptx> <tools dir with node_modules> <fonts dir with fonts.css> <out dir>
// Writes <out>/deck (index.html, slides/NN.html, media/, fonts/), a picture of every slide as the renderer drew it
// live (<out>/live) and as the written file shows it (<out>/file), and <out>/result.json. Needs `magick`.
// S29_ONLY=1,5,9 limits the slides.
import fs from 'node:fs'; import path from 'node:path'; import http from 'node:http'; import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url'; import crypto from 'node:crypto'; import { spawnSync } from 'node:child_process';

const [deck, tools, fonts, out] = process.argv.slice(2);
if (!deck || !tools || !fonts || !out) { console.error('node run.mjs <deck.pptx> <tools dir> <fonts dir> <out dir>'); process.exit(2); }
const here = path.dirname(fileURLToPath(import.meta.url));
const req = createRequire(path.resolve(tools, 'package.json'));
const puppeteer = req('puppeteer-core'), esbuild = req('esbuild'), JSZip = req('jszip');
const W = 1920, H = 1080, pad = n => String(n).padStart(2, '0');
const chrome = process.env.S29_CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const only = process.env.S29_ONLY ? process.env.S29_ONLY.split(',').map(n => +n - 1) : null;
const sha = b => crypto.createHash('sha1').update(b).digest('hex');
const dirs = Object.fromEntries(['deck', 'deck/slides', 'deck/media', 'deck/fonts', 'live', 'file', 'cmp'].map(d => [d, path.join(out, d)]));
for (const d of Object.values(dirs)) fs.mkdirSync(d, { recursive: true });

// ---- the file's own media, by content, so a picture in the page can be named without carrying its bytes across ----
const zip = await JSZip.loadAsync(fs.readFileSync(deck));
const media = new Map();   // sha1 -> { name, bytes }
for (const n of Object.keys(zip.files)) if (n.startsWith('ppt/media/')) { const b = await zip.file(n).async('nodebuffer'); media.set(sha(b), { name: path.basename(n), bytes: b }); }
console.log(media.size, 'media files in the deck');

// ---- fonts: copied beside the deck, their sheet rewritten to relative addresses ---------------------------------
const font_css = fs.readFileSync(path.join(fonts, 'fonts.css'), 'utf8');
for (const f of fs.readdirSync(fonts)) if (!f.endsWith('.css')) fs.copyFileSync(path.join(fonts, f), path.join(dirs['deck/fonts'], f));
fs.writeFileSync(path.join(dirs['deck/fonts'], 'fonts.css'), font_css.replaceAll('url("/fonts/', 'url("'));

// ---- the live page: the renderer at work, as in S28's clean run -------------------------------------------------
const b = await esbuild.build({ entryPoints: [path.join(here, '..', 's28-slides', 'adapters', 'aiden0z.js')], bundle: true, format: 'esm', write: false, nodePaths: [path.join(tools, 'node_modules')], platform: 'browser', logLevel: 'silent', define: { 'process.env.NODE_ENV': '"production"' } });
const base_css = `html,body{margin:0;background:#888}#stage{position:absolute;left:0;top:0;width:${W}px;height:${H}px;overflow:hidden;background:#fff}`;
const live_html = `<!doctype html><meta charset=utf-8><style id=s29base>${base_css}\n${font_css}</style><div id=stage></div><script>window.S28_NOEMB=1</script><script type=module src="/a.js"></script>`;
const types = { '.woff2': 'font/woff2', '.ttf': 'font/ttf' };
const server = http.createServer((q, s) => {
  const u = decodeURIComponent(new URL(q.url, 'http://x').pathname);
  const send = f => { if (!fs.existsSync(f)) { s.writeHead(404); return s.end(); } s.writeHead(200, { 'Content-Type': types[path.extname(f)] || 'application/octet-stream', 'Content-Length': fs.statSync(f).size }); fs.createReadStream(f).pipe(s); };
  if (u === '/deck.pptx') return send(deck);
  if (u === '/p') { s.writeHead(200, { 'Content-Type': 'text/html' }); return s.end(live_html); }
  if (u === '/a.js') { s.writeHead(200, { 'Content-Type': 'text/javascript' }); return s.end(b.outputFiles[0].text); }
  if (u.startsWith('/fonts/')) return send(path.join(fonts, path.basename(u)));
  s.writeHead(404); s.end();
});
await new Promise(r => server.listen(0, '127.0.0.1', r)); const base = `http://127.0.0.1:${server.address().port}`;

// in the live page: the stage's markup with every in-memory picture replaced by a token naming its content
const capture = async () => {
  const stage = document.getElementById('stage'); const hex = async u => { const buf = await (await fetch(u)).arrayBuffer(); const d = await crypto.subtle.digest('SHA-1', buf); return { h: [...new Uint8Array(d)].map(x => x.toString(16).padStart(2, '0')).join(''), buf }; };
  const found = new Map(); const b64 = buf => { let s = ''; const a = new Uint8Array(buf); for (let i = 0; i < a.length; i += 32768) s += String.fromCharCode.apply(null, a.subarray(i, i + 32768)); return btoa(s); };
  let canvases = 0, shadows = 0;
  for (const el of stage.querySelectorAll('*')) { if (el.shadowRoot) shadows++; if (el.tagName === 'CANVAS') { canvases++; const im = document.createElement('img'); im.src = el.toDataURL('image/png'); im.style.cssText = el.style.cssText; im.width = el.width; im.height = el.height; im.className = el.className; el.replaceWith(im); } }
  let html = stage.innerHTML;
  const styles = [...document.querySelectorAll('style')].filter(s => s.id !== 's29base' && !stage.contains(s)).map(s => s.textContent).join('\n')
    + [...(document.adoptedStyleSheets || [])].map(s => [...s.cssRules].map(r => r.cssText).join('\n')).join('\n');
  const urls = [...new Set((html + styles).match(/blob:[^"')\s&]+/g) || [])]; const blobs = [];
  for (const u of urls) { try { const { h, buf } = await hex(u); found.set(u, h); blobs.push({ u, h, size: buf.byteLength, type: (await (await fetch(u)).blob()).type }); } catch (e) { blobs.push({ u, error: String(e) }); } }
  window.__s29 = async (u) => b64(await (await fetch(u)).arrayBuffer());   // for a picture the file does not hold as such
  return { html, styles, blobs, canvases, shadows, scripts: stage.querySelectorAll('script').length, handlers: [...stage.querySelectorAll('*')].filter(e => [...e.attributes].some(a => /^on/i.test(a.name))).length };
};

// in either page: the lines of text as set, and the frames of the pictures whose address ends as an animated one does
const probe = async (gif_by_name) => {
  const stage = document.getElementById('stage'); const gifs = [];
  for (const el of stage.querySelectorAll('img,image')) {
    const u = el.tagName === 'IMG' ? el.currentSrc || el.src : (el.getAttribute('href') || el.getAttributeNS('http://www.w3.org/1999/xlink', 'href')); if (!u) continue;
    let gif = false; if (gif_by_name) gif = /\.gif$/i.test(u); else { try { const bl = await (await fetch(u)).blob(); gif = new TextDecoder().decode(await bl.slice(0, 4).arrayBuffer()) === 'GIF8'; } catch (e) {} }
    if (!gif) continue; const r = el.getBoundingClientRect(); let n = el.parentElement, c = [r.x, r.y, r.right, r.bottom];
    for (let k = 0; k < 4 && n && n !== stage; k++, n = n.parentElement) if (getComputedStyle(n).overflow !== 'visible') { const p = n.getBoundingClientRect(); c = [Math.max(c[0], p.x), Math.max(c[1], p.y), Math.min(c[2], p.right), Math.min(c[3], p.bottom)]; }
    gifs.push(c.map(v => Math.round(v)));
  }
  const lines = []; const tw = document.createTreeWalker(stage, NodeFilter.SHOW_TEXT); let cur = null, last = null;
  for (let n = tw.nextNode(); n; n = tw.nextNode()) for (const m of n.data.matchAll(/\S+/g)) {
    const r = document.createRange(); r.setStart(n, m.index); r.setEnd(n, m.index + m[0].length); const bx = r.getBoundingClientRect(); if (!bx.width && !bx.height) continue;
    const cy = bx.y + bx.height / 2; const same = last && Math.abs(cy - last.cy) < Math.max(bx.height, last.h) * 0.45 && bx.x >= last.x - 2;
    if (!same) { cur = []; lines.push(cur); } cur.push(m[0] + '@' + Math.round(bx.x)); last = { cy, h: bx.height, x: bx.x };
  }
  return { gifs, lines: lines.map(l => l.join(' ')) };
};

const res = { slides: [], errors: [], blocked: [], unmatched: 0, carried: 0 };
const launch = () => puppeteer.launch({ executablePath: chrome, headless: true, protocolTimeout: 900000, args: ['--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1', '--js-flags=--max-old-space-size=12000', `--window-size=${W},${H}`, '--hide-scrollbars', '--allow-file-access-from-files'] });
const settle = `(async()=>{await document.fonts.ready;await Promise.all([...document.images].map(im=>im.complete?0:new Promise(r=>{im.onload=im.onerror=r;setTimeout(r,15000)})));await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))})()`;
const clip = { x: 0, y: 0, width: W, height: H };
const slide_page = (n, body, styles) => `<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Slide ${n}</title>\n<link rel="stylesheet" href="../fonts/fonts.css">\n<style>${base_css}\n${styles}</style></head>\n<body><div id="stage">${body}</div></body></html>\n`;

// ---- pass 1: draw live, picture it, write it out ----------------------------------------------------------------
let browser = await launch(); let count = 0; const written = new Set(); let bytes = 0;
try {
  const page = await browser.newPage(); await page.setViewport({ width: W, height: H, deviceScaleFactor: 1 });
  await page.setRequestInterception(true);
  page.on('request', r => { const u = r.url(); if (u.startsWith(base) || u.startsWith('blob:') || u.startsWith('data:')) r.continue(); else { res.blocked.push(u.slice(0, 120)); r.abort(); } });
  page.on('pageerror', e => res.errors.push('live page: ' + String(e.message || e).slice(0, 300)));
  await page.goto(`${base}/p`, { waitUntil: 'load' }); await page.waitForFunction('window.S28', { timeout: 60000 });
  count = await page.evaluate(async () => await window.S28.open(await (await fetch('/deck.pptx')).arrayBuffer()));
  console.log('opened', count, 'slides');
  for (let i = 0; i < count; i++) {
    if (only && !only.includes(i)) continue; const s = { slide: i + 1 };
    try {
      await page.evaluate(async i => { await window.S28.show(i, document.getElementById('stage')); }, i); await page.evaluate(settle);
      fs.writeFileSync(path.join(dirs.live, pad(i + 1) + '.png'), await page.screenshot({ clip, type: 'png' }));
      const lp = await page.evaluate(probe, false); s.live = lp;
      const c = await page.evaluate(capture); let { html, styles } = c; s.canvases = c.canvases; s.shadows = c.shadows; s.scripts = c.scripts; s.handlers = c.handlers; s.pictures = c.blobs.length;
      for (const bl of c.blobs) {
        if (bl.error) { res.errors.push(`slide ${i + 1}: ${bl.error}`); continue; }
        let m = media.get(bl.h);
        if (!m) { res.unmatched++; const ext = (bl.type.split('/')[1] || 'bin').replace('jpeg', 'jpg').replace('svg+xml', 'svg'); const data = Buffer.from(await page.evaluate(u => window.__s29(u), bl.u), 'base64'); m = { name: `made-${bl.h.slice(0, 12)}.${ext}`, bytes: data }; media.set(bl.h, m); res.carried += data.length; }
        if (!written.has(m.name)) { fs.writeFileSync(path.join(dirs['deck/media'], m.name), m.bytes); written.add(m.name); bytes += m.bytes.length; }
        html = html.replaceAll(bl.u, '../media/' + m.name); styles = styles.replaceAll(bl.u, '../media/' + m.name);
      }
      fs.writeFileSync(path.join(dirs['deck/slides'], pad(i + 1) + '.html'), slide_page(i + 1, html, styles)); s.html_bytes = html.length;
    } catch (e) { s.error = String(e.message || e).slice(0, 300); }
    res.slides.push(s); if ((i + 1) % 10 === 0) console.log('written', i + 1);
  }
} catch (e) { res.errors.push('live: ' + String(e.message || e).slice(0, 400)); }
await browser.close().catch(() => {}); server.close();
const nums = res.slides.filter(s => !s.error).map(s => s.slide);
fs.writeFileSync(path.join(dirs.deck, 'index.html'), `<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Deck</title>\n<style>html,body{margin:0;background:#222}main{width:min(100vw,${W}px);margin:0 auto}.s{display:block;width:100%;aspect-ratio:16/9;margin:0 0 12px;overflow:hidden;position:relative}iframe{border:0;width:${W}px;height:${H}px;transform-origin:0 0;position:absolute;left:0;top:0;scale:calc(min(100vw,${W}px)/${W}px)}</style></head>\n<body><main>\n${nums.map(n => `<div class="s"><iframe loading="lazy" title="Slide ${n}" src="slides/${pad(n)}.html"></iframe></div>`).join('\n')}\n</main></body></html>\n`);
res.media_files = written.size; res.media_bytes = bytes;

// ---- pass 2: the written files, from disk, script off, nothing but file: allowed --------------------------------
browser = await launch();
try {
  const page = await browser.newPage(); await page.setViewport({ width: W, height: H, deviceScaleFactor: 1 });
  await page.setRequestInterception(true); const other = [];
  page.on('request', r => { const u = r.url(); if (u.startsWith('file:') || u.startsWith('data:')) r.continue(); else { other.push(u.slice(0, 120)); r.abort(); } });
  page.on('requestfailed', r => { if (r.url().startsWith('file:')) res.errors.push('missing: ' + r.url().slice(-60)); });
  for (const s of res.slides) {
    if (s.error) continue; const n = pad(s.slide); const f = path.join(dirs['deck/slides'], n + '.html');
    const text = fs.readFileSync(f, 'utf8'); s.file_has_script = /<script/i.test(text); s.file_has_blob = /blob:/.test(text); s.file_has_http = (text.match(/https?:\/\/[^"')\s<]+/g) || []).filter(u => !/www\.w3\.org/.test(u)).length;
    try {
      await page.goto(pathToFileURL(f).href, { waitUntil: 'load' }); await page.evaluate(settle);
      const p1 = await page.screenshot({ clip, type: 'png' }); fs.writeFileSync(path.join(dirs.file, n + '.png'), p1);
      await new Promise(r => setTimeout(r, 700)); s.moves = sha(p1) !== sha(await page.screenshot({ clip, type: 'png' }));
      const fp = await page.evaluate(probe, true); s.file = fp;
      s.lines_same = JSON.stringify(fp.lines) === JSON.stringify(s.live.lines); s.gifs_same = JSON.stringify(fp.gifs) === JSON.stringify(s.live.gifs); s.gifs = s.live.gifs.length;
      // pixels, with the animated pictures' frames painted over in both (they are at another moment of their loop)
      const mask = src => { const a = [src, '-alpha', 'off', '-fill', 'gray50']; for (const g of s.live.gifs) a.push('-draw', `rectangle ${g[0] - 2},${g[1] - 2} ${g[2] + 2},${g[3] + 2}`); return a; };
      const A = path.join(dirs.cmp, 'a.png'), B = path.join(dirs.cmp, 'b.png'); spawnSync('magick', [...mask(path.join(dirs.live, n + '.png')), A]); spawnSync('magick', [...mask(path.join(dirs.file, n + '.png')), B]);
      const r = spawnSync('magick', ['compare', '-metric', 'AE', '-fuzz', '2%', A, B, path.join(dirs.cmp, n + '.png')], { encoding: 'utf8' }); s.diff_px = parseFloat(r.stderr); s.diff_pct = +(s.diff_px / (W * H) * 100).toFixed(4);
    } catch (e) { s.error = 'file: ' + String(e.message || e).slice(0, 300); }
  }
  res.other_requests = other;
  // the index: does it open, and how long until its first slides are in
  const t = Date.now(); await page.goto(pathToFileURL(path.join(dirs.deck, 'index.html')).href, { waitUntil: 'load' }); res.index_ms = Date.now() - t;
  fs.writeFileSync(path.join(out, 'index.png'), await page.screenshot({ type: 'png' })); res.index_frames = page.frames().length - 1;
} catch (e) { res.errors.push('file: ' + String(e.message || e).slice(0, 400)); }
await browser.close().catch(() => {});

const S = res.slides.filter(s => !s.error), g = S.filter(s => s.gifs);
res.totals = { slides: res.slides.length, written: S.length, pixels_same: S.filter(s => s.diff_pct <= 0.1).length, lines_same: S.filter(s => s.lines_same).length, lines: S.reduce((n, s) => n + s.live.lines.length, 0),
  gifs: S.reduce((n, s) => n + s.gifs, 0), gif_slides: g.length, gif_slides_placed_same: g.filter(s => s.gifs_same).length, gif_slides_moving: g.filter(s => s.moves).length,
  with_script: S.filter(s => s.file_has_script || s.scripts || s.handlers).length, with_blob: S.filter(s => s.file_has_blob).length, with_http: S.filter(s => s.file_has_http).length, canvases: S.reduce((n, s) => n + s.canvases, 0), shadows: S.reduce((n, s) => n + s.shadows, 0),
  html_bytes: S.reduce((n, s) => n + s.html_bytes, 0), media_files: res.media_files, media_mb: +(res.media_bytes / 1048576).toFixed(1), pictures_not_in_file: res.unmatched, other_requests: (res.other_requests || []).length, worst_pct: Math.max(0, ...S.map(s => s.diff_pct || 0)) };
fs.writeFileSync(path.join(out, 'result.json'), JSON.stringify(res, null, 1));
console.log(JSON.stringify(res.totals, null, 1)); console.log('errors', res.errors.length, res.errors.slice(0, 8)); console.log('failing pixels:', S.filter(s => s.diff_pct > 0.1).map(s => `${s.slide}(${s.diff_pct})`).join(' '));

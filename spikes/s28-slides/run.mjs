// S28: one deck through several PPTX renderers, each in headless Chrome with the network shut.
//   node run.mjs <deck.pptx> <tools dir with node_modules> <out dir> [adapter ...]
// Per adapter: a picture of every slide at 1920x1080, whether it moves, and where the animated pictures landed
// against where the file says they sit. Optional: S28_FONTS=<dir of .ttf named Family-style.ttf> adds the deck's
// own fonts to the page (the "fonts supplied" run); S28_ONLY=1,5,9 limits the slides.
import fs from 'node:fs'; import path from 'node:path'; import http from 'node:http'; import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url'; import crypto from 'node:crypto';

const [deck, tools, out, ...asked] = process.argv.slice(2);
if (!deck || !tools || !out) { console.error('node run.mjs <deck.pptx> <tools dir> <out dir> [adapter ...]'); process.exit(2); }
const here = path.dirname(fileURLToPath(import.meta.url));
const req = createRequire(path.resolve(tools, 'package.json'));
const puppeteer = req('puppeteer-core'), esbuild = req('esbuild'), JSZip = req('jszip');
const adapters = asked.length ? asked : fs.readdirSync(path.join(here, 'adapters')).map(f => f.replace(/\.js$/, ''));
const W = 1920, H = 1080;

// ---- what the file says: per slide, the frame of every animated picture -------------------------------------
async function expected() {
  const z = await JSZip.loadAsync(fs.readFileSync(deck));
  const text = n => z.file(n).async('string');
  const pres = await text('ppt/presentation.xml'), prel = await text('ppt/_rels/presentation.xml.rels');
  const sz = pres.match(/<p:sldSz[^>]*>/)[0]; const cx = +sz.match(/cx="(\d+)"/)[1], cy = +sz.match(/cy="(\d+)"/)[1];
  const rels = x => Object.fromEntries([...x.matchAll(/<Relationship [^>]*>/g)].map(m => [m[0].match(/Id="([^"]+)"/)[1], m[0].match(/Target="([^"]+)"/)[1]]));
  const pr = rels(prel); const order = [...pres.matchAll(/<p:sldId [^>]*r:id="([^"]+)"/g)].map(m => 'ppt/' + pr[m[1]]);
  const slides = [];
  for (const sn of order) {
    const x = await text(sn), r = rels(await text(sn.replace('slides/', 'slides/_rels/') + '.rels')); const gifs = [];
    for (const m of x.matchAll(/<p:pic>.*?<\/p:pic>/gs)) {
      const b = m[0], e = b.match(/r:embed="([^"]+)"/); if (!e || !/\.gif$/i.test(r[e[1]] || '')) continue;
      const o = b.match(/<a:off [^>]*>/)[0], t = b.match(/<a:ext [^>]*>/)[0]; const n = (s, k) => +s.match(new RegExp(k + '="(-?\\d+)"'))[1];
      gifs.push({ x: n(o, 'x') / cx * W, y: n(o, 'y') / cy * H, w: n(t, 'cx') / cx * W, h: n(t, 'cy') / cy * H, crop: /<a:srcRect [^/]*\b[lrtb]="/.test(b) });
    }
    slides.push({ gifs, words: [...x.matchAll(/<a:t>([^<]*)<\/a:t>/g)].map(m => m[1]).join(' ').split(/\s+/).filter(Boolean).length });
  }
  return slides;
}

// ---- the page each adapter runs in --------------------------------------------------------------------------
function fontCss() {
  const dir = process.env.S28_FONTS; if (!dir) return '';
  if (fs.existsSync(path.join(dir, 'fonts.css'))) return fs.readFileSync(path.join(dir, 'fonts.css'), 'utf8');   // gfonts.mjs wrote the mapping
  const style = { regular: ['400', 'normal'], bold: ['700', 'normal'], italic: ['400', 'italic'], bolditalic: ['700', 'italic'] };
  return fs.readdirSync(dir).filter(f => f.endsWith('.ttf')).map(f => {
    const [fam, st] = f.replace(/\.ttf$/, '').split('--'); const [w, s] = style[st.toLowerCase()];
    return `@font-face{font-family:"${fam}";src:url("/fonts/${encodeURIComponent(f)}");font-weight:${w};font-style:${s}}`;
  }).join('\n');
}
const page_html = a => `<!doctype html><meta charset=utf-8><style>html,body{margin:0;background:#888}#stage{position:absolute;left:0;top:0;width:${W}px;height:${H}px;overflow:hidden;background:#fff}
${fontCss()}</style><div id=stage></div><script>window.S28_NOEMB=${process.env.S28_NOEMB ? 1 : 0}</script><script type=module src="/a/${a}.js"></script>`;

const types = { '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm', '.html': 'text/html', '.ttf': 'font/ttf', '.css': 'text/css', '.json': 'application/json' };
const built = {};
const server = http.createServer((q, s) => {
  const u = decodeURIComponent(new URL(q.url, 'http://x').pathname);
  const send = (f) => { if (!fs.existsSync(f) || !fs.statSync(f).isFile()) { s.writeHead(404); return s.end(); } s.writeHead(200, { 'Content-Type': types[path.extname(f)] || 'application/octet-stream', 'Content-Length': fs.statSync(f).size }); fs.createReadStream(f).pipe(s); };
  if (u === '/deck.pptx') return send(deck);
  if (u.startsWith('/p/')) { s.writeHead(200, { 'Content-Type': 'text/html' }); return s.end(page_html(u.slice(3))); }
  if (u.startsWith('/a/')) { const k = u.slice(3).replace(/\.js$/, ''); s.writeHead(200, { 'Content-Type': 'text/javascript' }); return s.end(built[k]); }
  if (u.startsWith('/nm/')) return send(path.join(tools, 'node_modules', path.normalize(u.slice(4)).replace(/^(\.\.[/\\])+/, '')));
  if (u.startsWith('/fonts/') && process.env.S28_FONTS) return send(path.join(process.env.S28_FONTS, path.basename(u)));
  s.writeHead(404); s.end();
});
await new Promise(r => server.listen(0, '127.0.0.1', r)); const base = `http://127.0.0.1:${server.address().port}`;

// ---- in the page: every picture that is a GIF, and where it shows --------------------------------------------
const probe = async () => {
  const stage = document.getElementById('stage'); const seen = [];
  const urls = [];
  for (const el of stage.querySelectorAll('img,image,video,*')) {
    let u = el.tagName === 'IMG' ? el.currentSrc || el.src : el.tagName.toLowerCase() === 'image' ? (el.getAttribute('href') || el.getAttributeNS('http://www.w3.org/1999/xlink', 'href')) : null;
    if (!u) { const bg = getComputedStyle(el).backgroundImage; const m = bg && bg.match(/url\("?([^")]+)"?\)/); if (m) u = m[1]; }
    if (u) urls.push([el, u]);
  }
  for (const [el, u] of urls) {
    let gif = false;
    try { if (u.startsWith('data:image/gif')) gif = true; else if (!u.startsWith('data:')) { const b = await (await fetch(u)).blob(); gif = new TextDecoder().decode(await b.slice(0, 4).arrayBuffer()) === 'GIF8'; } } catch (e) {}
    if (!gif) continue;
    const rects = []; let n = el; for (let k = 0; k < 4 && n && n !== stage; k++, n = n.parentElement) { const r = n.getBoundingClientRect(); rects.push([r.x, r.y, r.width, r.height]); }
    // a clip-path on an SVG picture: the clip's own box is the visible frame
    const cp = el.getAttribute && el.getAttribute('clip-path'); if (cp) { const id = cp.match(/#([^)"']+)/); const c = id && document.getElementById(id[1]); if (c && c.firstElementChild) { const r = c.firstElementChild.getBoundingClientRect(); rects.push([r.x, r.y, r.width, r.height]); } }
    seen.push(rects);
  }
  // the lines of text as they were set: words in document order, a new line where a word starts lower or further left
  const lines = []; const tw = document.createTreeWalker(stage, NodeFilter.SHOW_TEXT); let cur = null, last = null, par = null;
  for (let n = tw.nextNode(); n; n = tw.nextNode()) {
    const blk = n.parentElement && (n.parentElement.closest('p,div,text,li,td') || n.parentElement);
    for (const m of n.data.matchAll(/\S+/g)) {
      const r = document.createRange(); r.setStart(n, m.index); r.setEnd(n, m.index + m[0].length); const b = r.getBoundingClientRect(); if (!b.width && !b.height) continue;
      const cy = b.y + b.height / 2; const same = last && Math.abs(cy - last.cy) < Math.max(b.height, last.h) * 0.45 && b.x >= last.x - 2;
      const glued = same && last.node === n && last.end === m.index;   // one word cut in two by markup
      if (!same) { cur = []; lines.push(cur); }
      if (glued || (same && last.node !== n && !/\s$/.test(last.node.data) && !/^\s/.test(n.data) && m.index === 0 && last.end === last.node.data.length && b.x - last.r < b.height * 0.12)) cur[cur.length - 1] += m[0]; else cur.push(m[0]);
      last = { cy, h: b.height, x: b.x, r: b.right, node: n, end: m.index + m[0].length };
    }
  }
  return { lines: lines.map(l => l.join(' ')), gifs: seen, canvases: stage.querySelectorAll('canvas').length, nodes: stage.querySelectorAll('*').length, text: (stage.innerText || stage.textContent || '').split(/\s+/).filter(Boolean).length };
};

const want = await expected(); fs.mkdirSync(out, { recursive: true }); fs.writeFileSync(path.join(out, 'expected.json'), JSON.stringify(want));
const only = process.env.S28_ONLY ? process.env.S28_ONLY.split(',').map(n => +n - 1) : null;
const sha = b => crypto.createHash('sha1').update(b).digest('hex');
const chrome = process.env.S28_CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';

for (const a of adapters) {
  const dir = path.join(out, a + (process.env.S28_TAG ? '-' + process.env.S28_TAG : process.env.S28_FONTS ? '-fonts' : '')); fs.mkdirSync(dir, { recursive: true });
  const res = { adapter: a, fonts: !!process.env.S28_FONTS, slides: [], blocked: [], errors: [] };
  try {
    const b = await esbuild.build({ entryPoints: [path.join(here, 'adapters', a + '.js')], bundle: true, format: 'esm', write: false, nodePaths: [path.join(tools, 'node_modules')], platform: 'browser', logLevel: 'silent', define: { 'process.env.NODE_ENV': '"production"' } });
    built[a] = b.outputFiles[0].text;
  } catch (e) { res.errors.push('bundle: ' + String(e.message).slice(0, 400)); fs.writeFileSync(path.join(dir, 'result.json'), JSON.stringify(res, null, 1)); console.log(a, 'could not be bundled'); continue; }
  const browser = await puppeteer.launch({ executablePath: chrome, headless: true, protocolTimeout: 900000, args: ['--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1', '--js-flags=--max-old-space-size=12000', `--window-size=${W},${H}`, '--hide-scrollbars'] });
  try {
    const page = await browser.newPage(); await page.setViewport({ width: W, height: H, deviceScaleFactor: 1 });
    await page.setRequestInterception(true);
    page.on('request', r => { const u = r.url(); if (u.startsWith(base) || u.startsWith('blob:') || u.startsWith('data:')) r.continue(); else { res.blocked.push(u.slice(0, 120)); r.abort(); } });
    page.on('pageerror', e => res.errors.push('page: ' + String(e.message || e).slice(0, 300)));
    page.on('console', m => { if (m.type() === 'error' && res.errors.length < 40) res.errors.push('console: ' + m.text().slice(0, 300)); });
    await page.goto(`${base}/p/${a}`, { waitUntil: 'load' });
    await page.waitForFunction('window.S28', { timeout: 60000 });
    const t0 = Date.now();
    const n = await page.evaluate(async () => { const buf = await (await fetch('/deck.pptx')).arrayBuffer(); return await window.S28.open(buf); });
    res.open_ms = Date.now() - t0; res.count = n; console.log(a, 'opened', n, 'slides in', res.open_ms, 'ms');
    for (let i = 0; i < n; i++) {
      if (only && !only.includes(i)) continue;
      const s = { slide: i + 1 }; const t = Date.now();
      try {
        await page.evaluate(async i => { await window.S28.show(i, document.getElementById('stage')); await document.fonts.ready; await Promise.all([...document.images].map(im => im.complete ? 0 : new Promise(r => { im.onload = im.onerror = r; setTimeout(r, 15000); }))); await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); }, i);
        s.ms = Date.now() - t;
        const clip = { x: 0, y: 0, width: W, height: H };
        const p1 = await page.screenshot({ clip, type: 'png' }); fs.writeFileSync(path.join(dir, String(i + 1).padStart(2, '0') + '.png'), p1);
        await new Promise(r => setTimeout(r, 700)); const p2 = await page.screenshot({ clip, type: 'png' }); s.moves = sha(p1) !== sha(p2);
        const pr = await page.evaluate(probe); s.lines = pr.lines; s.nodes = pr.nodes; s.canvases = pr.canvases; s.text = pr.text; s.gifs_found = pr.gifs.length;
        const exp = want[i] ? want[i].gifs : []; s.gifs_expected = exp.length; s.words_expected = want[i] ? want[i].words : 0;
        const used = new Set(); let placed = 0, worst = 0;
        for (const g of exp) { let best = null; pr.gifs.forEach((rects, k) => { if (used.has(k)) return; for (const r of rects) { const d = Math.max(Math.abs(r[0] - g.x), Math.abs(r[1] - g.y), Math.abs(r[2] - g.w), Math.abs(r[3] - g.h)); if (!best || d < best.d) best = { d, k }; } }); if (best && best.d <= 4) { used.add(best.k); placed++; worst = Math.max(worst, best.d); } }
        s.gifs_placed = placed; s.worst_px = +worst.toFixed(1);
        // which font faces the page holds loaded after this slide (S28_NOEMB=1 asks an adapter to leave the file's own fonts alone)
        s.faces = await page.evaluate(() => [...document.fonts].filter(f => f.status === 'loaded').map(f => f.family.replace(/"/g, '') + ' ' + f.weight + ' ' + f.style).sort());
      } catch (e) { s.error = String(e.message || e).slice(0, 300); }
      res.slides.push(s);
    }
  } catch (e) { res.errors.push('run: ' + String(e.message || e).slice(0, 400)); }
  await browser.close().catch(() => {});
  const S = res.slides, sum = k => S.reduce((n, s) => n + (s[k] || 0), 0);
  res.totals = { slides_drawn: S.filter(s => !s.error).length, gifs_expected: sum('gifs_expected'), gifs_found: sum('gifs_found'), gifs_placed: sum('gifs_placed'), moving_slides: S.filter(s => s.moves).length, slides_with_gifs: S.filter(s => s.gifs_expected).length, words: sum('text'), words_expected: sum('words_expected') };
  fs.writeFileSync(path.join(dir, 'result.json'), JSON.stringify(res, null, 1));
  console.log(a, JSON.stringify(res.totals), 'blocked', res.blocked.length, 'errors', res.errors.length);
}
server.close();

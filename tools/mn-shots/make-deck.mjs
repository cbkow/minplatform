// make-deck.mjs <out dir> - a small made-up deck in the form `tools/deck-html/convert.mjs` writes (index.html, slides/NN.html,
// stills/NN.jpg, deck.json), for the manual's pictures: no presentation file is read. Needs the converter's packages
// (DECK_TOOLS = their node_modules) and Google Chrome.
import fs from 'fs'; import path from 'path'; import { createRequire } from 'module';
const require = createRequire(process.env.DECK_TOOLS + '/'); const puppeteer = require('puppeteer-core');
const out = process.argv[2]; const [W, H] = [1920, 1080];
const slides = [
  { bg: 'linear-gradient(120deg,#16284a,#e9a45c 55%,#d95f3b)', head: 'Tidewater', text: ['Look references for the harbour sequence', 'Round 2'] },
  { bg: '#10202b', head: 'Lanterns', text: ['The lanterns are the only warm light in the film.', 'Hold the glow two frames longer on every cut to the workshop.'] },
  { bg: '#1c1420', head: 'Harbour at dusk', text: ['Warm practicals, cool sky.', 'Can the logo come in with the last boat, not before it?'] },
  { bg: '#0d1b1e', head: 'Delivery', text: ['Web master first, festival master a week later.', 'Subtitles in English and French.'] },
];
for (const d of ['slides', 'stills']) fs.mkdirSync(path.join(out, d), { recursive: true });
const nn = i => String(i + 1).padStart(2, '0');
const page = (s, i) => `<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Look deck – ${i + 1}</title>
<style>html,body{margin:0;background:#888}#stage{position:absolute;left:0;top:0;width:${W}px;height:${H}px;overflow:hidden;background:${s.bg};color:#fff;font-family:Helvetica,Arial,sans-serif}
h1{position:absolute;left:110px;top:120px;margin:0;font-size:110px;color:#f2b56b}p{position:absolute;left:116px;margin:0;font-size:44px;width:1200px;line-height:1.3}small{position:absolute;left:116px;bottom:70px;font-size:24px;opacity:.7}</style></head>
<body><div id="stage"><h1>${s.head}</h1>${s.text.map((t, k) => `<p style="top:${330 + k * 170}px">${t}</p>`).join('')}<small>Tidewater — ${i + 1}</small></div></body></html>`;
slides.forEach((s, i) => fs.writeFileSync(path.join(out, 'slides', nn(i) + '.html'), page(s, i)));
fs.writeFileSync(path.join(out, 'index.html'), `<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Look deck</title>\n<style>html,body{margin:0;background:#222;overflow-x:hidden}main{width:min(100vw,${W}px);margin:0 auto}.s{display:block;width:100%;aspect-ratio:${W}/${H};margin:0 0 12px;overflow:hidden;position:relative}iframe{border:0;width:${W}px;height:${H}px;transform-origin:0 0;position:absolute;left:0;top:0;scale:calc(min(100vw,${W}px)/${W}px)}</style></head>\n<body><main>\n` +
  slides.map((_, i) => `<div class="s" id="s${i + 1}"><iframe loading="lazy" src="slides/${nn(i)}.html" title="Slide ${i + 1}"></iframe></div>`).join('\n') + `\n</main></body></html>`);
const b = await puppeteer.launch({ executablePath: process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', headless: true });
const p = await b.newPage(); await p.setViewport({ width: W, height: H, deviceScaleFactor: 1 });
for (let i = 0; i < slides.length; i++) { await p.goto('file://' + path.join(out, 'slides', nn(i) + '.html')); await p.screenshot({ path: path.join(out, 'stills', nn(i) + '.jpg'), type: 'jpeg', quality: 88 }); }
await b.close();
fs.writeFileSync(path.join(out, 'deck.json'), JSON.stringify({ title: 'Look deck', size: { width: W, height: H }, errors: [], fonts: { web: [], file: [], not_found: [] }, media_bytes: 0,
  slides: slides.map((s, i) => ({ n: i + 1, html: `slides/${nn(i)}.html`, still: `stills/${nn(i)}.jpg`, gifs: 0, text: [{ text: s.head, size: 40 }, ...s.text.map(t => ({ text: t, size: 16 }))] })) }, null, 1));
// the deck's words, as the import skill writes them: minNotes makes the entry a page from the first link
const link = f => 'minnotes:file/Decks/' + encodeURIComponent(path.basename(out)) + '/' + f;
console.log([`[View the deck](${link('index.html')})`, '', ...slides.flatMap((s, i) => [`## Slide ${i + 1}: ${s.head}`, '', ...s.text.flatMap(t => [t, '']), `[View slide ${i + 1}](${link(`slides/${nn(i)}.html`)})`, ''])].join('\n'));

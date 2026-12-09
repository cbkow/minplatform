// S28: each renderer's pictures against the reference pages (the source application's PDF, drawn at the same size).
//   node compare.mjs <out dir of run.mjs> <dir of reference PNGs, in page order> [renderer dir ...]
// The frames of the animated pictures (expected.json) are painted over in both, since a PDF holds one still of them.
// A pixel counts as different beyond ImageMagick's fuzz of 12.5 % (about 32 of 255). Needs `magick` on the path.
import fs from 'node:fs'; import path from 'node:path'; import { execFileSync, spawnSync } from 'node:child_process';
const [out, ref, ...asked] = process.argv.slice(2);
const want = JSON.parse(fs.readFileSync(path.join(out, 'expected.json'))); const refs = fs.readdirSync(ref).filter(f => f.endsWith('.png')).sort();
const dirs = asked.length ? asked : fs.readdirSync(out).filter(d => fs.existsSync(path.join(out, d, 'result.json')) && fs.existsSync(path.join(out, d, '01.png')));
const tmp = path.join(out, 'cmp'); fs.mkdirSync(tmp, { recursive: true }); const W = 1920, H = 1080;
const masked = (src, dst, gifs) => { const a = [src, '-resize', `${W}x${H}!`, '-alpha', 'off', '-fill', 'gray50']; for (const g of gifs) a.push('-draw', `rectangle ${Math.floor(g.x) - 3},${Math.floor(g.y) - 3} ${Math.ceil(g.x + g.w) + 3},${Math.ceil(g.y + g.h) + 3}`); execFileSync('magick', [...a, dst]); };
// the reference's lines of text, if its PDF is given as S28_PDF (needs `pdftotext`): a line of the renderer counts when
// the same words stand on one line of the reference's page
const norm = t => t.normalize('NFKC').replace(/[\u2018\u2019]/g, "'").replace(/[\u201c\u201d]/g, '"').replace(/\s+/g, ' ').trim().toLowerCase();
let reflines = null;
if (process.env.S28_PDF) { const x = execFileSync('pdftotext', ['-bbox-layout', process.env.S28_PDF, '-'], { encoding: 'utf8', maxBuffer: 1 << 28 }); const un = t => t.replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#39;|&apos;/g, "'");
  reflines = x.split(/<page /).slice(1).map(pg => [...pg.matchAll(/<line [^>]*>(.*?)<\/line>/gs)].map(l => norm([...l[1].matchAll(/<word [^>]*>([^<]*)<\/word>/g)].map(w => un(w[1])).join(' '))).filter(Boolean)); }
const all = {};
for (const d of dirs) {
  const rows = [];
  for (let i = 0; i < refs.length; i++) {
    const mine = path.join(out, d, String(i + 1).padStart(2, '0') + '.png'); if (!fs.existsSync(mine)) continue;
    const a = path.join(tmp, 'a.png'), b = path.join(tmp, 'b.png'); masked(path.join(ref, refs[i]), a, want[i].gifs); masked(mine, b, want[i].gifs);
    const r = spawnSync('magick', ['compare', '-metric', 'AE', '-fuzz', '12.5%', a, b, path.join(tmp, `${d}-${String(i + 1).padStart(2, '0')}.png`)], { encoding: 'utf8' });
    rows.push({ slide: i + 1, pct: +(parseFloat(r.stderr) / (W * H) * 100).toFixed(2) });
  }
  let lt = 0, lm = 0; const badl = [];
  if (reflines) { const res = JSON.parse(fs.readFileSync(path.join(out, d, 'result.json'))); for (const sl of res.slides) { if (!sl.lines) continue; const have = new Map(); for (const l of sl.lines.map(norm)) have.set(l, (have.get(l) || 0) + 1); let m = 0; const rl = reflines[sl.slide - 1] || []; for (const l of rl) if (have.get(l)) { have.set(l, have.get(l) - 1); m++; } lt += rl.length; lm += m; const row = rows.find(r => r.slide === sl.slide); if (row) { row.lines = rl.length; row.lines_same = m; } if (rl.length && m < rl.length) badl.push(sl.slide); } }
  const pass = rows.filter(r => r.pct <= 5).length, s = rows.map(r => r.pct).sort((x, y) => x - y);
  all[d] = { lines: lt, lines_same: lm, slides_all_lines_same: rows.length - badl.length, pass, of: rows.length, median: s[s.length >> 1], worst: s[s.length - 1], rows };
  if (reflines) console.log(d.padEnd(16), `lines set as the reference: ${lm}/${lt} (${(lm / lt * 100).toFixed(1)} %), slides with every line the same: ${rows.length - badl.length}/${rows.length}`);
  console.log(d.padEnd(16), `pass ${pass}/${rows.length}`, 'median', s[s.length >> 1] + '%', 'worst', s[s.length - 1] + '%', 'failing:', rows.filter(r => r.pct > 5).map(r => `${r.slide}(${r.pct})`).join(' '));
}
fs.writeFileSync(path.join(out, 'compare.json'), JSON.stringify(all, null, 1));

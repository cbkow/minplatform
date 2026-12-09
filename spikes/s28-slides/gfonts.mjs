// S28: the true weights of a deck's Google fonts, fetched from Google Fonts (Latin only), with a fonts.css that maps
// the family names a Slides export uses ("Nunito ExtraLight") onto them. For run.mjs's S28_FONTS.
//   node gfonts.mjs <out dir> "<name in the deck>=<Google family>:<weight>[:<weight when bold>]" ...
import fs from 'node:fs'; import path from 'node:path';
const [out, ...specs] = process.argv.slice(2); fs.mkdirSync(out, { recursive: true }); let css = '', got = {};
const ua = { 'User-Agent': 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36' };
async function face(fam, w, ital) {
  const key = `${fam}-${w}${ital ? 'i' : ''}`.replace(/ /g, ''); if (got[key]) return got[key];
  const r = await fetch(`https://fonts.googleapis.com/css2?family=${encodeURIComponent(fam)}:ital,wght@${ital ? 1 : 0},${w}`, { headers: ua }); if (!r.ok) throw new Error(`${key}: ${r.status}`);
  const t = await r.text(); const m = t.match(/\/\* latin \*\/[^}]*url\((https:[^)]+)\)/); if (!m) throw new Error(key + ': no latin face');
  fs.writeFileSync(path.join(out, key + '.woff2'), Buffer.from(await (await fetch(m[1])).arrayBuffer())); return got[key] = key + '.woff2';
}
for (const s of specs) {
  const [alias, rest] = s.split('='); const [fam, w, wb] = rest.split(':');
  for (const [cw, real] of [['400', w], ['700', wb || '700']]) for (const ital of [0, 1]) {
    try { const f = await face(fam, real, ital); css += `@font-face{font-family:"${alias}";src:url("/fonts/${f}");font-weight:${cw};font-style:${ital ? 'italic' : 'normal'}}\n`; }
    catch (e) { console.log('missing', String(e.message)); }
  }
}
fs.writeFileSync(path.join(out, 'fonts.css'), css); console.log(Object.keys(got).length, 'faces fetched,', specs.length, 'names mapped');

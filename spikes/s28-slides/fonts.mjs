// S28: the fonts a deck carries, written out as TrueType files named Family--style.ttf (for run.mjs's S28_FONTS).
//   node fonts.mjs <deck.pptx> <tools dir with node_modules> <out dir>
import fs from 'node:fs'; import path from 'node:path'; import { createRequire } from 'node:module';
const [deck, tools, out] = process.argv.slice(2);
const req = createRequire(path.resolve(tools, 'package.json')); const JSZip = req('jszip'), { eotToTtf } = req('mtx-decompressor');
const z = await JSZip.loadAsync(fs.readFileSync(deck));
const pres = await z.file('ppt/presentation.xml').async('string'), prel = await z.file('ppt/_rels/presentation.xml.rels').async('string');
const rel = Object.fromEntries([...prel.matchAll(/<Relationship [^>]*>/g)].map(m => [m[0].match(/Id="([^"]+)"/)[1], m[0].match(/Target="([^"]+)"/)[1]]));
fs.mkdirSync(out, { recursive: true }); let n = 0, bad = 0;
for (const m of pres.matchAll(/<p:embeddedFont>(.*?)<\/p:embeddedFont>/gs)) {
  const fam = m[1].match(/typeface="([^"]+)"/)[1];
  for (const s of m[1].matchAll(/<p:(regular|bold|italic|boldItalic) r:id="([^"]+)"/g)) {
    try { const ttf = eotToTtf(await z.file('ppt/' + rel[s[2]]).async('uint8array')); fs.writeFileSync(path.join(out, `${fam}--${s[1]}.ttf`), ttf); n++; }
    catch (e) { bad++; console.log('not converted:', fam, s[1], String(e.message).slice(0, 80)); }
  }
}
console.log(n, 'fonts written,', bad, 'failed');

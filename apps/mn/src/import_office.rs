//! Office documents as a note's blocks (canon row 335, stage 2): Word (`.docx`), Excel (`.xlsx`), OpenDocument text
//! and sheets (`.odt`, `.ods`). Each is a zip of XML parts, read with `xml.rs`.
//!
//! Word: the reader takes back what minNotes' own Word export writes (its styles: Heading1-6, Quote, Code with its
//! CodeLang line, ListParagraph with a numbering, the task boxes drawn as characters, the rule as a bottom border,
//! the NoteName header line - which is left out) and makes a decent job of other people's documents: headings by
//! style or outline level, lists by the numbering's kind, bold / italic / underline / strike, colours and highlights
//! (not greys), links, pictures by relationship, tables with header rows, merged cells and column alignment.
//! Not read: review comments, footnotes, text boxes' fallbacks, cell backgrounds, column widths.
//!
//! Sheets: every sheet with content is a table (its first row the header), under a level-2 heading with its name when
//! there are several. Dates are written as dates (the Qt app left Excel's serial numbers), a formula gives its last
//! value, a merged cell keeps its value in its first cell. Pictures in sheets are not read.
use crate::media::Places;
use crate::xml::{attr, tokens, Tok};
use mn_doc::{Block, BlockId, ColumnSpec, Kind, Mark, MarkKind, Rank, Spans};
use mn_edit::Clip;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

fn block(kind: Kind, text: String, spans: Spans) -> Block { Block { id: BlockId::new(), parent: None, rank: Rank::first(), kind, text, spans, conflict: None, children: vec![] } }

struct Zip(zip::ZipArchive<std::fs::File>);
impl Zip {
    fn open(path: &Path) -> Result<Zip, String> { Ok(Zip(zip::ZipArchive::new(std::fs::File::open(path).map_err(|e| e.to_string())?).map_err(|_| "The file is not a document of its kind (it is not a zip).".to_string())?)) }
    fn bytes(&mut self, name: &str) -> Option<Vec<u8>> { let mut f = self.0.by_name(name.trim_start_matches('/')).ok()?; if f.size() > 1 << 30 { return None } let mut b = Vec::with_capacity(f.size() as usize); f.read_to_end(&mut b).ok()?; Some(b) }
    fn text(&mut self, name: &str) -> Option<String> { self.bytes(name).map(|b| crate::import::decode(&b)) }
}

/// Runs of code paragraphs are one code block.
fn join_code(clip: Clip) -> Clip {
    let mut out: Clip = vec![];
    for t in clip {
        if let (Some(last), true) = (out.last_mut().filter(|l| l.len() == 1), t.len() == 1) { if let (Kind::Code { .. }, Kind::Code { .. }) = (&last[0].kind, &t[0].kind) { last[0].text.push('\n'); last[0].text.push_str(&t[0].text); continue } }
        out.push(t);
    }
    out
}

// ── Word

#[derive(Default)]
struct Para { text: String, spans: Spans, style: String, outline: Option<u8>, num: Option<i64>, level: u8, left: i64, jc: u8, rule: bool, pictures: Vec<String>, mono: bool, any: bool }

struct Docx<'a> { t: &'a [Tok], i: usize, rels: HashMap<String, String>, ordered: HashMap<i64, bool>, zip: &'a mut Zip, places: &'a Places, lost: usize, lang: Option<String> }

fn on(attrs: &[(String, String)]) -> bool { !matches!(attr(attrs, "w:val"), Some("0" | "false" | "none")) }
fn highlight(name: &str) -> Option<&'static str> {
    Some(match name { "yellow" => "#ffff00", "green" => "#00ff00", "cyan" => "#00ffff", "magenta" => "#ff00ff", "blue" => "#0000ff", "red" => "#ff0000", "darkYellow" => "#808000", "darkGreen" => "#008000", "darkCyan" => "#008080", "darkMagenta" => "#800080", "darkBlue" => "#000080", "darkRed" => "#800000", _ => return None })
}

impl Docx<'_> {
    /// A paragraph, from after its opening tag to its closing one.
    fn paragraph(&mut self) -> Para {
        let mut p = Para { mono: true, ..Default::default() };
        let (mut depth, mut in_ppr, mut in_run, mut in_rpr, mut in_t, mut skip) = (0usize, false, false, false, false, 0usize);
        let mut marks: Vec<Mark> = vec![]; let mut mono = false; let mut link: Option<String> = None; let mut cx: Option<f64> = None;
        // a link written as a field: its instruction (`HYPERLINK "address"`), then the text it shows
        let (mut in_instr, mut instr) = (false, String::new()); let field = |i: &str| i.trim().strip_prefix("HYPERLINK").and_then(|r| r.split('"').nth(1)).filter(|h| !h.is_empty()).map(|h| h.to_string());
        while self.i < self.t.len() {
            let tok = &self.t[self.i]; self.i += 1;
            match tok {
                Tok::Close(n) => match n.as_str() {
                    "w:p" => { if depth == 0 { break } depth -= 1; }
                    "mc:Fallback" => skip = skip.saturating_sub(1),
                    "w:pPr" => in_ppr = false, "w:r" => { in_run = false; marks.clear(); mono = false; } "w:rPr" => in_rpr = false, "w:t" => in_t = false, "w:hyperlink" | "w:fldSimple" => link = None, "w:instrText" => in_instr = false,
                    _ => {}
                },
                Tok::Text(x) if in_instr => instr.push_str(x),
                Tok::Text(x) => if in_t && skip == 0 && depth == 0 {
                    let at = p.text.len(); p.text.push_str(x); let end = p.text.len(); if !x.trim().is_empty() { p.any = true; p.mono &= mono; }
                    for m in &marks { if link.is_some() && matches!(m.kind(), MarkKind::Color | MarkKind::Underline) { continue } p.spans.put(at, end, m.clone()); }
                    if mono { p.spans.put(at, end, Mark::Code); } if let Some(l) = &link { p.spans.put(at, end, Mark::Link(l.clone())); }
                },
                Tok::Open { name, attrs, empty } => {
                    if name == "mc:Fallback" { if !empty { skip += 1; } continue } if skip > 0 { continue }
                    if name == "w:p" { if !empty { depth += 1; } continue } if depth > 0 { continue }
                    let val = attr(attrs, "w:val");
                    match name.as_str() {
                        "w:pPr" => in_ppr = !empty,
                        "w:pStyle" if in_ppr => p.style = val.unwrap_or("").to_ascii_lowercase(),
                        "w:outlineLvl" if in_ppr => p.outline = val.and_then(|v| v.parse::<u8>().ok()).filter(|v| *v < 9).map(|v| v.min(5) + 1),
                        "w:numId" if in_ppr => p.num = val.and_then(|v| v.parse().ok()).filter(|v| *v != 0),
                        "w:ilvl" if in_ppr => p.level = val.and_then(|v| v.parse::<u8>().ok()).unwrap_or(0).min(8),
                        "w:jc" if in_ppr => p.jc = match val { Some("center") => 1, Some("right" | "end") => 2, _ => 0 },
                        "w:ind" if in_ppr => p.left = attr(attrs, "w:left").or(attr(attrs, "w:start")).and_then(|v| v.parse().ok()).unwrap_or(0),
                        "w:bottom" if in_ppr => p.rule = !matches!(val, Some("none" | "nil")),
                        "w:r" => { in_run = !empty; marks.clear(); mono = false; }
                        "w:rPr" if in_run && !in_ppr => in_rpr = !empty,
                        "w:b" if in_rpr => if on(attrs) { marks.push(Mark::Bold) },
                        "w:i" if in_rpr => if on(attrs) { marks.push(Mark::Italic) },
                        "w:u" if in_rpr => if on(attrs) { marks.push(Mark::Underline) },
                        "w:strike" | "w:dstrike" if in_rpr => if on(attrs) { marks.push(Mark::Strike) },
                        "w:color" if in_rpr => if let Some(c) = val.filter(|v| *v != "auto").and_then(|v| crate::paste::css_colour(&format!("#{v}"))) { marks.push(Mark::Color(c)) },
                        "w:highlight" if in_rpr => if let Some(c) = val.and_then(highlight) { marks.retain(|m| m.kind() != MarkKind::Highlight); marks.push(Mark::Highlight(c.into())) },
                        "w:shd" if in_rpr => if let Some(c) = attr(attrs, "w:fill").filter(|v| !v.eq_ignore_ascii_case("auto")).and_then(|v| crate::paste::css_colour(&format!("#{v}"))) { if !marks.iter().any(|m| m.kind() == MarkKind::Highlight) { marks.push(Mark::Highlight(c)) } },
                        "w:rFonts" if in_rpr => mono = attr(attrs, "w:ascii").is_some_and(|f| { let f = f.to_ascii_lowercase(); f.starts_with("courier") || f.contains("mono") || f.starts_with("consolas") || f.starts_with("menlo") }),
                        "w:t" if in_run => in_t = !empty,
                        "w:instrText" if in_run => in_instr = !empty,
                        "w:fldChar" => match attr(attrs, "w:fldCharType") { Some("begin") => instr.clear(), Some("separate") => link = field(&instr), Some("end") => { link = None; instr.clear(); } _ => {} },
                        "w:fldSimple" => link = attr(attrs, "w:instr").and_then(field),
                        "w:br" | "w:cr" if in_run => if attr(attrs, "w:type") != Some("page") && !p.text.is_empty() { p.text.push('\n') },
                        "w:tab" if in_run && !in_ppr => p.text.push('\t'),
                        "w:noBreakHyphen" if in_run => p.text.push('-'),
                        "w:hyperlink" => link = attr(attrs, "r:id").and_then(|id| self.rels.get(id)).filter(|h| !h.is_empty()).cloned(),
                        "wp:extent" => cx = attr(attrs, "cx").and_then(|v| v.parse::<f64>().ok()).map(|v| v / 9525.0),
                        "a:blip" => if let Some(target) = attr(attrs, "r:embed").and_then(|id| self.rels.get(id)).cloned() {
                            let part = if let Some(abs) = target.strip_prefix('/') { abs.to_string() } else { format!("word/{target}") };
                            let name = part.rsplit('/').next().unwrap_or("picture").to_string();
                            match self.zip.bytes(&part).ok_or(String::new()).and_then(|b| crate::media::kept(self.places, &b, &name)) {
                                Ok(rec) => p.pictures.push(sized(rec, cx.take())), Err(_) => self.lost += 1 } },
                        _ => {}
                    }
                }
            }
        }
        p
    }
    /// A read paragraph as blocks, into `out`.
    fn emit(&mut self, mut p: Para, out: &mut Clip) {
        let keep = p.text.trim_end().len(); if keep < p.text.len() { p.spans.edit(keep, p.text.len() - keep, 0); p.text.truncate(keep); }
        let style = p.style.replace(' ', "");
        // our own export's lines around a block: the note's name (left out) and a code block's language (kept for it)
        if style == "notename" { return } if style == "codelang" { self.lang = Some(p.text.trim().to_string()); return }
        let lang = self.lang.take();
        if p.text.trim().is_empty() { if p.rule && p.pictures.is_empty() { out.push(vec![block(Kind::Divider, String::new(), Spans::new())]); } }
        else {
            let heading = style.strip_prefix("heading").and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=9).contains(n)).map(|n| n.min(6)).or(if style == "title" { Some(1) } else if style == "subtitle" { Some(2) } else { None }).or(p.outline);
            let mut kind = if let Some(level) = heading { Kind::Heading { level } }
                else if style == "code" || style.starts_with("htmlpre") || style == "sourcecode" || (p.any && p.mono && p.num.is_none()) { Kind::Code { lang: lang.unwrap_or_default() } }
                else if style == "quote" || style == "intensequote" || style == "blockquote" { Kind::Quote }
                else if let Some(n) = p.num { if self.ordered.get(&n).copied().unwrap_or(false) { Kind::Numbered { depth: p.level } } else { Kind::Bullet { depth: p.level } } }
                else { Kind::Paragraph };
            // a task box drawn as a character at the line's start (our export; other people's check lists)
            if matches!(kind, Kind::Paragraph | Kind::Bullet { .. }) { for (mark, state) in [('\u{2610}', 0u8), ('\u{25EA}', 1), ('\u{25D0}', 1), ('\u{2611}', 2), ('\u{2612}', 2)] {
                if let Some(rest) = p.text.strip_prefix(mark).filter(|r| r.starts_with(['\t', ' '])) { let cut = p.text.len() - rest.len() + 1;
                    let depth = match kind { Kind::Bullet { depth } => depth, _ => (p.left / 360 - 1).clamp(0, 8) as u8 };
                    p.spans.edit(0, cut, 0); p.text.drain(..cut); kind = Kind::Task { depth, state }; break } } }
            // a list written as text: a bullet character and a tab, further in by a tab a level
            if kind == Kind::Paragraph { let t = p.text.trim_start_matches('\t'); let depth = (p.text.len() - t.len()).min(8) as u8; if let Some(rest) = ['\u{2022}', '\u{25e6}', '\u{25aa}', '\u{b7}'].iter().find_map(|g| t.strip_prefix(*g)).filter(|r| r.starts_with('\t')) { let cut = p.text.len() - rest.len() + 1; p.spans.edit(0, cut, 0); p.text.drain(..cut); kind = Kind::Bullet { depth }; } }
            // a tab is not drawn in a note's text
            if !matches!(kind, Kind::Code { .. }) { p.text = p.text.replace('\t', " "); }
            match kind { Kind::Heading { .. } => p.spans.remove(0, p.text.len(), MarkKind::Bold), Kind::Code { .. } => p.spans = Spans::new(), _ => {} }
            if !matches!(kind, Kind::Code { .. }) { let lead = p.text.len() - p.text.trim_start().len(); if lead > 0 { p.spans.edit(0, lead, 0); p.text.drain(..lead); } }
            out.push(vec![block(kind, p.text, p.spans)]);
        }
        for rec in p.pictures { out.push(vec![block(Kind::Media { descriptor: rec }, String::new(), Spans::new())]); }
    }
    /// Blocks until `until` closes (the body, a cell).
    fn blocks(&mut self, until: &str, first_jc: &mut Option<u8>) -> Clip {
        let mut out: Clip = vec![]; let mut skip = 0usize;
        while self.i < self.t.len() {
            let tok = &self.t[self.i]; self.i += 1;
            match tok {
                Tok::Close(n) if n == until && skip == 0 => break,
                Tok::Close(n) if n == "mc:Fallback" => skip = skip.saturating_sub(1),
                Tok::Open { name, empty, .. } if name == "mc:Fallback" => { if !empty { skip += 1; } }
                Tok::Open { name, empty: false, .. } if skip == 0 && name == "w:p" => { let p = self.paragraph(); first_jc.get_or_insert(p.jc); self.emit(p, &mut out); }
                Tok::Open { name, empty: false, .. } if skip == 0 && name == "w:tbl" => { let t = self.table(); out.extend(t); }
                _ => {}
            }
        }
        out
    }
    /// A table, from after its opening tag: its tree - or, of one column (layout) or inside a cell, its content.
    fn table(&mut self) -> Clip {
        let mut rows: Vec<(bool, Vec<Clip>)> = vec![]; let mut align: Vec<u8> = vec![];
        while self.i < self.t.len() {
            let tok = &self.t[self.i]; self.i += 1;
            match tok {
                Tok::Close(n) if n == "w:tbl" => break,
                Tok::Open { name, empty, .. } => match name.as_str() {
                    "w:tr" if !empty => rows.push((false, vec![])),
                    "w:tblHeader" => if let Some(r) = rows.last_mut() { r.0 = true },
                    "w:tc" if !empty && !rows.is_empty() => {
                        // the cell's own properties come first, then its content
                        let (mut span, mut covered) = (1usize, false);
                        while self.i < self.t.len() { match &self.t[self.i] {
                            Tok::Open { name, attrs, .. } if name == "w:gridSpan" => span = attr(attrs, "w:val").and_then(|v| v.parse().ok()).unwrap_or(1).clamp(1, 64),
                            Tok::Open { name, attrs, .. } if name == "w:vMerge" => covered = !matches!(attr(attrs, "w:val"), Some("restart")),
                            Tok::Open { name, .. } if name == "w:p" || name == "w:tbl" => break, Tok::Close(n) if n == "w:tc" => break, _ => {} } self.i += 1; }
                        let mut jc = None; let inner = self.blocks("w:tc", &mut jc);
                        // a cell holds leaves: a table inside it gives its text, a line a row
                        let mut cell: Clip = vec![]; for tree in inner { if tree.len() == 1 { cell.push(tree); } else { for b in tree.into_iter().filter(|b| b.kind.is_text() && !b.text.is_empty()) { cell.push(vec![block(Kind::Paragraph, b.text, b.spans)]); } } }
                        if covered { cell.clear(); }
                        let row = rows.last_mut().unwrap(); let col = row.1.len();
                        if align.len() <= col { align.resize(col + 1, 0); } if align[col] == 0 && !covered { align[col] = jc.unwrap_or(0); }
                        row.1.push(cell); for _ in 1..span { row.1.push(vec![]); }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        let cols = rows.iter().map(|r| r.1.len()).max().unwrap_or(0);
        if cols < 2 { return rows.into_iter().flat_map(|r| r.1).flatten().collect() }
        align.resize(cols, 0);
        vec![crate::paste::table_tree(rows, align.into_iter().map(|a| ColumnSpec { align: a, ..Default::default() }).collect())]
    }
}

/// A picture's record with the width the document shows it at (when that is smaller than the picture).
fn sized(rec: String, shown: Option<f64>) -> String {
    let (Some(w), Ok(mut v)) = (shown.filter(|w| *w >= 16.0), serde_json::from_str::<serde_json::Value>(&rec)) else { return rec };
    if let (Some(pw), Some(ph)) = (v.get("w").and_then(|x| x.as_f64()), v.get("h").and_then(|x| x.as_f64())) { if pw > 0.0 && w < pw { v["w"] = serde_json::json!(w.round()); v["h"] = serde_json::json!((w * ph / pw).round()); } }
    v.to_string()
}

pub fn docx(path: &Path, places: &Places) -> Result<(Clip, usize), String> {
    let mut zip = Zip::open(path)?;
    let doc = zip.text("word/document.xml").ok_or("The file has no Word document in it.")?;
    let mut rels = HashMap::new();
    if let Some(x) = zip.text("word/_rels/document.xml.rels") { for t in tokens(&x) { if let Tok::Open { name, attrs, .. } = t { if name == "Relationship" { if let (Some(id), Some(target)) = (attr(&attrs, "Id"), attr(&attrs, "Target")) { rels.insert(id.to_string(), target.to_string()); } } } } }
    // which numberings count: a numbering's kind is its first level's format (the Qt reader's rule)
    let mut ordered: HashMap<i64, bool> = HashMap::new();
    match zip.text("word/numbering.xml") {
        None => { ordered.insert(1, false); ordered.insert(2, true); }
        Some(x) => { let (mut abs, mut of): (HashMap<i64, bool>, HashMap<i64, i64>) = Default::default(); let (mut cur, mut seen, mut num) = (None, false, None);
            for t in tokens(&x) { let Tok::Open { name, attrs, .. } = t else { continue }; let val = attr(&attrs, "w:val");
                match name.as_str() {
                    "w:abstractNum" => { cur = attr(&attrs, "w:abstractNumId").and_then(|v| v.parse::<i64>().ok()); seen = false; num = None; }
                    "w:numFmt" if !seen => if let Some(a) = cur { abs.insert(a, val != Some("bullet")); seen = true; },
                    "w:num" => { num = attr(&attrs, "w:numId").and_then(|v| v.parse::<i64>().ok()); cur = None; }
                    "w:abstractNumId" => if let (Some(n), Some(a)) = (num, val.and_then(|v| v.parse::<i64>().ok())) { of.insert(n, a); },
                    _ => {} } }
            for (n, a) in of { ordered.insert(n, abs.get(&a).copied().unwrap_or(false)); } }
    }
    let toks = tokens(&doc);
    let start = toks.iter().position(|t| matches!(t, Tok::Open { name, .. } if name == "w:body")).map(|i| i + 1).unwrap_or(0);
    let mut d = Docx { t: &toks, i: start, rels, ordered, zip: &mut zip, places, lost: 0, lang: None };
    let clip = d.blocks("w:body", &mut None);
    Ok((join_code(clip), d.lost))
}

// ── sheets (Excel, OpenDocument)

/// One sheet: its name, its cells that hold something (row, column, text), and its pictures - each in a cell
/// (row, column, the kept picture's record), or over the sheet with no cell of its own (those follow the table).
#[derive(Default)]
struct Sheet { name: String, cells: Vec<(usize, usize, String)>, pictures: Vec<(usize, usize, String)>, loose: Vec<String>,
    /// how cells look (row 644; Excel's files only): each cell's own style, and what a rule of the sheet lays over a
    /// cell for the value it holds
    looks: HashMap<(usize, usize), Look>, ruled: HashMap<(usize, usize), Look>,
    /// the columns' widths in px, where the sheet sets them
    widths: HashMap<usize, u32>,
    /// dropdowns: the cells one covers (ranges of row, column - first and last) and its options in order; and the
    /// colour a rule gives a value (lower case)
    lists: Vec<(Vec<(usize, usize, usize, usize)>, Vec<String>)>, value_colours: HashMap<String, String>,
    /// the cells that are links to the web, and where they lead
    links: HashMap<(usize, usize), String> }

/// What a style says of a cell's look: its text's weight, slant and colour (`#rrggbb`; black and greys are none, as
/// everywhere), its fill (`#rrggbbff`; white is none).
#[derive(Clone, Default, PartialEq)]
struct Look { bold: bool, italic: bool, ink: Option<String>, fill: Option<String>,
    /// a white or nearly white text colour: the text's own where the cell is filled, nothing elsewhere
    pale: Option<String> }
/// `FFRRGGBB` (or `RRGGBB`) as a text's colour and as a fill.
fn argb(v: &str) -> Option<String> { let v = v.trim(); let h = if v.len() == 8 { &v[2..] } else { v }; (h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit())).then(|| format!("#{}", h.to_ascii_lowercase())) }
fn ink_of(v: &str) -> Option<String> { argb(v).and_then(|c| crate::paste::css_colour(&c)) }
fn fill_of(v: &str) -> Option<String> { argb(v).filter(|c| c != "#ffffff").map(|c| format!("{c}ff")) }
/// `D3:D14 F2` as ranges of (row, column) - first and last, from 0.
fn ranges(sqref: &str) -> Vec<(usize, usize, usize, usize)> {
    sqref.split_whitespace().filter_map(|r| { let (a, b) = r.split_once(':').unwrap_or((r, r)); let (a, b) = (cell_ref(&a.replace('$', ""))?, cell_ref(&b.replace('$', ""))?); Some((a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1))) }).collect()
}
fn within(rs: &[(usize, usize, usize, usize)], r: usize, c: usize) -> bool { rs.iter().any(|x| r >= x.0 && r <= x.2 && c >= x.1 && c <= x.3) }
/// The cell styles of a workbook (`cellXfs`: each one's font and fill) and the looks its rules lay on (`dxfs`).
fn looks(styles: &str) -> (Vec<Look>, Vec<Look>) {
    let (mut fonts, mut fills, mut xfs, mut dxfs): (Vec<Look>, Vec<Option<String>>, Vec<Look>, Vec<Look>) = (vec![], vec![], vec![], vec![]);
    let (mut part, mut in_dxf, mut in_font, mut solid) = ("", false, false, false); let (mut cur, mut fill) = (Look::default(), None::<String>);
    for t in tokens(styles) { match t {
        Tok::Open { name, attrs, empty } => match name.as_str() {
            "fonts" if !empty => part = "fonts", "fills" if !empty => part = "fills", "cellXfs" if !empty => part = "xfs", "dxfs" if !empty => part = "dxfs",
            "dxf" if part == "dxfs" => { cur = Look::default(); in_dxf = !empty; if empty { dxfs.push(Look::default()); } }
            "font" if part == "fonts" || in_dxf => { if !in_dxf { cur = Look::default(); } in_font = !empty; if empty && !in_dxf { fonts.push(Look::default()); } }
            "b" if in_font => cur.bold = attr(&attrs, "val").is_none_or(|v| v != "0" && v != "false"),
            "i" if in_font => cur.italic = attr(&attrs, "val").is_none_or(|v| v != "0" && v != "false"),
            "color" if in_font => if let Some(v) = attr(&attrs, "rgb") { match ink_of(v) { Some(c) => cur.ink = Some(c), None => cur.pale = argb(v).and_then(|c| crate::paste::pale_colour(&c)) } },
            "fill" if part == "fills" => { fill = None; solid = false; if empty { fills.push(None); } }
            "patternFill" => solid = attr(&attrs, "patternType").is_some_and(|p| p != "none") || in_dxf,
            // a cell's solid fill is its foreground colour; a rule's is written as the background
            "fgColor" if solid && !in_dxf => fill = attr(&attrs, "rgb").and_then(fill_of),
            "fgColor" if in_dxf => if cur.fill.is_none() { cur.fill = attr(&attrs, "rgb").and_then(fill_of); },
            "bgColor" if in_dxf => if let Some(c) = attr(&attrs, "rgb").and_then(fill_of) { cur.fill = Some(c); },
            "xf" if part == "xfs" => { let n = |k: &str| attr(&attrs, k).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
                let mut l = fonts.get(n("fontId")).cloned().unwrap_or_default(); l.fill = fills.get(n("fillId")).cloned().flatten(); xfs.push(l); }
            _ => {} },
        Tok::Close(n) => match n.as_str() {
            "fonts" | "fills" | "cellXfs" | "dxfs" => part = "",
            "font" => { in_font = false; if part == "fonts" && !in_dxf { fonts.push(std::mem::take(&mut cur)); } }
            "fill" if part == "fills" => fills.push(fill.take()),
            "dxf" => { in_dxf = false; dxfs.push(std::mem::take(&mut cur)); }
            _ => {} },
        Tok::Text(_) => {} } }
    (xfs, dxfs)
}

/// A part named from another part's folder (`../media/a.png` from `xl/drawings`), as the zip names it.
fn part_path(folder: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') { return abs.to_string() }
    let mut at: Vec<&str> = folder.split('/').filter(|x| !x.is_empty()).collect();
    for step in target.split('/') { match step { ".." => { at.pop(); } "." | "" => {} x => at.push(x) } }
    at.join("/")
}
/// A part's relationships (`<folder>/_rels/<name>.rels`): id -> the part it names.
fn rels_of(zip: &mut Zip, part: &str) -> HashMap<String, String> {
    let (folder, name) = part.rsplit_once('/').unwrap_or(("", part)); let mut out = HashMap::new();
    if let Some(x) = zip.text(&format!("{folder}/_rels/{name}.rels")) { for t in tokens(&x) { if let Tok::Open { name, attrs, .. } = t { if name == "Relationship" { if let (Some(id), Some(target)) = (attr(&attrs, "Id"), attr(&attrs, "Target")) { out.insert(id.to_string(), part_path(folder, target)); } } } } }
    out
}
/// A picture in a cell is shown no wider than this (px): it is a figure beside values, not the page's picture.
const CELL_PICTURE: f64 = 240.0;

/// Sheets as blocks: a table each (the first row its header), a heading before each when there are several.
fn sheets(all: Vec<Sheet>) -> Result<Clip, String> {
    let all: Vec<Sheet> = all.into_iter().filter(|s| !s.cells.is_empty() || !s.pictures.is_empty() || !s.loose.is_empty()).collect(); let many = all.len() > 1; let mut out: Clip = vec![];
    for s in all {
        if many { out.push(vec![block(Kind::Heading { level: 2 }, s.name.clone(), Spans::new())]); }
        let picture = |rec: String| vec![block(Kind::Media { descriptor: rec }, String::new(), Spans::new())];
        if !s.cells.is_empty() || !s.pictures.is_empty() {
            let at = s.cells.iter().map(|c| (c.0, c.1)).chain(s.pictures.iter().map(|c| (c.0, c.1)));
            let rows = at.clone().map(|c| c.0).max().unwrap_or(0) + 1; let cols = at.map(|c| c.1).max().unwrap_or(0) + 1;
            if rows.saturating_mul(cols) > 4_000_000 { return Err(format!("The sheet \u{201c}{}\u{201d} is too large to be a note ({rows} rows, {cols} columns).", s.name)) }
            let mut grid: Vec<Vec<Clip>> = vec![vec![vec![]; cols]; rows];
            let mut columns = vec![ColumnSpec::default(); cols]; for (c, w) in &s.widths { if let Some(col) = columns.get_mut(*c) { col.width = Some(*w); } }
            // a column is a choice column where a dropdown of the sheet covers it (row 644): half its cells under the
            // header or more. Its options are the dropdown's, in order, then any other value the column holds; an
            // option's colour is what a rule of the sheet gives its value, else its text's own, else the palette's next
            let mut chips: HashMap<usize, Vec<mn_doc::ChoiceOption>> = HashMap::new();
            if rows > 1 { for c in 0..cols {
                let Some((_, labels)) = s.lists.iter().map(|(at, o)| ((1..rows).filter(|r| within(at, *r, c)).count(), o)).filter(|(n, _)| *n * 2 >= rows - 1).max_by_key(|(n, _)| *n) else { continue };
                let mut labels = labels.clone(); for (r, cc, text) in &s.cells { if *cc == c && *r > 0 && !labels.iter().any(|l| l.eq_ignore_ascii_case(text.trim())) { labels.push(text.trim().to_string()); } }
                if labels.len() > 40 { continue }
                let own = |l: &str| s.cells.iter().find(|(r, cc, t)| *cc == c && *r > 0 && t.trim().eq_ignore_ascii_case(l)).and_then(|(r, cc, _)| s.looks.get(&(*r, *cc))).and_then(|k| k.ink.clone());
                let options: Vec<mn_doc::ChoiceOption> = labels.iter().enumerate().map(|(i, l)| mn_doc::ChoiceOption { id: BlockId::new().to_string(), label: l.clone(),
                    color: s.value_colours.get(&l.to_lowercase()).cloned().or_else(|| own(l)).unwrap_or_else(|| mn_edit::typed::PALETTE[i % mn_edit::typed::PALETTE.len()].to_string()) }).collect();
                columns[c].kind = mn_doc::ColumnKind::Choice { options: options.clone() }; chips.insert(c, options);
            } }
            let mut fills: Vec<Vec<String>> = vec![vec![String::new(); cols]; rows];
            for ((r, c), l) in &s.looks { if *r < rows && *c < cols { if let Some(f) = &l.fill { fills[*r][*c] = f.clone(); } } }
            for (r, c, text) in s.cells {
                // a chip carries its option's colour: the cell under it keeps only the fill that is its own
                if let Some(o) = chips.get(&c).filter(|_| r > 0).and_then(|o| o.iter().find(|o| o.label.eq_ignore_ascii_case(text.trim())).map(|x| (o, x.id.clone()))) { let (t, sp) = mn_edit::typed::chip(o.0, &o.1); grid[r][c].push(vec![block(Kind::Paragraph, t, sp)]); continue }
                let (own, ruled) = (s.looks.get(&(r, c)), s.ruled.get(&(r, c))); let mut sp = Spans::new(); let n = text.len();
                if own.is_some_and(|l| l.bold) || ruled.is_some_and(|l| l.bold) { sp.put(0, n, Mark::Bold); }
                if own.is_some_and(|l| l.italic) || ruled.is_some_and(|l| l.italic) { sp.put(0, n, Mark::Italic); }
                if let Some(f) = ruled.and_then(|l| l.fill.clone()) { fills[r][c] = f; }
                let pale = ruled.and_then(|l| l.pale.clone()).or(own.and_then(|l| l.pale.clone())).filter(|_| !fills[r][c].is_empty());
                // a cell that is a link is a link: its colour is the links' own
                match s.links.get(&(r, c)) { Some(url) => sp.put(0, n, Mark::Link(url.clone())),
                    None => if let Some(c) = ruled.and_then(|l| l.ink.clone()).or(own.and_then(|l| l.ink.clone())).or(pale) { sp.put(0, n, Mark::Color(c)); } }
                grid[r][c].push(vec![block(Kind::Paragraph, text, sp)]);
            }
            for (r, c, rec) in s.pictures { grid[r][c].push(picture(sized(rec, Some(CELL_PICTURE)))); }
            out.push(crate::paste::table_tree_with(grid.into_iter().enumerate().map(|(i, r)| (i == 0 && rows > 1, r)).collect(), columns, &fills));
        }
        for rec in s.loose { out.push(picture(rec)); }
    }
    Ok(out)
}

/// `BC12` as (row, column), from 0.
fn cell_ref(r: &str) -> Option<(usize, usize)> {
    let letters = r.bytes().take_while(|b| b.is_ascii_alphabetic()).count(); if letters == 0 || letters > 3 { return None }
    let col = r[..letters].bytes().fold(0usize, |a, b| a * 26 + (b.to_ascii_uppercase() - b'A') as usize + 1); let row: usize = r[letters..].parse().ok()?;
    Some((row.checked_sub(1)?, col - 1))
}
/// A day count from 1970-01-01 as a date (the civil calendar).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468; let era = z.div_euclid(146_097); let doe = z.rem_euclid(146_097); let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153; let d = (doy - (153 * mp + 2) / 5 + 1) as u32; let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}
/// Excel's number for a moment, written as a date, a time, or both.
fn serial(v: f64, from_1904: bool) -> String {
    let secs = (v * 86_400.0).round() as i64; let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let time = if rest % 60 == 0 { format!("{:02}:{:02}", rest / 3600, rest / 60 % 60) } else { format!("{:02}:{:02}:{:02}", rest / 3600, rest / 60 % 60, rest % 60) };
    if days == 0 && !from_1904 { return time }
    let (y, m, d) = civil(days - 25_569 + if from_1904 { 1462 } else { 0 });
    if rest == 0 { format!("{y:04}-{m:02}-{d:02}") } else { format!("{y:04}-{m:02}-{d:02} {time}") }
}
/// A number format that shows a date or a time (Excel's built-in ones by their number, the others by their letters).
fn dated(id: u32, code: Option<&str>) -> bool {
    if matches!(id, 14..=22 | 27..=36 | 45..=47 | 50..=58) { return true }
    let Some(code) = code else { return false }; let (mut quoted, mut bracket) = (false, false);
    code.chars().any(|c| { match c { '"' => quoted = !quoted, '[' => bracket = true, ']' => bracket = false, _ => {} } !quoted && !bracket && matches!(c.to_ascii_lowercase(), 'y' | 'd' | 'h' | 's' | 'm') })
}
/// A number as Excel stored it, without the noise of its binary form (`0.30000000000000004`).
fn number(v: &str) -> String {
    if let Some(whole) = v.strip_suffix(".0").filter(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit() || b == b'-')) { return whole.to_string() }
    if v.len() < 16 || !v.contains('.') { return v.to_string() }
    match v.parse::<f64>() { Ok(f) => { let s = format!("{:.10}", f); s.trim_end_matches('0').trim_end_matches('.').to_string() } Err(_) => v.to_string() }
}

pub fn xlsx(path: &Path, places: &Places) -> Result<(Clip, usize), String> {
    let mut zip = Zip::open(path)?;
    let book = zip.text("xl/workbook.xml").ok_or("The file has no workbook in it.")?;
    let mut rels: HashMap<String, String> = HashMap::new();
    if let Some(x) = zip.text("xl/_rels/workbook.xml.rels") { for t in tokens(&x) { if let Tok::Open { name, attrs, .. } = t { if name == "Relationship" { if let (Some(id), Some(target)) = (attr(&attrs, "Id"), attr(&attrs, "Target")) { rels.insert(id.to_string(), target.to_string()); } } } } }
    // the texts cells share: each `si`'s text runs, without the phonetic guides
    let mut shared: Vec<String> = vec![];
    if let Some(x) = zip.text("xl/sharedStrings.xml") { let (mut cur, mut in_t, mut guide) = (None::<String>, false, 0usize);
        for t in tokens(&x) { match t {
            Tok::Open { name, empty, .. } => match name.as_str() { "si" => { if empty { shared.push(String::new()) } else { cur = Some(String::new()) } } "rPh" if !empty => guide += 1, "t" if !empty => in_t = true, _ => {} },
            Tok::Close(n) => match n.as_str() { "si" => shared.push(cur.take().unwrap_or_default()), "rPh" => guide = guide.saturating_sub(1), "t" => in_t = false, _ => {} },
            Tok::Text(x) => if in_t && guide == 0 { if let Some(c) = cur.as_mut() { c.push_str(&x); } },
        } } }
    // which cell styles show dates
    let mut date_style: Vec<bool> = vec![];
    if let Some(x) = zip.text("xl/styles.xml") { let mut codes: HashMap<u32, String> = HashMap::new(); let mut in_xfs = false;
        for t in tokens(&x) { match t {
            Tok::Open { name, attrs, empty } => match name.as_str() {
                "numFmt" => if let (Some(id), Some(code)) = (attr(&attrs, "numFmtId").and_then(|v| v.parse().ok()), attr(&attrs, "formatCode")) { codes.insert(id, code.to_string()); },
                "cellXfs" => in_xfs = !empty,
                "xf" if in_xfs => { let id = attr(&attrs, "numFmtId").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0); date_style.push(dated(id, codes.get(&id).map(|s| s.as_str()))); }
                _ => {} },
            Tok::Close(n) if n == "cellXfs" => in_xfs = false, _ => {} } } }
    let (xfs, dxfs) = zip.text("xl/styles.xml").map(|x| looks(&x)).unwrap_or_default();
    let from_1904 = book.contains("date1904=\"1\"") || book.contains("date1904=\"true\"");
    // pictures placed IN cells (Excel's "place in cell"): a cell's `vm` number leads, through the value metadata and
    // the rich values, to a relationship of the rich values' part
    let mut in_cell: Vec<Option<String>> = vec![];
    if let (Some(meta), Some(values), Some(rel)) = (zip.text("xl/metadata.xml"), zip.text("xl/richData/rdrichvalue.xml"), zip.text("xl/richData/richValueRel.xml")) {
        let rels = rels_of(&mut zip, "xl/richData/richValueRel.xml");
        let parts: Vec<Option<String>> = tokens(&rel).iter().filter_map(|t| match t { Tok::Open { name, attrs, .. } if name == "rel" => Some(attr(attrs, "r:id").and_then(|id| rels.get(id)).cloned()), _ => None }).collect();
        // each rich value's first number is its picture's place in that list
        let (mut firsts, mut want, mut in_v): (Vec<Option<usize>>, bool, bool) = (vec![], false, false);
        for t in tokens(&values) { match t { Tok::Open { name, empty, .. } => { if name == "rv" { firsts.push(None); want = true; } else if name == "v" && !empty { in_v = true; } } Tok::Text(x) => if in_v && want { if let Some(l) = firsts.last_mut() { *l = x.trim().parse().ok(); } want = false; }, Tok::Close(n) => if n == "v" { in_v = false; }, } }
        let mut in_value = false;
        for t in tokens(&meta) { match t { Tok::Open { name, attrs, empty } => { if name == "valueMetadata" { in_value = !empty; } else if name == "rc" && in_value { in_cell.push(attr(&attrs, "v").and_then(|v| v.parse::<usize>().ok()).and_then(|v| firsts.get(v).copied().flatten()).and_then(|i| parts.get(i).cloned().flatten())); } } Tok::Close(n) => if n == "valueMetadata" { in_value = false; }, _ => {} } }
    }
    let mut lost = 0usize; let mut kept: HashMap<String, Option<String>> = HashMap::new();
    let mut keep = |zip: &mut Zip, part: &str, lost: &mut usize| -> Option<String> {
        let rec = kept.entry(part.to_string()).or_insert_with(|| zip.bytes(part).and_then(|b| crate::media::kept(places, &b, part.rsplit('/').next().unwrap_or("picture")).ok())).clone();
        if rec.is_none() { *lost += 1; } rec };
    let mut all = vec![];
    for t in tokens(&book) {
        let Tok::Open { name, attrs, .. } = t else { continue }; if name != "sheet" { continue }
        let Some(target) = attr(&attrs, "r:id").and_then(|id| rels.get(id)) else { continue };
        let part = if let Some(abs) = target.strip_prefix('/') { abs.to_string() } else { format!("xl/{target}") };
        let Some(x) = zip.text(&part) else { continue };
        let mut sheet = Sheet { name: attr(&attrs, "name").unwrap_or("Sheet").to_string(), ..Default::default() };
        let (mut drawings, mut wanted): (Vec<String>, Vec<(usize, usize, String)>) = (vec![], vec![]); let sheet_rels = rels_of(&mut zip, &part);
        // the sheet's relationships that lead outside the file: its links to the web
        let mut outside: HashMap<String, String> = HashMap::new();
        { let (folder, name) = part.rsplit_once('/').unwrap_or(("", part.as_str())); if let Some(x) = zip.text(&format!("{folder}/_rels/{name}.rels")) { for t in tokens(&x) { if let Tok::Open { name, attrs, .. } = t { if name == "Relationship" && attr(&attrs, "TargetMode") == Some("External") {
            if let (Some(id), Some(url)) = (attr(&attrs, "Id"), attr(&attrs, "Target").filter(|u| u.starts_with("http://") || u.starts_with("https://"))) { outside.insert(id.to_string(), url.to_string()); } } } } } }
        let (mut row, mut col) = (0usize, 0usize); let (mut kind, mut style, mut at) = (String::new(), None::<usize>, None::<(usize, usize)>); let (mut in_v, mut in_is, mut text) = (false, false, String::new());
        // a dropdown's cells and, once its formula is read, its options; a rule's cells, the look it lays on, its value
        let (mut in_f, mut ftext) = (false, String::new()); let (mut list_at, mut rule_at, mut rule_look) = (None::<Vec<(usize, usize, usize, usize)>>, vec![], None::<Look>);
        let mut rules: Vec<(Vec<(usize, usize, usize, usize)>, String, Look)> = vec![]; let mut merged: Vec<(usize, usize, usize, usize)> = vec![];
        for t in tokens(&x) { match t {
            Tok::Open { name, attrs, empty } => match name.as_str() {
                "row" => { row = attr(&attrs, "r").and_then(|v| v.parse::<usize>().ok()).map(|r| r.saturating_sub(1)).unwrap_or(if sheet.cells.is_empty() && at.is_none() { 0 } else { row + 1 }); col = 0; }
                "c" => { let here = attr(&attrs, "r").and_then(cell_ref).unwrap_or((row, col)); col = here.1 + 1; row = here.0;
                    // a picture in the cell: its value is only the error Excel shows where pictures are not known
                    let pic = attr(&attrs, "vm").and_then(|v| v.parse::<usize>().ok()).and_then(|v| in_cell.get(v.wrapping_sub(1)).cloned().flatten());
                    if let Some(l) = attr(&attrs, "s").and_then(|v| v.parse::<usize>().ok()).and_then(|i| xfs.get(i)).filter(|l| **l != Look::default()) { sheet.looks.insert(here, l.clone()); }
                    if let Some(p) = pic { wanted.push((here.0, here.1, p)); at = None; in_v = false; in_is = false; }
                    else if !empty { at = Some(here); kind = attr(&attrs, "t").unwrap_or("n").to_string(); style = attr(&attrs, "s").and_then(|v| v.parse().ok()); text.clear(); } }
                "drawing" => if let Some(d) = attr(&attrs, "r:id").and_then(|id| sheet_rels.get(id)) { drawings.push(d.clone()); },
                // a column's width, in the widths of a digit: about seven px each and five of padding
                "col" => if let (Some(a), Some(b), Some(w)) = (attr(&attrs, "min").and_then(|v| v.parse::<usize>().ok()), attr(&attrs, "max").and_then(|v| v.parse::<usize>().ok()), attr(&attrs, "width").and_then(|v| v.parse::<f64>().ok())) {
                    for c in a.max(1)..=b.min(a.max(1) + 255) { sheet.widths.insert(c - 1, ((w * 7.0 + 5.0).round() as u32).clamp(48, 640)); } },
                "mergeCell" => if let Some(m) = attr(&attrs, "ref").map(ranges).and_then(|r| r.first().copied()) { merged.push(m); },
                "hyperlink" => if let (Some(at), Some(url)) = (attr(&attrs, "ref").and_then(|r| cell_ref(r.split(':').next().unwrap_or(r))), attr(&attrs, "r:id").and_then(|id| outside.get(id))) { sheet.links.insert(at, url.clone()); },
                "dataValidation" => list_at = (attr(&attrs, "type") == Some("list")).then(|| attr(&attrs, "sqref").map(ranges).unwrap_or_default()),
                "formula1" if list_at.is_some() && !empty => { in_f = true; ftext.clear(); }
                "conditionalFormatting" => rule_at = attr(&attrs, "sqref").map(ranges).unwrap_or_default(),
                "cfRule" => rule_look = (attr(&attrs, "type") == Some("cellIs") && attr(&attrs, "operator") == Some("equal")).then(|| attr(&attrs, "dxfId").and_then(|v| v.parse::<usize>().ok()).and_then(|i| dxfs.get(i)).cloned()).flatten(),
                "formula" if rule_look.is_some() && !empty => { in_f = true; ftext.clear(); }
                "v" if at.is_some() && !empty => in_v = true, "is" if at.is_some() && !empty => in_is = true, _ => {} },
            Tok::Text(x) => if in_v || in_is { text.push_str(&x) } else if in_f { ftext.push_str(&x) },
            Tok::Close(n) => match n.as_str() { "v" => in_v = false, "is" => in_is = false,
                // a dropdown's options written into the rule itself ("a,b,c"); one that names cells is left unread
                "formula1" => { in_f = false; if let Some(at) = list_at.take() { let f = ftext.trim(); if let Some(inner) = f.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
                    let options: Vec<String> = inner.split(',').map(|o| o.trim().replace("\"\"", "\"")).filter(|o| !o.is_empty()).collect(); if !options.is_empty() && !at.is_empty() { sheet.lists.push((at, options)); } } } }
                "dataValidation" => list_at = None,
                // a rule "this value, this look"
                "formula" => { in_f = false; if let Some(l) = rule_look.take() { let f = ftext.trim(); let v = f.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(f).replace("\"\"", "\""); if !v.is_empty() { rules.push((rule_at.clone(), v, l)); } } }
                "cfRule" => rule_look = None,
                "c" => if let Some(here) = at.take() { let raw = std::mem::take(&mut text);
                    let shown = match kind.as_str() { "s" => raw.trim().parse::<usize>().ok().and_then(|i| shared.get(i).cloned()).unwrap_or_default(), "b" => if raw.trim() == "1" { "TRUE".into() } else { "FALSE".into() }, "str" | "inlineStr" | "e" => raw,
                        _ => match (style.and_then(|s| date_style.get(s).copied()).unwrap_or(false), raw.trim().parse::<f64>()) { (true, Ok(v)) if v >= 0.0 => serial(v, from_1904), _ => number(raw.trim()) } };
                    if !shown.trim().is_empty() && here.0 < 1_048_576 && here.1 < 16_384 { sheet.cells.push((here.0, here.1, shown.trim_end().to_string())); } },
                _ => {} },
        } }
        // merged cells: the value stays in the first; the places it covers take its fill (a table here has no merged cells)
        for (r0, c0, r1, c1) in merged { let Some(f) = sheet.looks.get(&(r0, c0)).and_then(|l| l.fill.clone()) else { continue };
            for r in r0..=r1.min(r0 + 4095) { for c in c0..=c1.min(c0 + 255) { if (r, c) != (r0, c0) { sheet.looks.entry((r, c)).or_default().fill = Some(f.clone()); } } } }
        // the rules, laid on the cells that hold their values (the first rule that fits a cell, as the sheet has it)
        for (r, c, text) in &sheet.cells { if let Some((_, _, l)) = rules.iter().find(|(at, v, _)| within(at, *r, *c) && v.eq_ignore_ascii_case(text.trim())) { sheet.ruled.insert((*r, *c), l.clone()); } }
        for (_, v, l) in &rules { if let Some(c) = l.ink.clone().or(l.fill.as_ref().map(|f| f[..7].to_string())) { sheet.value_colours.entry(v.to_lowercase()).or_insert(c); } }
        for (r, c, p) in wanted { if let Some(rec) = keep(&mut zip, &p, &mut lost) { sheet.pictures.push((r, c, rec)); } }
        // pictures laid over the sheet: each belongs to the cell its top left corner is in
        for d in drawings { let Some(x) = zip.text(&d) else { continue }; let rels = rels_of(&mut zip, &d);
            let (mut from, mut which, mut cell): (bool, u8, (Option<usize>, Option<usize>)) = (false, 0, (None, None));
            for t in tokens(&x) { match t {
                Tok::Open { name, attrs, empty } => match name.as_str() {
                    "xdr:twoCellAnchor" | "xdr:oneCellAnchor" | "xdr:absoluteAnchor" => cell = (None, None),
                    "xdr:from" => from = !empty, "xdr:col" if from => which = 1, "xdr:row" if from => which = 2,
                    "a:blip" => if let Some(p) = attr(&attrs, "r:embed").and_then(|id| rels.get(id)).cloned() { if let Some(rec) = keep(&mut zip, &p, &mut lost) { match cell { (Some(r), Some(c)) if r < 1_048_576 && c < 16_384 => sheet.pictures.push((r, c, rec)), _ => sheet.loose.push(rec) } } },
                    _ => {} },
                Tok::Text(v) => { match which { 1 => cell.1 = v.trim().parse().ok(), 2 => cell.0 = v.trim().parse().ok(), _ => {} } which = 0; }
                Tok::Close(n) => { if n == "xdr:from" { from = false; } which = 0; }
            } } }
        all.push(sheet);
    }
    sheets(all).map(|c| (c, lost))
}

// ── OpenDocument

#[derive(Clone, Default)]
struct Style { marks: Vec<Mark>, parent: String, code: bool, quote: bool }

struct Odf<'a> { t: &'a [Tok], i: usize, styles: HashMap<String, Style>, ordered: HashMap<String, bool>, zip: &'a mut Zip, places: &'a Places, lost: usize, lists: Vec<bool> }

/// The styles a document's content names: what each turns on, and which list styles count.
fn odf_styles(toks: &[Tok], styles: &mut HashMap<String, Style>, ordered: &mut HashMap<String, bool>) {
    let (mut cur, mut list): (Option<(String, Style)>, Option<String>) = (None, None);
    for t in toks { match t {
        Tok::Open { name, attrs, empty } => match name.as_str() {
            "style:style" => { let n = attr(attrs, "style:name").unwrap_or("").to_string(); let parent = attr(attrs, "style:parent-style-name").unwrap_or("").to_string();
                let s = Style { code: n.starts_with("Preformatted") || parent.starts_with("Preformatted") || n.starts_with("Source_20_Text"), quote: n.starts_with("Quotations") || parent.starts_with("Quotations"), parent, ..Default::default() };
                if *empty { styles.insert(n, s); } else { cur = Some((n, s)); } }
            "style:text-properties" => if let Some((_, s)) = cur.as_mut() {
                if attr(attrs, "fo:font-weight").is_some_and(|v| v == "bold" || v.parse::<u32>().is_ok_and(|n| n >= 600)) { s.marks.push(Mark::Bold); }
                if attr(attrs, "fo:font-style").is_some_and(|v| v == "italic" || v == "oblique") { s.marks.push(Mark::Italic); }
                if attr(attrs, "style:text-underline-style").is_some_and(|v| v != "none") { s.marks.push(Mark::Underline); }
                if attr(attrs, "style:text-line-through-style").is_some_and(|v| v != "none") { s.marks.push(Mark::Strike); }
                if let Some(c) = attr(attrs, "fo:color").and_then(crate::paste::css_colour) { s.marks.push(Mark::Color(c)); }
                if let Some(c) = attr(attrs, "fo:background-color").and_then(crate::paste::css_colour) { s.marks.push(Mark::Highlight(c)); }
                if attr(attrs, "style:font-name").is_some_and(|f| { let f = f.to_ascii_lowercase(); f.contains("mono") || f.starts_with("courier") }) { s.marks.push(Mark::Code); } },
            "text:list-style" => list = attr(attrs, "style:name").map(|s| s.to_string()),
            "text:list-level-style-number" | "text:list-level-style-bullet" => if let (Some(l), Some("1")) = (&list, attr(attrs, "text:level")) { ordered.insert(l.clone(), name.ends_with("number")); },
            _ => {} },
        Tok::Close(n) => match n.as_str() { "style:style" => if let Some((n, s)) = cur.take() { styles.insert(n, s); }, "text:list-style" => list = None, _ => {} },
        _ => {}
    } }
}

impl Odf<'_> {
    fn style(&self, name: Option<&str>) -> Style {
        let Some(mut s) = name.and_then(|n| self.styles.get(n)).cloned() else { return Style::default() };
        // what its parent turns on, one step up (automatic styles sit on named ones)
        if let Some(p) = self.styles.get(&s.parent) { for m in &p.marks { if !s.marks.iter().any(|x| x.kind() == m.kind()) { s.marks.push(m.clone()); } } s.code |= p.code; s.quote |= p.quote; }
        s
    }
    /// A paragraph or a heading, from after its opening tag (`name`) to its close: its text, marks and pictures.
    fn paragraph(&mut self, name: &str) -> (String, Spans, Vec<String>) {
        let (mut text, mut spans, mut pictures) = (String::new(), Spans::new(), vec![]); let (mut depth, mut skip) = (0usize, 0usize); let mut on: Vec<(String, Vec<Mark>)> = vec![];
        while self.i < self.t.len() {
            let tok = &self.t[self.i]; self.i += 1;
            match tok {
                Tok::Close(n) => { if n == name && skip == 0 { if depth == 0 { break } depth -= 1; } else if n == "text:note" || n == "draw:text-box" || n == "office:annotation" { skip = skip.saturating_sub(1); } else if let Some(k) = on.iter().rposition(|x| &x.0 == n) { on.truncate(k); } }
                Tok::Text(x) => if skip == 0 { let at = text.len(); text.push_str(x); let mut seen: Vec<MarkKind> = vec![]; let linked = on.iter().any(|x| x.1.iter().any(|m| m.kind() == MarkKind::Link)); for m in on.iter().rev().flat_map(|x| x.1.iter()) { if linked && matches!(m.kind(), MarkKind::Color | MarkKind::Underline) { continue } if !seen.contains(&m.kind()) { seen.push(m.kind()); spans.put(at, text.len(), m.clone()); } } },
                Tok::Open { name: n, attrs, empty } => {
                    if matches!(n.as_str(), "text:note" | "draw:text-box" | "office:annotation") { if !empty { skip += 1; } continue } if skip > 0 { continue }
                    match n.as_str() {
                        x if x == name => { if !empty { depth += 1; } }
                        "text:span" if !empty => { let s = self.style(attr(attrs, "text:style-name")); on.push((n.clone(), s.marks)); }
                        "text:a" if !empty => on.push((n.clone(), attr(attrs, "xlink:href").filter(|h| !h.is_empty() && !h.starts_with('#')).map(|h| vec![Mark::Link(h.to_string())]).unwrap_or_default())),
                        "text:s" => { let c = attr(attrs, "text:c").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(200); text.push_str(&" ".repeat(c)); }
                        "text:tab" => text.push(' '), "text:line-break" => text.push('\n'),
                        "draw:image" => if let Some(href) = attr(attrs, "xlink:href").filter(|h| !h.contains("://")) { let name = href.rsplit('/').next().unwrap_or("picture").to_string();
                            match self.zip.bytes(href.trim_start_matches("./")).ok_or(String::new()).and_then(|b| crate::media::kept(self.places, &b, &name)) { Ok(rec) => pictures.push(rec), Err(_) => self.lost += 1 } },
                        _ => {}
                    }
                }
            }
        }
        (text, spans, pictures)
    }
    fn blocks(&mut self, until: &str) -> Clip {
        let mut out: Clip = vec![]; let mut inherited: Vec<Option<bool>> = vec![];
        while self.i < self.t.len() {
            let tok = &self.t[self.i]; self.i += 1;
            match tok {
                Tok::Close(n) if n == until => break,
                Tok::Close(n) if n == "text:list" => { self.lists.pop(); inherited.pop(); }
                Tok::Open { name, attrs, empty: false } => match name.as_str() {
                    "text:list" => { let own = attr(attrs, "text:style-name").and_then(|s| self.ordered.get(s).copied()); let kind = own.or(inherited.last().copied().flatten()); inherited.push(kind); self.lists.push(kind.unwrap_or(false)); }
                    "text:p" | "text:h" => {
                        let st = self.style(attr(attrs, "text:style-name")); let level = attr(attrs, "text:outline-level").and_then(|v| v.parse::<u8>().ok()).unwrap_or(1).clamp(1, 6);
                        let (mut text, mut spans, pictures) = self.paragraph(name);
                        let keep = text.trim_end().len(); if keep < text.len() { spans.edit(keep, text.len() - keep, 0); text.truncate(keep); }
                        if !text.trim().is_empty() {
                            let kind = if name == "text:h" { Kind::Heading { level } } else if st.code { Kind::Code { lang: String::new() } } else if let Some(ordered) = self.lists.last() { let depth = (self.lists.len() - 1).min(8) as u8; if *ordered { Kind::Numbered { depth } } else { Kind::Bullet { depth } } } else if st.quote { Kind::Quote } else { Kind::Paragraph };
                            match kind { Kind::Code { .. } => spans = Spans::new(), Kind::Heading { .. } => {} _ => { let len = text.len(); for m in st.marks { if !spans.as_slice().iter().any(|s| s.mark.kind() == m.kind()) { spans.put(0, len, m); } } } }
                            if !matches!(kind, Kind::Code { .. }) { let lead = text.len() - text.trim_start().len(); if lead > 0 { spans.edit(0, lead, 0); text.drain(..lead); } }
                            out.push(vec![block(kind, text, spans)]);
                        }
                        for rec in pictures { out.push(vec![block(Kind::Media { descriptor: rec }, String::new(), Spans::new())]); }
                    }
                    "table:table" => { let t = self.table(); out.extend(t); }
                    _ => {}
                },
                _ => {}
            }
        }
        out
    }
    fn table(&mut self) -> Clip {
        let mut rows: Vec<(bool, Vec<Clip>)> = vec![]; let mut head = 0usize;
        while self.i < self.t.len() {
            let tok = &self.t[self.i]; self.i += 1;
            match tok {
                Tok::Close(n) if n == "table:table" => break,
                Tok::Close(n) if n == "table:table-header-rows" => head = head.saturating_sub(1),
                Tok::Open { name, attrs, empty } => match name.as_str() {
                    "table:table-header-rows" if !empty => head += 1,
                    "table:table-row" if !empty => rows.push((head > 0, vec![])),
                    "table:table-cell" | "table:covered-table-cell" if !rows.is_empty() => {
                        let saved = std::mem::take(&mut self.lists);
                        let inner = if *empty { vec![] } else { self.blocks(name) }; self.lists = saved;
                        let mut cell: Clip = vec![]; for tree in inner { if tree.len() == 1 { cell.push(tree); } else { for b in tree.into_iter().filter(|b| b.kind.is_text() && !b.text.is_empty()) { cell.push(vec![block(Kind::Paragraph, b.text, b.spans)]); } } }
                        let row = rows.last_mut().unwrap(); row.1.push(cell);
                        for _ in 1..attr(attrs, "table:number-columns-repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(64) { row.1.push(vec![]); }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        let cols = rows.iter().map(|r| r.1.len()).max().unwrap_or(0);
        if cols < 2 { return rows.into_iter().flat_map(|r| r.1).flatten().collect() }
        vec![crate::paste::table_tree(rows, vec![ColumnSpec::default(); cols])]
    }
}

pub fn odt(path: &Path, places: &Places) -> Result<(Clip, usize), String> {
    let mut zip = Zip::open(path)?;
    let content = zip.text("content.xml").ok_or("The file has no OpenDocument content in it.")?;
    let (mut styles, mut ordered) = (HashMap::new(), HashMap::new());
    if let Some(x) = zip.text("styles.xml") { odf_styles(&tokens(&x), &mut styles, &mut ordered); }
    let toks = tokens(&content); odf_styles(&toks, &mut styles, &mut ordered);
    let start = toks.iter().position(|t| matches!(t, Tok::Open { name, .. } if name == "office:text")).map(|i| i + 1).ok_or("The file is not a text document.")?;
    let mut d = Odf { t: &toks, i: start, styles, ordered, zip: &mut zip, places, lost: 0, lists: vec![] };
    let clip = d.blocks("office:text");
    Ok((join_code(clip), d.lost))
}

pub fn ods(path: &Path, places: &Places) -> Result<(Clip, usize), String> {
    let mut zip = Zip::open(path)?;
    let content = zip.text("content.xml").ok_or("The file has no OpenDocument content in it.")?;
    let toks = tokens(&content); let mut all: Vec<Sheet> = vec![];
    let (mut row, mut col, mut row_rep, mut col_rep) = (0usize, 0usize, 1usize, 1usize); let (mut in_cell, mut skip, mut text, mut paras) = (false, 0usize, String::new(), 0usize);
    let mut row_cells: Vec<(usize, String)> = vec![]; let mut lost = 0usize; let mut cell_pics: Vec<String> = vec![];
    for t in &toks { match t {
        Tok::Open { name, attrs, empty } => { let rep = |k: &str| attr(attrs, k).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1);
            match name.as_str() {
                "table:table" => { all.push(Sheet { name: attr(attrs, "table:name").unwrap_or("Sheet").to_string(), ..Default::default() }); row = 0; }
                // a picture: in the cell it stands in, or over the sheet (then it follows the table)
                "draw:image" => if let Some(href) = attr(attrs, "xlink:href").filter(|h| !h.contains("://")) { let name = href.rsplit('/').next().unwrap_or("picture");
                    match zip.bytes(href.trim_start_matches("./")).ok_or(String::new()).and_then(|b| crate::media::kept(places, &b, name)) { Ok(rec) => { if in_cell { cell_pics.push(rec) } else if let Some(s) = all.last_mut() { s.loose.push(rec) } } Err(_) => lost += 1 } },
                "table:table-row" => { row_rep = rep("table:number-rows-repeated"); col = 0; row_cells.clear(); if *empty { row += row_rep; } }
                "table:table-cell" | "table:covered-table-cell" => { col_rep = rep("table:number-columns-repeated"); if *empty { col += col_rep; } else { in_cell = true; text.clear(); paras = 0; } }
                "office:annotation" if !empty => skip += 1,
                "text:p" if in_cell && skip == 0 => { if paras > 0 { text.push('\n'); } paras += 1; }
                "text:s" if in_cell && skip == 0 => { let c = attr(attrs, "text:c").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(200); text.push_str(&" ".repeat(c)); }
                "text:tab" if in_cell && skip == 0 => text.push('\t'), "text:line-break" if in_cell && skip == 0 => text.push('\n'),
                _ => {} } }
        Tok::Text(x) => if in_cell && skip == 0 && paras > 0 { text.push_str(x) },
        Tok::Close(n) => match n.as_str() {
            "office:annotation" => skip = skip.saturating_sub(1),
            "table:table-cell" | "table:covered-table-cell" => { in_cell = false; let shown = text.trim_end().to_string();
                // a value repeated across cells is written out (within reason); empty ones only move the place on
                if !shown.trim().is_empty() { for k in 0..col_rep.min(256) { row_cells.push((col + k, shown.clone())); } }
                if let Some(s) = all.last_mut() { for rec in cell_pics.drain(..) { s.pictures.push((row, col, rec)); } } col += col_rep; }
            "table:table-row" => { if let Some(s) = all.last_mut() { if !row_cells.is_empty() { for k in 0..row_rep.min(1000) { for (c, x) in &row_cells { if *c < 16_384 { s.cells.push((row + k, *c, x.clone())); } } } } } row += row_rep; row_cells.clear(); }
            _ => {} },
    } }
    sheets(all).map(|c| (c, lost))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn zip_of(path: &Path, parts: &[(&str, &[u8])]) { let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap()); for (n, b) in parts { z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap(); z.write_all(b).unwrap(); } z.finish().unwrap(); }
    fn kinds(c: &Clip) -> Vec<(Kind, &str)> { c.iter().map(|t| (t[0].kind.clone(), t[0].text.as_str())).collect() }
    fn dir(name: &str) -> std::path::PathBuf { let d = std::env::temp_dir().join(format!("mn-office-{name}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(d.join("staged")).unwrap(); d }

    #[test]
    fn a_word_document_becomes_blocks_with_its_formatting_lists_table_and_picture() {
        let d = dir("docx"); let places = Places::at(Some(d.clone())).staged_in(d.join("staged"));
        let png = min_image::write::png_rgba8_bytes(&[200u8; 4 * 40 * 20], 40, 20).unwrap();
        let p = |ppr: &str, runs: &str| format!("<w:p><w:pPr>{ppr}</w:pPr>{runs}</w:p>"); let r = |rpr: &str, t: &str| format!("<w:r><w:rPr>{rpr}</w:rPr><w:t xml:space=\"preserve\">{t}</w:t></w:r>");
        let body = [p("<w:pStyle w:val=\"NoteName\"/>", &r("", "the header")), p("<w:pStyle w:val=\"Heading2\"/><w:rPr><w:i/></w:rPr>", &r("<w:b/>", "Plan &amp; more")),
            p("", &format!("{}{}<w:hyperlink r:id=\"rL\">{}</w:hyperlink>{}", r("", "Some "), r("<w:b/><w:i w:val=\"0\"/><w:color w:val=\"C81E1E\"/>", "bold red"), r("<w:u w:val=\"single\"/><w:color w:val=\"0563C1\"/><w:strike/>", " link"), r("<w:highlight w:val=\"yellow\"/><w:color w:val=\"333333\"/>", " marked"))),
            p("<w:numPr><w:ilvl w:val=\"1\"/><w:numId w:val=\"1\"/></w:numPr>", &r("", "a bullet")), p("<w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"3\"/></w:numPr>", &r("", "a number")),
            p("<w:pStyle w:val=\"ListParagraph\"/><w:ind w:left=\"720\" w:hanging=\"360\"/>", &format!("{}{}", r("", "\u{2611}\t"), r("", "done"))),
            p("<w:pStyle w:val=\"Quote\"/>", &format!("{}<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText> HYPERLINK \"https://example.org/f\" </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>{}<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>", r("", "said "), r("", "here"))), p("", &r("", "\t\u{2022}\ttext bullet")), p("<w:pStyle w:val=\"CodeLang\"/>", &r("", "rust")), p("<w:pStyle w:val=\"Code\"/>", "<w:r><w:t>fn a() {}</w:t><w:br/><w:t>  b</w:t></w:r>"), p("", &r("<w:rFonts w:ascii=\"Courier New\"/>", "more code")),
            "<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\"/></w:pBdr></w:pPr></w:p>".to_string(),
            "<w:tbl><w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:tcPr><w:gridSpan w:val=\"2\"/></w:tcPr><w:p><w:r><w:t>Wide</w:t></w:r></w:p></w:tc><w:tc><w:p><w:pPr><w:jc w:val=\"right\"/></w:pPr><w:r><w:t>N</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:r><w:t>hidden</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>".to_string(),
            "<w:p><w:r><w:drawing><wp:inline><wp:extent cx=\"190500\" cy=\"95250\"/><a:graphic><a:blip r:embed=\"rP\"/></a:graphic></wp:inline></w:drawing></w:r><mc:AlternateContent><mc:Fallback><w:r><w:t>not this</w:t></w:r></mc:Fallback></mc:AlternateContent></w:p>".to_string()].concat();
        zip_of(&d.join("a.docx"), &[("word/document.xml", format!("<?xml version=\"1.0\"?><w:document><w:body>{body}<w:sectPr/></w:body></w:document>").as_bytes()),
            ("word/_rels/document.xml.rels", b"<Relationships><Relationship Id=\"rL\" Target=\"https://example.com\" TargetMode=\"External\"/><Relationship Id=\"rP\" Target=\"media/image1.png\"/></Relationships>"),
            ("word/numbering.xml", b"<w:numbering><w:abstractNum w:abstractNumId=\"0\"><w:lvl w:ilvl=\"0\"><w:numFmt w:val=\"bullet\"/></w:lvl><w:lvl w:ilvl=\"1\"><w:numFmt w:val=\"decimal\"/></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId=\"1\"><w:lvl w:ilvl=\"0\"><w:numFmt w:val=\"decimal\"/></w:lvl></w:abstractNum><w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num><w:num w:numId=\"3\"><w:abstractNumId w:val=\"1\"/></w:num></w:numbering>"),
            ("word/media/image1.png", &png)]);
        let (c, lost) = docx(&d.join("a.docx"), &places).unwrap(); assert_eq!(lost, 0);
        assert_eq!(kinds(&c)[..9], [(Kind::Heading { level: 2 }, "Plan & more"), (Kind::Paragraph, "Some bold red link marked"), (Kind::Bullet { depth: 1 }, "a bullet"), (Kind::Numbered { depth: 0 }, "a number"), (Kind::Task { depth: 1, state: 2 }, "done"), (Kind::Quote, "said here"), (Kind::Bullet { depth: 1 }, "text bullet"),
            (Kind::Code { lang: "rust".into() }, "fn a() {}\n  b\nmore code"), (Kind::Divider, "")]);
        assert!(c[5][0].spans.covers(5, 9, &Mark::Link("https://example.org/f".into())) && !c[5][0].spans.covers(0, 5, &Mark::Link("https://example.org/f".into())));
        assert!(c[0][0].spans.is_empty(), "a heading's bold is its own"); let s = &c[1][0].spans;
        assert!(s.covers(5, 13, &Mark::Bold) && s.covers(5, 13, &Mark::Color("#c81e1e".into())) && !s.covers(5, 13, &Mark::Italic));
        assert!(s.covers(13, 18, &Mark::Link("https://example.com".into())) && s.covers(13, 18, &Mark::Strike) && !s.covers(13, 18, &Mark::Underline) && !s.as_slice().iter().any(|x| x.mark == Mark::Color("#0563c1".into())));
        assert!(s.covers(18, 25, &Mark::Highlight("#ffff00".into())) && s.as_slice().iter().filter(|x| x.mark.kind() == MarkKind::Color).count() == 1, "a grey is no colour");
        assert!(matches!(&c[9][0].kind, Kind::Table { header_rows: 1, columns } if columns.len() == 3 && columns[2].align == 2));
        let texts: Vec<&str> = c[9].iter().filter(|b| b.kind.is_text()).map(|b| b.text.as_str()).collect(); assert_eq!(texts, ["Wide", "", "N", "a", "", ""]);
        assert!(matches!(&c[10][0].kind, Kind::Media { descriptor } if descriptor.contains(".minnotes/image1-") && descriptor.contains("\"w\":20")), "{:?}", c[10][0].kind); assert_eq!(c.len(), 11);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn a_workbook_becomes_a_table_a_sheet_with_dates_as_dates() {
        let d = dir("xlsx"); let places = Places::at(Some(d.clone())).staged_in(d.join("staged")); let png = min_image::write::png_rgba8_bytes(&[120u8; 4 * 400 * 100], 400, 100).unwrap(); let png2 = min_image::write::png_rgba8_bytes(&[60u8; 4 * 10 * 10], 10, 10).unwrap();
        zip_of(&d.join("a.xlsx"), &[("xl/workbook.xml", b"<workbook><sheets><sheet name=\"Shots\" sheetId=\"1\" r:id=\"r1\"/><sheet name=\"Empty\" sheetId=\"2\" r:id=\"r2\"/><sheet name=\"More\" sheetId=\"3\" r:id=\"r3\"/></sheets></workbook>"),
            ("xl/_rels/workbook.xml.rels", b"<Relationships><Relationship Id=\"r1\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"r2\" Target=\"worksheets/sheet2.xml\"/><Relationship Id=\"r3\" Target=\"/xl/worksheets/sheet3.xml\"/></Relationships>"),
            ("xl/sharedStrings.xml", b"<sst><si><t>Shot</t></si><si><r><t>Due </t></r><r><t>date</t></r><rPh><t>guide</t></rPh></si><si><t>010</t></si></sst>"),
            ("xl/styles.xml", b"<styleSheet><numFmts><numFmt numFmtId=\"164\" formatCode=\"yyyy\\-mm\\-dd\\ hh:mm\"/><numFmt numFmtId=\"165\" formatCode=\"0.0 &quot;days&quot;\"/></numFmts><cellStyleXfs><xf numFmtId=\"14\"/></cellStyleXfs><cellXfs><xf numFmtId=\"0\"/><xf numFmtId=\"14\"/><xf numFmtId=\"164\"/><xf numFmtId=\"165\"/></cellXfs></styleSheet>"),
            ("xl/worksheets/sheet1.xml", b"<worksheet><sheetData><row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\" t=\"s\"><v>1</v></c><c r=\"D1\" t=\"inlineStr\"><is><t>Note</t></is></c></row><row r=\"3\"><c r=\"A3\" t=\"s\"><v>2</v></c><c r=\"B3\" s=\"1\"><v>46339</v></c><c r=\"C3\" s=\"2\"><v>46339.75</v></c><c r=\"D3\" s=\"3\"><v>0.30000000000000004</v></c><c r=\"E3\" t=\"b\"><v>1</v></c><c r=\"F3\"><f>A1</f><v>12</v></c><c r=\"A4\" t=\"e\" vm=\"1\"><v>#VALUE!</v></c></row></sheetData><drawing r:id=\"rD\"/></worksheet>"),
            ("xl/worksheets/_rels/sheet1.xml.rels", b"<Relationships><Relationship Id=\"rD\" Target=\"../drawings/drawing1.xml\"/></Relationships>"),
            ("xl/drawings/drawing1.xml", b"<xdr:wsDr><xdr:twoCellAnchor><xdr:from><xdr:col>2</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>4</xdr:col><xdr:row>3</xdr:row></xdr:to><xdr:pic><xdr:blipFill><a:blip r:embed=\"rI\"/></xdr:blipFill></xdr:pic></xdr:twoCellAnchor></xdr:wsDr>"),
            ("xl/drawings/_rels/drawing1.xml.rels", b"<Relationships><Relationship Id=\"rI\" Target=\"../media/image1.png\"/></Relationships>"), ("xl/media/image1.png", &png), ("xl/media/image2.png", &png2),
            ("xl/metadata.xml", b"<metadata><futureMetadata><bk><extLst/></bk></futureMetadata><valueMetadata count=\"1\"><bk><rc t=\"1\" v=\"0\"/></bk></valueMetadata></metadata>"),
            ("xl/richData/rdrichvalue.xml", b"<rvData count=\"1\"><rv s=\"0\"><v>0</v><v>5</v></rv></rvData>"), ("xl/richData/richValueRel.xml", b"<richValueRels><rel r:id=\"rId1\"/></richValueRels>"),
            ("xl/richData/_rels/richValueRel.xml.rels", b"<Relationships><Relationship Id=\"rId1\" Target=\"../media/image2.png\"/></Relationships>"),
            ("xl/worksheets/sheet2.xml", b"<worksheet><sheetData/></worksheet>"), ("xl/worksheets/sheet3.xml", b"<worksheet><sheetData><row><c><v>1</v></c><c><v>2</v></c></row></sheetData></worksheet>")]);
        let (c, lost) = xlsx(&d.join("a.xlsx"), &places).unwrap(); assert_eq!(c.len(), 4); assert_eq!(lost, 0);
        assert_eq!(c[0][0].text, "Shots"); assert_eq!(c[2][0].text, "More"); assert!(matches!(&c[1][0].kind, Kind::Table { header_rows: 1, columns } if columns.len() == 6)); assert_eq!(c[1][0].children.len(), 4);
        // a picture over the sheet is in the cell of its corner (no wider than a cell's picture), one placed in a cell is in that cell
        let pics: Vec<&str> = c[1].iter().filter_map(|b| match &b.kind { Kind::Media { descriptor } => Some(descriptor.as_str()), _ => None }).collect(); assert_eq!(pics.len(), 2);
        assert!(pics[0].contains("image1-") && pics[0].contains("\"w\":240") && pics[0].contains("\"h\":60") && pics[1].contains("image2-"), "{pics:?}");
        let c13 = c[1][0].children[0]; let row1 = c[1].iter().find(|b| b.id == c13).unwrap(); let cell = c[1].iter().find(|b| b.id == row1.children[2]).unwrap(); assert!(c[1].iter().any(|b| b.parent == Some(cell.id) && matches!(b.kind, Kind::Media { .. })));
        let texts: Vec<&str> = c[1].iter().filter(|b| b.kind.is_text()).map(|b| b.text.as_str()).collect();
        assert_eq!(texts, ["Shot", "Due date", "Note", "", "", "", "", "", "", "", "", "010", "2026-11-13", "2026-11-13 18:00", "0.3", "TRUE", "12", "", "", "", "", ""]);
        assert_eq!(cell_ref("BC12"), Some((11, 54))); assert_eq!(serial(0.5, false), "12:00"); assert_eq!(serial(1.0, true), "1904-01-02"); assert!(dated(165, Some("0.0 \"days\"")) == false && dated(0, Some("[h]:mm")));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn a_workbook_keeps_its_cells_looks_and_its_dropdowns_are_choice_columns() {
        let d = dir("xlsx-looks"); let places = Places::at(Some(d.clone())).staged_in(d.join("staged"));
        zip_of(&d.join("a.xlsx"), &[("xl/workbook.xml", b"<workbook><sheets><sheet name=\"Shots\" sheetId=\"1\" r:id=\"r1\"/></sheets></workbook>"),
            ("xl/_rels/workbook.xml.rels", b"<Relationships><Relationship Id=\"r1\" Target=\"worksheets/sheet1.xml\"/></Relationships>"),
            ("xl/styles.xml", b"<styleSheet><fonts><font><sz val=\"10\"/><color rgb=\"FF000000\"/></font><font><b/><color rgb=\"FF0A53A8\"/></font></fonts>\
                <fills><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"solid\"><fgColor rgb=\"FFE4EEF5\"/><bgColor rgb=\"FFE4EEF5\"/></patternFill></fill></fills>\
                <cellXfs><xf fontId=\"0\" fillId=\"0\"/><xf fontId=\"1\" fillId=\"1\"/></cellXfs>\
                <dxfs><dxf><font><color rgb=\"FF795018\"/></font><fill><patternFill patternType=\"solid\"><fgColor rgb=\"FFFFF1DA\"/><bgColor rgb=\"FFFFF1DA\"/></patternFill></fill></dxf></dxfs></styleSheet>"),
            ("xl/worksheets/sheet1.xml", b"<worksheet><cols><col min=\"1\" max=\"1\" width=\"30\"/></cols><sheetData>\
                <row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>Shot</t></is></c><c r=\"B1\" t=\"inlineStr\"><is><t>State</t></is></c><c r=\"C1\" t=\"inlineStr\"><is><t>Note</t></is></c></row>\
                <row r=\"2\"><c r=\"A2\" s=\"1\" t=\"inlineStr\"><is><t>010</t></is></c><c r=\"B2\" t=\"inlineStr\"><is><t>PENDING</t></is></c><c r=\"C2\" t=\"inlineStr\"><is><t>Pending</t></is></c></row>\
                <row r=\"3\"><c r=\"A3\" t=\"inlineStr\"><is><t>020</t></is></c><c r=\"B3\" t=\"inlineStr\"><is><t>Other</t></is></c><c r=\"C3\" s=\"1\"/></row>\
                <row r=\"4\"><c r=\"A4\" t=\"inlineStr\"><is><t>030</t></is></c></row></sheetData>\
                <conditionalFormatting sqref=\"B2:C4\"><cfRule type=\"cellIs\" dxfId=\"0\" operator=\"equal\"><formula>&quot;PENDING&quot;</formula></cfRule></conditionalFormatting>\
                <dataValidations><dataValidation type=\"list\" sqref=\"B2:B4\"><formula1>&quot;PENDING,RECEIVED&quot;</formula1></dataValidation></dataValidations></worksheet>")]);
        let (c, _) = xlsx(&d.join("a.xlsx"), &places).unwrap(); let t = &c[0];
        let Kind::Table { columns, header_rows: 1 } = &t[0].kind else { panic!("a table with a header") };
        // the dropdown's column: its options in the sheet's order, then the value the list does not name; a rule's colour, then the palette
        let mn_doc::ColumnKind::Choice { options } = &columns[1].kind else { panic!("a choice column") };
        assert_eq!(options.iter().map(|o| (o.label.as_str(), o.color.as_str())).collect::<Vec<_>>(), [("PENDING", "#795018"), ("RECEIVED", mn_edit::typed::PALETTE[1]), ("Other", mn_edit::typed::PALETTE[2])]);
        assert_eq!(columns[0].width, Some(215)); assert!(matches!(columns[2].kind, mn_doc::ColumnKind::Text));
        let cell = |r: usize, k: usize| { let row = t.iter().filter(|b| matches!(b.kind, Kind::Row { .. })).nth(r).unwrap(); let cell = t.iter().find(|b| b.id == row.children[k]).unwrap(); let p = t.iter().find(|b| b.id == cell.children[0]).unwrap();
            (match &cell.kind { Kind::Cell { bg, .. } => bg.clone(), _ => String::new() }, p.text.clone(), p.spans.as_slice().iter().map(|s| s.mark.kind()).collect::<Vec<_>>()) };
        // a styled cell: its fill, its text bold and coloured; an empty styled cell keeps its fill
        assert_eq!(cell(1, 0), ("#e4eef5ff".into(), "010".into(), vec![MarkKind::Bold, MarkKind::Color])); assert_eq!(cell(2, 2).0, "#e4eef5ff");
        // a dropdown's cell is a chip of its option, with no fill of the rule's under it
        assert_eq!(cell(1, 1).0, ""); assert_eq!(cell(1, 1).2, vec![MarkKind::Choice]); assert_eq!(mn_edit::typed::chosen(&cell(1, 1).1, &t.iter().find(|b| b.text == cell(1, 1).1 && !b.spans.is_empty()).unwrap().spans), Some(options[0].id.clone()));
        // the same rule on a text cell: its fill and its text's colour (the value compared without its case)
        assert_eq!(cell(1, 2), ("#fff1daff".into(), "Pending".into(), vec![MarkKind::Color]));
        let _ = std::fs::remove_dir_all(&d);
    }
    /// The owner's own workbook (MN_XLSX_SAMPLE names it; never a tracked file): what the import makes of it.
    #[test]
    fn a_real_workbook_reads() {
        let Some(p) = std::env::var_os("MN_XLSX_SAMPLE") else { return }; let d = dir("xlsx-real"); let places = Places::at(Some(d.clone())).staged_in(d.join("staged"));
        let (c, lost) = xlsx(Path::new(&p), &places).unwrap(); let t = c.iter().find(|t| matches!(t[0].kind, Kind::Table { .. })).unwrap();
        let Kind::Table { columns, header_rows } = &t[0].kind else { unreachable!() };
        let kinds: Vec<String> = columns.iter().map(|c| match &c.kind { mn_doc::ColumnKind::Choice { options } => format!("choice[{}]", options.iter().map(|o| format!("{} {}", o.label, o.color)).collect::<Vec<_>>().join(", ")), _ => "text".into() }).collect();
        println!("workbook: {} trees, lost {lost}, header rows {header_rows}, {} rows, widths {:?}", c.len(), t.iter().filter(|b| matches!(b.kind, Kind::Row { .. })).count(), columns.iter().map(|c| c.width).collect::<Vec<_>>());
        for (i, k) in kinds.iter().enumerate() { println!("  column {i}: {k}"); }
        println!("  filled cells {}, chips {}, coloured texts {}, bold texts {}", t.iter().filter(|b| matches!(&b.kind, Kind::Cell { bg, .. } if !bg.is_empty())).count(), t.iter().filter(|b| b.spans.as_slice().iter().any(|s| s.mark.kind() == MarkKind::Choice)).count(),
            t.iter().filter(|b| b.spans.as_slice().iter().any(|s| s.mark.kind() == MarkKind::Color)).count(), t.iter().filter(|b| b.spans.as_slice().iter().any(|s| s.mark.kind() == MarkKind::Bold)).count());
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn opendocument_text_and_sheets_are_read() {
        let d = dir("odf"); let places = Places::at(Some(d.clone())).staged_in(d.join("staged"));
        let png = min_image::write::png_rgba8_bytes(&[90u8; 4 * 4 * 4], 4, 4).unwrap();
        zip_of(&d.join("a.odt"), &[("content.xml", b"<office:document-content><office:automatic-styles><style:style style:name=\"T1\" style:family=\"text\"><style:text-properties fo:font-weight=\"bold\" fo:color=\"#c81e1e\"/></style:style><style:style style:name=\"P9\" style:family=\"paragraph\" style:parent-style-name=\"Preformatted_20_Text\"/><text:list-style style:name=\"L1\"><text:list-level-style-number text:level=\"1\"/><text:list-level-style-bullet text:level=\"2\"/></text:list-style></office:automatic-styles><office:body><office:text><text:sequence-decls/><text:h text:outline-level=\"2\">A heading</text:h><text:p>Plain <text:span text:style-name=\"T1\">bold red</text:span><text:s text:c=\"2\"/><text:a xlink:href=\"https://example.com\">link</text:a><text:note><text:note-body><text:p>a footnote</text:p></text:note-body></text:note><text:line-break/>next</text:p><text:list text:style-name=\"L1\"><text:list-item><text:p>one</text:p><text:list><text:list-item><text:p>inner</text:p></text:list-item></text:list></text:list-item></text:list><text:p text:style-name=\"P9\">code 1</text:p><text:p text:style-name=\"P9\">code 2</text:p><table:table><table:table-header-rows><table:table-row><table:table-cell><text:p>H1</text:p></table:table-cell><table:table-cell><text:p>H2</text:p></table:table-cell></table:table-row></table:table-header-rows><table:table-row><table:table-cell><text:p>a</text:p></table:table-cell><table:covered-table-cell/></table:table-row></table:table><text:p><draw:frame><draw:image xlink:href=\"Pictures/p.png\"/></draw:frame></text:p></office:text></office:body></office:document-content>"), ("Pictures/p.png", &png)]);
        let (c, lost) = odt(&d.join("a.odt"), &places).unwrap(); assert_eq!(lost, 0);
        assert_eq!(kinds(&c)[..5], [(Kind::Heading { level: 2 }, "A heading"), (Kind::Paragraph, "Plain bold red  link\nnext"), (Kind::Numbered { depth: 0 }, "one"), (Kind::Numbered { depth: 1 }, "inner"), (Kind::Code { lang: String::new() }, "code 1\ncode 2")]);
        let s = &c[1][0].spans; assert!(s.covers(6, 14, &Mark::Bold) && s.covers(6, 14, &Mark::Color("#c81e1e".into())) && s.covers(16, 20, &Mark::Link("https://example.com".into())));
        assert!(matches!(&c[5][0].kind, Kind::Table { header_rows: 1, columns } if columns.len() == 2)); assert!(matches!(&c[6][0].kind, Kind::Media { .. })); assert_eq!(c.len(), 7);
        zip_of(&d.join("a.ods"), &[("content.xml", b"<office:document-content><office:body><office:spreadsheet><table:table table:name=\"One\"><table:table-column table:number-columns-repeated=\"1024\"/><table:table-row><table:table-cell office:value-type=\"string\"><text:p>Name</text:p></table:table-cell><table:table-cell table:number-columns-repeated=\"2\"/><table:table-cell><text:p>Date</text:p></table:table-cell><table:table-cell table:number-columns-repeated=\"1020\"/></table:table-row><table:table-row table:number-rows-repeated=\"2\"><table:table-cell><text:p>x</text:p><text:p>y</text:p></table:table-cell><table:table-cell table:number-columns-repeated=\"2\"/><table:table-cell office:value-type=\"date\" office:date-value=\"2026-11-13\"><text:p>13/11/26</text:p><draw:frame><draw:image xlink:href=\"Pictures/p.png\"/></draw:frame></table:table-cell></table:table-row><table:table-row table:number-rows-repeated=\"1048573\"><table:table-cell table:number-columns-repeated=\"1024\"/></table:table-row><table:shapes><draw:frame><draw:image xlink:href=\"Pictures/p.png\"/></draw:frame></table:shapes></table:table></office:spreadsheet></office:body></office:document-content>"), ("Pictures/p.png", &png)]);
        let (c, lost) = ods(&d.join("a.ods"), &places).unwrap(); assert_eq!((c.len(), lost), (2, 0)); assert!(matches!(c[1][0].kind, Kind::Media { .. })); assert_eq!(c[0].iter().filter(|b| matches!(b.kind, Kind::Media { .. })).count(), 1); assert!(matches!(&c[0][0].kind, Kind::Table { header_rows: 1, columns } if columns.len() == 4)); assert_eq!(c[0][0].children.len(), 3);
        let texts: Vec<&str> = c[0].iter().filter(|b| b.kind.is_text()).map(|b| b.text.as_str()).collect(); assert_eq!(texts, ["Name", "", "", "Date", "x\ny", "", "", "13/11/26", "x\ny", "", "", "13/11/26"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}

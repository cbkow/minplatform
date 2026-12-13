#!/usr/bin/env python3
"""The steps of the minnotes-import skill that need no judgement (canon row 648). Standard library only, macOS only.

  job.py place [<default name>]                 the system's save panel; makes the job's folder, prints its paths
  job.py collect <job.json> <since> <title>...  waits for the named downloads, moves them into the job's Sources
  job.py add <job.json> <file>...               copies files already on disk into the job's Sources
  job.py import <job.json>                      runs minNotes on every file in Sources, writes list.json
  job.py lines <job.json> [<from> [<to>]]       the imported blocks as numbered lines, flag words marked
  job.py write <job.json> <asks.json>           writes Summary.md with real links and imports it as a note
  job.py open <job.json>                        opens the collection in minNotes

For a collection that is OPEN in minNotes (canon row 656) the running application does the work, asked through a
file left in its session's folder - so what is not saved yet counts, and what is made is seen at once:
  job.py opened                                 the collections open in minNotes now
  job.py attach [<collection.mnd>]              a job on an open collection: prints its paths (Sources/<import>/ is new)
  job.py list <job.json>                        lists every document of the collection into list.json (no import)
`import`, `lines` and `write` then work as above; `import` adds what is in the job's Sources to a folder of the
import's name and touches nothing that was there.

A job is a folder: <name>/<name>.mnd, "minNotes Media" beside it (minNotes' own), Sources/ with the files as they
were downloaded, Decks/<deck>/ with each deck as HTML (made by tools/deck-html/convert.mjs), and .job/ with job.json,
list.json and the summary's parts. `since` is a time in seconds, taken
with `date +%s` BEFORE the first download is started.
"""
import json, os, re, shutil, subprocess, sys, time, urllib.parse
from pathlib import Path

HERE = Path(__file__).resolve().parent
KINDS = {".xlsx", ".docx", ".ods", ".odt", ".rtf", ".md", ".csv", ".tsv", ".txt", ".html", ".pdf"}   # what minNotes imports
DECKS = {".pptx"}                                                                            # converted first (minNotes row 651)
LATER = set()                                                                                # kept, not imported
OPEN_LINE = re.compile(r"^(Open (slide \d+|the deck) in the browser|View (slide \d+|the deck))$")


def die(msg, code=1):
    print(msg, file=sys.stderr); sys.exit(code)


def load(p):
    j = json.loads(Path(p).read_text()); j["_at"] = str(p); return j


def minnotes():
    """The newest minNotes that has the mode without a window: MINNOTES_BIN, a walk bundle, the installed one."""
    env = os.environ.get("MINNOTES_BIN")
    if env: return env if Path(env).exists() else die(f"MINNOTES_BIN names no file: {env}")
    walks = Path(os.environ.get("MN_WALK_DIR", "/Users/Shared/minNotes Walk"))
    best = None
    for d in walks.glob("b*/minNotes.app/Contents/MacOS/minNotes"):
        m = re.fullmatch(r"b(\d+)", d.parents[3].name)
        if m and int(m.group(1)) >= 161 and (best is None or int(m.group(1)) > best[0]): best = (int(m.group(1)), d)
    if best: return str(best[1])
    app = Path("/Applications/minNotes.app")
    if app.exists():
        v = subprocess.run(["/usr/libexec/PlistBuddy", "-c", "Print :CFBundleShortVersionString", str(app / "Contents/Info.plist")], capture_output=True, text=True).stdout.strip()
        if tuple(int(x) for x in re.findall(r"\d+", v)[:3]) >= (3, 0, 5): return str(app / "Contents/MacOS/minNotes")
        die(f"The installed minNotes is {v}; importing without a window needs 3.0.5 or later. Set MINNOTES_BIN to a newer one.")
    die("minNotes was not found. Install it, or set MINNOTES_BIN to its executable.")


def place(args):
    name = (args[0] if args else "Imported job").replace('"', "'").replace("\\", " ")
    script = ['with timeout of 900 seconds', 'activate',
              f'set f to choose file name with prompt "Name and place for the imported job" default name "{name}"',
              'return POSIX path of f', 'end timeout']
    r = subprocess.run(["/usr/bin/osascript"] + [x for s in script for x in ("-e", s)], capture_output=True, text=True)
    if r.returncode != 0: die("No place was chosen (the panel was cancelled).", 3)
    root = Path(r.stdout.strip()); root = root.with_suffix("") if root.suffix.lower() == ".mnd" else root
    if root.exists() and any(root.iterdir()): die(f"That folder is there already and is not empty: {root}", 4)
    (root / "Sources").mkdir(parents=True, exist_ok=True); (root / ".job").mkdir(exist_ok=True)
    job = {"name": root.name, "folder": str(root), "collection": str(root / f"{root.name}.mnd"), "sources": str(root / "Sources")}
    at = root / ".job" / "job.json"; at.write_text(json.dumps(job, indent=1))
    print(json.dumps({**job, "job": str(at)}, indent=1))


SESSIONS = Path(os.environ.get("MN_SESSIONS_DIR") or Path.home() / "Library/Application Support/minNotes/sessions")


def live():
    """The collections open in minNotes now: a session folder whose lock is held by a running minNotes."""
    import fcntl
    out = []
    for d in sorted(SESSIONS.iterdir()) if SESSIONS.exists() else []:
        lock, origin = d / "lock", d / "origin"
        if not lock.is_file() or not origin.is_file(): continue
        with open(lock) as f:
            try: fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB); fcntl.flock(f, fcntl.LOCK_UN); continue   # nobody holds it: a leftover
            except OSError: pass
        path = Path(origin.read_text().split("\n", 2)[2].strip())
        out.append({"session": str(d), "collection": str(path), "saved": path.parent != d})
    return out


def opened(args):
    print(json.dumps(live(), indent=1))


def attach(args):
    ls = live(); want = str(Path(args[0]).resolve()) if args else None
    if want: ls = [l for l in ls if str(Path(l["collection"]).resolve()) == want]
    if not ls: die("No collection is open in minNotes." if not want else f"That collection is not open in minNotes: {want}", 6)
    if len(ls) > 1: die("More than one collection is open; name one:\n" + "\n".join(l["collection"] for l in ls), 7)
    l = ls[0]
    if not l["saved"]: die("The open collection has never been saved. Save it in minNotes first (File > Save), so there is a folder to keep its sources beside.", 8)
    col = Path(l["collection"]); root = col.parent; name = free(root / "Sources" / f"Import {time.strftime('%Y-%m-%d')}").name
    (root / "Sources" / name).mkdir(parents=True); (root / ".job").mkdir(exist_ok=True)
    job = {"name": col.stem, "folder": str(root), "collection": str(col), "sources": str(root / "Sources" / name), "session": l["session"], "import_folder": name}
    at = root / ".job" / "job.json"; at.write_text(json.dumps(job, indent=1))
    print(json.dumps({**job, "job": str(at)}, indent=1))


def ask(job, req):
    """A request to the running minNotes that has the collection open; its answer."""
    d = Path(job["session"])
    if not any(l["session"] == str(d) for l in live()): die("The collection is no longer open in minNotes. Open it, then run `attach` again.", 6)
    out = Path(job["folder"]) / ".job" / f"answer-{os.getpid()}.json"; out.unlink(missing_ok=True)
    tmp = d / "job-request.tmp"; tmp.write_text(json.dumps({**req, "out": str(out)})); tmp.rename(d / "job-request.json")
    end = time.time() + float(os.environ.get("JOB_WAIT", "180"))
    while not out.exists():
        if time.time() > end:
            (d / "job-request.json").unlink(missing_ok=True)
            die("The open minNotes did not answer. It may be older than this skill needs (walk bundle b161, or 3.0.5), or a question is open in its window.", 9)
        time.sleep(0.2)
    a = json.loads(out.read_text()); out.unlink(missing_ok=True)
    if a.get("error"): die(f"minNotes: {a['error']}")
    return a


def relist(job):
    out = Path(job["folder"]) / ".job" / "list.json"
    if job.get("session"): out.write_text(json.dumps(ask(job, {"do": "list"})))
    else: run_minnotes(["--job-list", job["collection"], "--job-out", str(out)])
    return out


def do_list(args):
    job = load(args[0]); d = json.loads(relist(job).read_text())
    print(json.dumps({"list": str(Path(job["folder"]) / ".job" / "list.json"), "notes": [{"title": n["title"], "kind": n.get("kind", "note"), "blocks": len(n["blocks"])} for n in d["notes"]]}, indent=1))


def norm(s):
    return re.sub(r"[^a-z0-9]+", "", s.lower())


def free(dest: Path):
    n, out = 2, dest
    while out.exists(): out = dest.with_name(f"{dest.stem} {n}{dest.suffix}"); n += 1
    return out


def collect(args):
    job, since, titles = load(args[0]), float(args[1]), args[2:]
    if not titles: die("collect <job.json> <since> <title> [<title> ...]")
    down, src = Path.home() / "Downloads", Path(job["sources"])
    want, got, end = {t: norm(t) for t in titles}, {}, time.time() + float(os.environ.get("JOB_WAIT", "600"))
    while len(got) < len(want) and time.time() < end:
        busy = any(p.suffix in (".crdownload", ".download", ".part") for p in down.iterdir())
        for p in sorted(down.iterdir(), key=lambda p: p.stat().st_mtime):
            if p.suffix.lower() not in KINDS | DECKS | LATER or p.stat().st_mtime < since - 2 or p in got.values(): continue
            # a browser numbers a second copy "name (1).xlsx"; the title is matched without that
            stem = norm(re.sub(r"\s\(\d+\)$", "", p.stem))
            for t, n in want.items():
                if t not in got and stem == n: got[t] = p; break
        if len(got) < len(want): time.sleep(1 if busy else 2)
    moved = []
    for t, p in got.items():
        to = free(src / re.sub(r"\s\(\d+\)(?=\.[^.]+$)", "", p.name)); shutil.move(str(p), to); moved.append({"title": t, "file": str(to), "bytes": to.stat().st_size})
    print(json.dumps({"moved": moved, "not_found": [t for t in want if t not in got]}, indent=1))
    if len(got) < len(want): sys.exit(5)


def add(args):
    job = load(args[0]); out = []
    for f in args[1:]:
        p = Path(f).expanduser()
        if not p.is_file(): die(f"Not a file: {p}")
        to = free(Path(job["sources"]) / p.name); shutil.copy2(p, to); out.append(str(to))
    print(json.dumps({"added": out}, indent=1))


def run_minnotes(a):
    r = subprocess.run([minnotes()] + a, capture_output=True, text=True, env={**os.environ, "MN_NO_AUDIO": "1", "MN_NO_DIALOGS": "1"})
    if r.returncode != 0: die(f"minNotes ended with {r.returncode}: {r.stderr.strip()[-800:]}")


def deck_tools():
    """The converter and the folder its packages are installed in (once, with their scripts off)."""
    # (a copy of the skill installed on its own carries the converter in its folder, as `deck-html/`; in the repository it is `tools/deck-html`)
    beside = HERE.parent / "deck-html"
    conv = Path(os.environ.get("DECK_HTML", beside if beside.exists() else HERE.parents[2] / "tools" / "deck-html")) / "convert.mjs"
    if not conv.exists(): die(f"The deck converter was not found at {conv}. Set DECK_HTML to the folder that holds convert.mjs.")
    if not shutil.which("node") or not shutil.which("npm"): die("Decks need Node (node and npm) installed.")
    tools = Path(os.environ.get("DECK_TOOLS", Path.home() / ".cache" / "minnotes-import" / "deck-tools"))
    want = (conv.parent / "package-lock.json").read_bytes()
    if not (tools / "node_modules").exists() or not (tools / "package-lock.json").exists() or (tools / "package-lock.json").read_bytes() != want:
        tools.mkdir(parents=True, exist_ok=True)
        for f in ("package.json", "package-lock.json"): shutil.copy2(conv.parent / f, tools / f)
        r = subprocess.run(["npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund"], cwd=tools, capture_output=True, text=True)
        if r.returncode != 0: die(f"The converter's packages could not be installed: {r.stderr.strip()[-600:]}")
    return conv, tools


def deck(job, src):
    """A deck becomes a folder of HTML under Decks/ and a Markdown file of its words: a link to the deck's own page
    first (by which minNotes makes the entry a page, shown as the deck), then a section a slide - its text and a link
    to the slide. Returns the Markdown file and what to tell about the conversion."""
    conv, tools = deck_tools(); root = Path(job["folder"]); out = free(root / "Decks" / src.stem)
    r = subprocess.run(["node", str(conv), str(src), str(out)], capture_output=True, text=True, env={**os.environ, "DECK_TOOLS": str(tools)})
    if not (out / "deck.json").exists(): return None, {"deck": src.name, "error": (r.stderr or r.stdout).strip()[-600:]}
    d = json.loads((out / "deck.json").read_text()); rel = out.relative_to(root).as_posix()
    link = lambda p: "minnotes:file/" + "/".join(urllib.parse.quote(x, safe="-_.~") for x in f"{rel}/{p}".split("/"))
    # what stands on more than half the slides (a footer, a date, a page number) is not a slide's text
    shape = lambda t: re.sub(r"\d+", "#", t); seen = {}
    for s in d["slides"]:
        for k in {shape(t["text"]) for t in s["text"]}: seen[k] = seen.get(k, 0) + 1
    sizes = [t["size"] for s in d["slides"] for t in s["text"] if t["size"]]; small = min(sizes, default=0) * 1.25
    furniture = {k for k, n in seen.items() if len(d["slides"]) >= 3 and n > len(d["slides"]) / 2}
    furniture = {shape(t["text"]) for s in d["slides"] for t in s["text"] if shape(t["text"]) in furniture and t["size"] <= small}
    md = [f"[View the deck]({link('index.html')})", ""]
    for s in d["slides"]:
        if s.get("error"): md += [f"## Slide {s['n']}", "", "This slide could not be drawn.", ""]; continue
        texts = [t for t in s["text"] if shape(t["text"]) not in furniture]
        head = max(texts, key=lambda t: t["size"], default=None)
        if head and (len(head["text"]) > 70 or sum(t["size"] == head["size"] for t in texts) > 1): head = None
        # the text first, the slide's link after it: a link to one of the paragraphs is shown as the slide that link names
        md += [f"## Slide {s['n']}" + (f": {esc(head['text'])}" if head else ""), ""]
        for t in texts:
            if t is not head: md += [esc(t["text"]), ""]
        md += [f"[View slide {s['n']}]({link(s['html'])})", ""]
    at = root / ".job" / "decks"; at.mkdir(parents=True, exist_ok=True); f = at / f"{src.stem}.md"; f.write_text("\n".join(md))
    return f, {"deck": src.name, "folder": str(out), "slides": len(d["slides"]), "not_drawn": [s["n"] for s in d["slides"] if s.get("error")], "moving_pictures": sum(s.get("gifs", 0) for s in d["slides"]),
               "fonts_not_found": d["fonts"]["not_found"], "fonts_from_the_file": d["fonts"]["file"], "megabytes": round(d.get("media_bytes", 0) / 1e6, 1), "errors": d["errors"]}


def do_import(args):
    job = load(args[0]); src = Path(job["sources"]); out = Path(job["folder"]) / ".job" / "list.json"
    files = sorted(p for p in src.iterdir() if p.suffix.lower() in KINDS and not p.name.startswith("."))
    later = sorted(p.name for p in src.iterdir() if p.suffix.lower() in LATER)
    if not job.get("session") and Path(job["collection"]).exists(): die(f"The collection is there already: {job['collection']}")
    t = time.time(); decks = []
    for p in sorted(p for p in src.iterdir() if p.suffix.lower() in DECKS and not p.name.startswith(".")):
        f, told = deck(job, p); decks.append(told)
        if f: files.append(f)
    files.sort(key=lambda p: p.stem.lower())
    if not files: die("Sources holds nothing minNotes imports." + (f" {json.dumps(decks)}" if decks else ""))
    if job.get("session"):   # the open collection: the running minNotes imports into a folder of the import's name; the list is then of ALL its documents
        d = ask(job, {"do": "import", "files": [str(p) for p in files], "folder": job["import_folder"]}); relist(job)
    else:
        run_minnotes(["--job-import", job["collection"]] + [str(p) for p in files] + ["--job-out", str(out)])
        d = json.loads(out.read_text())
    print(json.dumps({"seconds": round(time.time() - t, 1), "list": str(out), "decks": decks, "kept_not_imported": later, "not_imported": d.get("not_imported", []),
                      "notes": [{"title": n["title"], "blocks": len(n["blocks"]), "pictures_not_found": n.get("pictures_not_found", 0)} for n in d["notes"]]}, indent=1))


def flags_of(job):
    for p in (Path(job["folder"]) / ".job" / "flags.json", Path.home() / ".config" / "minnotes-import" / "flags.json", HERE.parent / "flags.json"):
        if p.exists(): return json.loads(p.read_text()), p
    return {}, None


def numbered(job):
    """Every listed block of every note, numbered from 1 across the job, in reading order."""
    d = json.loads((Path(job["folder"]) / ".job" / "list.json").read_text()); out = []
    for n in d["notes"]:
        if n.get("kind") == "summary": continue   # a summary is not one of the documents it sums up
        slide = None; unit = "slide"   # in a deck's or a PDF's entry: the slide or page a block is under
        for b in n["blocks"]:
            m = re.match(r"(Slide|Page) (\d+)\b", b.get("text", "")) if b["kind"] == "heading" else None
            if m: slide = int(m.group(2)); unit = m.group(1).lower()
            if m and unit == "page": continue   # a PDF's "Page N" heading is ours, not the document's
            if b.get("text", "").strip() and not OPEN_LINE.match(b["text"].strip()): out.append({"n": len(out) + 1, "note": n["title"], "note_link": n["link"], "slide": slide, "unit": unit, **b})
    return out


def hits(text, flags):
    found = []
    for f, ws in flags.items():
        for w in ws:
            if re.search(r"(?<![A-Za-z0-9])" + re.escape(w) + r"(?![A-Za-z0-9])", text, 0 if w[:1].isupper() else re.I): found.append(f); break
    return found


def lines(args):
    job = load(args[0]); ls = numbered(job); flags, at = flags_of(job)
    a = int(args[1]) if len(args) > 1 else 1; b = int(args[2]) if len(args) > 2 else len(ls)
    print(f"# {len(ls)} lines in all; flags from {at}: {', '.join(flags)}")
    note = None
    for l in ls[a - 1:b]:
        if l["note"] != note: note = l["note"]; print(f"\n== {note}")
        kind = f"row {l['row']}" if l["kind"] == "row" else f"{l['unit']} {l['slide']}, {l['kind']}" if l.get("slide") else l["kind"]; h = hits(l["text"], flags)
        text = l["text"] if len(l["text"]) <= 600 else l["text"][:600] + " …"
        print(f"{l['n']} ({kind}){' [' + ', '.join(h) + ']' if h else ''} {text}")


def esc(s):
    return re.sub(r"([\[\]\\*_`<>|])", r"\\\1", s)


def write(args):
    job = load(args[0]); asks = json.loads(Path(args[1]).read_text())["asks"]; ls = {l["n"]: l for l in numbered(job)}; flags, _ = flags_of(job)
    bad = sorted({n for a in asks for n in a["lines"] if n not in ls})
    if bad: die(f"asks.json points at lines that are not in the list: {bad}")
    notes = []
    for l in ls.values():
        if l["note"] not in notes: notes.append(l["note"])
    out = ["# Summary of asks", "", f"{len(asks)} asks from {len(notes)} document{'s' if len(notes) != 1 else ''}: {', '.join(esc(n) for n in notes)}. Written by an assistant from the imported notes; each line below links to its place.", ""]
    for a in asks:
        fs = [f for f in a.get("flags", []) if not flags or f in flags]
        out += [f"## {esc(a['name'])}", "", esc(a["what"]) + (f" *{', '.join(fs)}*" if fs else ""), ""]
        by = {}
        for n in sorted(set(a["lines"])): by.setdefault(ls[n]["note"], []).append(ls[n])
        for note, group in by.items():
            if len(group) > 8:      # a long run in one document: one line of links, not a page of them
                out.append(f"- {esc(note)}: " + ", ".join(f"[{'row ' + str(l['row']) if l['kind'] == 'row' else l['unit'] + ' ' + str(l['slide']) if l.get('slide') else esc(l['text'][:24])}]({l['link']})" for l in group))
                continue
            for l in group:
                where = f", row {l['row']}" if l["kind"] == "row" else f", {l['unit']} {l['slide']}" if l.get("slide") else ""
                words = l["text"] if len(l["text"]) <= 90 else l["text"][:90].rsplit(" ", 1)[0] + " …"
                out.append(f"- [{esc(note)}{where}]({l['link']}): {esc(words)}")
        out.append("")
    # (in an open collection an earlier summary is kept: the new one carries the day in its name)
    md = Path(job["folder"]) / ".job" / ("Summary.md" if not job.get("session") else free(Path(job["folder"]) / ".job" / f"Summary {time.strftime('%Y-%m-%d')}.md").name); md.write_text("\n".join(out))
    if job.get("session"): ask(job, {"do": "import", "files": [str(md)], "summary": True})   # the open collection: added at the head, shown beside the page
    else: run_minnotes(["--job-import", job["collection"], str(md), "--job-summary", "--job-out", str(md.with_suffix(".json"))])   # the summary heads the list
    print(json.dumps({"summary": str(md), "asks": len(asks), "links": sum(len(set(a["lines"])) for a in asks)}, indent=1))


def open_(args):
    job = load(args[0])
    if job.get("session"): print(f"already open in minNotes: {job['collection']}"); return
    b = Path(minnotes()); app = b.parents[2]
    beside = ["--beside", "Summary"] if (Path(job["folder"]) / ".job" / "Summary.md").exists() else []   # the summary beside the page (minNotes row 649)
    subprocess.run(["/usr/bin/open", "-n", str(app), "--args", job["collection"]] + beside, check=True); print(f"opened {job['collection']}")


if __name__ == "__main__":
    cmds = {"place": place, "collect": collect, "add": add, "import": do_import, "lines": lines, "write": write, "open": open_, "opened": opened, "attach": attach, "list": do_list}
    if len(sys.argv) < 2 or sys.argv[1] not in cmds: die(__doc__, 2)
    cmds[sys.argv[1]](sys.argv[2:])

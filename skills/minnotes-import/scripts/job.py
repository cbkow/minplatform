#!/usr/bin/env python3
"""The steps of the minnotes-import skill that need no judgement (canon row 648). Standard library only, macOS only.

  job.py place [<default name>]                 the system's save panel; makes the job's folder, prints its paths
  job.py collect <job.json> <since> <title>...  waits for the named downloads, moves them into the job's Sources
  job.py add <job.json> <file>...               copies files already on disk into the job's Sources
  job.py import <job.json>                      runs minNotes on every file in Sources, writes list.json
  job.py lines <job.json> [<from> [<to>]]       the imported blocks as numbered lines, flag words marked
  job.py write <job.json> <asks.json>           writes Summary.md with real links and imports it as a note
  job.py open <job.json>                        opens the collection in minNotes

A job is a folder: <name>/<name>.mnd, "minNotes Media" beside it (minNotes' own), Sources/ with the files as they
were downloaded, and .job/ with job.json, list.json and the summary's parts. `since` is a time in seconds, taken
with `date +%s` BEFORE the first download is started.
"""
import json, os, re, shutil, subprocess, sys, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
KINDS = {".xlsx", ".docx", ".ods", ".odt", ".rtf", ".md", ".csv", ".tsv", ".txt", ".html"}   # what minNotes imports
LATER = {".pptx"}                                                                            # kept, not imported yet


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
        if m and int(m.group(1)) >= 150 and (best is None or int(m.group(1)) > best[0]): best = (int(m.group(1)), d)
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
            if p.suffix.lower() not in KINDS | LATER or p.stat().st_mtime < since - 2 or p in got.values(): continue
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


def do_import(args):
    job = load(args[0]); src = Path(job["sources"]); out = Path(job["folder"]) / ".job" / "list.json"
    files = sorted(p for p in src.iterdir() if p.suffix.lower() in KINDS and not p.name.startswith("."))
    later = sorted(p.name for p in src.iterdir() if p.suffix.lower() in LATER)
    if not files: die("Sources holds nothing minNotes imports." + (f" Kept for later: {', '.join(later)}" if later else ""))
    if Path(job["collection"]).exists(): die(f"The collection is there already: {job['collection']}")
    t = time.time(); run_minnotes(["--job-import", job["collection"]] + [str(p) for p in files] + ["--job-out", str(out)])
    d = json.loads(out.read_text())
    print(json.dumps({"seconds": round(time.time() - t, 1), "list": str(out), "kept_not_imported": later, "not_imported": d.get("not_imported", []),
                      "notes": [{"title": n["title"], "blocks": len(n["blocks"]), "pictures_not_found": n.get("pictures_not_found", 0)} for n in d["notes"]]}, indent=1))


def flags_of(job):
    for p in (Path(job["folder"]) / ".job" / "flags.json", Path.home() / ".config" / "minnotes-import" / "flags.json", HERE.parent / "flags.json"):
        if p.exists(): return json.loads(p.read_text()), p
    return {}, None


def numbered(job):
    """Every listed block of every note, numbered from 1 across the job, in reading order."""
    d = json.loads((Path(job["folder"]) / ".job" / "list.json").read_text()); out = []
    for n in d["notes"]:
        for b in n["blocks"]:
            if b.get("text", "").strip(): out.append({"n": len(out) + 1, "note": n["title"], "note_link": n["link"], **b})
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
        kind = f"row {l['row']}" if l["kind"] == "row" else l["kind"]; h = hits(l["text"], flags)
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
                out.append(f"- {esc(note)}: " + ", ".join(f"[{'row ' + str(l['row']) if l['kind'] == 'row' else esc(l['text'][:24])}]({l['link']})" for l in group))
                continue
            for l in group:
                where = f", row {l['row']}" if l["kind"] == "row" else ""
                words = l["text"] if len(l["text"]) <= 90 else l["text"][:90].rsplit(" ", 1)[0] + " …"
                out.append(f"- [{esc(note)}{where}]({l['link']}): {esc(words)}")
        out.append("")
    md = Path(job["folder"]) / ".job" / "Summary.md"; md.write_text("\n".join(out))
    run_minnotes(["--job-import", job["collection"], str(md), "--job-first", "--job-out", str(md.with_suffix(".json"))])   # the summary heads the list
    print(json.dumps({"summary": str(md), "asks": len(asks), "links": sum(len(set(a["lines"])) for a in asks)}, indent=1))


def open_(args):
    job = load(args[0]); b = Path(minnotes()); app = b.parents[2]
    beside = ["--beside", "Summary"] if (Path(job["folder"]) / ".job" / "Summary.md").exists() else []   # the summary beside the page (minNotes row 649)
    subprocess.run(["/usr/bin/open", "-n", str(app), "--args", job["collection"]] + beside, check=True); print(f"opened {job['collection']}")


if __name__ == "__main__":
    cmds = {"place": place, "collect": collect, "add": add, "import": do_import, "lines": lines, "write": write, "open": open_}
    if len(sys.argv) < 2 or sys.argv[1] not in cmds: die(__doc__, 2)
    cmds[sys.argv[1]](sys.argv[2:])

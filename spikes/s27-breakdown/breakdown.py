#!/usr/bin/env python3
"""S27 - sections and deliverables of a deck: rules alone, a local model, both (docs/spikes/S27-breakdown.md).

    breakdown.py rules  <dir>                 rules only, scored against <dir>/key.json
    breakdown.py model  <dir> <url> <model>   the model's answers, saved to <dir>/out/model-<tag>.json, then scored

<dir> holds src/<deck>.pdf and key.json; everything written goes to <dir>/out/. No packages: pdftotext must be on PATH.
"""
import json, os, re, statistics, subprocess, sys, time, unicodedata, urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path

WORK = r"video|film|spot|cutdown|cut-down|animation|asset|gif|banner|still|edit|version|teaser|trailer|bumper"
SECTION_WORD = r"approach|option|concept|spot|script|section|part|bonus|deliverables|schedule|timeline|specs?"


def norm(s):
    return re.sub(r"\s+", " ", s.replace("\u201c", '"').replace("\u201d", '"').replace("\u2019", "'")).strip().lower()


def read_lines(pdf):
    """Every line of the file: page (from 1), text, left edge, top, type height. Lines pdftotext split at one height
    (a bullet and its text) are joined again."""
    xml = subprocess.run(["pdftotext", "-bbox-layout", str(pdf), "-"], capture_output=True, text=True, check=True).stdout
    xml = re.sub(r"<!DOCTYPE[^>]*>", "", xml).replace('xmlns="http://www.w3.org/1999/xhtml"', "")
    out = []
    for pno, page in enumerate(ET.fromstring(xml).iter("page"), 1):
        ph = float(page.get("height"))
        raw = []
        for line in page.iter("line"):
            words = [w.text or "" for w in line.iter("word")]
            if not "".join(words).strip():
                continue
            raw.append({"x": float(line.get("xMin")), "x2": float(line.get("xMax")), "y": float(line.get("yMin")),
                        "h": float(line.get("yMax")) - float(line.get("yMin")), "text": " ".join(words)})
        raw.sort(key=lambda l: (round(l["y"] / 3), l["x"]))
        merged = []
        for l in raw:
            m = merged[-1] if merged else None
            # a bullet and the text beside it; not two columns of a script (those are far apart or long)
            if m and abs(m["y"] - l["y"]) < 3 and 0 <= l["x"] - m["x2"] < 40 and len(m["text"]) <= 3:
                m["text"] += " " + l["text"]; m["x2"] = l["x2"]; m["tx"] = l["x"]
            else:
                merged.append(dict(l, tx=l["x"]))
        for l in merged:
            out.append({"page": pno, "text": unicodedata.normalize("NFKC", l["text"]).strip(), "x": l["x"], "tx": l["tx"], "y": l["y"], "h": l["h"], "ph": ph})
    return out


def clean(lines):
    """Without running text (the same line on three or more pages) and page numbers."""
    seen = {}
    for l in lines:
        seen.setdefault(norm(l["text"]), set()).add(l["page"])
    keep = [l for l in lines if len(seen[norm(l["text"])]) < 3 and not re.fullmatch(r"\d{1,4}", l["text"].strip())]
    for i, l in enumerate(keep):
        l["n"] = i + 1
    return keep


def caps(t):
    letters = [c for c in t if c.isalpha()]
    return len(letters) >= 3 and all(c.isupper() for c in letters)


def rules_sections_layout(lines):
    found, last = [], None
    for p in sorted({l["page"] for l in lines}):
        pl = [l for l in lines if l["page"] == p]
        chars = sum(len(l["text"]) for l in pl)
        pick = None
        if chars <= 130 and len(pl) <= 6:                         # a divider page: its largest line
            pick = max(pl, key=lambda l: l["h"])
        else:
            body = statistics.median([l["h"] for l in pl for _ in range(max(1, len(l["text"]) // 10))])
            big = [l for l in pl if l["h"] >= 1.3 * body and len(l["text"].split()) <= 8 and l["y"] < 0.5 * l["ph"]]
            if big:
                pick = max(big, key=lambda l: (l["h"], -l["y"]))
            else:                                                  # no larger type: a short first line that reads as a title
                top = sorted(pl, key=lambda l: (l["y"], l["x"]))[:3]
                for l in top:
                    t = l["text"]
                    if len(t.split()) <= 8 and not t.rstrip().endswith((".", ",", ";")) and (caps(t) or re.match(SECTION_WORD, t, re.I) or t.istitle()):
                        pick = l; break
        if not pick:
            continue
        same = sorted([l for l in pl if abs(l["h"] - pick["h"]) < 0.5 and abs(l["y"] - pick["y"]) < 3.2 * pick["h"]], key=lambda l: l["y"])
        pick = same[0]                                            # a headline over several lines: its first line
        title = norm(re.sub(r"\bcontinued\b.*", "", pick["text"], flags=re.I))
        if title and title == last:                               # the same headline again: the section goes on
            continue
        last = title
        found.append(pick["n"])
    return found


def rules_sections_flat(lines):
    found, last = [], None
    for i, l in enumerate(lines):
        t = l["text"]
        if len(t.split()) > 7 or t.rstrip().endswith((".", ",", ";", "?", "!", ":")) or re.match(r"^[\W\d]", t):
            continue
        if not (caps(t) or re.match(rf"({SECTION_WORD})\b", t, re.I)):
            continue
        if re.match(r"^[A-Z][A-Z/ ]*\s*:", t):   # a speaker's cue in a script
            continue
        title = norm(t)
        if title == last:
            continue
        last = title
        found.append(l["n"])
    return found


def rules_deliverables(lines):
    rows, stack = [], []                                           # stack: (text's left edge, line number) of open parents
    for l in lines:
        t = l["text"]
        body = re.sub(r"^[\u25cf\u25cb\u2022\u25e6\-\*o]\s+", "", t)
        qty = re.match(r"(\d+)\s*x\b", body, re.I)
        length = re.search(r"(:\d{2}(?:\s*-\s*:?\d{2})?)s?\b|(~?\d+(?:\.\d+)?\s*-?\s*(?:minute|min|second|sec)s?)\b", body, re.I)
        if not ((qty or length) and re.search(WORK, body, re.I)) or len(body.split()) > 16:
            if l["page"] != (rows[-1]["page"] if rows else None):
                stack = []
            continue
        while stack and (stack[-1][0] >= l["tx"] - 4 or stack[-1][2] != l["page"]):
            stack.pop()
        rows.append({"line": l["n"], "page": l["page"], "qty": int(qty.group(1)) if qty else None,
                     "length": (length.group(1) or length.group(2)) if length else None, "parent": stack[-1][1] if stack else None})
        stack.append((l["tx"], l["n"], l["page"]))
    return rows


# ---- the model ----

def ask_cli(model, system, user):
    """The same question to a cloud model through the Claude command line: no tools, one turn (the ceiling test)."""
    t0 = time.time()
    try:
        r = subprocess.run(["claude", "-p", "--model", model, "--system-prompt", system, "--tools", "", "--strict-mcp-config", "--output-format", "json"],
                           input=user, capture_output=True, text=True, timeout=900, cwd="/tmp")
        d = json.loads(r.stdout)
        m = re.search(r"\{.*\}", d.get("result") or "", re.S)
        who = ",".join(d.get("modelUsage", {}).keys())
        if d.get("is_error") or not m:
            return {"error": "no answer: " + str(d.get("result"))[:80]}, who, time.time() - t0, {"cost": d.get("total_cost_usd", 0)}
        return json.loads(m.group(0)), who, time.time() - t0, {"cost": d.get("total_cost_usd", 0)}
    except Exception as e:                                         # noqa
        return {"error": repr(e)}, None, time.time() - t0, {}


def ask(url, model, system, user, tries=2):
    if url == "claude-cli":
        return ask_cli(model, system, user)
    req = {"model": model, "temperature": 0, "max_tokens": 24000,
           "messages": [{"role": "system", "content": system}, {"role": "user", "content": user + os.environ.get("S27_SUFFIX", "")}]}
    req.update(json.loads(os.environ.get("S27_EXTRA", "{}")))     # a variant: thinking off, another limit
    body = json.dumps(req).encode()
    head = {"Content-Type": "application/json"}
    if os.environ.get("S27_KEY"):                                  # a server that asks for a key
        head["Authorization"] = "Bearer " + os.environ["S27_KEY"]
    for k in range(tries):
        try:
            t0 = time.time()
            with urllib.request.urlopen(urllib.request.Request(url.rstrip("/") + "/chat/completions", body, head), timeout=900) as r:
                ans = json.load(r)
            text = ans["choices"][0]["message"].get("content") or ""
            text = re.sub(r"<think>.*?</think>", "", text, flags=re.S)
            m = re.search(r"\{.*\}", text, re.S)
            if not m:                                              # no answer at all (thinking to the limit) is a failure, not "nothing found"
                return {"error": "no answer, finish=" + str(ans["choices"][0].get("finish_reason"))}, ans.get("model"), time.time() - t0, ans.get("usage", {})
            return json.loads(m.group(0)), ans.get("model"), time.time() - t0, ans.get("usage", {})
        except Exception as e:                                     # noqa: a spike - say what happened and go on
            err = repr(e)
    return {"error": err}, None, 0.0, {}


SYS_H = ("You read the numbered lines of a document a client sent to a studio that makes films, animation and design. "
         "You answer with JSON only and you only ever point at line numbers that are in the text.")
ASK_H = ("Some of these lines are headlines: each begins a new section of the document - a spot, a script, an approach, "
         "a list of deliverables, a part of the set or the event, the title. List the numbers of the headline lines, in order. "
         "A headline that only repeats the one of the section already running (a continuation) is NOT listed. "
         "Speakers' cues, picture descriptions, legends and body text are not headlines.\n"
         'Answer: {"headlines": [numbers]}\n\n')
SYS_D = SYS_H
ASK_D = ("Which of these lines name a piece of work the studio is to make and deliver - a video, a film, a cutdown, an animation, "
         "an asset - as an item of a list of deliverables? Script lines, descriptions of pictures, headlines and notes are NOT items. "
         "For each item give its line number, the count and the length exactly as written in that line (null when not written), "
         "and the line number of the item it is a cutdown or version of (null when it stands for itself). "
         "When the page lists nothing to deliver, answer with an empty list.\n"
         'Answer: {"items": [{"line": n, "qty": n or null, "length": "text" or null, "parent": n or null}]}\n\n')


def numbered(lines, pages):
    out, p = [], None
    for l in lines:
        if pages and l["page"] != p:
            p = l["page"]; out.append(f"--- page {p} ---")
        out.append(f"{l['n']}: {l['text']}")
    return "\n".join(out)


def run_model(decks, url, model):
    res = {"asked_for": model, "decks": {}}
    for name, lines in decks.items():
        d = {"answered_as": set(), "seconds": 0.0, "calls": 0, "cost": 0.0}
        for mode, pages in (("layout", True), ("flat", False)):
            if os.environ.get("S27_PIECES"):                       # the smaller ask: a page (flat: 30 lines) at a time
                if pages:
                    parts = [[l for l in lines if l["page"] == p] for p in sorted({l["page"] for l in lines})]
                else:
                    parts = [lines[i:i + 30] for i in range(0, len(lines), 30)]
                got, last = [], None
                for part in parts:
                    lead = ("These lines continue a document. " + (f'The headline of the section running before them: "{last}". ' if last else "They are its beginning. "))
                    a, who, s, u = ask(url, model, SYS_H, lead + ASK_H + numbered(part, False)); d["cost"] += u.get("cost", 0) or 0
                    if "error" in a: d.setdefault("errors", []).append(a["error"])
                    ns = [n for n in (a.get("headlines") or []) if isinstance(n, int)]
                    got += ns
                    by = {l["n"]: l["text"] for l in part}
                    if ns and ns[-1] in by: last = by[ns[-1]]
                    d["answered_as"].add(who); d["seconds"] += s; d["calls"] += 1
                d["sections_" + mode] = got
                continue
            a, who, s, u = ask(url, model, SYS_H, ASK_H + numbered(lines, pages)); d["cost"] += u.get("cost", 0) or 0
            d["sections_" + mode] = a.get("headlines", []) if isinstance(a, dict) else []
            if "error" in a: d.setdefault("errors", []).append(a["error"])
            d["answered_as"].add(who); d["seconds"] += s; d["calls"] += 1
        items = []
        for p in sorted({l["page"] for l in lines}):
            a, who, s, u = ask(url, model, SYS_D, ASK_D + numbered([l for l in lines if l["page"] == p], False)); d["cost"] += u.get("cost", 0) or 0
            if "error" in a: d.setdefault("errors", []).append(a["error"])
            for it in (a.get("items") or []):
                if isinstance(it, dict) and isinstance(it.get("line"), int):
                    items.append(it)
            d["answered_as"].add(who); d["seconds"] += s; d["calls"] += 1
        d["deliverables"] = items
        d["answered_as"] = sorted(x for x in d["answered_as"] if x)
        res["decks"][name] = d
    return res


# ---- scoring ----

def score_sections(lines, found, key, neutral, cont):
    by_n = {l["n"]: l for l in lines}
    hit, wrong, used, ok_lines = set(), [], set(), set()
    for n in sorted(x for x in found if isinstance(x, int)):
        l = by_n.get(n)
        if l is None:
            wrong.append((n, "no such line")); continue
        if l["page"] in neutral:
            continue
        prev = by_n.get(n - 1)                                     # the second line of a headline set over two or three lines
        if prev and (n - 1) in ok_lines and prev["page"] == l["page"] and abs(prev["h"] - l["h"]) < 0.5:
            ok_lines.add(n); continue
        k = next((i for i, e in enumerate(key) if e["page"] == l["page"] and e["has"] in norm(l["text"]) and i not in used), None)
        if k is None:
            wrong.append((n, f"p{l['page']} {l['text'][:50]}"))
        else:
            used.add(k); hit.add(k); ok_lines.add(n)
    missed = [f"p{e['page']} {e['has']}" for i, e in enumerate(key) if i not in hit]
    return hit, wrong, missed


def length_ok(a, b):
    f = lambda s: re.sub(r"[^0-9a-z:\-]", "", (s or "").lower()).rstrip("s")
    return f(a) == f(b) or (f(b) and f(b) in f(a))


def score_deliv(lines, rows, key):
    by_n = {l["n"]: l for l in lines}
    hit, wrong, used, fields = {}, [], set(), 0
    key_lines = {}
    for r in rows:
        l = by_n.get(r.get("line"))
        if l is None:
            wrong.append((r.get("line"), "no such line")); continue
        k = next((e for e in key if e["page"] == l["page"] and e["has"] in norm(l["text"]) and e["id"] not in used
                  and length_ok(l["text"], e["length"])), None)
        if k is None:
            wrong.append((r["line"], f"p{l['page']} {l['text'][:50]}")); continue
        used.add(k["id"]); hit[k["id"]] = r; key_lines[k["id"]] = r["line"]
    for kid, r in hit.items():
        k = next(e for e in key if e["id"] == kid)
        ok = (r.get("qty") == k["qty"]) and length_ok(str(r.get("length")), k["length"]) and \
             ((k["parent"] is None and r.get("parent") in (None, 0)) or (k["parent"] is not None and r.get("parent") == key_lines.get(k["parent"])))
        fields += ok
    return set(hit), wrong, [f"p{e['page']} {e['has']} {e['length']}" for e in key if e["id"] not in hit], fields


def pct(a, b):
    return "-" if not b else f"{100 * a / b:.0f}%"


def report(decks, key, model=None):
    tot = {}
    def add(what, who, hit, n_key, wrong, n_found):
        t = tot.setdefault((what, who), [0, 0, 0, 0]); t[0] += hit; t[1] += n_key; t[2] += wrong; t[3] += n_found
    for name, lines in decks.items():
        ks, kd = key["sections"][name], key["deliverables"][name]
        neutral, cont = key["neutral_pages"][name], key["continuation_pages"][name]
        m = model["decks"][name] if model else None
        print(f"\n== {name}: {len(lines)} lines, {len(ks)} sections and {len(kd)} deliverables in the key")
        for mode, fn in (("layout", rules_sections_layout), ("flat", rules_sections_flat)):
            r = fn(lines)
            sets = {"rules": r}
            if m:
                sets["model"] = m["sections_" + mode]; sets["both"] = sorted(set(r) | set(m["sections_" + mode]))
            for who, found in sets.items():
                hit, wrong, missed = score_sections(lines, found, ks, neutral, cont)
                add("sections " + mode, who, len(hit), len(ks), len(wrong), len(found))
                print(f"  sections {mode:6} {who:5}: found {len(hit)}/{len(ks)}, not in the key {len(wrong)}" + (f"   missed: {missed}" if missed else "") + (f"   extra: {[w[1] for w in wrong]}" if wrong else ""))
        r = rules_deliverables(lines)
        sets = {"rules": r}
        if m:
            sets["model"] = m["deliverables"]
            seen = {x["line"] for x in r}; sets["both"] = r + [x for x in m["deliverables"] if x["line"] not in seen]
        for who, rows in sets.items():
            hit, wrong, missed, fields = score_deliv(lines, rows, kd)
            add("deliverables", who, len(hit), len(kd), len(wrong), len(rows)); tot.setdefault(("fields", who), [0, 0, 0, 0])[0] += fields; tot[("fields", who)][1] += len(kd)
            print(f"  deliverables    {who:5}: found {len(hit)}/{len(kd)} (count, length and parent all right: {fields}), not in the key {len(wrong)}" + (f"   missed: {missed}" if missed else "") + (f"   extra: {[w[1] for w in wrong]}" if wrong else ""))
        if m:
            print(f"  model: answered as {m['answered_as']}, {m['calls']} calls, {m['seconds']:.0f} s, cost {m.get('cost', 0):.2f}" + (f", errors {m['errors']}" if m.get("errors") else ""))
    print("\n== both decks")
    for (what, who), (hit, n, wrong, found) in tot.items():
        if what == "fields":
            print(f"  rows right in every field  {who:5}: {hit}/{n}")
        else:
            print(f"  {what:16} {who:5}: recall {pct(hit, n)} ({hit}/{n}), of its {found} answers {wrong} not in the key")


def main():
    mode, root = sys.argv[1], Path(sys.argv[2])
    key = json.loads((root / "key.json").read_text())
    decks = {p.stem: clean(read_lines(p)) for p in sorted((root / "src").glob("*.pdf"))}
    (root / "out").mkdir(exist_ok=True)
    for name, lines in decks.items():
        (root / "out" / f"{name}-lines.txt").write_text("\n".join(f"{l['n']}\tp{l['page']}\th{l['h']:.1f}\tx{l['tx']:.0f}\ty{l['y']:.0f}\t{l['text']}" for l in lines))
    model = None
    if mode == "model":
        url, name = sys.argv[3], sys.argv[4]
        out = root / "out" / ("model-" + re.sub(r"[^a-z0-9.]+", "-", name.lower()) + os.environ.get("S27_TAG", "") + ".json")
        model = json.loads(out.read_text()) if out.exists() and "--again" not in sys.argv else run_model(decks, url, name)
        out.write_text(json.dumps(model, indent=1))
    report(decks, key, model)


if __name__ == "__main__":
    main()

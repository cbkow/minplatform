#!/usr/bin/env python3
"""S27, second question: mentions of the studio's own kind of work in a client's document.
A list of flags (the owner's, kept outside the repository: <dir>/flags.json, {"Flag": ["word", ...]}) is matched as
words; then a model is asked, a page at a time, which lines mention such work, answering with line numbers and flags.

  mentions.py <dir> words
  mentions.py <dir> model <url|claude-cli> <model> [--again]
  mentions.py <dir> compare <saved name> <saved name> ...     (words and every saved answer, line by line)
  mentions.py <dir> group <saved name> <url|claude-cli> <model>   (the passages gathered into asks: one per thing to make)
  mentions.py <dir> curate <saved name>                       (the list a person would read: by flag, passages, repeats as one)
"""
import json, re, sys
from pathlib import Path
from breakdown import read_lines, clean, ask, numbered

SYS = ("You read the numbered lines of a document a client sent to a studio that makes motion graphics, animation and "
       "visual effects. You answer with JSON only and you only ever point at line numbers that are in the text.")


def prompt(flags):
    return ("The studio keeps a list of flags for the kinds of work it does: " + ", ".join(flags) + ".\n"
            "Which of these lines mention something the studio's motion graphics or effects team would have to make or "
            "handle - text or a title set on the picture, a graphic, an animation, a logo, an interface, the content of a "
            "screen or a device, a made or composited element, a transition that is a graphic - whether or not a word of "
            "the list is used? Give each such line with the flags that fit it (only names from the list). "
            "The flag AI is only for how the work is to be made, not for a story about AI. A figure of speech, spoken "
            "dialogue, and a camera or acting direction with nothing to make are NOT mentions. Nor is a heading of the "
            "document itself (the name of a section, a script or an approach): Title is for text that is to appear in "
            "the picture. Inside the description of a screen, the line that says there is a screen is the mention, not "
            "every line of what the footage on it shows. When a mention runs over several lines, give every line of it. "
            "When the page holds none, answer with an empty list.\n"
            'Answer: {"mentions": [{"line": n, "flags": ["name", ...]}]}\n\n')


def words(lines, flags):
    out = {}
    for l in lines:
        for f, ws in flags.items():
            for w in ws:
                if re.search(r"(?<![A-Za-z0-9])" + re.escape(w) + r"(?![A-Za-z0-9])", l["text"], 0 if w.isupper() or w[:1].isupper() else re.I):
                    out.setdefault(l["n"], set()).add(f)
    return {n: sorted(v) for n, v in out.items()}


def run(decks, flags, url, model):
    res = {"asked_for": model, "decks": {}}
    for name, lines in decks.items():
        d = {"mentions": {}, "seconds": 0.0, "calls": 0, "errors": [], "answered_as": set(), "cost": 0.0}
        for p in sorted({l["page"] for l in lines}):
            part = [l for l in lines if l["page"] == p]
            a, who, s, u = ask(url, model, SYS, prompt(flags) + numbered(part, False))
            d["seconds"] += s; d["calls"] += 1; d["answered_as"].add(who); d["cost"] += u.get("cost", 0) or 0
            if "error" in a: d["errors"].append(f"p{p}: {a['error']}")
            here = {l["n"] for l in part}
            for m in (a.get("mentions") or []):
                if isinstance(m, dict) and isinstance(m.get("line"), int):
                    if m["line"] not in here: d["errors"].append(f"p{p}: line {m['line']} is not on the page")
                    else: d["mentions"][str(m["line"])] = [f for f in (m.get("flags") or []) if f in flags]
        d["answered_as"] = sorted(x for x in d["answered_as"] if x)
        res["decks"][name] = d
    return res


ASK_G = ("Below are numbered passages from one document; each was marked as mentioning work for the studio's motion "
         "graphics or effects team. Gather them into ASKS: one ask per distinct thing the studio would have to make or "
         "handle (one graphic device, one animated sequence, one character, the text set on the picture, the content of "
         "one kind of screen...). Passages that speak of the same thing - on other pages, in another version of a script, "
         "in other words - belong to ONE ask, also when they were found under different words. Give each ask a name of "
         "two to six words and one sentence saying what is asked for, using only what the passages say. A passage that "
         "on reading asks for nothing to be made goes into not_work. Every passage number appears exactly once.\n"
         'Answer: {"asks": [{"name": "...", "summary": "...", "passages": [numbers]}], "not_work": [numbers]}\n\n')


def passages_of(lines, m):
    out, cur = [], None
    for l in lines:
        if l["n"] in m:
            if cur and l["n"] == cur["last"] + 1 and l["page"] == cur["page"]:
                cur["text"] += " " + l["text"]; cur["last"] = l["n"]; cur["flags"] |= set(m[l["n"]])
            else:
                cur = {"page": l["page"], "first": l["n"], "last": l["n"], "text": l["text"], "flags": set(m[l["n"]])}; out.append(cur)
    return out


def group(root, decks, w, src, url, model):
    got = json.loads(saved(root, src).read_text())
    out, stats = [f"# The asks, gathered by {model} from the passages {src} and the word list found", ""], []
    for name, lines in decks.items():
        m = {int(k): set(v) for k, v in got["decks"][name]["mentions"].items()}
        for n, fl in w[name].items(): m.setdefault(n, set()).update(fl)
        ps = passages_of(lines, m)
        text = "\n".join(f"{i}: (page {p['page']}; {', '.join(sorted(p['flags'])) or '-'}) {p['text']}" for i, p in enumerate(ps, 1))
        a, who, secs, u = ask(url, model, SYS, ASK_G + text)
        if "error" in a:
            out += [f"## {name}: no answer ({a['error']})", ""]; stats.append(f"{name}: no answer, {secs:.0f} s"); continue
        seen, bad = [], 0
        asks = [x for x in (a.get("asks") or []) if isinstance(x, dict)]
        for x in asks:
            x["passages"] = [i for i in (x.get("passages") or []) if isinstance(i, int)]
            bad += sum(1 for i in x["passages"] if not 1 <= i <= len(ps)); seen += x["passages"]
        nw = [i for i in (a.get("not_work") or []) if isinstance(i, int)]
        missing = sorted(set(range(1, len(ps) + 1)) - set(seen) - set(nw)); twice = sorted({i for i in seen + nw if (seen + nw).count(i) > 1})
        stats.append(f"{name}: {len(ps)} passages -> {len(asks)} asks, {len(nw)} set aside as not work; left out {len(missing)}, used twice {len(twice)}, numbers not in the list {bad}; {secs:.0f} s, answered as {who}")
        out += [f"## {name}: {len(ps)} passages, {len(asks)} asks", ""]
        for x in asks:
            good = [ps[i - 1] for i in x["passages"] if 1 <= i <= len(ps)]
            pages = sorted({p["page"] for p in good}); flags = sorted(set().union(*[p["flags"] for p in good])) if good else []
            out += [f"### {x.get('name')}", f"{x.get('summary')}", f"*pages {', '.join(map(str, pages))} - {len(good)} passages - {', '.join(flags)}*", ""]
            out += [f"- p{p['page']}: {p['text'][:200]}" for p in good] + [""]
        if nw: out += ["### set aside as not work"] + [f"- p{ps[i-1]['page']}: {ps[i-1]['text'][:160]}" for i in nw if 1 <= i <= len(ps)] + [""]
        if missing: out += ["### left out by the model"] + [f"- p{ps[i-1]['page']}: {ps[i-1]['text'][:160]}" for i in missing] + [""]
    dest = root / "out" / ("asks-" + re.sub(r"[^a-z0-9.]+", "-", model.lower()) + ".md")
    dest.write_text("\n".join(out)); print("\n".join(stats)); print("\n".join(o for o in out if o.startswith("###"))); print(dest)


def saved(root, name):
    return root / "out" / ("mentions-" + re.sub(r"[^a-z0-9.]+", "-", name.lower()) + ".json")


def main():
    root, mode = Path(sys.argv[1]), sys.argv[2]
    flags = json.loads((root / "flags.json").read_text())
    decks = {p.stem: clean(read_lines(p)) for p in sorted((root / "src").glob("*.pdf"))}
    w = {name: words(lines, flags) for name, lines in decks.items()}
    if mode == "group":
        return group(root, decks, w, sys.argv[3], sys.argv[4], sys.argv[5])
    if mode == "curate":
        got = json.loads(saved(root, sys.argv[3]).read_text())
        out = [f"# Mentions, as {sys.argv[3]} and the word list found them", ""]
        for name, lines in decks.items():
            m = {int(k): set(v) for k, v in got["decks"][name]["mentions"].items()}
            for n, fl in w[name].items(): m.setdefault(n, set()).update(fl); 
            src = {n: ("both" if str(n) in got["decks"][name]["mentions"] and n in w[name] else "model" if str(n) in got["decks"][name]["mentions"] else "words") for n in m}
            passages, cur = [], None                                # lines that follow each other on a page are one passage
            for l in lines:
                if l["n"] in m:
                    if cur and l["n"] == cur["last"] + 1 and l["page"] == cur["page"]:
                        cur["text"] += " " + l["text"]; cur["last"] = l["n"]; cur["flags"] |= m[l["n"]]; cur["src"].add(src[l["n"]])
                    else:
                        cur = {"page": l["page"], "last": l["n"], "text": l["text"], "flags": set(m[l["n"]]), "src": {src[l["n"]]}}; passages.append(cur)
            merged = {}                                             # the same words on several pages are one entry
            for p in passages:
                e = merged.setdefault(re.sub(r"\W+", " ", p["text"].lower()).strip(), dict(p, pages=[]))
                e["pages"].append(p["page"]); e["flags"] |= p["flags"]; e["src"] |= p["src"]
            out += [f"## {name}: {len(m)} lines, {len(passages)} passages, {len(merged)} entries", ""]
            for f in flags:
                es = [e for e in merged.values() if f in e["flags"]]
                if es:
                    out.append(f"### {f} ({len(es)})")
                    out += [f"- p{', p'.join(str(x) for x in e['pages'])}{'' if 'model' in e['src'] or 'both' in e['src'] else ' (word only)'}: {e['text']}" for e in es]
                    out.append("")
            none = [e for e in merged.values() if not e["flags"]]
            if none: out += [f"### no flag given ({len(none)})"] + [f"- p{e['pages'][0]}: {e['text']}" for e in none] + [""]
        dest = root / "out" / ("curated-" + re.sub(r"[^a-z0-9.]+", "-", sys.argv[3].lower()) + ".md")
        dest.write_text("\n".join(out)); print("\n".join(o for o in out if o.startswith("#"))); print(dest)
        return
    if mode == "model":
        url, name = sys.argv[3], sys.argv[4]
        out = saved(root, name)
        res = json.loads(out.read_text()) if out.exists() and "--again" not in sys.argv else run(decks, flags, url, name)
        out.write_text(json.dumps(res, indent=1))
        names = [name]
    else:
        names = sys.argv[3:]
    got = {n: json.loads(saved(root, n).read_text()) for n in names}
    cols = ["words"] + names
    for name, lines in decks.items():
        sets = {"words": set(w[name])} | {n: {int(k) for k in got[n]["decks"][name]["mentions"]} for n in names}
        print(f"== {name}: {len(lines)} lines; " + "; ".join(f"{c} {len(sets[c])}" for c in cols))
        for n in names:
            d = got[n]["decks"][name]
            print(f"   {n}: {d['calls']} calls, {d['seconds']:.0f} s, answered as {d['answered_as']}, errors {d['errors']}")
        for l in lines:
            if any(l["n"] in s for s in sets.values()):
                marks = " ".join(("X" if l["n"] in sets[c] else ".") for c in cols)
                fl = set(w[name].get(l["n"], []))
                for n in names: fl |= set(got[n]["decks"][name]["mentions"].get(str(l["n"]), []))
                print(f"  {marks}  p{l['page']:<2} #{l['n']:<3} [{', '.join(sorted(fl))}] {l['text'][:110]}")
        for c in cols:
            npass, last = 0, None
            for l in lines:
                if l["n"] in sets[c]:
                    if last is None or l["n"] != last[0] + 1 or l["page"] != last[1]: npass += 1
                    last = (l["n"], l["page"])
            print(f"   {c}: {len(sets[c])} lines in {npass} passages")
        for i, a in enumerate(cols):
            for b in cols[i + 1:]:
                print(f"   {a} and {b}: both {len(sets[a] & sets[b])}, only {a} {len(sets[a] - sets[b])}, only {b} {len(sets[b] - sets[a])}")


if __name__ == "__main__":
    main()

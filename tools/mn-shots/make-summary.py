#!/usr/bin/env python3
"""make-summary.py <list.json> - a made-up summary of the demo collection, for the manual's pictures: the lines are
looked up by their words in the list minNotes printed (`--job-list`), so the links are real ones."""
import json, sys
notes = json.load(open(sys.argv[1]))["notes"]
def find(title, words):
    for n in notes:
        if n["title"] != title: continue
        slide = page = None
        for b in n["blocks"]:
            t = b.get("text", "")
            if b["kind"] == "heading" and t.startswith("Slide "): slide = t.split()[1].rstrip(":")
            if b["kind"] == "heading" and t.startswith("Page "): page = t.split()[1]
            if words.lower() in t.lower():
                where = f", row {b['row']}" if b["kind"] == "row" else f", slide {slide}" if slide else f", page {page}" if page else ""
                return f"- [{title}{where}]({b['link']}): {t[:88]}"
    sys.exit(f"not found: {title}: {words}")
asks = [("Hold the lantern glow", "The glow of the lanterns should stay two frames longer on the cuts to the workshop. *Animation*",
         [("Look deck", "Hold the glow"), ("Review - Reel 2", "left after them")]),
        ("Logo with the last boat", "The logo comes in with the last boat of the harbour shot, not before it. *Logo*", [("Look deck", "Can the logo")]),
        ("Web master first", "The web master is delivered first; the festival master follows a week later. *Delivery*",
         [("Look deck", "Web master first"), ("Delivery spec", "Web:"), ("Schedule", "TW_060")])]
out = ["# Summary of asks", "", f"{len(asks)} asks from 4 documents: Look deck, Delivery spec, Review - Reel 2, Schedule. Written by an assistant from the imported documents; each line below links to its place.", ""]
for name, what, lines in asks: out += [f"## {name}", "", what, ""] + [find(t, w) for t, w in lines] + [""]
print("\n".join(out))

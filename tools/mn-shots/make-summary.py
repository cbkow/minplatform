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
asks = [("Lanterns carry the warmth", "The lanterns are the film's only warm light; the workshop shot is where it shows most. *Look*",
         [("Kickoff", "only warm light"), ("Schedule", "TW_040")]),
        ("Reviews twice a week", "Reviews are held on Tuesdays and Fridays; the notes on a reel are what is left after them. *Review*",
         [("Kickoff", "Tuesdays and Fridays"), ("Review - Reel 2", "left after them")]),
        ("Web master first", "The web master is delivered first, in the first week of April. *Delivery*",
         [("Delivery spec", "Web:"), ("Schedule", "TW_060"), ("Kickoff", "first week of April")])]
out = ["# Summary of asks", "", f"{len(asks)} asks from 4 documents: Kickoff, Schedule, Review - Reel 2, Delivery spec. Each line below links to its place.", ""]
for name, what, lines in asks: out += [f"## {name}", "", what, ""] + [find(t, w) for t, w in lines] + [""]
print("\n".join(out))

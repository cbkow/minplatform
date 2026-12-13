---
name: minnotes-import
description: Import Google Sheets, Docs and Slides (or XLSX, DOCX, PPTX, PDF, Markdown and CSV files already on disk) into a new minNotes collection, with their pictures, and optionally write a summary of asks whose lines link to the exact rows and paragraphs. Use when the user asks to bring a job's documents, a Drive folder, a tracker sheet or a brief into minNotes, to "import this into minNotes", or to summarise what a client's documents ask for inside minNotes. macOS only.
---

# Import documents into minNotes

Google files are found with the Drive connector, downloaded by Chrome from Google's own export address, and imported
by minNotes itself, so pictures in cells and pages arrive whole. The summary is an ordinary note written afterwards
from the list of blocks minNotes prints.

Everything mechanical is in `scripts/job.py` (standard library, run with `python3`). Do not rebuild its steps by hand,
and never type a `minnotes:` link yourself: the script copies links from minNotes' list.

## Before anything else: three questions

Ask them in one message, at the start of EVERY run. There is no stored default for any. Skip a question the request
has already answered ("summarise what I have open" answers 1 and 3 and makes 2 moot).

1. **Where**: a NEW collection, or the collection OPEN in minNotes now.
2. **What to import**: a Drive folder, file names, links, or files on disk - or nothing, when the open collection is
   only to be summarised.
3. **Summary of asks: yes or no.**

## The open collection

When the answer to 1 is the open collection, the running minNotes does the work: what is not saved there yet counts,
and what is made shows at once. Step 2 below is replaced by

```
python3 scripts/job.py attach
```

which prints the job's paths as `place` does. Exit 6: no collection is open - ask the user to open it. Exit 7: several
are open - it lists them; ask which and pass that path to `attach`. Exit 8: the collection was never saved - ask the
user to save it first.

- **Adding documents**: steps 1, 3 and 4 as below. They go into a folder named for the import ("Import 2026-12-13");
  nothing that was in the collection is moved, changed or removed. After step 4 the list holds EVERY document of the
  collection, so a summary (step 5) covers what was there and what was added.
- **Summarising only**: no steps 1, 3 or 4. Run `python3 scripts/job.py list <job.json>`, then step 5.
- A summary is ADDED at the head of the collection, with the day in its name; an earlier summary is kept. Say so, and
  that the user can delete the old one. Earlier summaries are not among the lines a new one is written from.
- Step 6 is not needed: the collection is open. Tell the user the changes are in minNotes and NOT yet saved to the
  file - saving is theirs.
- Canvases are not listed or summarised.
- Exit 9 from any step: the open minNotes did not answer - it is older than walk bundle b161 / minNotes 3.0.5, or a
  question is open in its window.

## Steps

### 1. Find the files

Search with the Drive connector (`search_files`). Show the user the list you found - title, kind, size when known -
and which of them will be imported. A file is imported when it is a Google Sheet, a Google Doc, or a file of a kind
minNotes reads (xlsx, ods, docx, odt, rtf, md, csv, tsv, txt, html, pdf), or a deck (Google Slides, pptx). If the request was a named file or folder and the match is
plain, go on; if several things fit, ask which.

Do not read the files' contents through the Docs or Sheets connectors. They return no pictures and cost far more than
the download.

### 2. Name and place

```
python3 scripts/job.py place "<suggested name>"
```

This opens the system's save panel on the user's screen; tell them it is up. It prints the job's folder and the path
of `job.json`, which every later step takes. Exit 3 means the user cancelled: stop. Exit 4 means the folder is in
use: ask again.

### 3. Download

Needs Claude in Chrome (`claude --chrome`). Take the time first, then open each export address in a tab; the file
lands in `~/Downloads` with no prompt.

```
date +%s
```

| Kind | Address |
|---|---|
| Sheet | `https://docs.google.com/spreadsheets/d/<id>/export?format=xlsx` |
| Doc | `https://docs.google.com/document/d/<id>/export?format=docx` |
| Slides | `https://docs.google.com/presentation/d/<id>/export/pptx` |
| A file stored in Drive | `https://drive.google.com/uc?export=download&id=<id>` |

Then, with the titles exactly as Drive gave them:

```
python3 scripts/job.py collect <job.json> <the time> "<title>" "<title>" ...
```

It waits for each download to finish (up to ten minutes, `JOB_WAIT` in seconds to change it), moves it into
`Sources`, and lists what it did not find. A 100 MB sheet takes about two minutes.

When the browser tools answer that the extension is not connected, do not give up at the first answer:

1. Check that Chrome is running (`pgrep -x "Google Chrome"`). If it is not, start it (`open -a "Google Chrome"`) and
   wait a few seconds.
2. Ask for the tab list again, up to three times a few seconds apart. A connection that dropped usually comes back on
   the second try.
3. Only then tell the user, and offer the two ways on: they download the files themselves (File > Download in each),
   after which `collect` with the same titles or `add` with the paths takes over; or they start the session again with
   `claude --chrome`. A session started without the browser tools cannot gain them from inside.

Close every tab you opened. Files already on disk go in with:

```
python3 scripts/job.py add <job.json> <file> ...
```

### 4. Import

```
python3 scripts/job.py import <job.json>
```

Prints each note with its number of blocks and `pictures_not_found`. Report any picture count above zero and
anything under `not_imported`; do not hide them.

A PDF is an entry of its own: selecting it shows the PDF where a note would be, and its pages' words are kept with
the entry, so a summary's link ("<name>, page 5") opens the PDF at that page. A PDF of scans has no words to cite: say
so when one was imported.

A deck is converted first: `Decks/<deck>/` in the job's folder holds it as plain HTML with its animated pictures
moving. In the collection the deck is an entry of its own, beside the notes: selecting it shows the deck itself, live,
where a note would be, with a strip of small slides, zoom and find. The words of its slides are kept with the entry,
so Search finds them and a summary's link ("<deck>, slide 3") opens the deck at that slide. This needs Node and Chrome on the machine; the converter's packages are installed once into
`~/.cache/minnotes-import/deck-tools`, and typefaces are fetched from Google Fonts by name (nothing of the deck's
content is sent). Under `decks` the step reports each deck: report `not_drawn`, `errors`, and `fonts_not_found`
other than Arial or another font every system has. A 46-slide deck of 500 MB took 17 seconds. The picture is the
converter's drawing of the slide, close to the original, not a copy of it: say so once when a deck was imported.

### 5. The summary (only when the answer was yes)

Read the imported text as numbered lines. Words of the flag list are marked in brackets as hints.

```
python3 scripts/job.py lines <job.json>            # all
python3 scripts/job.py lines <job.json> 1 400      # a part, for a long job
```

Read every line, in parts of about 400 when there are more. Then gather ASKS: one ask per distinct thing the studio's
motion graphics or effects team would have to make or handle - text or a title set on the picture, a graphic, an
animation, a logo, an interface, the content of a screen or device, a composited element. Rules that held in tests:

- A mention counts whether or not a flag word is used; a flag word alone does not make a mention (a figure of
  speech, spoken dialogue, a camera or acting direction, the document's own headings are not asks).
- Lines that speak of the same thing, in other rows or other documents, are ONE ask with several lines.
- In a tracker sheet where every row is a deliverable, group rows by what is to be made (a kind of title, a
  format), not one ask per row, unless there are few rows.
- Rules to follow (a style guide's "always", "never") are not asks. Put them in one last ask named "Rules to follow"
  when there are any.
- Use only what the lines say. No guesses about deadlines, counts or formats that are not written there.

Write `asks.json` into the job's `.job` folder:

```json
{"asks": [{"name": "two to six words", "what": "One sentence saying what is asked for.", "flags": ["Title", "Legal"], "lines": [14, 15, 62]}]}
```

`flags` takes names from the flag list only. Then:

```
python3 scripts/job.py write <job.json> <asks.json>
```

It writes `Summary.md` with a link for every line and imports it as the note "Summary", first in the list.

### 6. Open and report

```
python3 scripts/job.py open <job.json>
```

Tell the user: where the job is, the notes made with their block counts, pictures not found, files kept but not
imported, and for a summary the number of asks. When a summary was written the collection opens with it in a column beside the page:
a link pressed there opens its row or paragraph in the page, and View > Back returns.

## The flag list

The first of these that exists is used: `<job>/.job/flags.json`, `~/.config/minnotes-import/flags.json`, the
`flags.json` beside this file. Its form is `{"Flag": ["word", "words", ...]}`; a word starting with a capital is
matched with its case. When the user wants a flag added, edit their own file under `~/.config`, not the one shipped
here.

## What this does not do

- A deck's slide transitions, videos and speaker notes are not carried; a slide the converter cannot draw is named.
- Comments in a Google Doc are not read.
- Chips in a sheet's dropdowns arrive without their colours; the cell's own fill is kept.
- Nothing is imported into a collection that exists; each run makes a new one.
- Nothing is sent anywhere. The files stay in the job's folder; their text passes through the assistant only for
  the summary.

## Which minNotes is used

`MINNOTES_BIN` when set, else the newest walk bundle from b161 on, else the installed minNotes from 3.0.5 on. Older
versions have no import without a window and are refused.

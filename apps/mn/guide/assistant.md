---
title: Import with an Assistant
layout: default
nav_order: 11
---

# Import with an Assistant

minNotes comes with a skill for Claude Code, **minnotes-import**. With it an
assistant brings a job's documents into a collection for you: it finds them
in Google Drive, downloads them, has minNotes import them, and can write a
summary of what they ask for, each line a link to its place.

It is the one way a presentation becomes a [deck](collections.md#pdfs-and-decks)
in a collection, and the usual way a [summary](collections.md#summaries)
is written.

The skill runs on macOS.

## What you need

- minNotes 3.0.5 or later.
- [Claude Code](https://claude.com/claude-code), started with its Chrome
  connection (`claude --chrome`), and Google Chrome signed in to the Google
  account that can open the files.
- The Google Drive connector in Claude, to find the files.
- For decks: Node.js. The converter's own packages are installed the first
  time a deck is imported.

The skill is a folder, `skills/minnotes-import`, in the
[minplatform repository](https://github.com/cbkow/minplatform). Copy or link
it into `~/.claude/skills`.

## Asking

Ask in plain words. For example:

- "Import the Tidewater folder from my Drive into minNotes, with a summary."
- "Add this sheet to the collection I have open in minNotes."
- "Summarise the collection I have open in minNotes."

The assistant asks what it was not told: where the documents go (a new
collection, or the one open in minNotes), what to import, and whether you
want a summary.

## What is imported

| From | What it becomes |
|---|---|
| Google Sheets, Excel, OpenDocument sheets | A note with a table per sheet; see [Import](import.md) |
| Google Docs, Word, OpenDocument text, RTF | A note |
| Markdown, text, CSV, TSV, web pages | A note |
| PDF | A PDF entry |
| Google Slides, PowerPoint | A deck |

Google's own files are downloaded as Excel, Word and PowerPoint files by
Chrome, from Google's export address. Pictures in cells and pages arrive
with them.

## A new collection

The system's save panel asks for a name and a place. The assistant makes a
folder there:

| In the folder | What it is |
|---|---|
| `<name>.mnd` | The collection |
| `minNotes Media` | Pictures and PDFs the notes show |
| `Sources` | The files as they were downloaded |
| `Decks` | Each deck as web pages |

The folder can be moved or copied as a whole. When the import is done the
collection opens in minNotes, with the summary beside the page when one was
written.

## The collection you have open

The assistant can work on the collection that is open in minNotes. minNotes
itself does the importing, so what you have not saved yet counts and what
is added shows at once.

- New documents go into a folder named for the import, such as
  "Import 2026-12-13". Nothing that was in the collection is moved, changed
  or removed.
- A summary covers every document of the collection: those that were there
  and those just added. Canvases are left out.
- A new summary is added at the top, with the day in its name, and shown
  beside the page. An earlier summary is kept; delete it when you no longer
  want it.
- The changes are in minNotes and not saved to the document. Saving is
  yours.
- A collection that was never saved is refused: save it first, so there is
  a folder to keep the sources beside.

## Decks

A presentation is converted to web pages, a page a slide, with its animated
pictures moving. Typefaces the deck names are fetched from Google Fonts by
name; nothing of the deck's content is sent. A typeface that is not there
is taken from the deck's own file when it carries one, and the assistant
names any it could not find.

The slides are the converter's drawing of the deck, close to the original
and not a copy of it. Videos, transitions and speaker notes are not carried.

## Summaries

The assistant writes the summary from the words of the imported documents.
Each ask has a line or two saying what is wanted, then the places it came
from as links: "Schedule, row 12", "Brief, page 3", "Deck, slide 5". Press
a link to open that place in the page.

A summary is an assistant's reading of the documents. Check it against the
places it links to before you rely on it.

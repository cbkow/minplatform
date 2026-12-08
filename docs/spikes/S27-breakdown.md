# S27 - a breakdown of a client's document: rules alone, and what a local model adds (2026-12-07)

**Why.** The owner's idea of 2026-12-07 for minNotes: documents a client sends (briefs, decks, scripts) are dropped
onto a job, and beside them stands one working table of the spots or tasks they describe - lengths, cutdowns, specs,
dates - with every cell pointing at the page it came from. Two layers are thought of: rules that need no model, and,
optionally, a model behind an address the user sets, asked narrow questions and only ever pointing at lines that
exist. Before any of it is designed, one thing has to be known: is the model layer worth wiring in at all?

**The question.** On two real decks, with an answer key made by hand first: how many of the sections and of the
listed deliverables do rules alone find, and how many more does a local model add without inventing any?

**Pass bar** (for "the model layer is worth wiring in"; written before anything ran). All three:

1. rules and model together find **90 % or more** of the key's sections and of its deliverables;
2. the model adds **10 points or more** of recall over the rules alone, on sections or on deliverables, in at least
   one of the two readings below;
3. the model's own answers hold **no invented deliverable** (every row it names is in the key) and **80 % or more**
   of the headlines it names are in the key.

Two readings of the same decks: **with the layout** (each line's page, place and type size, as a PDF gives them) and
**flat** (the lines in order with no pages and no sizes - what a document whose headlines are not formatted as
headlines looks like to a program).

**Time box.** One afternoon.

**What is tried** (`spikes/s27-breakdown/breakdown.py`, Python with no packages; the decks, the key and every output
are under the ignored `fixtures/breakdown/`). Lines are read with `pdftotext -bbox-layout`. The rules: lines that
repeat on three or more pages are dropped as running text; a page with very little text is a divider and its text a
headline; otherwise the largest short line near the top is one; flat, a short line in capitals or one that starts
with a section word is one. A deliverable is a line with a count ("1x") or a length (":30") and a word for a piece
of work; its indent gives the line it is a cutdown of. The model (LM Studio on a Mac Studio, the common chat
interface, temperature 0) gets numbered lines and answers with line numbers only: once for headlines over a whole
deck, once per page for deliverables.

**What is NOT tried.** Any document but two decks made in the same slide program; a DOCX; a scanned page; the
comparison of two versions of one document; names of one spot spelled two ways; anything a picture or a colour
carries; the app's own PDF reader (`min-pdf` gives the same boxes per character); a cloud model.

## Verdict: FAIL by the bar as written (2026-12-07) - and what the numbers say all the same

Two decks, 16 and 15 pages, exported from a slide program; the key holds 28 sections and 10 listed deliverables (all
ten on one page of one deck; the other deck lists none). The model: a 35 B local model on a Mac Studio, reached over
the network; a 110 GB model was run on the same questions for comparison.

| | rules alone | the 35 B model alone | both |
|---|---|---|---|
| Sections, with the layout | 25 of 28 (89 %), 3 wrong answers | 24 of 28 (86 %), 7 wrong of 38 | 26 of 28 (93 %), 7 wrong |
| Sections, flat | 16 of 28 (57 %), 16 wrong of 36 | 23 of 28 (82 %), 13 wrong of 43 | 25 of 28 (89 %), 21 wrong |
| Listed deliverables | 10 of 10, every count, length and parent right, 0 wrong | 10 of 10, every field right, 1 row outside the key | the same |

Against the bar: (1) together 93 % and 100 % with the layout - met; flat 89 % - one section short. (2) Flat, the
model takes recall from 57 % to 89 % - met. (3) NOT met: the model named one row outside the key, and flat only
70 % of the headlines it named are in the key (with the layout 82 %).

**What it says.**

- **Where the type sizes exist, rules are enough.** A deck's headlines are found by size and place, and a list of
  deliverables written as "1x :30s ..." with indented cutdowns is read whole, parents and all, with nothing made
  up. The model added one headline there and four wrong ones.
- **Where they do not, the model is worth having, as a proposer.** With no pages and no sizes the rules fall to
  57 % and half of what they name is wrong; the model finds 82 %. Three in ten of its headlines are still not
  sections (a diagram's labels, a legend, a subtitle), so its answers are proposals for a person, never rows that
  appear by themselves.
- **The one row "outside the key" is real.** It is the headline of a bonus piece the deck describes on two later
  pages and its own list does not name - set aside in the key beforehand as implied work. The model was told
  headlines are not items and named it anyway; a producer would want to be told. The larger model named that one
  and its subtitle. Neither model named anything on the deck that has no list. No line number was made up by
  either model in any answer.
- **The sample was too easy for the deliverables question.** One clean bulleted list. A brief in prose, a DOCX, a
  list set as a drawn table: none of that was in front of the rules.

**Found on the way, each of them a thing the design has to carry.**

- A reply with no answer is not "nothing found". The first run gave the 35 B model 6000 tokens; it spent them
  thinking on three of four headline questions and returned nothing, which scored as a tidy zero. With 24000 it
  answered all. The 110 GB model thought to 24000 tokens on all four headline questions over a whole deck (twenty
  minutes a deck) and answered none; its headline numbers are void, not zero. Its per-page deliverable answers came.
- The 35 B model took about two and a half minutes a deck for 18 calls.
- A colour carried meaning: on the deliverables page a highlight marks which items feature one performer. No text
  layer holds it.
- A title was two text runs set on top of each other (an earlier wording left under the new one); read as text they
  interleave.
- Type set with ligatures ("ﬁlm") defeats a plain word match until the text is normalised. The rules' first run,
  before that and before a headline over several lines was taken as one, gave 86 % / 57 % / 9 of 10.
- A title that is also the running head of later pages is dropped with the running text (the one section both
  layers missed on the second deck).

**Not answered here, and needed before a design:** a document in prose or a DOCX with unformatted headlines for
real (the flat reading only imitates one); two versions of one document; a second run of the same model for
steadiness; the models with thinking switched off.

## The ceiling: the same questions to two cloud models (2026-12-07, the owner's word, for this test only)

To learn whether the model layer's noise is the idea's or the local models', the same prompts and the same numbered
lines went, one run each, to a top cloud model and to a mid one (through a command line, no tools, one turn).

| | 35 B local | cloud, top | cloud, mid |
|---|---|---|---|
| Sections, with the layout | 24 of 28, 7 wrong of 38 | 24 of 28, **0 wrong** of 25 | 24 of 28, 1 wrong of 27 |
| Sections, flat | 23 of 28, 13 wrong of 43 | 24 of 28, **1 wrong** of 26 | 22 of 28, 1 wrong of 25 |
| Listed deliverables | 10 of 10, all fields right | 10 of 10, all fields right | 10 of 10, all fields right |
| Rows outside the key | 1 | 4 | 3 |
| Time for a deck (18 calls) | about 150 s | about 40 s | about 35 s |
| No answer | 3 of 4 headline calls at the first token limit | none | none |

- **The noise was the local model's.** Recall is the same for all three; what differs is the wrong answers: 7 and 13
  from the local model, 0 and 1 from the top cloud model. Flat or with the layout made almost no difference to it.
- **What the cloud models "missed" are merges a reader could defend**: a section's own title page taken as part of
  the section its divider opened (twice), a "references" page as part of the set design before it, and the title
  that the cleaning step had already removed.
- **Rows outside the key are the implied work, mostly.** The top model named the bonus piece and its subtitle, and
  on the deck with no list the animated side panels - the very item the key had set aside as implied. The mid model
  named one description that is not a piece of work. So "no row outside the key" was the wrong bar: the useful
  answer to "what is to be delivered" goes beyond the list, and it has to arrive marked as the model's.
- Cost as the command line reported it: about half a dollar a deck on the top model, a quarter of that on the mid
  one, its own overhead included; not a measured price.

**So:** the design holds with a capable model - a proposer whose proposals are nearly all right - and does not hold
with today's local ones, where three in ten proposals are wrong and an answer may not come.

## The 110 GB local model asked in small pieces (2026-12-07, the owner: try it in place of the 35 B one)

Asked for headlines over a whole deck, this model had answered nothing (above). Six ways of switching its thinking
off through the chat interface changed nothing. So the ask was made smaller (`S27_PIECES=1`): headlines one page at a
time with the layout, thirty lines at a time flat, each piece led by the headline running before it. One run.

| | 35 B, whole deck | 110 GB, in pieces | cloud, top, whole deck |
|---|---|---|---|
| Sections, with the layout | 24 of 28, 7 wrong of 38 | **26 of 28**, 8 wrong of 36 | 24 of 28, 0 wrong of 25 |
| Sections, flat | 23 of 28, 13 wrong of 43 | 20 of 28, 7 wrong of 28 | 24 of 28, 1 wrong of 26 |
| Listed deliverables | 10 of 10, all fields right | 10 of 10, all fields right | 10 of 10, all fields right |
| Rows outside the key | 1 | 2 | 4 |
| Time for a deck | about 150 s (18 calls) | **41 and 45 minutes** (42 and 39 calls) | about 40 s |
| No answer | none at 24000 tokens | 1 piece on each deck | none |

- **It answers when the ask is small**, and with the layout it finds more sections than any other model tried here.
  About one in four of the headlines it names is still not one - the same noise as the 35 B model, not the cloud
  model's.
- **Flat it is worse than the 35 B model on recall** (71 % against 82 %). A piece of thirty lines with no page
  boundary hides what a whole deck shows; one piece on the second deck also returned nothing, and that deck's flat
  recall was 8 of 15.
- **The time rules it out as it stands**: over a minute a call, three quarters of an hour a deck, against two and a
  half minutes for the 35 B model. Nearly all of it is thinking that could not be switched off.
- Not a like-for-like comparison: the 35 B model was never asked in pieces. One run each.

**So:** the larger local model does not change the verdict. It trades the 35 B model's answers for a little more
recall where the type sizes exist, at about seventeen times the time, with the same share of wrong proposals.

## A second question, tried without a bar: mentions of the studio's own work, gathered into asks (2026-12-07/08)

The owner turned from headlines to what is wanted first: every place a document speaks of work for the studio's
motion graphics and effects team, summarised as asks, each pointing at its pages. This was explored, not judged
against a number: no answer key exists yet, so everything below is counts, agreement between readers, and the owner's
reading of the result. Script: `spikes/s27-breakdown/mentions.py`; the owner's list of flags (about two dozen words
of the trade, with a few of a job's own added on the way) is kept outside the repository.

**Step 1, pointing.** A page at a time the model gets the numbered lines and the flag names and answers with line
numbers and flags. Beside it, the flags matched as plain words.

| both decks, 534 lines | word match | cloud, top | 35 B local |
|---|---|---|---|
| Lines marked | 92 | 114 | 94 |
| Passages (marked lines that follow each other) | 71 | 65 | 60 |
| Time | none | about 2.5 min | about 6 min |
| No answer, or a line number not on the page | - | none | none |

- Words alone are not enough: of two dozen flags, most never occur, because a client does not write in the studio's
  vocabulary; and the commonest hits were a subject of the story and figures of speech. What the words missed and both
  models found: text to be set on the picture, the content of screens, a made character, and one client's own
  abbreviation for its product animation, used throughout a deck.
- The first wording of the question left the 35 B model marking the document's own headings as titles and every line
  of footage shown on a screen. Three sentences added to the question removed both. After that the local model's
  answer was nearly a subset of the cloud model's: 89 lines marked by both, 5 by the local model alone, 25 by the
  cloud model alone. Which of those 25 are finds is not known.

**Step 2, gathering.** The passages (the local model's, with the word hits) go to a model once per deck: gather them
into asks, one per thing to make, name each in a few words, say in one sentence what is asked for, set aside what is
not work. Every passage number must appear exactly once; the script checks that.

| 74 passages | cloud, top | 35 B local |
|---|---|---|
| Asks | 14 | 17 |
| Set aside as not work | 12 | 7 |
| Passages left out / used twice / invented | 0 / 0 / 0 | 1 / 0 / 0 |
| Time | about 30 s | about 4.5 min |

A graphic device that a deck names in four ways on four pages came out as one ask with eight passages under it. The
local model kept two asks that are scenes for a camera, not work, and split some things the cloud model had merged.

**The owner's reading (2026-12-08), on both lists side by side:** "they seem comparible. Fable is obviously better,
but the qwen is usable."

**What this does to the verdict above.** The FAIL stands for the question it answered: headlines, where one in four
of a local model's answers was wrong. For this question - point at mentions, then gather them - the same local model
gave a list its owner calls usable, with every entry checkable against its pages. The local-only shape is open again
for this use.

**Not known:** recall (what neither model marked); the summaries were read, not checked sentence by sentence against
their passages; one run each, and a second run of the local model marked a few lines more; nothing but two decks from
one slide program.

**Five more documents, the same two steps unchanged (2026-12-08; 96 pages: two more decks, a schedule, a style
guide, and a director's treatment in prose set in a layout program).** One run each, no key.

| | pages | lines | cloud, top: lines marked, asks | 35 B local: lines marked, asks |
|---|---|---|---|---|
| A short deck | 8 | 62 | 45, 1 | 39, 2 |
| A schedule | 3 | 41 | 0, 0 | 0, 0 |
| A deck of scripts | 17 | 229 | 51, 15 | 51, 10 |
| A style guide | 29 | 421 | 263, 4 | 173, 7 |
| A treatment in prose | 39 | 432 | 39, 7 | 12, 8 |

- **Scripts: the two agree again** (the same 51 lines' worth; the local model gathers more coarsely).
- **Prose: the local model misses most of it.** In the treatment it marked 12 lines against the cloud model's 39 and
  so never saw four of the cloud model's seven asks - each of them described over a paragraph, in ordinary words,
  with no flag word in it. This is the case the owner first named, and here the local model is not yet usable.
- **A style guide is rules, not asks.** The cloud model marked its pages and then set 47 of 52 passages aside when
  gathering; the local model turned the rules into asks ("logo handling", "font usage"). The rules matter to the
  work, but they are a different list.
- **A schedule holds no mention**, as both said; its dates are another question.
- The local model took 22 minutes for the pointing step and returned nothing for one page (its thinking ran to the
  limit); the cloud model took six minutes.

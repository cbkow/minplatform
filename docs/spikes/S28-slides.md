# S28 - drawing a deck again from its PowerPoint file, with its moving pictures moving (2026-12-08)

**Why.** The owner's idea for minNotes of a summary beside the real content met a fact: art directors put animated
GIFs in their decks, so a PDF of a deck is not the deck. A deck made in Google Slides can be had as a PowerPoint
file, and that file was seen to hold every GIF as its own animated file, with the frame it sits in on its slide and
how it is cropped. Before anything is designed on that, one thing has to be known: can a slide be drawn again from
the file by something that exists today, closely enough, with the GIFs playing where they sat?

**The question.** For one real deck (46 slides, 38 placed GIFs on 24 slides, exported by the application it was made
in): which of the open-source PowerPoint-to-HTML/SVG renderers draws it, keeps every GIF animated in its frame, and
how far is each slide from the picture the source application itself makes of it?

**Pass bar** (per renderer). Parts 1 and 3 were measured before this was written down; part 2 was written before
its reference existed.

1. **Motion:** every placed GIF is in the page as an animated picture, and its visible frame is within **4 px** (on a
   slide 1920 px wide) of the frame the file gives.
2. **Picture:** against the source application's own PDF of the deck, drawn at 1920 x 1080, with the GIFs' frames
   masked out: a slide passes when **5 % or less** of its pixels differ by more than 32 of 255; the renderer passes
   with **42 of 46** slides (90 %).
3. **Alone:** it asks nothing of the network while it works.

**Time box.** One evening for the renderers; part 2 waits for the reference PDF.

## How it was run

`spikes/s28-slides/run.mjs` serves the deck and the renderers from this machine only and opens one page per renderer
in headless Chrome, whose name lookups are mapped to nowhere and whose every request off this machine is refused
and counted. One small adapter per renderer (`adapters/`) gives them the same two calls: open the file, show slide
n on a stage of 1920 x 1080. Per slide it keeps a picture, takes a second 0.7 s later (different = it moves), and
looks in the page for every picture whose bytes begin as a GIF, comparing where it shows with the frame read from the
file. The packages were installed with their install scripts off, at pinned versions; the deck, the packages, the
pictures and the results are in the ignored `fixtures/render/`.

Two runs: **as shipped**, and **fonts supplied** - the deck carries its own fonts (28 files, compressed embedded
OpenType); `fonts.mjs` writes them out as TrueType and the page declares them, so a renderer that names the right
family finds it. Neither family the deck uses is installed on the machine.

## What was found

| renderer (version) | output | opened in | GIFs animated | frames within 4 px | fonts as shipped | network |
|---|---|---|---|---|---|---|
| `@aiden0z/pptx-renderer` 1.4.0 | HTML/SVG | 1.4 s | 38 of 38 | 38 of 38 | the deck's own, in part (some text fell to a serif) | none |
| `@jvmr/pptx-to-html` 1.1.2 | HTML | 11.0 s | 38 of 38 | 38 of 38 | none (a serif throughout) | none |
| `pptx-preview` 1.0.7 | HTML | 9.1 s | 38 of 38 | 38 of 38 | none (a serif throughout) | none |
| `pptx-svg` 0.6.10 | SVG | 1.4 s | 38 of 38 | 18 of 38 by this measure (*) | none (a sans-serif of the system) | none |
| `pptxviewjs` 1.2.0 | canvas | - | - | - | - | - |

(*) Its cropped pictures are placed by a pattern or a clip the measure does not follow; by eye its GIFs sit where
the others' do. Not settled.

- All four that ran drew all 46 slides, a slide in about 0.1 to 0.3 s once the file is open (the slowest single
  slide 3 s).
- All 24 slides with a GIF were seen to move, in all four. (The first renderer was also flagged as moving on a few
  slides with no GIF - something painted late; a fault of the measure, not looked into.)
- Every renderer puts the slide's words in the page as text (4296 to 4407 words counted against 4368 in the file;
  the highest count includes one renderer's own page number, the lowest was not looked into).
- With the fonts supplied all four look like the deck at a glance. What still differs between them is the setting
  of text: one loses the space between paragraphs and sets a whole text bold, one lets two columns run into each
  other, one draws its own previous/next buttons on the slide. `@aiden0z/pptx-renderer` showed none of these on the
  slides looked at - six of 46, by eye, no reference.
- `pptxviewjs` refused the file through its documented call ("Invalid file input"). It draws on a canvas, where a
  GIF could only be a still, so it was not pursued.
- Not tried: a renderer without a package in the registry, the commercial converters, LibreOffice (not installed).

**Things met on the way.**

- The crop matters: 33 of the 38 placements are cropped in the file.
- The fonts a deck carries are under their makers' terms (one family here says so in its own name table). Using them
  to show that deck is one thing; keeping or passing them on is a question for a design, not for this paper.
- A GIF's frames can differ in size and need the frames before them; all four leave the decoding to the browser,
  which is why none of them got it wrong.
- The file is half a gigabyte, 82 % of it GIFs. Opening it took 1.4 s in two renderers and 9 to 11 s in the two
  that read every picture up front.

## Verdict

**Not done.** Part 1: three renderers PASS (38 of 38), one is unsettled. Part 3: all four PASS. Part 2 cannot be
answered without the source application's own picture of each slide, and until it is, "looks like the deck" is my
eye on a handful of slides and nothing more.

**Needed to finish:** the same deck as a PDF from the application it was made in.

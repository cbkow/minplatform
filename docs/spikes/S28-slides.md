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

## Part 2, with the reference (the same evening)

The owner supplied the deck as a PDF from the application it was made in (46 pages, its fonts inside). Its pages
were drawn at 1920 x 1080 and `compare.mjs` set each renderer's slides against them, the GIFs' frames painted over
in both.

**Two things the reference showed at once.**

- **The fonts in the PowerPoint file are not the deck's.** The export names seven families ("... ExtraLight",
  "... SemiBold", "... Black") but puts only two weights of each real family in the file: the slot of the extra-light
  family holds a medium, the slot of the black one a bold. The PDF holds the true ones. So no renderer can set this
  deck's text right from the file alone. The two real families are open fonts; `gfonts.mjs` fetched their true
  weights and mapped the export's names onto them - a third run, **true fonts**, beside **as shipped** and **the
  file's own fonts**.
- **The picture bar as written is blind to text.** A slide set in the wrong typeface throughout differs from the
  reference in about as many pixels as one set in the right one; what moves the number is photographs, which the PDF
  holds recompressed. So a second measure was added after the fact: the **lines of text as set** - the words standing
  on each line of the reference's page (`pdftotext`), against the words on each line in the renderer's page. It
  counts a line when the same words stand on one line; it does not see sizes, weights or places.

| renderer | fonts | picture bar: slides within 5 % | lines set as the reference (of 747) | slides with every line the same |
|---|---|---|---|---|
| `@aiden0z/pptx-renderer` | as shipped | **45 of 46** | 74.3 % | 23 |
| | the file's own | 45 of 46 | 81.9 % | 25 |
| | true | 45 of 46 | **87.6 %** | 24 |
| `pptx-svg` | as shipped | **44 of 46** | 23.7 % | 1 |
| | the file's own | 44 of 46 | 77.6 % | 20 |
| | true | 44 of 46 | 78.3 % | 15 |
| `@jvmr/pptx-to-html` | as shipped | 38 of 46 | 27.2 % | 1 |
| | the file's own | 38 of 46 | 78.8 % | 21 |
| | true | 38 of 46 | 82.6 % | 21 |
| `pptx-preview` | as shipped | 38 of 46 | 23.6 % | 1 |
| | the file's own | 37 of 46 | 78.0 % | 19 |
| | true | 37 of 46 | **89.8 %** | 27 |

- **Corrected 2026-12-08, after the owner looked at the slide:** the one slide the first renderer fails (11, 7 %)
  is a drawing fault, not a faint difference in a photograph as first written here without looking. Its large picture
  is mirrored in the file (`flipH`) and cropped with a negative edge; the renderer draws it unmirrored, cropped
  differently, and short of its frame. The same renderer draws the deck's other mirrored pictures right.
- Mirroring also answers why two renderers fail the same slides: eight slides hold a mirrored picture (6, 11, 12, 14,
  15, 17, 24, 41), and `@jvmr/pptx-to-html` and `pptx-preview` fail seven of them by 6 to 17 % (the eighth scores
  4 %, its mirrored picture being small); they ignore the mirroring. Read from the scores and the file, not checked
  slide by slide by eye. The pixel bar let a wrong picture through at 7 %: it is no judge of whether a slide is right.
- Where lines differ, on the slides read, it is a word going over to the next line: the text is a hair wider or
  narrower than the source application sets it. No renderer sets every line as the reference on more than 27 of the
  46 slides, with any fonts.
- With the true fonts the titles take their real weight (the extra-light title, the black subhead); with the file's
  own fonts they do not, in any renderer.

## Part 3, the fonts once more (2026-12-08, later)

The owner's reading of the pictures: the lines that break differently are the fonts' doing. Two things were found.

- The run called "true fonts" above was not clean for `@aiden0z/pptx-renderer`. It reads the file's embedded fonts
  itself, and its copies - the substituted weights - won over the true faces supplied under the same names: a run set
  in the extra-light face was still drawn heavy. Run "as shipped", it shows a second fault: some families fall
  back to the browser's serif. The likely reason, read from its defaults and not tested: it takes in at most 16
  embedded faces within 250 ms, and the file holds 28.
- With the file's fonts left unread (`embeddedFontLimits: { maxFaces: 0 }`; `S28_NOEMB=1` in the harness, which now
  also records the faces loaded per slide) and only the true faces supplied, that run is drawn light, as in the
  reference. Lines set as the reference: 673 of 747 (90.1 %, from 87.6 %), slides with every line the same 26 of 46
  (from 24); pixels unchanged (45 of 46, the mirrored picture).

Of the 74 lines still different, 13 on five slides are the measure's own fault (two header texts that overlap come out
of the PDF's text in another order). The other 61, on 15 slides, are one kind: a word at the end of a line that fits on
one side and not on the other, in both directions, each moving the lines below it in its paragraph. On the one slide
measured, a full line is as wide as the reference's to the pixel. So the fonts were the larger part and are not all of
it; what is left is a decision at the edge of a text box. Its cause is not known: the width the renderer gives a box,
the rounding of widths, the application's own rule for breaking a line, or a different version of the same face.

## Verdict

**PASS, for `@aiden0z/pptx-renderer` and for `pptx-svg`, by the bar as written** (motion 38 of 38 for the first,
unsettled by this measure for the second; picture 45 and 44 of 46; no network). `@jvmr/pptx-to-html` and
`pptx-preview` FAIL the picture bar (37 or 38 of 46).

What the bar did not ask and the evening showed: **none of them sets the text exactly.** The best set about nine
lines in ten as the source application does, and only with the deck's true fonts fetched from outside the file. So
the answer to the question is: a deck can be drawn again from its PowerPoint file with every GIF playing in its
place, crops kept, in a fraction of a second a slide - and it will look like the deck and not be the deck: some
lines break a word early or late, and without the true fonts the weights are wrong.

**Not known.** Any other deck (this is one deck, one maker, one template); a deck made in PowerPoint or Keynote; a
deck with tables, charts, shapes or rotated pictures; fonts that are not open ones; whether the remaining line
breaks can be closed by a setting.

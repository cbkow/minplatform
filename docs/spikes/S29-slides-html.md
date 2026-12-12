# S29: a deck written out as plain HTML

2026-12-12. Follows S28 (`S28-slides.md`), whose last word was that the renderer's picture of a deck is a live
HTML layout in a browser's memory and that writing it to disk was untested.

**Question.** Can the layout `@aiden0z/pptx-renderer` builds for a slide be written out as files that show the same
slide when opened from disk, with no script and no network?

**Pass bar.** On S28's deck (46 slides, 38 placed animated pictures), the written files opened from disk in headless
Chrome, against the renderer's own live picture in the same browser: 46 of 46 slides within 0.1 % of pixels (the
animated pictures' frames painted over, they stand at another moment of their loop), every line of text broken the
same with every word at the same horizontal position, every animated picture in the same frame and moving, no
`script` element, no event attribute, no in-memory address left in a file, and no request to anything but `file:`.

**Time box.** Two hours. Used: under one.

## What was run

`spikes/s29-slides-html/run.mjs <deck.pptx> <tools> <fonts> <out>`. It uses S28's adapter as in S28's clean run (the
file's embedded fonts left unread, the true faces supplied). Per slide it draws the slide live, takes its picture, and
writes `deck/slides/NN.html`: the stage's markup and the styles the renderer added to the page. Pictures are held by
the renderer as in-memory addresses; each is named by the hash of its content and found among the file's own media
under that hash, so its bytes come straight from the PPTX to `deck/media/`. The fonts and their sheet go to
`deck/fonts/`. `deck/index.html` lists the slides as frames loaded as they come into view. A second browser then opens
every written slide from disk, with every request but `file:` refused, and measures it against the live one.

## Result

| Measure | Result |
|---|---|
| Slides written | 46 of 46 |
| Slides within 0.1 % of pixels | 46 of 46 (worst 0.009 %) |
| Slides with every line and word position the same | 46 of 46 (756 lines) |
| Animated pictures in the same frame | 38 of 38, on 24 slides |
| Slides with animated pictures that move | 24 of 24 |
| Script elements, event attributes, in-memory addresses | none |
| Requests other than `file:` | none |
| Pictures that had to be carried out of the page | none: all 127 are the file's own media, byte for byte |
| Canvases, shadow trees | none |
| Size | markup 380 kB for 46 slides; media 488 MB (the deck is 509 MB) |
| Time | 2 min 44 s for the write and the check together |
| The index | opens in 0.3 s with its 46 frames |

One slide's markup holds web addresses: they are the slide's own hyperlinks, kept as links.

## Verdict

**PASS.** A slide as this renderer draws it can be written to disk as one small HTML file beside the deck's own media
and fonts, and that file shows the same slide with nothing running. What is on disk is ordinary markup: text in
positioned boxes, `img` elements, inline SVG.

**What this does not change.** Everything S28 found about the renderer still holds for the written files, since they
are its picture: about nine lines in ten break as in the source application, one mirrored picture with a negative
crop edge is drawn wrong, and the true fonts must be supplied from outside the file.

**Not known.** Any other deck; another browser engine (only Chrome was used, and the system's web view on macOS is a
different one); slide transitions and video, which this deck does not use; how the folder behaves at this size when
synced or sent; and where it would be shown, since minNotes has no web view.

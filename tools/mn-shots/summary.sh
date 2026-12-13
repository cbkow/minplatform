#!/bin/sh
# summary.sh - the manual's pictures of a summary beside the page, a PDF entry and a deck entry (canon rows 653-655).
#   sh tools/mn-shots/summary.sh        (after `run.sh build`; needs Google Chrome, Node, and the deck converter's packages:
#                                        DECK_TOOLS, default ~/.cache/minnotes-import/deck-tools/node_modules)
# A copy of the demo collection gets a made-up deck (make-deck.mjs), the demo's PDF as an entry and a made-up summary
# whose links are real ones (make-summary.py), through the application's mode without a window. macOS only.
set -e
cd "$(dirname "$0")/../.."
D="${MN_DEMO_DIR:-/Users/Shared/minNotes Demo}"; W="$PWD/target/mn-shots"; OUT="${MN_SHOTS_OUT:-$W/out}"; X="$D/Summary"
BIN="${MN_BIN:-target/release/minNotes}"; export DECK_TOOLS="${DECK_TOOLS:-$HOME/.cache/minnotes-import/deck-tools/node_modules}"
export MN_NO_AUDIO=1 MN_NO_DIALOGS=1 MN_SESSIONS_DIR="$W/sessions"
rm -rf "$X" "$W/sessions"; mkdir -p "$X/Decks" "$X/.parts" "$OUT"; cp "$D/Tidewater.mnd" "$X/"; [ -d "$D/minNotes Media" ] && cp -R "$D/minNotes Media" "$X/"
node tools/mn-shots/make-deck.mjs "$X/Decks/Look deck" > "$X/.parts/Look deck.md"
"$BIN" --job-import "$X/Tidewater.mnd" "$X/.parts/Look deck.md" "$D/Media/Delivery spec.pdf" --job-out "$X/.parts/made.json"
"$BIN" --job-list "$X/Tidewater.mnd" --job-out "$X/.parts/list.json"
python3 tools/mn-shots/make-summary.py "$X/.parts/list.json" > "$X/.parts/Summary.md"
"$BIN" --job-import "$X/Tidewater.mnd" "$X/.parts/Summary.md" --job-summary --job-out "$X/.parts/summary.json"
for s in summary deck; do rm -rf "$W/sessions"
  "$BIN" "$X/Tidewater.mnd" --beside Summary --shots "tools/mn-shots/extra/$s.shots" --shots-out "$OUT" | grep -E "^shots: (wrote|no |unknown|webshot)" || true; done
# the system's picture has the window's title bar (32 points at two pixels a point): cut to the application's own 2560 x 1600
python3 tools/mn-shots/crop-top.py "$OUT/mn3-deck-entry.png" 64

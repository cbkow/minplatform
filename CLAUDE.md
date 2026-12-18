# minplatform — working notes for Claude

- **Phase 6 (minTranscode): OPEN since 2026-12-17, stage 1 of 5 being built (row 670).** Done: the macOS FFmpeg that encodes
  (`tools/ffmpeg/build-macos-encode.sh`), S30, `crates/mt-task` (the decisions, tests only), `crates/mt-encode`, the engine (rows
  671-672; `tools/mt-check/check.py` after every change to it). Step 4 (row 673): black as a clip in the
  player, QCView's clip bar and transport bar in `crates/qcv-bars`. Step 5 (row 674): `apps/mt`,
  the window with Prepare. Step 6 (rows 675-676): batches
  run, in worker processes; the window is ONE list of batches (no Prepare / Queue tabs), the player opens on request. Step 7, presets: built, on the owner's walk
  (rows 677-684: the editor, FFmpeg settings in one field, black for them too, alpha, a file under a size; whole folders, Run Again; a color on the file - minColor, OCIO, a LUT alone - which a delivery applies or leaves; QCView's Color drawer, now in `crates/qcv-bars`, under the player; *Faster*, the computer's own H.264 and HEVC encoder; row 684: FFmpeg's ProRes at a step chosen for each frame, Apple's equal on Windows). Step 7 is built; step 8: the owner walked it on Windows (row 685, "works great"); open: a producer's test, test B (Media Composer). The plan and the stage's build spec are the owner's local documents; the local memory says where.
- **UFB 2.1.2 is RELEASED on macOS and PACKED for the Store (2026-12-16, tag `ufb-v2.1.2` at `1f889b1`, rows 668-669; it
  takes 2.1.1's place in the Store; copies in `~/Desktop/UFB 2.1.2 release`):** a link opens in a tab of its own with one
  pane, a second pane never starts on the folder beside it, the sidebar's sections are the tab strip's grey.
- **State (2026-12-16): QCView 3.0.9 is RELEASED on macOS and SUBMITTED to the Store by the owner (tag `v3.0.9` at
  `3748fa5`, rows 665-666; copies in `~/Desktop/QCView 3.0.9 release`).** One change: colours outside
  Rec.709 reach the screen (extended linear sRGB / scRGB, as negative components) and the PQ / HLG outputs; stage 3 and
  the wire had clamped them. A linear P3 surface for macOS was weighed and not built; a macOS setting for the gamut the
  RENDERINGS end in (OpenDRT, AgX, the Blender config's P3 views) is HELD until the owner asks for it (row 665). **The
  same fix went out the same day in UFB 2.1.1 and minNotes 3.0.6** (row 667, tags `ufb-v2.1.1`, `minnotes-v3.0.6` at
  `c086c60`, RELEASED on macOS, PACKED for the Store, copies on the Desktop); minRender needs none of it. Not seen: a Windows monitor with HDR on.
- **State (2026-12-01, the day's end): QCView 3.0.8, UFB 2.0.10 and minNotes 3.0.4 are RELEASED on macOS; QCView's
  Store package was SUBMITTED by the owner that night, UFB's and minNotes' are with the owner to submit.** Tags `v3.0.8`
  at `64d4b44`, `ufb-v2.0.10` and `minnotes-v3.0.4` at `d5ec4a7`; copies in `~/Desktop/QCView 3.0.8 release`,
  `~/Desktop/UFB 2.0.10 release`, `~/Desktop/minNotes 3.0.4 release`. QCView 3.0.8 = rows 622-642: clips opened through a
  provider (the frame link), the RAW header and the Inspector's Source and RAW groups, frames kept on the GPU on
  Windows, the crash mend of row 629, compact mode's bar. UFB 2.0.10 and minNotes 3.0.4 = the crash mend alone. The
  known providers' table has its first row, QCRAW - a closed program of the owner's, released the same day from its
  own repository; it is the ONE place a provider is named here (row 642), and its page is `docs/qcraw.md` of the QCView
  site (last in the navigation). `min-ui` and `min-present` are MIT OR Apache-2.0 since that day (row 641; `LICENSE.md`
  lists the eight permissive crates). The frame link's `PROTOCOL.md` is version 1, no longer a draft: a change that
  would break an end written from it is a version 2. Not seen by a person: any of the three updates through its feed,
  UFB and minNotes on either system (each staged Windows app was started once by script), QCView's notice for a
  missing provider (checked by script). The record of the night is the LAST section of
  `docs/phase2/handoff-2026-11-10.md`. Before, 2026-11-28: QCView 3.0.8,
  UFB 2.0.10 and minNotes 3.0.4 were set in the manifests, nothing tagged (row 629). What they carry: a crash mended in
  `min-ffmpeg` (a file whose video stream has no decoder could end the process, row 629 - in all three), and in QCView
  the frame link (rows 622-633): a clip QCView cannot decode itself is pulled frame by frame from a PROVIDER - another
  program, found through a description file - into shared memory QCView owns, or on Windows into a block on its own
  graphics card (`crates/min-framelink` with `PROTOCOL.md`, MIT or Apache-2.0; `crates/qcv-player/src/remote_decoder.rs`;
  `crates/min-present/src/card_block.rs`; spikes S24, S25). Such clips are a kind of their own (`RemoteSequence`,
  the "RAW" header in the project panel), with a View of their own in the Inspector (row 625) and a setting,
  Performance, "Keep frames from other programs on the GPU" (Windows, on by default, row 633). Compact mode's bar took
  the family's set of controls (row 628); the Inspector shows no Range rows for frames by number (row 624). Everything
  about providers in this repository is worded generically: no vendor, no SDK, no program is named.
  `examples/pattern_provider` in `min-framelink` is a provider that reads no file, for tests on any machine;
  the provider tests in `qcv-player` run only with `QCV_REMOTE_CLIP` set.
- **State (2026-11-26, evening): QCView 3.0.7 is RELEASED on macOS and PACKED for the Store (tag `v3.0.7`, row 617: compact mode's controls are a glass bar over the picture, the timecode stays on a plate while the bar is away, `apps/qcv/src/compact_strip.rs`; on macOS the compact window is the system's titled window with its title bar folded in, `mac::compact_chrome`; on Windows it has the system's shadow and is resized from its own edges).** Earlier that day: QCView 3.0.6 was RELEASED on macOS and SUBMITTED to the Store by the owner (tag `v3.0.6`: 3.0.5, released the same
  day on macOS only, plus the Quick Look panel at full size - `preferredContentSize` is in points; rows 604-616, tag `v3.0.5`: a Quick Look
  preview and thumbnails for EXR and MXF - `apps/qcv-quicklook`, two sandboxed extensions in the bundle's `PlugIns`, read
  `docs/spikes/S20-quicklook.md`, `S21`, `S22` and `packaging/macos/make-quicklook.sh` before touching them; macOS keeps MOV
  and MP4 for itself -, rewind and fast-forward in the compact strip, EXR layers without RGB shown grey; the Windows
  machine's vcpkg pin moved, `tools/deps/vcpkg-windows.pin`).** Before, 2026-11-23: UFB 2.0.8 went out (its line below); the Windows build machine was replaced that day and has built only UFB so far. On 2026-11-19 minRender 1.0.2, QCBridge 0.5.0 and UFB 2.0.7 went out (their lines below). **QCView 3.0.4 is RELEASED on macOS
  and SUBMITTED to the Store by the owner (2026-11-19, rows 596-598, tag `v3.0.4`: ProRes RAW plays again - its mosaic made colour on
  the GPU, `bayer.wgsl`, with the clip's own colour data, linear Rec.2020 to the chain - and six camera encodings in
  minColor from minColorAE 0.1.7's core; the LAST section of `docs/phase2/handoff-2026-11-10.md`).** minColorAE 0.1.7
  is RELEASED too (GitHub `v0.1.7`, after the owner's look in After Effects). Phase 2 — `apps/qcv` is the QCView port (binary `QCView`). Before it: **QCView 3.0.3 was RELEASED on macOS
  and PACKED for the Store (2026-11-18, rows 554-583, tag `v3.0.3`: the pen path tool, container pixel aspect and Custom
  aspect, Export to minNotes, the audio tile, Blender 5.3; the last sections of `docs/phase2/handoff-2026-11-10.md`).**
  Before it: **QCView 3.0.2 was RELEASED on macOS**
  (tag `v3.0.2`; the DMG, the site and the appcast live in QCView-Player, whose `main` is the home page and whose `2.x`
  branch holds QCView 2's source — read QCView's code from `2.x`). **Windows 3.0.2 is PACKED for the Microsoft Store**
  (the submission is the user's; it supersedes the 3.0.1 that was pending certification). 3.0.2 = audio files (single
  view, playlists, dual), the playbar's waveform following the timeline, and four port fixes (rows 277–280). The Stream
  card was built and REMOVED (row 244) — do not re-propose it. **Read `docs/phase2/handoff-2026-11-10.md` first** (its
  LAST sections are where things stand — the 3.0.2 section and its "Open after this release" list), then
  `handoff-2026-11-09.md` (how to run things) and the canon `docs/rust-wgpu-port.md` (rows are the rulings, each dated;
  the newest are at the end of the last Decisions table).
- **Phase 3 (minNotes): minNotes 3.0.5 is RELEASED on macOS and SUBMITTED to the Store by the owner** (2026-12-13, tag `minnotes-v3.0.5` at `fd590c7`, rows 643-658: serif headings and light paper, sheets pasted and imported with their looks, links to a place, a summary read beside the page, a PDF and a deck as entries of their own - `DocKind::Summary`, `Pdf`, `Page` -, the large view in the page's place; a new crate, `crates/min-webview`, the system's web view, which UFB does not use yet; `skills/minnotes-import` and `tools/deck-html` are the owner's own import flow and are NOT in the manual or the site - say nothing of them in public copy; copies in `~/Desktop/minNotes 3.0.5 release`). Before it **3.0.4** (2026-12-01, tag `minnotes-v3.0.4`: the crash mend of row 629). Before it **3.0.3** (2026-11-26, tag `minnotes-v3.0.3`, row 618: a video strip's rewind and fast-forward held buttons, its lighter line and plate, and on Windows the window follows its screen's SDR white, row 602). Before it **minNotes 3.0.2 was RELEASED on macOS and PACKED for the Store** (2026-11-18, tag
  `minnotes-v3.0.2`, rows 564-583: saves on storage that refuses a full sync, a video's caption bar, the pen path on
  videos, canvases, pictures and PDF pages, notes handed over by QCView). Before it **minNotes 3.0.0 was RELEASED** (2026-11-14; opened 2026-11-10 as a rethink, not a port - "QCView's
  behaviour wins ties" below does NOT apply to it, row 268). `apps/mn` (binary `minNotes`) on `crates/mn-doc`,
  `mn-store`, `mn-layout`, `mn-edit`. macOS: a notarized DMG on the minNotes repository's release `v3.0.0`, the Sparkle
  feed carries it. Windows: the Microsoft Store only (the Store is the updater; no installer) - the package was
  SUBMITTED by the user; the work resumes on Partner Center's answer or a bug. The minNotes repository's `main` is the
  site, the manual and the feed; its `2.x` branch is minNotes 2's source. **Read `docs/phase3/handoff-2026-11-10.md`:
  its LAST section ("Where minNotes stands after the 3.0.0 release") is the place to resume**, with the runbook just
  above it, and rows 268-497.
- **Phase 4 (minRender): minRender 1.0.3 is RELEASED on macOS and PACKED for the Microsoft Store** (2026-11-27, row 619, tag `minrender-v1.0.3`: a node that is ending kills its render at once - before, Restart App, Settings' Save or Exit during a render left the farm, rendered the chunk out, and after a restart the node was gone -, and on Windows the window follows its screen's SDR white, row 602). Before it **1.0.2 was RELEASED on macOS and PACKED for the Microsoft Store** (2026-11-19, rows
  593-594, tag `minrender-v1.0.2`: on Windows the kill works from the Store package again, the empty job detail; a kill
  test on Windows must run from INSIDE a package). Before it 1.0.1 (2026-11-15; parity with a live 0.5.x farm, rows 387-433). `apps/mr` (binary `minRender`: node, leader, window, tray and the leash in one
  executable). macOS: a notarized DMG on the minRender repository's release `v1.0.3`, the Sparkle feed carries it.
  Windows: the Store only - the package was built for the owner to submit. The minRender repository's `main` is the
  site, the manual and the feed; its `0.5.x` branch is 0.5.11's source. **Read
  `docs/phase4/step10-store-release-flow.md`** and rows 421-432 before touching packaging; a farm's folder on storage
  that syncs is a FEATURE (rows 429-430).
- **Phase 5 (UFB): UFB 2.1.0 is RELEASED on macOS and PACKED for the Store (2026-12-14, tag `ufb-v2.1.0` at `2612b96`, rows 659-664: the audit of UFB as a file browser, its first two groups - nothing acts on a file nobody chose; a copy that takes time keeps what it did, lists what failed with Try Again, asks before it starts, tells its pace and time left, in three lanes (`ops.rs`) -, a window that comes back with its tabs, the lighter bars and chips, the job-view button in the sidebar; groups 3 and 4 of the audit are NOT built; copies in `~/Desktop/UFB 2.1.0 release`).** Before it: **UFB 2.0.10 was RELEASED on macOS and PACKED for the Store (2026-12-01, tag `ufb-v2.0.10`: the crash mend of row 629).** Before it: **UFB 2.0.9 was RELEASED on macOS and PACKED for the Store (2026-11-26, tag `ufb-v2.0.9`, row 618: the lightbox's transport is a glass bar over the picture, with held rewind and fast-forward).** Before it: **UFB 2.0.8 was RELEASED on macOS and PACKED for the Store (2026-11-23, rows 599-602, tag `ufb-v2.0.8`: a sequence's cache band and stride chip in the lightbox, a job's strip in its type's order with After Effects first, a 3D item's render folders shown open - a trial -, and on Windows the window follows its screen's SDR white, the check now `min_present::Presenter::follow_screen`, which QCBridge's window still has to call (minNotes does since 3.0.3, minRender since 1.0.3); the Windows machine is a NEW one since that day; read `docs/phase5/handoff-2026-11-17.md`'s LAST section, "Where UFB stands at the end of 2026-11-23").** Before it: **UFB 2.0.7 was RELEASED on macOS and PACKED for the Store (2026-11-19, row 595, tag `ufb-v2.0.7`: a job in the sidebar opens as a folder, Open as Job, New Web Link in an entry's menu, the link glyph; read `docs/phase5/handoff-2026-11-17.md`'s LAST section, "Where UFB stands at the end of 2026-11-19").** Before it: **UFB 2.0.6 was RELEASED on macOS and PACKED for the Store (2026-11-18, rows 584-592, tag `ufb-v2.0.6`: links pressed in a Links cell, web links as files, New minNote, the dated folders, the double click as a preference, and on Windows a drive letter the system remembers is not chosen; read `docs/phase5/handoff-2026-11-17.md`'s LAST section, "Where UFB stands at the end of 2026-11-18").** Before it: UFB 2.0.4 was RELEASED on macOS (2026-11-17, row 553: the disk image through `appcast.xml`; nothing is taken over from 1.4.x any more, row 549; tag `ufb-v2.0.4`) and PACKED for the Store. Before it 2.0.3 (row 548; the LAST version with the way up from 1.4.x - rows 546-547: two feeds, `appcast-mac.xml` frozen, the next release ships the disk image through `appcast.xml` and takes nothing over; **read `docs/phase5/handoff-2026-11-17.md`'s LAST section, "Where UFB stands at the end of 2026-11-17" - the release as it is made now, and where the steps for a Store comment are**; Windows is PACKED for the Store, the submission the owner's). Before it: 2.0.2 (row 544: the UFB repository's release `v2.0.2`, its `main` = the site, the manual and the feed; worktree `../ufb-2.0`, branch `2.0-release`; an installed 1.4.x is offered it) and PACKED for the Microsoft Store (the submission is the owner's); tags `ufb-v2.0.2`, `ufb-v2.0.3`, pushed. The local branch `backup/pre-rewrite-2026-11-17` is never pushed. Rows 536-544: the release identity, the installer package, the Store package, tag `ufb-v2.0.1`; the UFB repository's new tree is its branch `2.0-release`, worktree `../ufb-2.0`, its old source the branch `1.4.x`; resume from the LAST sections of `docs/phase5/handoff-2026-11-17.md`).** Its history: open since 2026-11-15, five spikes answered (S15-S19); `apps/ufb` is a browser with thumbnails, a context menu and file operations - new folder, rename, duplicate, trash, copy and move with the conflict question, drag and drop, undo - the lightbox for stills, video, sound, sequences, text, PDF and (macOS) HTML, image sequences as one entry (slices 2a-4c and 5, rows 463-479), optional tabs (rows 480-481), and the first step of the project side: jobs in the sidebar, a job in a tab with its sections and items, New Job and Add from the project type, on a test database with 1.4.2's schema (slice 6a, rows 482-488) and the items' metadata - the star, columns, cells edited in place (slice 6b first walk, rows 489-490), the tracker and All Tracked (second walk, row 491), the board (third walk, row 492), the metadata following renames with Relink and Remove (fourth walk, row 493); shared path identities and the mesh's node on a TEST epoch (slice 7, rows 494-497: the node, the snapshot, the folder alone as the fallback, edits merged by cell, the shared secret); saved shares in the sidebar, found where the system has them, and the Sync entry at its foot (slice 8, rows 498-501); a studio's own project types per jobs folder (slice 6c, row 502); links and copied paths (row 503); the node checked beside a genuine 1.4.2 node in isolation (row 504, `tools/ufb-oldnode`); the tray, the application staying after its last window, `ufb:` and `union:` links (row 505) - behind a safety belt (it changes nothing outside the folders it is started with, row 468); run by script on both systems (rows 470, 477, 478).** `../ufb` (1.4.2) was read into six specs in
  `docs/phase5/`; the owner then ruled the course item by item (rows 434-505): a file browser that works like one,
  "a window, not a file system replacement"; optional tabs (hidden until asked for, row 480), a dual pane, real menus, native file operations with undo; no
  cache layer, no agent, no third-party driver; **resume from `docs/phase5/handoff-2026-11-17.md`** (built, never
  exercised, the agreed order of what is next); mounts are "ask and watch"; metadata and the mesh stay compatible
  with 1.4.2 and are mended additively; a project-type schema. It will live in `apps/ufb`. Read rows 434-505 first.
- **QCBridge (the Blender bridge; its own repository `../QCBridge`, GPL-3): 0.5.0 is RELEASED (2026-11-19, GitHub `v0.5.0`).**
  Its agent's settings window is built on THIS repository's `min-ui`, `min-theme` and `min-present` as path dependencies
  (`../../minplatform/crates/...`, `agent/src/settings/window.rs`): a change to those crates' public API can break the
  agent's build - build `../QCBridge/agent` after one, and a QCBridge release names a pushed commit here. The round's
  record (the start measured and mended within SRT - Kyber was weighed and dropped again; a geometry-nodes bake on the
  replica; the window; the release as it is made) is in the local Claude memory, not in this repository; QCView's part
  of it is the timing lines of a live stream's start in the log (`stream_feed.rs`, `min-ffmpeg`'s live open).
- **Talk before building.** Design changes get a scoped proposal — "rulings needed" with [proposed] defaults — and are built on
  the user's go. Every ruling is dated in the canon. A new step starts with an agent reading QCView's code into a spec.
- **QCView's behaviour wins ties.** Read QCView-Player's code before porting a piece; a divergence needs a written reason (and a
  QCView bug found on the way is listed for the user to rule on, not fixed silently).
- **Carry QCView's shortcuts** with every ported panel (grep its Main.qml, the C++ key filter, `key_map.rs`); the key goes in
  the tooltip.
- **Strings:** every UI string through `min_i18n::trc("<QCView's context>", …)`; a new string gets drafts in all 11 languages via
  `tools/i18n/add_drafts.py` (marked drafted / unreviewed).
- **Walks:** build `--release`, launch the app for the user's walk after each change, never kill an instance the user may be
  using (ask them to quit it), never send synthetic input to the user's desktop.
- The sibling repos (`../QCView-Player`, `../minNotes`, `../ufb`, `../MinRender`, the QCBridge companions) may be
  edited ONLY on a branch that never touches `main` (user 2026-11-07: "you can touch other repos as long as we work in a
  branch for now without affecting main"); pushing the branch is fine, merging is the user's call. Measure and read them
  freely; vendor frozen contract sources with a stamp.
- **Pushing is asked for ONCE PER SESSION** (the owner, 2026-11-19: "request permission once per session ... there might
  be a time where we are experimenting and don't yet want to push"). At the first commit of a session that could be
  pushed, ask whether this session may push as the work goes. With a yes, push your own commits to `main` here and to
  working branches of the sibling repos without asking again that session; with a no, or before the answer, commit
  locally and say how far `main` is ahead. A yes does not carry to the next session. Merging a sibling repo's `main`,
  tags and releases are on the owner's word each time, whatever the answer.
- Spike protocol (§21.3): one question, one pass bar with a number, one time box, one written
  verdict in `docs/spikes/`. No verdict = not done. Spikes die; they are never renamed into crates.
- `docs/spikes/P0-baseline.md` holds the measured Qt numbers every pass bar is compared against.
- PRIVACY (this repo is PUBLIC): `fixtures/` (client footage, derived fixtures, traces, logs, `sources.env`) is gitignored and
  must stay so; no tracked file names a client, a job, a source filename (a `.blend`, a clip) or a path under `~/Sync`.
  Spikes and tools take media paths from `fixtures/sources.env` or the command line, never as literals. Traces/logs/screens go
  under `fixtures/` or `docs/spikes/**/out/` (both ignored). Machine-specific recipes (the Windows box) live in the local
  Claude memory, not here. Tests on the Windows box use synthetic fixtures generated there only.

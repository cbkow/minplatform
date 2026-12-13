---
title: Collections, Notes & Folders
permalink: /documents/
nav_order: 4
---

# Collections, Notes & Folders

A **collection** is one `.mnd` file. It holds **notes**, **folders** and
**canvases**, and with them **summaries**, **PDFs** and **decks** as entries
of their own, all listed as a tree in the sidebar. Keep the file on a local disk,
a NAS share or a sync folder and open it from macOS or Windows.

A window shows one collection at a time. Opening another collection, or
making a new one, closes the one that is open first, and asks about changes
that are not saved to the document yet (see [Saving & Shared Storage](saving.md)).

![The Tidewater collection: the sidebar tree beside the Welcome note](images/mn3-sidebar-tree.png)

## Starting

With no collection open the window reads "No collection is open" and offers
two buttons, **New Collection…** and **Open…**. The line under the heading
names the keys and a third way in: "New Collection… (Ctrl+Alt+N), Open…
(Ctrl+O), or drop a file here" (on macOS the keys are shown as symbols). See
[Files dropped on the sidebar or the first window](#files-dropped-on-the-sidebar-or-the-first-window).

| Command | macOS | Windows |
|---|---|---|
| **File > New Collection…** | `Option+Cmd+N` | `Ctrl+Alt+N` |
| **File > Open…** | `Cmd+O` | `Ctrl+O` |
| **File > Close Collection** | `Cmd+W` | `Ctrl+W` |

- **New Collection…** asks nothing: an **untitled** collection opens at
  once, in editing, with the caret in its one empty note. It has no file
  yet. The footer reads "Untitled — not saved to a document yet" until the
  first **Save**, which asks where the file goes. See
  [A new collection](saving.md#a-new-collection).
- **Open…** takes a collection (`.mnd`) or a package (`.mnpkg`). A package is
  unpacked to a folder first and the unpacked collection is opened.
- **File > Open Recent** lists the last ten collections you opened, with
  **Clear Menu** at the end.

## The sidebar

The sidebar lists the collection's tree. Each row is a note, a canvas or a
folder; a canvas has a box icon, a folder a caret when it has something in it.
A PDF, a deck and a summary each have an icon of their own; see
[PDFs and decks](#pdfs-and-decks) and [Summaries](#summaries).

- Click a note or a canvas to open it. Clicking a folder selects it and
  opens nothing.
- Click a folder's caret to fold or unfold it. The caret does nothing else:
  the selection stays where it was.
- The open note or canvas is the filled row.
- A dot at the end of a row marks a note with changes that are not saved to
  the document yet.
- Drag the sidebar's edge to change its width.

The three buttons at the top of the sidebar make new entries:

| Button | Menu | macOS | Windows |
|---|---|---|---|
| New note | **File > New Note** | `Cmd+N` | `Ctrl+N` |
| New canvas | | | |
| New folder | **File > New Folder** | `Shift+Cmd+N` | `Ctrl+Shift+N` |

A new entry goes beside the selected row, or inside it when the selected row
is a folder. A new note opens ready to type: making a note or a canvas puts
the window in editing (see [Reading and Editing](#reading-and-editing)). A new folder is called
"New folder" and opens its name for editing. A new canvas opens at once; see
[The Canvas](canvas.md).

### Names

A note has a name of its own, edited in the sidebar. Until you give it one,
a note is called by its first line, and a note with no text shows as
"Untitled". A canvas without a name also shows as "Untitled".

To rename a row, double-click it, or select it and press `Enter`, or choose
**Rename** from its context menu or **File > Rename**. Type the name and
press `Enter`; `Esc` leaves the name as it was. Clearing a note's name gives
it back its first line.

### The context menu

Right-click a row for **Rename**, **New Note**, **New Canvas**,
**New Folder** and **Delete…**. Right-click the empty part of the tree for
**New Note**, **New Canvas** and **New Folder**.

![The context menu of a row in the sidebar](images/mn3-sidebar-context-menu.png)

### Deleting

**Delete…** asks first. Deleting a folder removes the folder and everything
in it. The entry leaves the document at the next **Save**.

If you delete the note that is open, another note opens in its place; when
none is left, a new empty note is made.

### Keys in the tree

Click a row and the tree takes the keys:

| Key | Does |
|---|---|
| `Up` / `Down` | Move the selection; a note opens as it is reached |
| `Left` | Fold a folder, or go to the row's folder |
| `Right` | Unfold a folder |
| `Enter` | Rename the selected row |
| `Delete` or `Backspace` | Delete the selected row (asks first) |
| `Esc` | Give the keys back to the note |

### Moving rows

Drag a row to put a note, a canvas or a folder somewhere else in the tree.

- **Between two rows:** a line shows where the row will land. Let go over
  the upper half of a row to land before it, over the lower half to land
  after it.
- **Into a folder:** let go over the middle of the folder's row; the folder
  lights up. The row goes inside it.
- **Out to the top level:** let go below the last row, or beside a row that
  is at the top level.

A folder moves with everything in it. A folder cannot be dropped into
itself or into something inside it, and nothing can be dropped into the
User Guide. The new order is part of the collection: it reaches the
document at the next **Save**.

Two other drags end on the tree or start from it:

- Drag blocks by their grip onto another note's row to move them to the end
  of that note (see [Editing](editing.md)).
- With a canvas open, drag a note's row onto the canvas to put the note
  there as a card (see [The Canvas](canvas.md)).

### The User Guide

This manual is inside the application, as a folder of pages named
**User Guide** at the foot of the sidebar, after the collection's own tree.
It is away at every start and comes when you ask for it.

| Command | macOS | Windows |
|---|---|---|
| **Help > User Guide** | | |
| **Help > Keyboard Shortcuts** | `Cmd+/` | `Ctrl+/` |
| **View > Show / Hide the User Guide** | | |

- **Help > User Guide** shows the folder and opens its first page.
  **Help > Keyboard Shortcuts** opens the page of keys.
- **View > Show / Hide the User Guide** puts the folder away, or brings it
  back.
- Once shown, the folder stays until you hide it or quit minNotes. It is
  not remembered: the next start has it away again.
- Click a page's row to open it. A link from one page to another opens that
  page.
- The pages can only be read: nothing can be typed in them, and their rows
  cannot be renamed, deleted, added to or dropped on.
- The guide is not part of your collection. It is not saved into the
  document, exported or packaged with it, and the sidebar's search does not
  look in it.
- The guide is shown beside a collection: with no collection open,
  minNotes asks you to open or make one first.

## Searching the collection

The field at the top of the sidebar searches every note of the collection.
Click it or press `Shift+Cmd+F` / `Ctrl+Shift+F`.

![Search results in the sidebar for "harbour"](images/mn3-sidebar-search.png)

- While something is typed in the field, the results stand in the tree's
  place: one row for each note with its name and the number of occurrences,
  and under it up to three lines of the note with the word found shown
  stronger.
- A note is a result when it holds every word you typed, in any order. Put
  words in quotes to keep them together.
- Notes whose name holds the words come first; the rest follow in the tree's
  order.
- Searched: the notes' names, their text, and the notes written on videos
  that have been shown. Not searched: the text inside PDFs, and canvases.
- The search reads the collection as it stands, including changes that are
  not saved to the document yet.
- Click a result to open the note with the find bar on that word, at that
  occurrence. `Enter` opens the first result. `Esc` empties the field and
  brings the tree back.

To find text inside the open note only, use `Cmd+F` / `Ctrl+F`; see
[Editing](editing.md).

## The toolbar and the footer

The **toolbar** over the page holds what edits at the caret: block types,
indent, inline formatting and colours, and the things you insert. Its
buttons are described in [Editing](editing.md). The toolbar changes with what
is current: a video block, a picture or PDF block, and a canvas each show
their own set of tools.

The **footer** under the page holds what acts on the note and the collection
as wholes.

![The footer: the sidebar and Side Note buttons, the readout, and the pin, paper, find, undo, redo and Save](images/mn3-footer.png)

- At the left end, the sidebar's button; it is lit while the sidebar is open.
  Beside it, the Side Note button puts the summary beside the page away and
  brings it back; see [Summaries](#summaries).
- Next to it, the **readout**: where the collection stands. It reads "Saved",
  "1 note changed — not saved to the document", "Saving…", and so on (the
  full list is in [Saving & Shared Storage](saving.md)). Short notices also
  appear here for a few seconds, such as "Moved 2 blocks to “Kickoff” — Undo
  takes them back".
- At the right end: Always on Top (the pin), the note's paper (a sun or a
  moon), find in this note, undo, redo and Save. The pin is lit while the
  window is kept on top; see [Always on Top](#always-on-top). The paper
  button is described under [Light and dark paper](#light-and-dark-paper).
  The Save button is lit while something is not saved to the document yet.

The button for reading (the book) is the last one at the right end of the
toolbar; see [Reading and Editing](#reading-and-editing).

### Light and dark paper

A note's page is dark or light. The interface around it stays dark.

- The footer's sun button gives the open note light paper; on a light note
  the button is a moon and gives dark paper back.
  **View > Light Paper** does the same.
- The paper is the note's own and is kept in the collection: everyone who
  opens the collection sees the note on the same paper.
- A note imported from Word, a spreadsheet, OpenDocument or RTF starts on
  light paper. So does every new note while **View > New Notes on Light
  Paper** is ticked.
- Canvases stay dark.
- A version of minNotes before 3.0.5 opens the collection and shows every
  note dark; the choice is kept in the file.

### Hiding them

| Command | macOS | Windows |
|---|---|---|
| **View > Sidebar** | `Cmd+1` | `Ctrl+1` |
| **View > Toolbar** | `Cmd+2` | `Ctrl+2` |
| **View > Footer** | `Cmd+3` | `Ctrl+3` |

**View > Toolbar Over the Page / Across the Window** switches the toolbar
between sitting over the page only, beside the sidebar (the default), and
running across the whole window above the sidebar.

### Always on Top

**View > Always on Top** keeps the minNotes window above the windows of
other applications, for notes you want in sight while you work in another
program. Choose it again to let the window go back among the others.

| Switch | macOS | Windows |
|---|---|---|
| **View > Always on Top** | `Option+Cmd+T` | `Ctrl+Alt+T` |
| The pin button in the footer | | |

The menu item is ticked and the pin is lit while it is on. The choice is
kept on this machine and holds the next time minNotes starts.

### The menu bar on Windows

On macOS the menus are in the system's menu bar. On Windows they are a bar
at the top of the window: **File**, **Edit**, **Format**, **Export**,
**View** and **Help**, with the same items and the same keys, `Ctrl` in
the place of `Cmd`. What macOS keeps in its **minNotes** menu is there too:
**Exit** at the foot of **File**, and **Licenses…** and the version under
**Help**.

To use the bar from the keyboard, tap `Alt` or press `F10`, or hold `Alt`
and press a menu's letter; then the arrow keys, `Enter` and `Esc`. The
letters are in [Keyboard Shortcuts](shortcuts.md#window).

## Reading and Editing

The window is either in **reading** or in **editing**. Reading is for looking
at a collection without changing it by accident; editing is for writing.

- A collection that exists opens in reading. A new, untitled collection
  is in editing.
- Making a note or a canvas puts the window in editing.
- The choice is remembered for each collection on this machine: a
  collection you left in editing opens in editing the next time.

One switch serves the whole window:

| Switch | macOS | Windows |
|---|---|---|
| The book button at the right end of the toolbar | | |
| **View > Reading Mode** | `Cmd+R` | `Ctrl+R` |

The footer confirms with "Reading — the note cannot be changed" or
"Editing".

In reading:

- There is no caret and nothing can be typed. The toolbar keeps the book
  button alone, lit; its other tools are put away.
- Blocks show no grip, tables no handles, and a picture no outline or
  resize corners.
- You can still select and copy text, find in the note, search the
  collection, export, play and scrub a video, turn a PDF's pages and use a
  code block's copy button.
- A plain click opens a link.
- A click on a task's box still takes it to its next state (see
  [Editing](editing.md)). This is the one change reading allows.
- Writing notes on a video and drawing, on a video, a picture or a PDF
  page, are off.
- On a canvas a drag moves the view and nothing is moved, drawn or
  entered. A click still chooses a card, so that a video card can be
  played and a PDF card's pages turned; see [The Canvas](canvas.md).
- A table shown as a board can be looked at, not changed; see
  [Tables](tables.md#a-table-as-a-board).
- **Open PDF** and **Open Image** work, with text selection, copy and find
  in a PDF; see [The Large View](media.md#the-large-view).
- A key that would change the note does nothing. The footer says
  "Reading — press Cmd+R to edit" ("press Ctrl+R" on Windows). A file
  dropped on the page gets the same answer.
- The note's text is not offered to the desktop's writing tools, such as
  Grammarly, so nothing is underlined on a page you are only reading.
- A note that is only read is never marked as changed: the frame a video
  was left on and the page a PDF shows are not written into the note while
  reading.

The sidebar is not part of reading: you can make, rename and delete
entries there in either state.

## PDFs and decks

A PDF or a deck can be an entry of the collection, beside the notes. Its row
has its own icon, and selecting it shows the document where a note would be.
The sidebar stays, and so does a summary beside the page.

![A PDF entry open beside a summary](images/mn3-pdf-entry.png)

- **A PDF** opens in the PDF's view: every page in one scrolling column,
  with the strip of small pages, zoom, find, text you can select and copy,
  and the drawing tools. It is the view described in
  [The Large View](media.md#the-large-view), without a way back: you leave
  it by choosing another entry. Make one with **File > Import…** or by
  dropping a PDF on the sidebar; see [Import](import.md).
- **A deck** is a presentation converted to web pages, shown live: its
  animated pictures move and its text can be selected. At the left is a strip
  of small slides; click one to go to it. The keys are in
  [Keyboard Shortcuts](shortcuts.md#a-deck). **Open in Browser**, at the
  right of the view's head, opens the same pages in your browser. Decks are
  made by the import assistant; see [Import with an Assistant](assistant.md).

![A deck entry with its strip of small slides, beside a summary](images/mn3-deck-entry.png)

The words of a PDF's pages and of a deck's slides are kept with the entry.
Searching the collection finds them, and a link to a place can lead to a
page or a slide.

A PDF dropped on the page of a note is still a block of that note; see
[Media & Drawing](media.md#pdfs).

## Summaries

A summary is a note written to sum up the others: a list of what the
documents ask for, each line a link to the place it came from. It is read
in a column **beside the page**, between the sidebar and the page, so that
the summary and the document it points into are seen together.

![A summary beside the Schedule note](images/mn3-summary-beside.png)

- Click a summary's row to show it beside the page. It never opens in the
  page itself.
- Press a link in the summary to open its place in the page: a paragraph
  of a note, a row of a table, a page of a PDF, a slide of a deck. The
  summary stays where it is.
- Drag the line at the column's right edge to change its width. The X at
  its head puts it away; so do **View > Side Note** (`Cmd+4` / `Ctrl+4`)
  and the Side Note button in the footer, and each brings it back.
- A summary's row has a list icon in blue, and a mark at its end while it
  is shown.
- The column is for reading. To change a summary, right-click its row and
  choose **Make Regular Note**, edit it as any note, then choose
  **Make Summary** on the same row.
- Any note can be made a summary with **Make Summary**. A regular note
  cannot be shown beside the page.

Summaries are usually written by the import assistant; see
[Import with an Assistant](assistant.md).

## Files dropped on the sidebar or the first window

Dropping files on the sidebar brings them into the collection. (A file
dropped on the page of a note becomes a picture or a file chip in that note
instead; see [Media & Files](media.md).)

| What you drop | What happens |
|---|---|
| A collection (`.mnd`) or a package (`.mnpkg`) | It is opened, with the usual question about unsaved changes. Other files in the same drop are left, and the footer says so. One made by minNotes 2 is offered its import; see [Coming from minNotes 2](from-2.md) |
| Documents that **File > Import…** reads (Markdown, HTML, Word and so on) | Each becomes a new note, as an import does; see [Import](import.md) |
| A PDF | An entry of its own, shown in the page's place; see [PDFs and decks](#pdfs-and-decks) |
| Any other files (pictures, videos, anything else) | One new note, named for the first file, with the files in it as blocks |

Where the new notes go depends on the row you drop on: into a folder, beside
a note or canvas, or at the top level when you drop on the empty part of the
tree. The row is outlined while the files are over it. The footer says what
was made, and the last note made is opened.

**The first window.** With no collection open, the whole window takes a
drop, by the same rules. A collection or a package opens. Documents and
other files start a new, untitled collection and land in it: the documents
as imported notes, the other files as one note. Save it when you want to
keep it; see [A new collection](saving.md#a-new-collection).

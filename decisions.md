# Decisions

Choices made without asking, for you to review. Newest first. Each entry says what was chosen,
what else was considered, why, and how to undo it.

## Status of branches (all merged into `main`)

Everything below is in `main`, merged after you tried it and said so. The "Checked" column says
what had been checked before the merge.

```sh
cargo run --release -p app -- 1706.03762v7      # Mac app
cd crates/app && trunk serve --release          # web: http://127.0.0.1:8080
```

| Branch | What it adds | Checked |
|---|---|---|
| `try/cache` | Versioned cache: files in `cache/v1/`, IndexedDB in the browser | Native run plus tests. The browser path type-checks but hasn't run |
| `try/figures` | Figures cached as bytes and drawn from them | Native: 4 figures cached as PNG bytes. Not yet seen in a browser |
| `try/input` | Real gpui link field; paste no longer opens; Open paper button | Simulated-keystroke tests (type, select all, copy, cut, paste, Return) |
| `try/web-shell` | HTML bar in the browser, gpui draws only the paper | wasm build, lint and a JS syntax check. **Not opened in a browser** |
| `try/math` (on top of `try/web-shell`) | Real math rendering (Typst): display and inline formulas | Fixture test: 450 of 452 formulas render. Seen on screen in round 3 (below) |
| `try/caption-math` | Math in captions, notes, table cells, references and headings; Book weight (D14, D15) | Tests |
| `try/white-figures` | Figure images on a white card (D16) | Tests, including a gpui window test of the card size |
| `try/toc` | Contents panel, ⌘\\ to hide or show (TOC1, TOC2, D17) | Tests against arXiv's own sidebar in all four fixtures; click and key tests |
| `try/tables` (on `try/round3`) | Tables with merged cells, headers and rules; file format 2 (T3, T4) | Tests; offscreen screenshots of Transformer Table 3 and Llama 2 Table 1 |
| `try/annotate` (on `try/tables`) | Select, copy, highlight, underline, notes panel, ⌘/ sheet (A1–A6) | gpui window tests for every gesture and key, including real mouse events over laid-out text; offscreen dark-mode screenshots. **Not tried by hand yet** |
| `try/round3` | All of the above, merged | All checks pass. Offscreen Metal screenshots (dark and light) of the Transformer and DDPM. **Not opened in a browser; clicks and keys checked only in tests** |

## 2026-11-30: citation links and preview (`try/phase-1`, hover only)

Phase 1, task 2. Citation markers that lead to a reference in the paper are links on screen. The
click, the jump and opening a reference's link come in later tasks.

### L1. A hit counts only over the glyphs, and reports a citation, not a position
- **Chose:** each text with citations hit-tests its own layout on every mouse move and reports the
  citation index under the pointer, with the line box it's on, in a `Hit` cell beside `Pointer`.
  Only `Ok` from `index_for_position` counts; `Err` (empty space past a line's end, including a
  wrapped line's end) is no hit. The paper takes the cell on every move, so a margin never shows
  an old hit. Selection keeps its nearest-character snapping. Table cells report a citation but
  stay unselectable. A marker over several words is one index, so one link. In a flow every word
  is its own box, rounded up to whole pixels, so inside a marker the whole box of each word
  except the last counts, which closes the gaps of about half a pixel between words; the last
  word's own slack and the empty end of a line do not. Nothing is hovered while a mouse button
  is held for a drag.
- **Alternatives:** reuse `Pointer` and look the position up afterwards (cells have no position;
  the nearest-character snapping would make the empty space after a line a hit); gpui's
  `InteractiveText` (A4 says why not).
- **Undo:** stop calling `Cites::moved` in `PaperView::drag`.

### L2. The hand cursor follows state, one frame late
- **Chose:** the paper area gets `cursor_pointer` while the pointer is over a resolved citation.
  The state changes on a mouse move and redraws only when it changes.
- **Alternatives:** a hitbox over each marker (would sit over the text and could block selection).
- **Undo:** remove the `when(pointing)` line in `PaperView::render`.

### L3. The preview waits 400 ms, and 300 ms of grace lets the pointer reach it
The rules for every event (moves, presses, drags, double-clicks, Esc, scrolling, leaving the
paper or the window, moved text, timers) are one table, in the doc comment of `Rules` in
`crates/app/src/citations.rs`; each row has a test. This entry gives the choices behind it.
- **Opens:** after 400 ms with the pointer on one marker that has a reference (timed with gpui's
  background executor, so tests move the clock). Not while a mouse button is held for a drag, and
  not for the marker whose card a press or Esc just closed (see "After closing").
- **Size and place:** it hangs from the line of text the pointer is on: below it, or above it
  where there is more room, never over the glyphs under the pointer. One check (`room`) decides
  opening, drawing and keeping it open. Height: the roomier side of the line less 12 px. Width:
  at most 360 px and at most the window's width less 16 px. The label is one line, ending in
  "…"; the text shows whole 20 px lines, at most eight. **No card opens when the roomier side
  can't hold the label and one line of text (66 px, or 46 without a label, plus the 12 px), or
  when the window is under 136 px wide** (120 px of card is the least worth reading). Nothing is
  then open, so Esc does its normal job; a card whose room goes away later is cleared after the
  next frame, never during it. Nothing is covered or cut off at any edge.
- **Grace time:** 300 ms after the pointer leaves the marker, the paper or the card, if a card is
  open; entering the card cancels it; crossing another marker neither ends it early nor
  restarts it.
- **Closes at once, with no grace time:** a press with any button anywhere outside the card (a
  press inside it never closes it); Esc; the pointer leaving the window; scrolling by wheel, keys
  or the automatic scroll; a jump (`go_to`); zooming; a side panel opening or closing; and a
  marker the hover, the card or the dismissal depends on being drawn elsewhere or not at all.
- **Esc:** with a card open it closes it, wherever the keyboard focus is, and does nothing else
  (an open note keeps its text; the next Esc cancels it as before). With none open Esc changes
  nothing: it goes on as before and the hover, a pending wait and the dismissal are untouched. In
  the app this is a keystroke interceptor (a paper key binding never sees Esc in the note field
  or without focus). On the web the link field has the keyboard and the app never hears its Esc,
  so a page-level `keydown` listener (`web/shell.js`, deciding in `web/escape.js`) calls
  `close_card`, which takes the same path. It skips events already handled, ones from gpui's
  hidden textarea, the Esc that ends an IME composition (`isComposing`, or `keyCode` 229, which
  is what Safari sends) and Esc with Shift, Control, Option or Command (the app ignores those).
- **After closing:** a press or Esc remembers the marker it was made on (a press while the hover
  is empty, such as the second press of a double-click after a small drag, keeps what the first
  one dismissed). That marker doesn't open again until the pointer moves off it with no button
  held, or leaves the paper with no button held, or the text moves; a drag from the press
  doesn't count as leaving.
- **Which marker:** the hover, the card and the dismissal each hold one marker, a citation plus
  the text it is drawn in. Their rules compare the citation number only, because each word of a
  multi-word marker in a flow is its own text and moving between them must change nothing; the
  texts record where they are each frame and a watcher after the paper compares whole markers
  (citation and text), resetting after the frame, never during it.
- **Alternatives:** 200 ms grace (too short to cross the gap at a normal speed); 500 ms (the
  card lingers over text the reader has moved on from); closing as soon as the paper is
  unhovered (entering the card unhovers the paper, so it could never be reached); `on_mouse_exit`
  (needs the element to be hovered, which it isn't after a key press or from the toolbar); a
  fixed card height or width (it covered the citation in short windows and ran off narrow ones).
- **Why a flag:** the paper's and the card's hover events can arrive in either order; the card
  sets `over_card` and the paper's "left" handler checks it, so the order doesn't matter. Both
  use `InputModalityIndependent`, since a key press would otherwise clear hover under a still
  pointer.
- **Undo:** change `DELAY`, `GRACE`, `MIN_WIDTH` in `citations.rs`; remove `watch_escape` for
  Esc, and the `keydown` listener in `web/shell.js` for the web.
- **Not verified:** the web's Esc path in a browser; the minimum width of 120 px is a choice, not
  a measurement.

### L4. The preview isn't a dialog and has no catalog key
- **Chose:** a small card with the reference's label and text. It does not take focus, so the
  keyboard stays on the paper. It blocks the mouse for what's under it but still lets the wheel
  through (which then closes it).
- **Alternatives:** a modal or side panel (`dialog.*`: it interrupts, takes focus and needs a
  click to close, too heavy for a glance at a reference); expanding the reference inline (moves
  the text the reader is reading); gpui's tooltips (below).
- **gpui's tooltips, read in `elements/text.rs` and `elements/div.rs`:** `InteractiveText::tooltip`
  does take a character index (`text.rs:1152`), so a marker's glyphs could get one. But it is
  built non-hoverable (`tooltip_is_hoverable = false`, `text.rs:1317`) and passes no delay, so it
  uses gpui's default 500 ms (`DEFAULT_TOOLTIP_SHOW_DELAY`, `div.rs:53`) and closes on a press or
  a scroll (`clear_active_tooltip_if_not_hoverable`, `div.rs:3855` and `:3896`), so the pointer
  can't enter it. An element's `hoverable_tooltip` stays open through presses and scrolls and its
  delay can be set with `tooltip_show_delay`, but it belongs to one element's whole box, not to a
  marker's glyphs inside a text. Neither gives the card's own rules: closing on Esc, a drag, a
  jump or moved text, the dismissed marker, a 300 ms grace, and a placement that never covers the
  line. Using `InteractiveText` would also replace the `StyledText` that selection and the
  per-word flow use (A4). It could host the card if those rules were added around it.
- **Catalog:** `ui-ux-dialog` and `ui-ux-passive` have no key for a hover preview (`dialog.*` are
  modal or side panels; `chart.tooltip` is for charts). No key was invented; the preview needs one
  in the suite's catalog before it can be named there.
- **Undo:** delete `Cites::preview` and its call in `PaperView::render`.

### L5. Accessibility: one real link node per marker, named by its reference
- **Chose:** after each text with a citation, an absolute canvas places a `Role::Link` node (own
  id, no mouse handlers, so it changes neither layout nor selection) over the marker's glyphs,
  named "Reference 22" for the label `[22]` (the label without brackets; a non-numeric label
  gives "Reference Smith"; a missing one "Reference"). For a marker split over lines or words
  there is one node, over its **first part** (the first line of a wrapped text, the first word
  of a flow). A marker that starts a wrapped line is placed at the left edge of that line, not
  at the end of the line before. Markers without a reference have no node. Each citation also
  carries its `source` (`document::source_url`), found in the background, for task 3 to open.
- **Alternatives:** synthetic children (no bounds or actions of their own); one node per line
  part (duplicate names for one link); a full-size overlay per flow word (the glyph bounds are
  available for flows too, so the same canvas serves both).
- **Not verified:** test windows use a no-op accessibility hook, so only the names and the
  bounds of the node are tested. Nobody has checked it with VoiceOver.
- **Undo:** remove the `link_node` children in `styled`.

### L6. Gaps, written down
- **The keyboard can't reach citations until task 4.** A preview opens on hover only; there is no
  Tab stop, key or accessibility action yet. Until then the links are for the pointer.
- **No accessibility on the web (P1).** gpui_web has no accessibility adapter, so the link nodes
  exist in the tree but nothing reads them in a browser. Hover, the cursor and the preview work
  the same on wasm (it builds and lints; it hasn't been run in a browser).
- **Unresolved markers** draw as plain text and are logged once per open (all unresolved hrefs,
  citations or not). Other links look as before.
- **Alternatives:** none worth the work. Making citations reachable by keyboard now would build
  task 4; logging only unresolved citations is deferred.
- **Undo:** the first two end with tasks 4 and a web accessibility adapter in gpui_web; for the
  third, drop the `eprintln!` loop in `Reader::open`.

## 2026-11-29: projects, zoom, canvas and Claude Code (planned)

Made before building, after checking the pinned gpui, the test papers and the Claude Code docs.
Each phase updates its rows if the build shows something different.

| # | Chose | Considered, and why not | Undo |
|---|---|---|---|
| P1 | Every phase targets the Mac and the web. What a browser can't do gets a clear message, never a silent gap | Mac only: you asked for the web too | Put the feature behind a non-wasm `cfg` |
| P2 | One shell state in Rust with two renderers: gpui on the Mac, HTML on the web. It replaces D3's three calls with one call each way | Writing the logic twice: the copies would drift | Go back to D3's calls in `web_shell.rs` |
| P3 | On the web, the home page, create dialog and navbar are HTML. gpui draws the paper, canvas and annotations | gpui for all of it: loses the browser's own text fields (D1) | Draw the gpui versions on wasm |
| P4 | A new pure crate, `project`, for the user's work, its commands and undo | Inside `app` or `store`: harder to test alone | Move it into `store` |
| P5 | Every command gets a new version number that is never reused; undo goes back to the older number | +1 and −1: undo plus a new edit could look saved and lose work | None: needed for safe saving |
| P6 | `project.json`, `document.json` (the user's work) and `view.json` (zoom, scroll, panels) are separate. `## Notes` in the paper file stays empty | Notes in the paper's Markdown: risks its lossless round trip | Export into `## Notes` on save |
| P7 | Conflicts are found by comparing a hash of `document.json` with the last one saved or loaded | File dates: the browser's storage has none | Compare dates on the Mac |
| P8 | One save at a time per project, always writing the latest state | Saves in parallel: they share a temporary file name | Give each write its own temporary name |
| P9 | Delete uses the macOS Trash, or a `trash/` area kept for 30 days in the browser, both with Undo | Deleting for good in the browser: no way back | Change the 30 days |
| P10 | Saved papers are copied into projects, and the originals stay. A saved copy of the same version is reused | Moving them: a failed move could lose papers. Downloading again: breaks "fetch once" | Delete the copied projects |
| P11 | Links come from the parsed document. All that resolve are kept, but only citations can be clicked. The rest are logged and shown as plain text | Using the HTML: a paper opened from disk may not have it | Make the other link kinds clickable |
| P12 | A click on a citation opens the reference's link, or an arXiv ID or DOI in its text. Only `http` and `https` links open | Links only: just 70 of 312 references in five papers have one; IDs bring it to about 169 | Drop the text search in `source_url` |
| P13 | One scale multiplies every length in the paper, so zooming keeps the same lines | Scaling only the text (today): lines re-wrap | Put back the fixed column width |
| P14 | ⌘[ goes back through jumps, then to the previous project, then Home | Jumps only: loses today's Back | Change the `Back` handler |
| P15 | A is the arrow tool only on the canvas. Space pages the paper and pans the canvas. Tab switches modes only from the paper or canvas | Global keys: they clash with A1 and with typing | The key bindings |
| P16 | Annotations are saved and can be undone. This replaces A2; A3's delete without asking stays | Keeping them in memory: they're lost on quit | Don't load `document.json` |
| P17 | The terminal uses `alacritty_terminal`, including its own PTY, if its dependencies need no C library | `portable-pty`: a second crate for the same job. Zed's terminal code: it's GPL, so it isn't copied | Add `portable-pty` |
| P18 | In the browser, the terminal and Ask Claude say "Claude Code needs the Mac app" | A bridge to the computer: needs a server | Hide both on the web |
| P19 | Claude Code contacts Anthropic only when the user opens its panel or asks a question. Quick questions get read-only tools, and permission checks are never skipped | Full tools: a paper could contain instructions aimed at Claude | Remove the Claude features |
| P20 | The Mac supplies the double-click time and Reduce Motion setting. The web uses 500 ms and the browser's reduced-motion setting | Fixed values everywhere: ignores the user's settings | Use fixed values |
| P21 | ⌘Q and closing the window wait for the save and can be stopped. A Dock quit or logout can't be. The web saves when hidden and warns before leaving with unsaved work | Relying on gpui's quit hook: it gets 200 ms and can't cancel | Remove the checks before quitting |

## 2026-11-30: annotations (`try/annotate`, on top of `try/tables`)

### A1. Shortcuts borrowed from the readers people already use
- **Chose:** Preview's ⌃⌘H / ⌃⌘U / ⌃⌘N, Hypothesis' single keys on a selection (h, u, n or a) and
  ⌃⇧H to hide marks, Zotero's ⌥1 / ⌥2 tools, Apple Books' ⇧⌘N notes panel. Colours on ⌃⌘1–5;
  the last colour is kept. A middle-button drag highlights directly (the spec's gesture).
  ⌘/ shows them all.
- **Alternatives:** our own scheme; only one source.
- **Why:** nothing new to learn. The single keys only work while the paper has focus (gpui key
  context "PaperView"), so typing in the link or note field never triggers them.
- **Undo:** `paper_view::bind_keys`.

### A2. Annotations live in memory only, with no undo
- **Chose:** marks and notes last until another paper opens or the app quits. Nothing is written to
  the paper's `.md` or the cache, and there's no undo, as you asked.
- **Why:** your call for this round. The model already uses the spec's anchors
  (`document::Annotation`, block id plus char offset), so saving them into `## Notes` later is a
  small, separate step.
- **Undo:** n/a. To save them, write `PaperView::annotations` through `store` on change.

### A3. Delete without asking
- **Chose:** click a mark, then ⌫ (or Delete mark in the Notes panel) removes it at once.
- **Alternatives:** a confirmation; undo.
- **Why:** deleting a mark is routine and redoing it takes one drag (`ui-ux-active`: routine
  actions skip the confirmation). Undo was ruled out for this round (A2).
- **Undo:** add a confirmation in `delete_annotation`.

### A4. Selection hit-tests the text under the pointer
- **Chose:** each piece of selectable text hit-tests its own gpui text layout on every mouse move
  and press (past a line's end counts as the nearest character). The paper's press, drag and
  release take that position for the same event, so a press in a margin finds none and clears.
  A drag ends when the button is let go anywhere, even outside the paper. Heading numbers are
  drawn apart from the heading text, so the text maps 1:1 to the block's plain text. The paper
  takes keyboard focus when it opens.
- **Alternatives:** gpui's `InteractiveText` hover (tried first: it only reports when the
  character changes, so presses were dropped); keep every layout and hit-test it from the view
  (gpui panics on layouts that weren't painted, and a virtual list has plenty); gpui's editor (far
  more code).
- **Limits:** table cells can't be selected. Dragging into a margin keeps the last character
  reached. Words in a paragraph with inline math are separate boxes, so a highlight there shows
  hairline seams between some words.

### A5. A one-line note field in a Notes panel on the right
- **Chose:** the existing text field, in the panel, mirroring the contents panel on the left.
  Return or ⌘↩ saves (empty removes the note), Esc cancels. A dot in the margin marks a paragraph
  with a noted mark. Clicking a noted mark opens the panel.
- **Alternatives:** a popover at the mark; a multi-line editor.
- **Why:** reuse. The field is one line while typing, and the note wraps when shown.
- **Undo:** `PaperView::notes_panel`.

### A6. Five semi-transparent colours
- **Chose:** yellow (default), green, blue, pink and purple at 35 % opacity (60 % when selected).
  Underlines are 2 px in the colour (3 px when selected). Each colour is named in the Notes panel
  ("Highlight", "Underline"), so colour isn't the only cue for the kind.
- **Checked:** dark mode, by screenshot. Light mode hasn't been looked at.

### A7. A toolbar that is always on screen
- **Chose:** a row above the paper, on the Mac and the web: Highlight, Underline, five colours, Add
  note, Delete mark (only when a mark is selected), Notes and Shortcuts. Each button shows its key,
  and a short hint says what's possible now. With text selected, Highlight and Underline mark it;
  otherwise they turn that tool on or off. This replaces the floating tool badge.
- **Alternatives:** a popover at the selection (needs its position on screen, and shows nothing
  until you select); buttons in the top bar (that bar is HTML on the web, so they'd be built twice).
- **Why:** the tools were keyboard-only, so nothing on screen showed they existed.
- **Checked:** real clicks in gpui window tests; the buttons wrap and stay clear of the Notes panel
  at 980 px with both panels open; a dark-mode Mac screenshot (taken before wrapping was added).
  The web build contains the toolbar, but **nobody has clicked it in a browser**.
- **Undo:** remove `PaperView::toolbar` from `render`; the keys still work.

## 2026-11-30: tables (`try/tables`, on top of `try/round3`)

### T3. Tables keep merged cells, headers and rules
- **Chosen:** no more "too complex" placeholder.
  - Each top-level `ltx_tabular` in a table float becomes a grid of cells, with rowspan/colspan, header
    (`th`, `ltx_th`, `thead`), alignment, and thin or thick horizontal rules (`ltx_border_t/b`,
    `_tt/_bb`).
  - A tabular nested in a cell stays part of that cell's text.
  - Drawn with gpui's CSS grid (columns `minmax(min-content, 1fr)`), so merged cells span as in the
    paper.
- **Result:** Transformer Table 3 (rowspans) and Llama 2's tables now render. Llama 2 has exactly its
  53 non-empty top-level tabulars. Checked by eye in offscreen screenshots.
- **Known issue:** a table slightly wider than the column scrolls sideways inside its box, but gpui
  shows no scrollbar, so the last column looks cut off (Llama 2 Table 1's LR column). Possible fixes:
  shrink wide tables to fit, or draw a scroll hint.

### T4. File format 2, and old papers rebuilt from their saved HTML
- **Format:** a table is a pipe table (a merged cell padded with empty cells across its columns),
  with its cells' layout in the block's JSON attributes; defaults are left out.
- **Migration:** a format-1 file is reported as outdated. The app rebuilds it from the
  `source.html` kept beside it (no download), keeps the metadata, and saves it as format 2. Without
  that HTML it's fetched again.
- Checked on the real cache: the Transformer paper was migrated on open.

## 2026-11-29: round 3 (bolder math, math in captions, contents, white figures)

### D14. Bolder math: the font's Book weight, not a stroke
- **Chosen:** bundle New Computer Modern Math **Book** in place of Regular. It has the same family
  name and metrics, and it is the heavier weight the font's authors made for screens.
- **Considered:**
  - A thin text stroke in Typst (`#set text(stroke: …)`). The stroke is in points, so it doesn't
    scale with the formula, it thickens joins unevenly, and it grows the glyphs past their measured
    bounds.
  - Bundling both weights (2.7 MB) to switch later. Not needed.
- **Measured** at 15 pt, rasterized at 8×: 13.6% more ink over five sample formulas, identical
  widths and baselines, nothing clipped. Fixture coverage unchanged (450 of 452).
- **Undo:** put `NewCMMath-Regular.otf` back (from `typst-assets` 0.15.1) and bump `RENDER_VERSION`.

### D15. Inline math everywhere text appears, each text size with its own pictures
- **The report:** "below 3.2.2, a small description with LaTeX rendering missing" in *Attention Is
  All You Need*. The Figure 2 caption there has no math. The small text is footnote 4, shown just
  above the 3.2.2 heading: its `q`, `k` and `q·k = Σ qᵢkᵢ` were raw LaTeX, because only paragraphs
  and list items used the word/formula flow (D12).
- **Chosen:** figure and table captions, table cells, footnotes, references and headings all use
  the same `Body` as paragraphs. A flow carries its text type (size, line height) and sets it
  itself, so its words, its formulas and its baseline can't disagree. One collector,
  `paper_view::formulas`, walks every text, so everything it finds is rendered.
- **Considered:** drawing the 15 px pictures scaled down to 13 px in captions. gpui rasterizes an
  SVG once at its own size and then scales the bitmap, so that would be softer (and headings would
  be scaled *up*). Each size is rendered instead (13 px for captions, 16–21 px for headings),
  cached per size like the zoom levels (D13). A formula used at two sizes renders twice.
- **Undo:** make `body()` return `Body::Text` for the small types; their math goes back to LaTeX.

### TOC1. Every heading, nested by the paper's structure, as on arXiv
- **Chosen:** `document::table_of_contents` lists every heading: the abstract, sections,
  subsections, run-in paragraph titles and References. This is the same set as arXiv's own sidebar.
  An entry's depth is one below the nearest earlier heading of a lower level.
- **Considered:** using the raw heading level. Rejected because LaTeXML gives the abstract an
  `h6` and paragraph titles an `h4`/`h5`, so the abstract would be indented four steps.
- **Checked:** against the arXiv sidebar saved in each fixture: same entries, order and depth.
  The one difference is that DDPM's sidebar drops an unnumbered appendix.
- **Undo:** remove `crates/document/src/toc.rs` and its export in `lib.rs`.

### TOC2. A panel left of the paper that hides and shows as a whole
- **Chosen:**
  - 220 px wide, so the 680 px column still fits the default window.
  - Clicking an entry puts its heading at the top of the view.
  - The section at the top of the view is marked with an accent bar and bold text.
  - ⌘\\ or the Hide / Show contents button toggles it. It starts open, and the choice is kept from
    paper to paper.
- **Considered:** folding each section separately. Skipped as more than needed.
- **Known limits:**
  - In a long paper, the marked entry can scroll out of the panel; the panel doesn't follow it.
  - Figures and display formulas are a fixed 680 px wide. With the panel open they are clipped
    in windows narrower than about 964 px (before, about 744 px). The default 980 px window fits.
    Hide the panel in a narrow window.
  - If the last section is shorter than the window, clicking it can't bring its heading to the
    top, so the section before it stays marked.
  - Entries can't be reached with the keyboard yet (only the panel toggle), like the rest of the
    app's accessibility gap.
- **Undo:** remove `crates/app/src/contents.rs` and its calls.

### D16. Figures on a white card the size of the decoded image
- **Chosen:** each figure image is drawn on a white card (`figure_paper` theme role, white in both
  modes) with a 4 px margin and 4 px corners. Many figures are transparent PNGs drawn in black,
  unreadable on the dark background. The card takes the decoded image's size (`fit()`), not the
  size the page declares, so a wrongly declared aspect leaves no white band. The outer box keeps
  the declared size, so the list height doesn't change when a figure decodes (D6).
- **Considered:** a white background on the `img` itself. Rejected because gpui paints it over
  the whole box in every load state, so dark mode would flash white while the image decodes.
- **Known limit:** DDPM declares Figure 6 as 1×1 px, so it shows as a small white dot in dark
  mode (it was an invisible 1 px image before). The declared size is the bug; it is left as is.
- **Undo:** in `figure_box`, draw `img(...)` without the card, and remove `figure_paper`.

### D17. Contents titles keep a heading's math as LaTeX
- **Chosen:** a contents entry shows the heading's plain text, with inline math as its LaTeX
  source. Only DDPM in the fixtures has this: "Forward process and L_{T}", "Reverse process and
  L_{1:T-1}" and "…, and L_{0}". The reading column renders those formulas (D15).
- **Considered:**
  - Rendering the math in the panel too. That needs the panel's entries to be `Body`s, a fourth
    text size for formulas, and the formula collector to walk the contents. It is the right fix
    if this reads as a bug, but it is more than a merge should add.
  - Dropping the math, as arXiv's sidebar does. That leaves titles ending in "and".
- **Undo / upgrade:** make `contents::Section.title` a `paper_view::Body` built from the
  heading's spans, and add the contents to `paper_view::formulas`.

## 2026-11-29: math rendering

### D9. Typst's math engine, with mitex converting LaTeX
- **Chosen:** `crates/math` converts LaTeX to Typst math with mitex and lays it out with Typst
  (TeX-quality, pure Rust). It writes SVG, and gpui draws that as an image.
- **Considered:**
  - Our own MathML renderer (best long-term fit, but a TeX layout engine of 1,500+ lines).
  - Unicode approximations (no fractions or roots).
  - The `katex` crate (needs a C JavaScript engine).
- **Coverage:** 450 of 452 formulas in the fixtures render. The 2 failures use `\textsc`, and are
  shown as LaTeX instead.
- **Speed:** DDPM's 126 unique formulas render in 0.55 s in the background, and come from the cache
  in 4.5 ms after that.
- **Undo:** remove `crates/math` and the `render_formulas` task; formulas go back to monospace LaTeX.

### D10. Accepted: a small assembly shim under Typst
- Typst's evaluator depends on `stacker`, which uses `psm` to build a few hundred lines of assembly
  with the system C compiler, so the stack can grow during deep recursion. No C library is linked,
  and nothing is built for wasm.
- It can't be removed without forking Typst. This is the only C-toolchain use in the app.

### D11. Size cost: bundle one font instead of Typst's 9.6 MB set
- Measured, release builds:

  | Build | Before math | With math | Round 3 (`try/round3`) |
  |---|---|---|---|
  | Mac binary | 17.5 MB | **58.5 MB** | 58.7 MB |
  | Web bundle | 13.2 MB | **39.0 MB** (14.7 MB gzipped) | 39.1 MB (14.8 MB gzipped) |

  MB is 10⁶ bytes: `target/release/arxiv-reader` and the `.wasm` from `trunk build --release`,
  gzip at its default level. Round 3 adds 0.13 MB of font (Book weight, D14) and the contents code.

- Most of the increase is Typst's own code. Its bibliography, syntax-highlighting and image modules
  can't be switched off.
- The 1.4 MB font (New Computer Modern Math Book since D14, GUST licence) is also used for
  `\text{…}`. The GPL-licensed text font is not bundled.
- **If size matters later:** D9's alternative (our own MathML renderer) removes Typst entirely.

### D12. Inline math as wrapped word and formula pieces
- gpui text can't hold images. A paragraph or list item with math is therefore laid out as pieces
  that wrap like text: words with their styles, plus formula images. Every piece hangs its baseline
  on the bottom of its line, using gpui's own baseline rule and the real font metrics.
- Paragraphs without math are unchanged.
- **Known limits:** selecting text inside these paragraphs will need extra work later. (Inline math
  in captions, table cells, notes and headings: done in D15.)

### D13. Formulas render again on zoom and light/dark changes
- Each zoom level and theme gets its own sharp picture, cached per size and colour.

## 2026-11-29: round 2 (input, figures, cache, web shell)

### D1. The HTML shell is for the web build only; the Mac app stays all gpui
- **Chosen:** in the browser, the top bar (back, title, link field, Open button, status) is plain
  HTML, and gpui draws only the paper into a canvas below it. The Mac app keeps everything in gpui,
  with a real text field (D5).
- **Considered:** an HTML shell for the Mac app too.
- **Why:** an HTML shell on macOS needs a webview, and the spec forbids webviews. In the browser an
  HTML page with a gpui canvas breaks no rule, and the browser's own `<input>` gives normal text
  editing, shortcuts and paste for free.
- **Undo:** delete `crates/app/web/` and re-enable the gpui top bar for wasm (`reader.rs`).

### D2. Shell technology: plain HTML plus one small JavaScript module (not htmx or Astro)
- **Chosen:** `crates/app/index.html` and `crates/app/web/shell.js`, built and served by trunk as
  now.
- **Considered:**
  - htmx: built around a server that returns HTML fragments, and the spec rules out a backend server.
  - Astro (static): would work, since Node 26 and npm are installed, but it adds a second build
    (npm plus trunk), `node_modules`, and a config, all for one page with one form.
- **Why:** the shell is one form and a status line. Plain HTML needs no extra tools, and the JS has
  no dependencies.
- **Undo or upgrade:** if the shell grows (library, settings, search), move `index.html` into an
  Astro `src/pages/index.astro` and copy trunk's `dist/` into Astro's `public/`. The JS↔Rust calls
  (D3) stay the same.

### D3. The JS↔Rust boundary is one module with three calls
- **Chosen:**
  - JS → Rust: `open_paper(link)` and `go_back()`, exported with `#[wasm_bindgen]`. They feed a
    channel that a gpui task reads.
  - Rust → JS: `window.arxivStatus({ state, message, title })`, called on loading, error and ready.
  - All of it lives in `crates/app/src/web_shell.rs`, the same idea as `tokio_bridge.rs`.
- **Why:** keeps the browser-specific surface small and in one place, testable by reading one file.

### D4. Paste no longer opens the paper; Open is a separate step
- **Chosen:**
  - ⌘V only puts the text into the field.
  - Return, or the **Open paper** button, opens it. The button appears only when the field has text.
  - The app-wide ⌘V → open binding is gone. The button never reads the clipboard, which is what
    caused Safari's "Paste" bubble.
- **Considered:** keeping the label "Paste link". It was rejected because labels should name their
  action (verb + noun), and the button now opens rather than pastes.
- **Overrides:** the spec's "paste-to-open", per your feedback.

### D5. A real text field on the Mac
- **Chosen:** gpui's own `examples/input.rs` (an `EntityInputHandler`), cut down to one line:
  - cursor and selection;
  - ⌘A, ⌘C, ⌘X, ⌘V, ← → Home End, Shift to select;
  - input methods.
- **Why:** it's the reference implementation from the pinned gpui commit. Writing our own would
  repeat its bugs.

### D6. Figures are cached as raw bytes and drawn from those bytes, on both targets
- **Chosen:** every figure is downloaded once through our rate-limited client into the cache. The
  paper view draws it from the cached bytes (`ImageSource::Image`, decoded off the UI thread). The
  box keeps the aspect ratio from the page, and the image is fitted inside it without stretching.
- **Why:** in the browser, gpui has no HTTP client unless the app installs one, so `img(url)` never
  loaded anything. Bytes from the cache work the same everywhere and offline.

### D7. One cache with two backends: a folder natively, IndexedDB in the browser
- **Chosen:** a key–value cache of raw bytes, versioned by layout (`cache/v1/…`), with an async API
  (`get`, `put`, `has`).
  - Native backend: files under `cache/v1/`, written atomically (tmp file, fsync, rename).
  - Browser backend: one IndexedDB object store, through `web-sys`, which replaces `localStorage`
    (a few MB, text only).
  - The paper store (`.md`, `source.html`, figures) is built on it, with the same keys on both targets.
- **Considered:**
  - The browser's private file system (OPFS): Safari's support for writing files from the page's
    main thread is uncertain.
  - The `idb` / `rexie` crates: avoidable with about 80 lines over `web-sys`.
- **Why:** binary-safe, large enough for figures and raw HTML, one API everywhere. The version in
  the path lets a future format change start fresh without misreading old data.
- **Undo:** the old `cache/*.md` files are not migrated. Delete `cache/` to start over.

### D8. Work is split into stacked branches, merged only after a browser check
- **Chosen:** `try/cache`, then `try/figures` (on top of `try/cache`), then `try/input`, then
  `try/web-shell`. Each is pushed for you to try, and none is merged into `main` until it has been
  checked in a real browser: by me through Safari's remote automation if you enable it, otherwise by you.
- **Why:** last round's web build was merged on native tests alone and had three bugs you found.
  Compile-and-test is not enough for UI.
- **Enabling my checks:** Safari, then Settings, then Advanced: "Show features for web developers".
  Then Developer: "Allow remote automation". With that on, I can screenshot the page and read the
  console.

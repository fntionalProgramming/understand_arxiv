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

## 2026-12-01: the canvas (`try/phase-3`)

| | Choice | Alternatives | Undo |
|---|---|---|---|
| K1 | Each of the paper's rows is laid out once at 100 %, and only its height is kept. `Rows` adds the heights up, so in each frame only the rows in the render rect have to be laid out. The heights add up to exactly the height of the reading view's list in all five papers, and formulas rendered at six zoom levels from 1 to 400 % changed none of them. **A small exception to 3.3:** each row's text is shaped before it's on screen, and again if its first formulas arrive after that. The frame's height and every place in it depend on where lines break. Llama 2 takes about 0.2 s in a release build, and it can be split over frames | Guessing heights until a row is drawn: notes would move away from their passages. Saving the heights: they'd still have to be measured once, and again when the fonts change | Give `Rows` guessed heights |
| K2 | "One viewport" in 3.2 is the view's size at 100 %, whatever the zoom. Zooming out stops when the whole area fits, even under 25 % (ruling 42). Below 50 %, each zoom key step halves the scale or doubles it | A viewport that grows as you zoom out: the area would never fit. Stopping at 25 %: none of the five measured papers would fit in a view 800 px tall | `camera::area`, `Camera::zoomed` and `canvas_zoom` |
| K3 | The 50,000 × 50,000 area is always around the middle of the paper, so it doesn't move when items do. In a direction where the paper is longer, it's exactly as long as the paper (ruling 43). **This exception to the cap is needed:** Llama 2 is 82,996.5 units tall. All of it can be reached, and items can go beside it, but not above or below it. `kept_in` keeps what's being placed inside | Keeping the cap: the end of Llama 2 couldn't be reached. An area that follows the items: adding one could put another outside it | `camera::limits` |
| K4 | A pan can pull the canvas up to 60 px past its edge, and the farther it is, the less it follows. The spec only says "short" | A longer band, or none: the spec asks for a short one | `BAND` in `camera.rs` |
| K5 | The paper's top left corner is always at (0, 0), and it isn't one of the items. Items are drawn in the order they were made, with arrows on top | A paper that can be moved, or a saved order: the spec asks for neither | `Object`'s order, and a saved place for the paper |
| K6 | An arrow's end is bound to the middle of an item's side, to a text range in the paper (two anchors, like an annotation's), or it's free. Sides of the paper and margin notes can't be bound to, but the text they're about can. Only the place of a text range needs a layout, so the app gives it to `Arrow::path`. If an item or a text range doesn't exist, the arrow isn't drawn, but it stays in the file | Saving points for bound ends: they'd be wrong after a move or a reflow. Deleting broken arrows: the spec says never to delete one silently | `Target` |
| K7 | An elbow arrow leaves and arrives at a right angle to its item's side, with one or two corners. A free or text end goes the way that the two ends are farther apart. The line doesn't go around items. The label is in the middle of the line's length | Going around items: not in the spec | `Arrow::path` |
| K8 | A command holds only the things it changes, before and after, in two `Work` values. So deleting an item and freeing its arrows is one command. Typing in an item or a label is one command, as it is for notes | A list of changes with a type for each kind: more code for the same result | `Change` in `doc.rs` |
| K9 | A place or size in a file has to be a number up to 10,000,000, and sizes can't be negative. Otherwise the file can't be read, as with unknown fields, so it isn't opened or overwritten. Commands that would save such a number are ignored. An f32 turns 1e300 into infinity, which would be saved as `null`, and then the project couldn't be opened | Changing bad numbers when the file is read: the next save would overwrite the originals | `geometry.rs` and `ProjectDoc::apply` |
| K10 | If a file uses an id twice for the same kind of thing, the first keeps it, and the others get new ids. Arrows stay with the first. The project isn't marked as edited, so the new ids are saved with the next edit. Ids over 2⁶³ aren't counted when new ones are chosen, so new ids can't run out | Refusing the file: nothing in it is lost, so it can be opened. Dropping the copies: that loses work | `sort` in `doc.rs` |
| K11 | An image on the canvas has a number, and Task 2 names its file after that number. A name in the file could be a path | Saving the file's name | `Content::Image` |
| K12 | The index is built again whenever something changes. Building it for 2,000 items takes 0.28 ms in a release build (5.4 ms in a debug build), and a query takes 0.8 µs | Changing only the moved item: more code, and it's fast enough | `index.rs` |
| K13 | Files without items or arrows are saved without those fields, so older versions of the app can still open them. They can't open a project with something on its canvas (S1) | Always saving both | `Work` |
| K14 | Leaving the canvas always goes back to the place in the reading view that it was opened from, even if the camera has moved (ruling 47: "back to that spot" in 3.1, and criterion 2). Nothing on the canvas changes the reading view's saved place or zoom. The canvas opens at the reading view's zoom. A project left on it opens there again, at its saved camera, and leaving it goes to the saved reading place. `view.json` has the two new fields only if the canvas is open, so older versions can open the other projects (K13) | Going to what's in the middle of the canvas, as before. That doesn't fit the spec, but it would keep the place of someone who has read on there | Have `set_mode` put the middle of the canvas in `restore` |
| K15 | "Preparing the canvas…" is `page.loading`. The app shows all its loading states as text, not as a skeleton. The switch is `tab.selected`, but as two buttons, because arrow keys already scroll the paper. An image that can't be added or shown is `status.error` | A skeleton only here | `loading` in `canvas_view.rs` |
| K16 | Panning past the edge with the wheel goes back 100 ms after the last movement, and takes 200 ms (or no time, with reduced motion). Browsers don't say when the fingers are lifted. Wide tables still scroll sideways under the wheel, as in the reading view | Going back when the fingers are lifted: only possible on the Mac | `REST` and `RETURN` in `canvas_view.rs` |
| K17 | ⇧1 and ⇧2 are bound to what they type: "!", and "@" or a straight double quote. The Mac and the browser only send that. On layouts where those keys type something else, such as French, they don't work. ⇧2 shows the selected item, a mark with its note, or the blocks with the selected text. The arrow keys and Page Up and Down do nothing on the canvas | Binding plain 1 and 2: too easy to press by accident. Reading key codes: gpui doesn't pass them on | `bind_keys` in `paper_view.rs` |
| K18 | Below 30 %, each of the paper's blocks is one grey bar, and figures stay. A click in the contents, or on a mark in the Notes panel, puts its block a third of the way down, without a scroll. So does a jump to a reference, which still flashes, and ⌘[ still leads back | A bar for each line: there are too many, and at this size they look the same | `RowPainter::draw_bars` and `show_row` |
| K19 | Each note or question is right of the paper, next to the line its passage starts on, or below the one above if there's no room. It can't be moved. A short question has the same card as in the reading view, and a long one only its text. A double-click edits the note in the Notes panel. Positions and heights are noted when something is first drawn. Until then, a note counts as 80 units tall, next to the top of its block, so it can move a little when it's first drawn (3.3) | Cards with a fixed height: long answers would be cut off. Laying out all of them at once: not allowed by 3.3 | `note_rects` in `canvas_notes.rs` |
| K20 | Text, Sticky note, Image and Delete item are in a small bar over the canvas, not in the toolbar. In the toolbar, they could make it wrap, and then switching modes would move the text. A click places a text or note, and typing starts right away. Dragging moves an item, and its bottom right corner resizes it. Text can't be made too small to show, and images keep their shape. Only one item can be selected | New items in the middle of the view: that's where the paper is. More handles: not needed | `canvas_tools` and `press_item` |
| K21 | Esc, ⌘↩ or a click somewhere else stops editing an item and keeps its text. ⌘Z there stops too, and takes back what was typed. Return starts a new line, and Tab doesn't switch modes. The text field has a new mode for several lines, which breaks them the same way at every zoom level. The old mode is still drawn by its own code | Esc brings back the old text, as for notes: losing a long text would be worse, and ⌘Z does it | `edit_item`, and `Lines` in `text_field.rs` |
| K22 | Only PNG, JPEG, GIF and WebP files up to 20 MB are used, by their contents. No side can be longer than 8,192 px, and all frames together can have up to 50 million pixels (200 MB decoded). That's read from the headers, without a crate, before anything is decoded, and again each time the file is loaded. In a JPEG, the largest size in any valid `FF C0` to `FF C2` header counts, even if it's inside other data, and without one the file is refused (ruling 51). Decoders don't all skip the same bytes, so following the segments could find another size than theirs. So a JPEG is refused if its other data happens to contain a valid header with too large a size. 8,192 px is what browsers with WebGPU always allow. Only the first frame of an animation is shown. A new image is decoded once before it's copied, so a damaged one isn't added, and photos get the right shape | Limits only on the file size: a small file can decode to many GB. The `image` crate: another direct dependency | `images.rs` in `store` |
| K23 | An image's file is `assets/<number>`, without an ending, and numbers aren't used again. Deleting an image, and undoing it, both leave its file, so undo and redo still have it. Nothing removes it later. Images are only loaded when they're near the view, and freed from memory when the project closes | Removing unused files when a project closes: not in the spec | `Store::add_image` |
| K24 | gpui has no file picker or drops in the browser, so `shell.js` has them and passes the bytes on. It reads at most one byte more than the limit, so the app gives the same reason as on the Mac. Several dropped files are added one after another, 24 units apart | Reading the files in Rust: needs new web-sys features | `addImage` in `shell.js` |
| K25 | On the canvas, the middle button pans, as the spec says, so it doesn't highlight there | Highlighting with it over text: the two would conflict | `press_canvas` |
| K26 | On the canvas below 30 %, formulas aren't rendered for a new zoom or for light or dark mode, and what's being rendered stops (ruling 48). They're rendered once it's back at 30 % or more. The first render always runs, at 100 % if a project opens there below 30 %, because the canvas needs it for its heights. The reading view still renders them at 25 % | Going on with the render for the last zoom above 30 %: nothing would show it | `PaperView::formula_zoom` |
| K27 | Dragging an arrow over the paper's text picks **the sentence under the pointer**, which is highlighted until the button is released. Sentences are found with `unicode-segmentation`, which the text field already uses. Some abbreviations before a capital letter, like "et al. Deep", end one too early. Below 30 %, there's no text to pick, so the end is free | The word under the pointer: the spec says "one sentence". Text that's selected first: more steps, and it can't be done in the middle of a drag | `sentence_at` in `paper_view.rs` |
| K28 | An arrow to a passage ends just under its letters, but still in its line. If the passage is on one line, that's under its middle, or else under its last char. gpui counts the start of a line as the end of the line before it, so where a passage starts can be noted on the wrong line. Its last char can't, so that's the second place that's noted, and not the end after it. Until both are drawn, the arrow ends at the top of the passage's row, or at the pointer while it's dragged there | The middle char: in a long formula, it would be noted before that formula, which can be on the line above | `passage_point` in `canvas_arrows.rs` |
| K29 | An arrow snaps to an item up to 8 px around it, at the side whose middle is nearest. The item gets the colour of a selected one, and the arrow a dot at its end. An item wins over the text under it. Over a margin note, the end is free (K6). An arrow can't start and end within 6 px, so a click doesn't make one, and the tool stays on. After a drag, it's off and the arrow is selected. A press or double-click within 6 px of an arrow, or on its label, is for the arrow, even if an item or text is under it | Showing all the sides of all items while dragging: more to look at, and the spec doesn't ask for it | `end_for`, `save_arrow` and `press_arrow` |
| K30 | Straight, Elbow, Edit label and Delete arrow are in the bar over the canvas while an arrow is selected. A double-click edits its label too, the same way as an item's text (K21), so Return starts a new line. Labels break their lines at 200 units. Until one is drawn, it counts as 200 × 26 units (3.3). An empty label is removed. Lines and arrowheads get bigger and smaller with the zoom, but lines are at least 1 px wide. Below 30 %, labels are bars | A field in the bar: it's farther from the arrow, and it would be another kind of field | `canvas_tools` and `label_editor` |
| K31 | "Canvas text" in 4.2 means the text of text blocks, sticky notes and arrow labels. In `notes.md`, they come after the marks, each in its own section, and every line is quoted like a note's. Empty texts are left out, and so are images and where things are. What an arrow points at isn't there either, because it isn't text | Also listing each arrow's ends: 4.2 doesn't ask for it | `notes` in `context.rs` |
| K32 | Nothing was changed for speed. With 2,000 items (49 to 64 in view), 400 arrows and DDPM, three panning runs with the display at full speed had a median of 1.9 to 2.1 ms, a 95th percentile of 2.5 to 3.1 ms and a worst frame of 8.7 ms (14 of those 2,700 frames took more than 8 ms, all in one run). **Zooming doesn't always meet the 8 ms.** In DDPM, the 95th percentile was about 6 ms and the worst frame 8.4 ms. Llama 2 wasn't measured with the display at full speed. With the display off, so that nothing was presented, zooming in it had a median of 9.9 ms, a 95th percentile of 14.7 ms and a worst frame of 18.9 ms, and DDPM had 6.9, 9.1 and 10.5 ms. In the same conditions, but without items or arrows, the reading view had 5.9, 11.6 and 15.2 ms in Llama 2, and 3.9, 6.9 and 9.8 ms in DDPM. So it already goes over 8 ms, and the canvas with its items and arrows adds to that. In a profile of Llama 2's canvas, about 45 % of the drawing time was letters, mostly at sizes not drawn before (Z1), and about 17 % was the arrows' paths. It doesn't show how much of the difference each one makes | Drawing letters at fewer sizes while zooming: they'd be less sharp, and the reading view draws them the same way, so it would change too. Drawing arrows more cheaply: that alone wouldn't be enough | Nothing to undo |
| K33 | When the project is loaded again because another program changed it, writing a note, an item's text or a label ends, and so does dragging an item or an arrow's end. Nothing on the canvas stays selected. Otherwise, the next key or letting go would save the old text or place over the new one. If a note or a text on the canvas had the keyboard, the paper gets it | Showing the new text in the open field: the cursor could be in the wrong place, and the item, arrow or note could be gone | `PaperView::reloaded` |

## 2026-12-01: zoom (`try/zoom`)

| | Choice | Alternatives | Undo |
|---|---|---|---|
| Z1 | Text is laid out at 100 %, and then its line breaks, letter positions and other lengths are multiplied by the zoom. Letters are drawn at their real size, so they stay sharp. In a measurement with the Mac's fonts, laying text out again at the new size moved the breaks in all or almost all paragraphs, because the system font gets up to 10 % wider or narrower. At 400 %, letters are a little further apart than in text laid out at that size | Keeping only the breaks: lines would be up to 10 % too wide or too narrow, and words would move sideways. A different font for the paper: it changes the look, and rounding could still move the breaks | Lay text out with gpui's `StyledText` again instead of `ScaledText` |
| Z2 | Table cells with math stay on one line, as cells without math already did. A table that's too wide scrolls sideways | Wrapping them: the column widths aren't known before layout | Give the cells a width in `render_table` |
| Z3 | Up to 100 %, a column that fits the view is centred. Above 100 %, the point under the pointer stays put sideways too, even while the column fits. The only limit is that neither side gap gets wider than it is at 100 %, and zooming in from the centred view never reaches that limit. **A small exception to the spec's Reflow rule:** the paper scrolls sideways whenever an edge of the column is out of view, not only when the column is wider than the view. Zooming around a point away from the middle can push part of a column that fits out of view, and otherwise it couldn't be scrolled back. Scrolling stops at the same limit, so it can show the 100 % margin past the column's edge, and the first scroll never makes it jump. Positions across are measured from the middle of the view and of the column. `view.json` has `across`, or a zoomed project would reopen in a different place | Scrolling only when the column is wider than the view, as the spec says: following both of the spec's rules exactly hides text. Centring every column that fits (the first version): in a wide window, a word away from the middle moved sideways, so the first of 1.1's criteria didn't hold. Measuring from the left edges: the column would move for a frame when the view changes size | Use `view` instead of `view.min(content)` in `Axis::clamped`. To remove `ViewState::across`, change the saved files too, because files that have it would be refused |
| Z4 | Zooming multiplies the saved jump places by the change in zoom, so Back still returns to the same sentence. Each place also has where the view was across the paper, which doesn't depend on the zoom. Task 5 didn't handle zoom | Clearing them, as in the plan: after a zoom, Back would go Home | Clear `places` in `Jumps::zoomed` |
| Z5 | A formula keeps its old picture until gpui has decoded the new one. The old picture is then removed from memory | Switching at once: the formula is blank until the new one is decoded. Decoding all of them first: uses too much memory at 400 % | Draw `Formula::image` directly |
| Z6 | On the web, `shell.js` sends the zoom keys to the app only while a project is open and no dialog is. Safari's pinch is sent on as gpui's own `PinchEvent`, so it also zooms only over the uncovered paper. For Ctrl + scroll, each event multiplies the zoom by e^(distance / 100), with the exponent kept between -0.25 and 0.25, so one click of a wheel isn't too much | gpui's key bindings alone: with the keyboard in the HTML navbar, the page would zoom. Zooming straight from the page's message: a pinch over the panel would zoom the paper. No limit on one event: a wheel click of 100 px would be 2.7 times | Remove the `zoom` and `pinch` actions, or change `zoom_gestures` |

## 2026-11-30: Claude Code's terminal (`try/phase-4`)

| # | Chosen, and why | Alternatives | How to undo |
|---|---|---|---|
| C1 | A project always opens with the panel closed, and only its height comes back, so nothing starts until the user acts (P19). `panel_open` is still in `view.json`, because that file refuses fields it doesn't know. `panel_height` is now optional: without one, it's 30% of the window. Projects opened before have the old default, 200 px, as their saved height | Opening the panel without starting Claude Code: an empty terminal | Use `panel_open` in `Reader::show` |
| C2 | Closing the panel hides it, and Claude Code goes on. It stops when the project or window closes and when the app quits: a hangup for its process group, and a kill if anything is left after 0.5 s. One thread waits for the end and sends all signals, so a process ID that's been used again can't get them. Only a quit waits for this, because nothing runs after it (gpui's own limit, 0.2 s, is too short) | `portable-pty`'s `kill`: only the program itself, not its group. A kill at once: Claude Code couldn't clean up | `session::wait` and `stop_all` |
| C3 | `killpg` is declared in `session.rs`, as a safe function: it takes two numbers and touches no memory | `libc` as a direct dependency. Running `/bin/kill` | Use `libc::killpg` |
| C4 | `project.json` notes that a session was started (`claude_started`), and a duplicate starts without that note. If a `--continue` start exits with an error, the next Restart leaves it out. Other restarts use it | `view.json`: it's copied into duplicates | Remove the field; old files with it then can't be opened (S1) |
| C5 | `claude` is looked for in absolute folders only (the PATH, then the usual three), and gets them all as its PATH, because it may need `node` from one. `TERM_PROGRAM` is `aRxiv`, so it doesn't use features of the terminal the app was started from. A first prompt comes after `--`. Outside the home folder, every parent folder's instructions are excluded | The first prompt without `--`: it could be taken for an option | `claude.rs` |
| C6 | The emulator answers questions about the cursor, its own features and colours, so that Claude Code can tell light from dark. It ignores questions about the clipboard and the size in pixels, and links can't be clicked. If the app turns light or dark, its answers change at the next start | No colours: text chosen for a dark background can't be read on a light one | `Replies::send_event` |
| C7 | Not in the spec, so not built: mouse clicks for programs, other cursor shapes, ⌥ as Meta, and kitty's key codes (⇧Return is Return). An update that a program starts and doesn't finish is shown with its next output | Building them | None |
| C8 | Text without bracketed paste keeps its newlines, and they're never turned into Return | Turning them into Return, like some terminals: a paste could then answer a question | `session::paste` |
| C9 | The panel's edge uses gpui's drag, because the panel hides the pointer from what's below it. When the panel opens, it gets the keyboard, and when it closes, the paper gets it back. When Claude Code isn't running, Tab goes to the panel's button. Opening the panel again looks for `claude` again. ⌘J is gone | A mouse listener on the window's root: it stops working over the panel | `Reader::bottom_panel` |
| C10 | In the browser, the panel is the same but for its content, "Claude Code needs the Mac app". The button and ⌃` are handled by the page, so they also work when the paper doesn't have the keyboard | An HTML panel: its resizing would have to be written twice | `terminal_web.rs`, `shell.js` |
| C11 | Known limits: skills in a parent folder's `.claude/skills` still load. A folder whose name has a special character, such as `(` or `[`, may not match its exclude, because Claude Code reads excludes as patterns. macOS may use ⌃↑ and ⌃↓ for Mission Control, and then they don't reach the app | Moving projects out of this repo's folder | None |

## 2026-12-01: Context and asking (`try/phase-4`)

| # | Chosen, and why | Alternatives | How to undo |
|---|---|---|---|
| C12 | A question is part of its highlight (`Annotation::question`), so adding, deleting and undoing it already work. Its answer is added to every undo and redo step that has the question, so it isn't a step of its own and clears no redo. All those steps get new version numbers, so a state that now has the answer can't look saved without it (P5). Undoing to an older save may therefore save once more. Retrying a question from an earlier session adds no step: to take it back, delete the highlight. Older builds can't open a project with questions (S1) | An `answers` list in `Work`: needs its own commands. A step for the answer: ⌘Z after a later edit would take back the answer instead | `ProjectDoc::answer` |
| C13 | Annotation ids aren't used again while a project is open, so a late answer can't go to another question | Comparing only the question's text | `ProjectDoc::add` |
| C14 | `CLAUDE.md` holds only what 4.2 lists, with the title, ID and path in code spans. In `notes.md` and `qa-history.md`, every line from the paper or the user is in a blockquote. The last two are also written before each start. Duplicates copy all three like other files | Leaving them out of duplicates: a changed `CLAUDE.md` would be lost | `crates/store/src/context.rs` |
| C15 | Every file write now removes an old temporary file and makes a new one, so it can't follow a link. `CLAUDE.md` is made with the same kind of call, which fails if anything is there | `O_NOFOLLOW`: needs a constant from `libc` | `disk::put` |
| C16 | A question is sent once its version of the project is saved. Until then, its card says "Asking Claude…". If saving fails, the bar says so, and Claude isn't asked | Sending at once: a crash could lose the question | `PaperView::ask` |
| C17 | Short answers use `session::wait`, like the terminal, with a process group of their own. Each pipe has a thread, and each output is read up to 256 KB. Past that, the program is stopped. A failure's reason is Claude's own text, the error output or the exit code, up to 500 characters | `tokio::process`: a new crate in the tree | `session::run` |
| C18 | The composer isn't in the paper's key context, so the paper doesn't get its keys. It's placed in the same frame as its text, so it follows the text. Choosing a length or "Show all" gives the field the keyboard back, so that Return sends | Placing it at the pointer: the pointer may have moved | `composer.rs` |
| C19 | The card is under the block where its passage ends, in that block's list item. When a card changes, only its item is measured again, and the text at the top of the view stays where it is. Cards are always open when a project opens, and are hidden with the marks. Sending a question shows hidden marks again, so its answer can be seen | A list item of its own: every item number, in jumps too, would change | `ask.rs` |
| C20 | A long question's `>_` marker is where its passage ends, and only opens the panel. "Send again" is in the Notes panel, with the question. A question that waits for Claude Code to be ready is pasted then, also after a restart. The app never sends Return (ruling 34) | "Send again" on the marker: too big for a small marker | `ask::marker`, `Terminal::open` |
| C21 | The paper's menu opens only over a selection or a selected highlight, because "Ask Claude" is its only item. In the browser, C and "Ask Claude" open the panel, which says "Claude Code needs the Mac app" | A second message in the browser | `PaperView::open_composer` |
| C22 | With no text selected, C and "Ask Claude" ask about the selected highlight, if it's shown. It can be a question's highlight, because a click picks the newest mark (ruling 37). The new question gets a highlight of its own over the same text, so the one already there stays as it was (ruling 35) | Adding the question to that highlight: deleting the question would then delete it too | `passage_to_ask` |

## 2026-11-30: Home, dialogs and navbar (`try/phase-2`)

P2, P3 and P14 as planned. D3's calls, D4 (the Open step) and the paper history are gone.

| # | Chose | Considered, and why not | Undo |
|---|---|---|---|
| H1 | The app and the page have one call each way, with a name and a list of texts (`arxivShell(part, fields)` and `shell(action, values)`). Only parts that changed are sent. What's typed on the page goes into the same `TextField`s in Rust | JSON: `app` would need `serde_json` | `web_shell.rs` |
| H2 | On the web, the canvas and gpui's text area get `visibility: hidden` unless a project is open. From gpui's source: the canvas keeps its size, its resize observer still works, and once shown it takes clicks and the focus that the page gives it | `display: none`: gpui would be resized to 0 × 0, which changes the saved panel height and breaks finding the saved place | The `canvas, textarea` rule in `index.html` |
| H3 | An import fetches the paper, then makes the project as a separate step. Esc drops both. A running fetch can't be stopped: it ends in the background, so the paper may still be saved, but no project is made and nothing opens. If Esc comes while the project's files are being copied, the Mac may finish the copy, and its card appears the next time the projects are read. In the browser, the copy stops and leaves an unfinished one that isn't listed (S2) | Deleting a finished copy after Esc: deletes without asking | `Home::import`, `Home::cancel` |
| H4 | The link is checked when the keyboard leaves it, unless it's empty. An empty link is an error only on "Import paper" | Checking an empty link too: switching to the browser to copy a link would show an error | `ArxivImportField::blurred` |
| H5 | The menu of a project that can't be read has only Show in Finder and Move to Trash. Its card shows the project's id, to tell it apart | The whole menu: nothing else works. No menu: it could never be removed | `Item::works` |
| H6 | An empty name becomes the paper's title, also in Rename and Edit details. A click outside a dialog doesn't close it, and a Cancel button does the same as Esc | Closing on a click outside: loses what was typed | `Home::submit`, `Home::dialog` |
| H7 | On the Mac, the grid has one keyboard focus and a current cell, which is announced as the focused one. macOS sends the menu key as the character U+0010 (checked with `UCKeyTranslate`) | A focus for each card: more to keep in step | `home_view.rs` |
| H8 | Home reads all projects again each time it's shown, with skeleton cards until then, so sizes and dates are up to date. Missing sizes are worked out one at a time after that | Keeping the old cards: they'd be wrong for a moment | `Home::show` |
| H9 | Why a move, copy or rename failed is shown until the next change. If Undo fails, it's offered for another 10 s | Hiding errors after a few seconds: they can be missed | `Home::change`, `Home::undo` |
| H10 | While a project opens, or if it can't, the navbar has Home and the app's name. A click on the navbar no longer moves the keyboard | An empty navbar: no way back with the mouse | `Reader::navbar` |
| H11 | The page handles ⌘N on Home, but a browser may keep it for itself. Then the tile is the way | Another key: not in the spec | The key listener in `shell.js` |
| H12 | Only the name, not the whole card, is replaced while renaming. A click elsewhere keeps the input open until Return, Esc, a menu or another card | Saving on a click elsewhere: the spec says Return saves | `Home::edit` |

## 2026-11-30: projects and saving (`try/phase-2`)

P1 to P21 below still apply. These are the choices they left open.

| # | Chose | Considered, and why not | Undo |
|---|---|---|---|
| S1 | The three JSON files refuse fields they don't know, so a file from a newer app can't be opened, as if it were broken. That includes `view.json`. Later phases must add new fields with `#[serde(default)]` to keep opening old files | A version number in each file: it has to be raised by hand with every change | Remove `deny_unknown_fields` |
| S2 | `project.json` is written last. A folder without it is an unfinished copy and isn't listed; its files stay on disk. A write to a project first checks that the file is there, so a late save or figure can't bring back part of a deleted project | Deleting unfinished copies: deletes without asking | `Store::check_exists`, `Store::project_ids` |
| S3 | A project's folder is `projects/<paper>-<time in ms>`, with the paper under `papers/` in the same layout as the shared one, so the same code reads both. Formula pictures stay shared in `math/`, because they can be drawn again | A random ID: needs a crate | `Store::new_id`, `Store::key` |
| S4 | One lock in `Store` for everything that writes to a project, so a rename and a size update can't overwrite each other | A lock for each project: more code, and writes are short | None |
| S5 | A command is one annotation before and after, and undo swaps them | One type for each kind of edit: each needs its own undo | `project::Change` |
| S6 | A note changes with each key typed, so a force-quit loses at most the last second of it. Typing it is one command, and Esc puts the old note back | Changing it on Return (as before): a force-quit would lose the whole note | The note field's events in `paper_view.rs` |
| S7 | ⌘Z and ⇧⌘Z work while the paper has the keyboard, not while typing in a field | Everywhere: would undo marks while typing | `paper_view::bind_keys` |
| S8 | If the file can't be read when the window is in front again, nothing is written until it can be. With unsaved edits, the bar says "Not saved" | Writing over it: it may come from a newer app | `OpenProject::start_check` |
| S9 | A project that can't be saved asks the same question whether the app quits, the window closes, or another paper or the start screen opens. The last button then says "Close without saving" unless the app is quitting. During a conflict, the question is which version to keep | Saving in the background after closing: the edits would be out of sight | `Reader::leave` |
| S10 | "Export a copy…" writes the user's work (`document.json`) as one file, and then the question comes back, so nothing closes until the user says so. In the browser it's a download | The whole folder: the paper can be fetched again. Closing after the export: in the browser, the app can't tell whether the download worked | `Reader::export` |
| S11 | The place in the paper is the block at the top of the view and how much of it is above the view (0 to 1). It's put back once the first frame has measured that block | A character in the block: needs its laid-out lines, and figures have none | `PaperView::view_state` |
| S12 | `view.json` is saved with everything else, and 1 s after a change. If that fails, it's only logged, because it isn't the user's work. A quit waits for it too (P21), unless saving it failed | Only when closing: a crash or force-quit would lose the place | `OpenProject::set_view` |
| S13 | A duplicate is named "… copy" and keeps the original's last opened date, so a link still opens the project that was used last | Now as its date: the copy would count as opened | `Store::duplicate_project` |
| S14 | In the browser, a write counts only when its transaction is complete, because the storage can still be full after the request worked. "Saved" and the moves to `trash/` need this | The request's success, as before | `committed` in `browser.rs` |
| S15 | Only `Store::open_default` uses the real Trash. A store in any other folder, as in the tests, uses `trash/` | A setting for tests: one could forget it | `Store::system_trash` |
| S16 | `tokio` (its lock, which needs no runtime) and `objc2-foundation` (the Trash) are new dependencies of `store`. Both were already in the tree, at the same versions | Our own lock; the `trash` crate | Remove them with S4 and P9 |
| S17 | A save comes at most 1 s after the first unsaved edit, and more edits don't put it off. During retries, an edit waits for the next try | Waiting for 1 s without edits, as 2.5 says ("debounced"): typing a long note without a pause would never be saved, which breaks criterion 7 | Remove `self.timer.is_none()` in `OpenProject::changed` |

## 2026-11-30: citation links, preview and clicks (`try/phase-1`)

Phase 1, tasks 2 and 3. Citation markers that lead to a reference in the paper are links on
screen: a hand, a text preview, a click that opens the reference's link and a double-click that
jumps to it. Task 5 added the smooth jump, the flash and the way back (L9 to L11). Keyboard use
of citations was dropped, because the spec doesn't ask for it.

### L1. A hit counts only over the glyphs, and each event reports its own hit
- **Chose:** each text with citations hit-tests its own layout on every mouse move, press and
  release and reports the citation under the pointer (and the line box) in a `Hit` cell; the paper
  takes the cell in that same event, so a press or release never reads an older hit. Only `Ok` from
  `index_for_position` counts, so the empty space past a line's end is no hit; a marker over
  several words is one citation. Table cells report too but stay unselectable. Nothing is hovered
  while a button is held (a drag, even one that started outside the paper).
- **Alternatives:** reuse `Pointer` (cells have none, and its nearest-character snapping would make
  line ends hits); gpui's `InteractiveText` (A4).
- **Undo:** stop calling `Cites::moved` in `PaperView::drag`.

### L2. The hand cursor follows the hover
- **Chose:** the paper area gets `cursor_pointer` while a resolved citation is hovered.
- **Alternatives:** a hitbox per marker (sits over the text and could block selection).
- **Undo:** remove the `when(pointing)` line in `PaperView::render`.

### L3. A small text-only preview after 400 ms
- **Chose:** after 400 ms over one citation a card shows its label and the reference (at most 8
  lines), under the pointer's line, kept inside the window by gpui's `snap_to_window_with_margin`.
  It **takes no mouse input**, so it never blocks a click, a drag or a scroll. Leaving the
  citation or the paper, a press, a drag, a scroll, a zoom or a jump closes it and cancels the wait;
  a drag never opens one. After a press the card doesn't return until the pointer leaves and comes
  back. Esc is untouched (it does what it did before the preview).
- **Alternatives:** a card the pointer can enter, with grace time, dismissal memory, room checks and
  an Esc path (built first and removed at the user's request: too much state for a glance); gpui's
  tooltip (500 ms, not tied to a marker's glyphs, closes on a press); a modal or side panel (too
  heavy).
- **Undo:** delete `Cites::preview` and its call in `PaperView::render`.

### L4. The preview isn't a dialog and has no catalog key
- **Chose:** no catalog key was invented: `dialog.*` is for modals and side panels, `chart.tooltip`
  for charts. A hover preview needs a key in the suite's catalog before it is named there.
- **Alternatives:** use `dialog.*` (modal, takes focus) or `chart.tooltip` (wrong context).
- **Undo:** once the catalog has a key, name the preview with it; nothing in code depends on this.

### L5. Accessibility: one real link node per marker, named by its reference
- **Chose:** after each text with a citation, an absolute canvas places a `Role::Link` node (no
  mouse handlers, so no change to layout or selection) over the marker's first part, named
  "Reference 22" for the label `[22]`. Markers without a reference have no node.
- **Alternatives:** one node per line part (duplicate names); synthetic children (no bounds).
- **Not verified:** VoiceOver, or any real accessibility tree; test windows have a no-op hook, so
  only names and bounds are tested.
- **Undo:** remove the `link_node` children in `styled`.

### L6. Gaps
- Citations can't be reached by keyboard, because the spec doesn't ask for it (a planned task was
  dropped). gpui_web has no accessibility adapter (P1),
  so on the web nothing reads the link nodes. Unresolved markers draw as plain text and are logged
  once per open. Nothing here has been seen in a browser.

### L7. A click opens the source after the double-click time; a double-click jumps
- **Chose:** a left press with `click_count` 1 on a resolved citation, released over the same
  citation with no text selected, opens its source once the system double-click time has passed
  (a gpui `Task`, so dropping it cancels). A press, a drag, a scroll, a zoom, a jump, or another
  paper opening (or going back to the start screen) cancels it. The second press of a
  double-click on a citation jumps to its reference (L9; `target` is the resolved link's block,
  never a label lookup) and selects no word; the third press is a normal triple-click. A drag is
  "any text got selected", as text selection already decides, or, on any citation, a move of more
  than 4 px with the button held (table cells can't be selected). A right press only ends a preview
  and a pending open; middle presses never open or jump. On an unresolved citation clicks select as
  before.
- **Alternatives:** open at once (a double-click would open then jump); a click that opens while the
  pointer still moves (selection already says what a drag is).
- **Undo:** stop calling `Cites::pressed` and `released` in `PaperView`.

### L8. The interval and opening a link are in `system.rs`
- **Chose:** the interval is `NSEvent::doubleClickInterval()` on the Mac (objc2-app-kit 0.3, already
  in the tree through gpui, features `std` and `NSEvent` only; it is a safe call and the click path
  runs on the main thread) and 500 ms on the web (gpui_web groups clicks under 400 ms, and every
  press cancels). `open_url` checks for http(s) again, in any letter case, before `cx.open_url` on
  the Mac; on the web it calls `window.open(url, "_blank", "noopener,noreferrer")` through
  `web-sys` (feature `Window`), because gpui_web's `open_url` sets neither.
- **Web risk:** the open happens on a timer after the click ended, so a browser may block the new
  tab as a popup. `noopener` makes `window.open` return nothing even on success, so a block can't
  be told apart and no error is shown. Not checked in Chrome or Safari.
- **Alternatives:** an "Open source" button in the preview (built, then removed to keep to the spec);
  gpui_web's `open_url`.
- **Undo:** change `system::open_url`.

### L9. A jump is placed again in every frame, by the list itself
- **Chose:** each frame of the 250 ms jump sends the list to the reference's row, and a `canvas` in
  that row asks for the place it wants with `request_autoscroll`. The list measures the rows above
  and moves before anything is painted, so unmeasured rows don't matter and no frame shows a wrong
  place. From below, the jump starts where the reference is, but at most half a view from its final
  place; from above, it starts with the reference at the top of the view. Either way the text only
  moves towards its final place.
- **Cost:** the rows are laid out twice per frame during the jump (frame times not measured). gpui
  doesn't drop the first pass's accessibility nodes, and a repeated one panics in debug builds, so
  the citations' link nodes are left out of those frames and come back in the next one.
- **Alternatives:** `ListState::measure_all` (lays out the whole paper on opening, and again on each
  zoom or change of width); `scroll_by` after the first frame (more state, and it needs the end of
  the paper worked out separately).
- **Undo:** call `go_to(item)` instead of `jump(item)` in `PaperView::press`.

### L10. Flash, pill and Back
- **Chose:** the flash starts with the jump (the reference is in sight from the first frame), so it
  ends 1.5 s after the double-click. The "Back to text" pill is shown for 10 s after a jump, while
  there is somewhere to return to. Going back is instant and ends the flash. ⌘[ goes to
  the paper's saved places first, and then Home (P14). Each place is a list offset and how far
  across the paper the view was. They're kept in `PaperView`, so opening another paper clears them.
- **Alternatives:** starting the flash when the scroll ends (gone 1.75 s after the double-click);
  scrolling smoothly on the way back (the spec asks only for a return).
- **Undo:** remove the `back_to_text` call in `Reader::back`, or `jump_flash` and `back_pill` from
  `PaperView`'s render.

### L11. Reduced motion is read at launch and when the window becomes active
- **Chose:** `main.rs` passes `system::reduce_motion()` to `cx.set_reduce_motion`, and the rest of
  the app reads `cx.reduce_motion()`. On the Mac it is `NSWorkspace` (objc2-app-kit features
  `NSWorkspace` and `NSAccessibility`), in the browser `matchMedia` (web-sys feature
  `MediaQueryList`). Neither adds a crate.
- **Alternatives:** listening for changes (more code; the setting is changed in another app).
- **Undo:** remove the two `set_reduce_motion` calls in `main.rs`.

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
| P7 | Conflicts are found when the window is in front again: on the Mac by the date of `document.json`, in the browser by its contents, because the browser keeps no dates | A hash before every write: the spec doesn't ask for it | Check in `OpenProject::start_save` too |
| P8 | One save at a time per project, always writing the latest state | Saves in parallel: they share a temporary file name | Give each write its own temporary name |
| P9 | Delete uses the macOS Trash, or a `trash/` area in the browser, both with Undo. Nothing clears `trash/` | Clearing it after 30 days: not in the spec | None |
| P10 | A new project gets its own copy of the paper's files, and the originals in `papers/` stay. A saved copy of the same version is reused. Papers that were already saved get a project when they're opened, not all at once | Moving them: a failed move could lose papers. Downloading again: breaks "fetch once". Copying every saved paper on the first run: not in the spec | Delete the copied projects |
| P11 | Links come from the parsed document. All that resolve are kept, but only citations can be clicked. The rest are logged and shown as plain text | Using the HTML: a paper opened from disk may not have it | Make the other link kinds clickable |
| P12 | A click on a citation opens the reference's link, or an arXiv ID or DOI in its text. Only `http` and `https` links open | Links only: just 70 of 312 references in five papers have one; IDs bring it to about 169 | Drop the text search in `source_url` |
| P13 | One scale multiplies every length in the paper, so zooming keeps the same lines | Scaling only the text (today): lines re-wrap | Put back the fixed column width |
| P14 | ⌘[ goes back through jumps, then Home (the previous paper is removed with the link field, in Phase 2 Task 2) | Jumps only: loses today's Back. The previous project: not in the spec | Change the `Back` handler |
| P15 | A is the arrow tool only on the canvas. Space pages the paper and pans the canvas. Tab switches modes whenever a project is open, except in a text field, the composer, a dialog or Claude's terminal (ruling 50, for 3.1 and criterion 1). A click in the Notes or Contents panel, or anywhere else around the paper, gives it the keyboard, unless it starts typing | Tab only from the paper or canvas, as before: it did nothing after a click in a side panel. Other global keys: they clash with A1 and with typing | The key bindings |
| P16 | Annotations are saved and can be undone. This replaces A2; A3's delete without asking stays | Keeping them in memory: they're lost on quit | Don't load `document.json` |
| P17 | The terminal uses `alacritty_terminal` for emulation and `portable-pty` for the PTY, as the spec says (this replaces the earlier choice). Neither needs a C library, checked with `cargo tree` | `alacritty_terminal`'s own PTY, the earlier choice: one crate less, but not what the spec says. Zed's terminal code: it's GPL, so it isn't opened or copied | Use `alacritty_terminal::tty` in `session.rs` |
| P18 | In the browser, the terminal and Ask Claude say "Claude Code needs the Mac app" | A bridge to the computer: needs a server | Hide both on the web |
| P19 | Claude Code contacts Anthropic only when the user opens its panel or asks a question. Quick questions get read-only tools, and permission checks are never skipped | Full tools: a paper could contain instructions aimed at Claude | Remove the Claude features |
| P20 | The Mac supplies the double-click time and Reduce Motion setting. The web uses 500 ms and the browser's reduced-motion setting | Fixed values everywhere: ignores the user's settings | Use fixed values |
| P21 | ⌘Q, closing the window and quits from outside the app (the Dock, logging out) wait for the save and can be stopped. For quits from outside, the app adds `applicationShouldTerminate:` to gpui's delegate class. With nothing to save, they go ahead at once. Otherwise the quit is cancelled, which also stops a logout, and the app starts its own. If the method can't be added, they aren't held back, and that's logged. A force-quit or crash can't be stopped. Only a quit on Home was tried in the real app, so there the method is only known not to block quitting. A test calls it through the Objective-C runtime. The web saves when hidden and warns before leaving with unsaved work | gpui's quit hook: it gets 200 ms and can't cancel. `NSTerminateLater`: it doesn't cancel a logout, but AppKit waits in a special mode where gpui's tasks may not run | Remove `hold_quits` and the checks before quitting |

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
**Replaced by P16: they're saved and can be undone. A3's delete without asking stays.**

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
- **Update (2026-11-30, you asked for a way to unhighlight):** selecting any part of a mark's text
  also works, with ⌫ or the toolbar's Unhighlight button ("Remove underline" if there are only
  underlines). Every mark the selection touches is removed whole, with its note, and each ⌘Z brings
  one back. Splitting a mark to clear only part of it was left out to keep this simple. To undo
  this, make `marks_to_delete` return only the selected mark.
- **Update (2026-12-01):** selecting text never removes a question, because its answer would go
  too. Click its passage, then press ⌫ or **Delete question**. Neither way removes hidden marks. The
  alternative was to ask first, but a click on the passage is already a clear choice. To undo this,
  remove the `question` check and `marks_shown` from `marks_to_delete`.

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

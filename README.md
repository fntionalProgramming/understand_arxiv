# aRxiv

A local, native macOS reader for arXiv papers, written in Rust with [gpui](https://github.com/zed-industries/zed/tree/main/crates/gpui).
Import an arXiv paper, and it opens as a project in a clean reading column. It is fetched once, saved
as a Markdown file, and opens instantly from disk after that. No server, no account: the app itself
only contacts arXiv. Claude Code, which contacts Anthropic, runs only when you open its panel or ask
a question.

## Build

You need:

- macOS with Xcode and its Metal Toolchain (`xcodebuild -downloadComponent MetalToolchain`)
- [rustup](https://rustup.rs). The pinned toolchain in `rust-toolchain.toml` (Rust 1.100.1)
  installs itself on the first build.

```sh
cargo build --release
```

The first build fetches Zed's repository, which takes a while because gpui is pinned to a
commit of it.

## Run

```sh
cargo run --release -p app                    # start on Home
cargo run --release -p app -- 2402.08954      # open a paper's project at launch
```

Home shows your projects, the last opened first, and ends with a "New project" tile. The tile (or
⌘N) asks for an arXiv link or ID, and for a name and a description if you like. "Import paper"
always makes a new project, and doesn't download a version that's already saved. A link at launch
opens the last used project for that version, or makes one.

Right-click a card, or use its "…" button, to rename, edit, duplicate or find the project, or move
it to the Trash. "Undo" is offered for 10 s after that. Only the button goes away: the project
stays in the Trash.

Any of these forms work: `https://arxiv.org/abs/2402.08954`, `…/abs/2402.08954v1`,
`…/pdf/2402.08954`, `…/html/2402.08954v1`, `2402.08954`, and old-style IDs like
`math/0601001`. A link without a version opens the latest version.

Only papers with an arXiv HTML version can be shown (most papers since December 2023, and many
older ones). For the rest, the app shows an error.

Zooming never moves the line breaks. Each project opens at the zoom level it was closed at. In the
browser, the zoom keys zoom the page on Home and in dialogs, and the paper otherwise.

A contents panel left of the paper lists its sections, marks the one you are reading, and jumps to
a section when you click it. Figures are drawn on a white card, so dark line art stays readable in
dark mode.

| Keys | Action |
|---|---|
| ⌘N on Home | New project |
| ← → ↑ ↓ on Home | Move between the cards (and up and down in a card's menu) |
| Return on Home | Open the card, or do what its menu's item says |
| ⇧F10 or the menu key on Home | Open the card's menu |
| Tab on Home | Go to the card's "…" button and to Undo; in a dialog, to the next field or button |
| Esc on Home | Close the menu or dialog (this also stops an import), or keep the old name |
| ⌘[ | Back to where the last jump to a reference started, then Home |
| Space, Shift-Space, PageDown, PageUp | Scroll by a page |
| ↓ / ↑ | Scroll by a line |
| ⌘↓ / ⌘↑, End / Home | Jump to the end / top |
| ⌘= / ⌘- / ⌘0 | Zoom in / zoom out / back to 100% (so does a click on the zoom % in the bar) |
| Pinch, or Ctrl + scroll, over the paper | Zoom around the pointer, from 25 to 400% |
| Scroll sideways | Move across the paper when it's wider than the window |
| ⌘\\, or Hide / Show contents | Hide or show the table of contents (click an entry to go there) |
| ⌃` (control-backtick), or the panel button | Open or close the Claude Code panel |
| ⌘S | Save now |
| ⌘Z / ⇧⌘Z | Undo / redo a mark or note (while the paper has the keyboard) |
| ⌘Q | Quit |

### Canvas

Tab, or the switch in the navbar, changes between the reading view and the canvas, and keeps your
place. On the canvas, the paper is one frame, with your notes and questions next to their passages.
Use the bar at its top to put text, sticky notes and images around the paper. After **Text** or
**Sticky note**, click where it goes. Drag an item to move it, or its corner to resize it.

After **Arrow**, drag from where the arrow starts to what it points at. Over an item, it snaps to
the middle of a side. Over the paper's text, it snaps to a sentence. Both are highlighted, and the
arrow stays with them. Anywhere else, its end is free. Click an arrow to drag its ends, and use the
bar to choose **Straight** or **Elbow**, edit its label or delete it.

You can also drop images on the canvas. They're copied into the project. They can be PNG, JPEG,
GIF or WebP files up to 20 MB, up to 8,192 pixels on each side and 50 million pixels in total.

| Keys on the canvas | Action |
|---|---|
| Tab | Back to the reading view (in a text field, it doesn't switch) |
| Scroll, Space-drag or middle-button drag | Move around |
| Pinch, Ctrl + scroll, ⌘= / ⌘- / ⌘0 | Zoom, up to 400% and out until everything fits |
| ⇧1 / ⇧2 | Show everything / what's selected (not on every keyboard layout) |
| A | Draw an arrow |
| Double-click an item's text or an arrow, then Esc, ⌘↩ or a click somewhere else | Edit its text or label, then stop |
| ⌫, **Delete item** or **Delete arrow** | Delete what's selected (⌘Z brings it back) |

### Annotating

Select text by dragging (double-click a word, triple-click a paragraph), then mark it with the
toolbar above the paper or the keys below. With nothing selected, Highlight and Underline in the
toolbar turn that tool on or off. Marks and
notes are saved in the paper's project a second after each change. ⌘/ shows these keys in the app.

| Keys | Action |
|---|---|
| ⌘C | Copy the selection |
| ⌃⌘H or H | Highlight the selection |
| ⌃⌘U or U | Underline the selection |
| Middle-button drag | Highlight straight away |
| ⌥1 / ⌥2 | Highlighter / underliner tool: every selection is marked as soon as you let go |
| ⌃⌘1 … ⌃⌘5 | Yellow, green, blue, pink, purple (the selected mark and the next one) |
| ⌃⌘N, N, or A (but not on the canvas) | Write a note on the selection (highlighted first) or the selected mark |
| C, or right-click and **Ask Claude** | Ask Claude about the selected text, or else the selected highlight (see below) |
| Return or ⌘↩ / Esc | Save / cancel the note |
| Select highlighted text or click a mark, then ⌫ or **Unhighlight** | Remove the highlight or underline (⌘Z brings it back). With selected text, questions stay. Hidden marks always stay |
| ⇧⌘N | Show or hide the Notes panel (every mark, in reading order; click one to go there) |
| ⌃⇧H | Show or hide all marks |
| Esc | Close the sheet, stop the tool, then clear the selection |

### Asking Claude

Select text or click a highlight, press C, and type a question. Return sends it, and Esc closes the
box. The passage gets a highlight of its own, and the question is saved before Claude gets it. ⌘Z
takes back the question and its answer. To delete them, click the passage, then press ⌫ or
**Delete question**.

- **Short:** the answer, about 3 sentences, is in a card under the passage, and is saved. Claude
  can only read files for this. If it fails, the card says why and has **Retry**. A question that
  had no answer when the project closed has it too.
- **Long:** the question goes to Claude Code in the panel. If that's running, the question is only
  pasted, so press Return to send it. Click the `>_` marker at the end of the passage to open the
  panel. If the question didn't arrive, use **Send again** in the Notes panel (⇧⌘N). The answer
  stays in the terminal.

### Claude Code

The panel button at the right of the navbar (or ⌃`) opens a terminal at the bottom of a project. The
first time, it starts [Claude Code](https://code.claude.com/docs/en/setup) in the project's folder.
In a project where the app has started it before, it goes on with the last conversation. It keeps
running while the panel is closed, and stops when you close the project. If it exits, "Restart"
starts it again. A project always opens with the panel closed.

Before it starts, the app writes three files in the project's folder:
- `CLAUDE.md` tells Claude Code where the paper and the other files are, and to start with a
  summary. The app writes it only if there isn't one, so you can change it.
- `notes.md` has your marks, notes and texts on the canvas, with its arrows' labels, and `qa-history.md` has your questions and the short
  answers. The app also writes both again with each save, so don't edit them.

The first start in a project asks for that summary.

Claude Code doesn't read instruction files (such as `CLAUDE.md`) from the folders between your home
folder and the project. Skills in those folders still load.

Opening the panel makes room for it once. Resizing it then changes only the panel, which covers the
paper, from 120 px to 85% of the window. All keys go to Claude Code while the terminal has the
keyboard, except for ⌃`, the keys below and the app's ⌘ shortcuts.

| Keys | Action |
|---|---|
| Drag the top edge, or ⌃↑ / ⌃↓ | Resize the panel (macOS may use these keys for Mission Control) |
| Double-click the top edge | Go back to the default height, 30% of the window |
| Drag, double-click or triple-click | Select characters, words or lines |
| ⌘C / ⌘V | Copy the selection / paste |
| Scroll | See earlier output |

## Run in the browser

The same app builds for the web (WebAssembly; gpui draws with WebGPU, so use a current Chrome, Edge or Safari):

```sh
brew install trunk                 # once
cd crates/app && trunk serve --release
# then open http://127.0.0.1:8080
```

The navbar, Home and its dialogs are plain HTML on the web (normal text fields: paste, shortcuts and
editing all work as in any page), and gpui draws the paper. Differences on the web:
- Some browsers keep ⌘N for a new window. There's no "Show in Finder", and "Move to Trash" uses a
  `trash/` area in the browser's storage.
- The panel says "Claude Code needs the Mac app", and asking Claude opens it. No files are written
  for Claude Code. Saved answers are shown.
- arXiv's metadata API doesn't allow browser requests (no CORS header), so the title, authors,
  abstract and version are read from the paper's HTML page. Categories and dates aren't shown.
- The cache is the browser's IndexedDB (database `cache`): papers, raw HTML and figure bytes.

## Math

Formulas are typeset with [Typst](https://typst.app)'s math engine: `crates/math` converts each
formula's LaTeX to Typst math with mitex, lays it out in New Computer Modern Math and draws the result
as an image. Display equations are centred with their number; inline formulas sit on the text's
baseline, in paragraphs, lists, headings, captions, table cells, footnotes and references. Formulas render in the background after the paper opens and are cached (`cache/v1/math/`),
so reopening is instant. A formula that can't be rendered (about 0.4% of those in the test papers,
e.g. `\textsc`) is shown as its LaTeX. The paper file itself always keeps the LaTeX.

## Where papers are stored

Everything fetched goes into a `cache/` folder in the directory you run the app from (the repository
root with `cargo run`; it's gitignored):

```text
cache/v1/
  papers/2402.08954v1.md              metadata (front matter), the paper body, and ## Notes
  papers/2402.08954v1/source.html     the HTML exactly as fetched from arXiv
  papers/2402.08954v1/figures/*.png   figures, downloaded once
  projects/<id>/project.json          name, description, when it was last opened, size,
                                      and whether Claude Code was started
  projects/<id>/document.json         your marks, notes, questions, short answers and canvas
  projects/<id>/view.json             zoom, place in the paper, the canvas's view, open panels
                                      and the panel's height
  projects/<id>/CLAUDE.md, notes.md, qa-history.md
                                      what Claude Code reads, made from the files above
  projects/<id>/assets/               copies of the images on its canvas
  projects/<id>/papers/               the project's own copy of the paper's files
```

Old-style IDs use `_` for `/` in file names, e.g. `math_0601001v1.md`.

Each `.md` file opens in any Markdown editor. Front-matter values are JSON (which is valid YAML),
and each block is preceded by a comment such as `<!-- block: S2.p3.1 paragraph -->` that holds
its stable ID, so the app can rebuild the exact same document from the file.

Deleting a paper from `papers/` doesn't change its projects.

## Develop

```sh
cargo test                                    # all tests; no network
cargo test -p arxiv -- --ignored              # live fetch from arxiv.org
cargo clippy --all-targets -- -D warnings
cargo fmt --check
node --test crates/app/web/home.test.js       # the web page
ARXIV_PERF=1 cargo run --release -p app -- 2307.09288v2   # time to first frame + scroll fps
```

| Crate | Role |
|---|---|
| `crates/arxiv` | ID parsing, the rate-limited arXiv client, metadata and HTML fetching |
| `crates/document` | The document IR and the LaTeXML HTML → IR parser |
| `crates/store` | The per-paper Markdown file: writing, reading, file layout |
| `crates/app` | The gpui application |

The test fixtures in `crates/document/tests/fixtures/` are arXiv HTML pages of four papers,
kept so the parser tests run without the network. Each paper stays under its authors' license.

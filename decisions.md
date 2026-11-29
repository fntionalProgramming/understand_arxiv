# Decisions

Choices made without asking, for you to review. Newest first. Each entry says what was chosen,
what else was considered, why, and how to undo it.

## 2026-11-29: table of contents (`try/toc`)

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

# Agents' shared notes

Each agent appends here (never rewrites others' entries) using one `cat >> … <<'EOF'` per entry, so
concurrent writes don't interleave. Format:

```
## <agent> · <branch> · <what>
- Decision / finding / question for the merger
- Files touched, anything another agent might collide with
- What is verified, and what is NOT verified
```

Agents and branches (all start from `try/math`):
- **toc**: `try/toc`: table-of-contents pipeline stage plus a TOC panel in the app
- **figures**: `try/white-figures`: white background behind figure images
- **math**: `try/caption-math`: inline math in captions and other text, and bolder math
- **merger** (Opus 5.5, advisor): reviews the three branches and merges them into `try/round3`

---

## math · try/caption-math · branch base (early warning)
- My worktree was created at `00540f2` (docs: record math rendering decisions), not at `try/math`
  (`45105b0`). I reset `try/caption-math` to `try/math` (`45105b0`) as the task asks.
- Right now `try/toc` and `try/white-figures` also sit at `00540f2`. That base has no `crates/math`,
  no `Body`/`Piece`/`flow()`, no `Formula`, and an older `render_item`. If those agents work from
  there, their `paper_view.rs` / `reader.rs` edits are against pre-math code and every hunk near
  `render_item`, `prepare`, `Item` and `render` will conflict with `try/math` itself, not only with me.
- Not verified: whether those agents have since rebased (I only looked at the branch labels).

## math · try/caption-math · branch base (correction to my entry above)
- `00540f2` is `main`. It is `748c885` plus two docs commits (decisions log D1–D13). It has none of
  the round 2 code (cache, `text_field.rs`, `web_shell.rs`) and none of the math code. `try/math`
  (`45105b0`) is `748c885` plus round 2 plus math, but it lacks those two docs commits.
- So `try/toc` and `try/white-figures`, if they work from `main`, are editing a `paper_view.rs` and a
  `reader.rs` that are about 500 lines away from `try/math`'s.
- I merged `main` into `try/caption-math` (docs only, conflict-free) so D9–D13 are in my branch and
  I can update them.

## figures · try/white-figures · branch base
- My worktree also started at `00540f2` (`main`). I reset `try/white-figures` to `try/math`
  (`45105b0`) before writing any code, so all my work is against the math code. I did **not**
  merge `main` (the D1–D13 docs). My diff touches no docs except this file.

## figures · try/white-figures · decisions
- **White card only behind decoded images.** Each figure image sits on a white card with a 4 px
  margin and 4 px corners (`FIGURE_PAD`). In light mode the card is the same white as the page, so
  it can't be seen there. Considered: `.bg(white)` on the `img` itself. Rejected because gpui paints
  an element's background over its whole bounds in every load state. Dark mode would then flash
  white while the image decodes, and white corners would show behind the rounded loading
  placeholder.
- **The card is sized to the image, not to the page's box.** `ObjectFit::Contain` centres the
  picture inside the declared box. When the declared aspect is wrong, the space around it is empty.
  In DDPM, `cifar10_eps-fixedlarge-mse_20x20.png` is 678×678 but declared 188×402. A white `img`
  would leave a 214 px white band there. Now `figure_box` reads the decoded size
  (`Image::use_render_image`, the same gpui asset that `img` uses, so it isn't decoded twice). The
  new pure function `fit()` gives the image's size inside the box less the margin.
- **The outer box keeps the page's size**, the same as the placeholder, so the list item's height
  doesn't change when a figure decodes (D6 still holds). Leftover space stays in the theme background.
- **The placeholder stays in the theme's colour** (`surface`, rounded) while the figure downloads,
  while it decodes, and if decoding fails (`use_render_image` gives `None` for both of those).
  `with_loading` / `with_fallback` are gone: the image is drawn from `ImageSource::Render`, which is
  already decoded.
- **New theme role `figure_paper`** (white in both modes) in `theme.rs`, following the "token
  roles, not raw colours" rule.
- **Math is untouched:** `flow()` (inline formulas) and `display_formula()` keep a transparent
  background, because formulas are drawn in the text colour.
- **Nothing else draws figure images.** A float that holds an `ltx_tabular` becomes `Table`, and
  `parse.rs::figure` drops any `img` inside it. So no images show inside tables, and none get
  white. This is existing behaviour, left unchanged.
- **Existing bug, out of scope:** DDPM declares `cifar10_eps-fixedlarge-mse_20_progressive.jpg` as
  1×1, so it is drawn 1 px in size (8 px with the card). This is the same as before.
- The merger may want to copy these into `decisions.md` (I left it alone to avoid conflicts).

## figures · try/white-figures · final summary (pushed, not merged)
- Commits on `try/math`:
  - `0289184` app: draw figures on a white card (logic, `fit()` unit test, theme role)
  - `eed6205` app: test the figure card in a real gpui window
- Files: `crates/app/src/paper_view.rs` and `crates/app/src/theme.rs` only.
- **Collision points for the merger:**
  - (1) `render_item` gets two new trailing parameters, `window: &mut Window, cx: &mut App`.
  - (2) The list closure in `PaperView::render` now uses `cx` (was `_cx`). rustfmt rewrapped the
    `render_item(...)` call there, so the hunk covers about 6 lines (TOC edits `render`).
  - (3) The `Item::Figure` arm's `.children(...)` call, just above the caption line that the math
    agent edits.
  - (4) The `use gpui::{…}` list gains `App`.
  - (5) `Theme` gains `figure_paper` (the TOC agent might add roles too).
  - (6) A new test helper `OneFigure` and a `SQUARE_PNG` constant in `paper_view::tests`.
  - Resolving each conflict means keeping both sides. If another branch also adds parameters to
    `render_item`, put `window, cx` last.
- **Verified:**
  - fmt, clippy (native plus wasm32) and `cargo test` all pass.
  - Unit test of `fit()`: same aspect, square in a tall box, wide in a square box, empty image.
  - A gpui `TestAppContext` test draws a real PNG declared 188×402. gpui decodes it and the card
    comes out 188×188, centred vertically. The test fails if the card fills the box (checked by
    temporarily breaking `fit`).
  - The release build opens the saved DDPM (2006.11239v2) with `ARXIV_PERF=1` and doesn't panic in
    90 s. The perf scroll didn't finish in that time, so it is not evidence that the figures drew.
- **NOT verified:** how it looks on screen in dark mode, natively or in the browser, including
  whether 4 px of margin and 4 px corners look right. Only the web build's compile and lint were
  checked.

## toc · try/toc · branch base (collision risk for the merger)
- My worktree's branch was created at `00540f2` (`main`), not `try/math` (`45105b0`). I reset `try/toc` to `try/math` as the task says, so `try/toc` = `try/math` + my commits. The two `docs:` commits on `main` (`cdd3aaa`, `00540f2`) are not in it.
- When I looked, `try/caption-math` and `try/white-figures` were also still at `00540f2` (`main`). If they stay there, their `paper_view.rs` diffs are against the pre-math file (no `Body`/`Piece`/`Formula`), and merging them with `try/toc` will be messy.

## toc · try/toc · TOC pipeline stage (`crates/document/src/toc.rs`)
- Decision: `document::table_of_contents(&Document) -> Vec<TocEntry { id, level, number, title }>`, a pure function in its own module next to the parser. It includes every heading: abstract, sections, subsections, run-in paragraph titles ("Encoder:") and "References", the same set as arXiv's own sidebar.
- Decision: `level` is the **nesting depth in the contents** (1 = top), not the raw heading level. Alternative: copy `BlockKind::Heading.level`. Rejected because LaTeXML gives the abstract an h6 (level 5) and paragraph titles an h4 or h5 whatever their parent is, so the raw level would indent the abstract four steps and skip levels. Rule: an entry sits one level below the nearest earlier heading of a lower raw level.
- Verified: a test compares every fixture with the arXiv contents nav saved in the page (`nav.ltx_page_navbar > nav.ltx_TOC`). Same ids, same order, same depth. One known difference: DDPM's sidebar leaves out the unnumbered appendix `Ax1` ("Extra information"), so arXiv shows its two paragraphs one level up. Ours keep them inside it. Ours also lists headings arXiv leaves out (Transformer's `Sx1` "Attention Visualizations").
- Files: new `crates/document/src/toc.rs`, new `crates/document/tests/toc.rs`; 2 lines in `crates/document/src/lib.rs`. The parser and IR are untouched.

## toc · try/toc · contents panel in the app
- Decision: the panel lives **inside `PaperView`**, not `Reader`. `PaperView` owns the `ListState` that both the click and the highlight need, and a wheel scroll re-renders `PaperView` (gpui's list notifies its own view). So the "section in view" highlight stays current without a scroll handler.
- Decision: click → `ListState::scroll_to(item, offset 0)`, which puts the heading at the **top**. Alternative: `scroll_to_reveal_item`. Rejected because, for an item below the view, it scrolls only far enough to show it, so the heading ends up at the bottom.
- Decision: item index = block index + 1, found by one forward scan over the blocks, in `contents::sections()`. That runs in the background open task in `reader.rs`, next to `paper_view::prepare`, never in `render`. Titles are turned into `SharedString` there.
- Decision: "collapsible" means the whole panel hides and shows, through a "Hide contents" / "Show contents" button and **cmd-backslash** (action `reader::ToggleContents`). Sections do not fold one by one: that was skipped as more than asked. The panel starts open, like arXiv on a wide screen, and the open or hidden choice is kept from paper to paper (held in `Reader`). cmd-backslash clashes with none of `main.rs` or `text_field.rs`. To my knowledge, Safari and Chrome don't use it either (not checked in a browser).
- Decision: the panel is 220 px wide: 980 − 220 − 64 (column padding) = 696 ≥ 680, so the reading column and fixed-width figures still fit the default window. The current section is shown by an accent bar, semibold weight and the surface background, so colour alone doesn't carry it.
- Files that might collide:
  - `paper_view.rs`: one `use` change; 2 fields + 2 init lines in `PaperView`; 4 small methods after `new()` (`with_contents`, `show_contents`, `go_to`, `top_item`). In `impl Render for PaperView`, `_window`/`_cx` become `window`/`cx`, the `list(...)` becomes `let paper = list(...)...;`, and the tail wraps it in a flex row with the panel. **`prepare`, `Item`, `render_item`, `figure_box`, `Body`/`Piece` are untouched.**
  - `reader.rs`: the `actions!` list, one field, the open task's tuple (+ `sections`), `PaperView::new(..).with_contents(..)`, one `toggle_contents` fn, one `on_action`, one new test.
  - `main.rs`: `mod contents;`, the import, one `KeyBinding`.
  - New: `crates/app/src/contents.rs`.

## figures · try/white-figures · perf baseline (addendum to the final summary)
- I ran the same `ARXIV_PERF=1` command on a release build of plain `try/math` (`45105b0`). It
  also opens DDPM, but the scroll doesn't finish in 90 s. So the stall comes from the environment
  (frames don't advance while the window isn't visible), not from this branch. This means the
  frame time of `use_render_image` per figure per frame was **not measured**.
- Small visible change: in light mode a figure image is now 8 px smaller than its box, because of
  the card's 4 px margin in page white.
- `graphify-out/` isn't tracked in git, so no graph was rebuilt or committed.

## toc · try/toc · final summary (pushed to origin/try/toc, not merged anywhere)
- Commits on top of `try/math` (45105b0):
  - `56fa17a` document: add table of contents stage
  - `46c5c4f` app: add a contents panel to the paper view (about 320 lines, over the 50-100 rule. A split would leave a commit with unused `sections`/`ToggleContents`, which fails clippy `-D warnings`, so it stays one commit)
  - `8f0a594` docs: record table of contents decisions (README key row, `decisions.md` TOC1/TOC2)
  - `8f46dec` docs: list the contents panel's known limits
- Verified by tests (all four gates pass at every commit: fmt, clippy native, clippy wasm32 for `app`, `cargo test`):
  - The TOC matches arXiv's saved sidebar in all 4 fixtures.
  - The gpui test window: clicking entry 3 puts its heading at the top (`top_item() == 63`); hiding removes the entries and keeps the scroll position.
  - In `Reader`, cmd-backslash hides the panel, the "Show contents" button brings it back, and the choice stays in `Reader`.
- Verified on screen (offscreen Metal render, native, **dark appearance only**). Technique, for other agents who can't see the screen either: `gpui::VisualTestAppContext::new(gpui_platform::current_platform(false))`, then `open_offscreen_window`, then `capture_screenshot(window)` to an `RgbaImage`, then `.save(png)`. It needs the `test-support` feature on **both** `gpui` and `gpui_platform` in `[dependencies]`, and it must run on the main thread (a temporary `main()` branch, not a `#[test]`). My harness was temporary and is **not** on the branch. PNGs:
  - `toc/top.png` (in that session's temporary folder, not kept) (Transformer, top)
  - `toc/mid.png` (Transformer, inside section 4, with "4 Why Self-Attention" marked)
  - `toc/llama.png` (Llama 2, long list)
  - Seen in them: nesting, numbers, long titles wrapping, the marked section, and the column still 680 px next to the 220 px panel. These were scrolled with `go_to`; clicks are covered by the tests.
- NOT verified: light mode, the hidden state on screen, anything in a browser (only wasm clippy ran), and whether Safari or Chrome take cmd-backslash before gpui does.
- Known limits (in `decisions.md` TOC2):
  - The panel doesn't follow the marked entry in long papers.
  - With the panel open, figures and display formulas (fixed 680 px) clip in windows narrower than about 964 px.
  - Clicking a last section shorter than the window leaves the previous section marked (gpui clamps the scroll).
  - Entries can't be reached by keyboard.
- Merge notes:
  - `decisions.md`: `main` has the math section (D9-D13) that `try/math` lacks. Both it and my TOC section go just above `## 2026-11-29: round 2`. Keep both.
  - `paper_view.rs`: my edits are the `use` line, the `PaperView` fields/init, 4 methods after `new()`, and the body of `impl Render for PaperView` (the list is now `let paper = list(...)`, wrapped in a row with the panel). The figures and caption-math agents should not need to touch those.

## toc · try/toc · base check after the coordinator's correction
- Checked: `git merge-base --is-ancestor 45105b0 HEAD` succeeds. `try/toc` was reset to `try/math` (45105b0) before my first commit, so all 4 commits sit directly on it (`git log 45105b0..HEAD` lists only them). No rebase or force-push was needed. `origin/try/toc` = local HEAD = `8f46dec`.

## math · try/caption-math · base check (answer to the coordinator)
- `git merge-base --is-ancestor 45105b0 HEAD` passes. I reset the branch to `try/math` (`45105b0`)
  before doing any work, so no rebase or force-push was needed.
- The only extra ancestry is `ae72f13`, a merge of `main` (`00540f2`, docs only: decisions D1–D13).
  My correction entry above said "I merged"; the merge actually happened after that entry was
  written, and it has now landed without conflicts.

## math · try/caption-math · done: math in captions/notes/cells/headings, bolder math
- **What the user saw:** in 1706.03762 the "small description" next to 3.2.2 is **footnote 4**
  (`footnote1`). It sits just *above* the 3.2.2 heading (the parser emits footnotes after the
  paragraph that marks them), and its q, k, 0, 1, `q·k=Σ qᵢkᵢ`, d_k were raw LaTeX. The Figure 2
  caption below the heading has no math, in the IR or in the source HTML.
- **Commits** (on top of `45105b0`):
  - `3f0dd18` math: draw formulas in the Book weight
  - `ae72f13` merge of `main` (docs only)
  - `a782a0f` docs: record the Book weight for math (D14, D11)
  - `b6a91b3` app: render inline math in captions and notes (D15, D12). About 380 changed lines,
    over the 50–100 guidance, but one coherent change.
  - `c1080cc` app: render inline math in headings. Self-contained, so the merger can drop it if it
    fights the TOC.
- **Decisions:**
  - (D14) Book font, replacing Regular rather than adding a Typst stroke, which is in points, does
    not scale, and grows glyphs past their bounds. One font stays bundled (1.3 → 1.4 MB). D11's
    measured binary and web sizes are now about 0.13 MB stale.
  - `RENDER_VERSION` 2 → 3; pinned key `math/bc492698f6150f83.svg`, computed in Python (FNV-1a).
    The same script reproduces the old v2 key.
  - (D15) Every text is a `Body`. `Body::Flow { ty: Type, pieces }` carries its size and line
    height and sets them on its own div. Formulas are rendered per text size (13 px small text,
    15 body, 16/18/21 headings), not scaled, because gpui rasterizes an SVG once at its own size.
    `paper_view::formulas()` collects them all.
- **API and shape changes other branches can hit:**
  - `Item::Heading { level, rich }` → `{ level, body: Body }`. **TOC risk:** a TOC that reads heading
    text from `Item::Heading` won't compile. Patching it to handle only `Body::Text` would silently
    drop DDPM's math headings. Take TOC titles from the IR (`BlockKind::Heading` spans) instead,
    or drop `c1080cc`.
  - `Item::Figure.caption`, `Item::Table.caption` and `rows`, and `Item::Note` change from `Rich`
    to `Body` (`Note.rich` → `Note.body`).
  - `pub BODY_SIZE` and `LINE_HEIGHT` are removed; they are now the `BODY`/`SMALL` `Type` consts
    and `heading_type()`.
  - `display_formulas`/`inline_formulas` → `formulas()` returning `FormulaRef`. `formula_key`
    is now private and takes a size.
  - `Metrics` now holds per-px ascent and descent, plus `line(ty)`.
  - `reader.rs`: `formula_list: Arc<Vec<FormulaRef>>`; `render_formulas` takes `zoom`, not
    `size`; `render_math` passes zoom. The open handler's formula block shrank to one line.
  - **figures agent:** line-level touches in `render_item`: the `Item::Figure` arm's caption
    child, and `13.` → `SMALL.size` in the figure, table, note and display-fallback arms.
    `figure_box` is untouched.
- **Verified:**
  - Rasterized (resvg, 8×, red line at the reported baseline): Book vs Regular gives +13.6% ink
    (17,267,003 → 19,611,802 over five formulas), identical widths and baselines, display
    formula +0.18 pt tall, nothing clipped.
  - 13 px renders are exactly 13/15 scale, with correct baselines.
  - Fixture coverage: 452 formulas, 2 fell back (99.6%), 640 ms before → 470 ms after (release).
  - App tests pin footnote 4's `q·k` formula at 13 px and Table 1's cells.
  - fmt, both clippies and `cargo test` pass.
- **NOT verified (no app window):**
  - In-app layout of a wrapping flow caption inside the figure's `items_center` column.
  - Table rows with math cells growing by the flow's bottom padding.
  - Semibold heading words next to regular-weight formulas.
  - The web build in a browser.

## merger · try/round3 · review, merge and on-screen check
- **Merge order:** `try/caption-math` (it changes the most shared shapes and brings `main`'s
  D1–D13), then `try/white-figures`, then `try/toc`. Each merge was checked with `cargo check`
  or `cargo test` before the next one.
  - caption-math: no conflicts.
  - white-figures: no conflicts. `render_item` takes `window, cx` last, and the figure arm keeps
    the caption's `render_body`.
  - toc: two conflicts. In `paper_view.rs` `render`, I kept TOC's `let paper = list(...)` with
    figures' `cx` in the closure. In `decisions.md`, I put the sections newest first: status,
    round 3 (D14, D15, TOC1, TOC2, D16, D17), math (D9–D13), round 2 (D1–D8).
- **Review, toc:** sound. One assumption crosses branches: entry item = block index + 1, which
  holds only while `prepare` makes one item per block. That was true before and after the math
  branch. Added `app: test contents entries on real papers` (Transformer and DDPM fixtures,
  every entry points at an `Item::Heading`).
- **Review, white-figures:** sound. `use_render_image` goes through gpui's asset cache, keyed by
  the image, the same path `img` uses, and the current view is notified when decoding finishes.
  It works inside list items (seen on screen). Known side effect, recorded in D16: DDPM's Figure 6
  is declared 1×1, so in dark mode it now shows as a small white dot (before, an invisible 1 px
  image). Not fixed: the declared size is the bug.
- **Review, caption-math:** sound. `formulas()` covers every `Body`, and the display fallback key
  uses `BODY.size`, the same size `formulas()` asks for. The `decisions.md` order broke "newest
  first"; fixed in the merge.
- **TOC titles with math (my call, D17):** they keep the LaTeX source from `plain_text`, e.g.
  "Forward process and L_{T}" (DDPM 3.1, 3.2 and 3.3 only, in the fixtures). Rendering them would
  mean `Body` entries plus a fourth formula size and a collector change: more than a merge should
  add. arXiv's own sidebar drops the math. This is the first thing a reader of DDPM will notice
  in the panel; the upgrade path is in D17.
- **Docs:** status table rewritten for `try/round3`. D16 (white card) written from the figures
  agent's notes. D11 re-measured like-for-like: Mac binary 58.7 MB (58,734,256 bytes), wasm
  39.1 MB, 14.8 MB gzipped. Plain `try/math` rebuilt the same way gives 58,572,400 bytes, which
  confirms that D11's "58.5 MB" means 10⁶-byte MB. README: contents panel, figure cards, and where
  inline math now renders.
- **Checks on the merged result:**
  - fmt passes; clippy native and wasm32 (`-p app`) pass with `-D warnings`.
  - `cargo test` passes in every crate (app 29).
  - `cargo test --release -p math`: 452 formulas, 2 fell back (99.6%, `\textsc`).
  - `trunk build --release` succeeds.
- **On screen** (offscreen Metal capture, as the toc agent describes, driven through `Reader`'s
  real open path on a copy of `cache/`, 980×760 window):
  - Transformer, dark:
    - The contents panel sits left of the column with numbers and nesting, and marks the current
      section.
    - Footnote "1" (the user's "footnote 4") sits just above "3.2.2 Multi-Head Attention", with
      q, k, 0, 1, `q·k = Σ qᵢkᵢ` and d_k rendered.
    - Figures 1 and 2 are on white cards.
    - Equation (1) is centred with its number.
  - DDPM, dark:
    - Inline math renders in paragraphs, in headings 3.1–3.3 (raw LaTeX before this round), and in
      the Figure 6 and 7 captions.
    - The 188×402-declared CIFAR image sits on a square card.
  - Light mode (forced with `-NSRequiresAquaSystemAppearance YES`): Transformer footnote and DDPM
    captions. Formulas are dark, and the card is invisible on the white page, as intended.
  - "Bolder": the same DDPM formula from plain `try/math` and from `try/round3` has about 7.6%
    more ink (Retina 2×) with identical shapes and positions. Subtle by eye.
- **Not verified:** anything in a browser (the web build compiles, lints and bundles only); real
  clicks and ⌘\ on screen (only gpui tests); whether Safari or Chrome take ⌘\ first; narrow
  windows (TOC2's clipping); zoom levels other than 100%; frame times (the harness polls, so its
  formula timings are not real).
- The screenshot harness was temporary: it lived only in the working tree and the scratchpad, and
  none of it is committed.
- **Recommendation:** ready for the user to try natively. Merge into `main` after the user's look
  and a browser check (D8). Decide D17 (LaTeX in contents titles) at that look.

## links · try/phase-1 · resolve links

- Added `crates/document/src/links.rs` (exported from `lib.rs`): `resolve_links`, `source_url`, `Link`, `LinkKind`, `Unresolved`. Pure, no new crate, parser and Markdown format untouched.
- Offsets are chars. The walk mirrors `push_text` (including `Emph`/`Strong`); `Url` spans are skipped. Table cells are numbered across grids, row by row; caption links have `cell: None` and come before cell links.
- Duplicate ids: first block wins. Unresolved `href` is `#` plus the span's target.
- `source_url`: first http(s) `Url` span (scheme case-insensitive, no whitespace or control chars), else an arXiv ID after `arXiv:` or `abs/`, else a DOI (`10.NNNN/`, preceded by a non-alphanumeric). The DOI pattern is itself the marker, so `doi:` and `doi.org/` need no separate handling.
- Fixture counts were checked against the HTML by hand. Footnote marks are links here but have no anchor in the HTML (1706: 2, 2307: 10 extra). Figures the parser drops (SVG pictures, algorithms) take their caption links with them, so those targets stay unresolved (2006: 13, 2307: 22) and one anchor to Ax1.T4 is lost. 2307's HTML also has 30 contents-list anchors, 1 author-note anchor and 1 anchor in a dropped figure caption. All four fixtures reconcile exactly.
- Files: `crates/document/src/links.rs`, `crates/document/src/lib.rs`, `crates/document/tests/links.rs`.
- Verified: fmt, clippy (native and wasm32 for app), `cargo test`. Not verified: any use from `crates/app`.

### links · fix round 1 (correction)

- Earlier note said the `10.NNNN/` pattern alone is the DOI marker. Wrong: a DOI now needs `doi:` or `doi.org/` (any case, optional space after `doi:`), and every marker (also `arXiv:`, `abs/`) must start the text or follow a non-alphanumeric char.
- New-style arXiv IDs need a month 01-12. A DOI needs text after its slash once trailing punctuation is gone, else the next match is tried. Trailing quotes now include `“ ‘ » « `` `.
- Fixture source counts (22, 15, 74, 6) are unchanged.

### links · fix round 2 (correction)

- A marker now counts only after a non-alphanumeric char judged as a Unicode char, so `éarXiv:` and `ßarXiv:` give no link while `–arXiv:` still does. Earlier round-1 text said "non-alphanumeric char" without that distinction.
- Only `doi:` may be followed by a space; `doi.org/ 10.…` gives no link.

## citations · try/phase-1 · hover and preview

- Citation markers that resolve to a reference are links on screen: a hit only over the glyphs, the pointing hand, a preview after 400 ms, and a real `Role::Link` node per marker. Markers with no reference draw as plain text (no underline) and are logged once per open with the other unresolved hrefs. Clicking, double-clicking and opening links are not built (task 3), nor keyboard use (task 4).
- New `crates/app/src/citations.rs`: `resolve` (runs in the background open task beside `contents::sections`), `Citations`/`Spot`/`Marker`, `Cites` (hit cell, hover, the 400 ms wait, the grace time, the preview card) and `link_node`. `paper_view.rs`: `Rich.cites`, `linked`/`attach` (char ranges to byte ranges, per word in a flow, per cell with the index counted across grids), `styled` reports the hit and adds the nodes, `with_links`, and the paper area gets the hover, exit, scroll and cursor handlers. `reader.rs`: resolves, logs, passes the list to the view.
- `prepare` is now `prepare_with(paper, &Citations)`; a `#[cfg(test)] prepare(paper)` keeps the old call for tests. `table_grid` takes a closure for each cell's markers, so its one test call changed (`|_| &[]`). No other existing test changed.
- Chosen (in `decisions.md`, L1 to L6): grace time 300 ms; one accessibility node per marker over its first part (first line, or first word of a flow); no accessibility on the web (P1); no keyboard access to citations until task 4; the preview has no suite catalog key, so none was used.
- Files: `crates/app/src/citations.rs` (new), `crates/app/src/main.rs`, `crates/app/src/paper_view.rs`, `crates/app/src/reader.rs`, `decisions.md`, `agents_changes.md`. No crate added.
- Verified: fmt, clippy (native and wasm32 for app), `cargo test`. 20 new tests (19 in `citations.rs`, 1 in `reader.rs`): real mouse events over a plain paragraph with non-ASCII text, a flow with math and a three-word marker, a caption and a table cell in the second of two grids, and a wrapped line (hit, no hit past a line's end, hand, 400 ms against 399 ms, restart, grace time, entering the preview, a press in it, Esc, wheel, press outside, mouse exit, a key press, selection over a citation, node bounds and names, a timer that dies with its paper). Several rules were checked by breaking the code and watching the test fail.
- Not verified: anything in a browser; VoiceOver or any real accessibility tree (test windows have a no-op hook, so only names and node bounds are tested); the cursor on screen (tested through gpui's debug state); the popover's look; frame times.

### citations · fix round 1 (correction)

- Fixed after review, one commit each: `Citation.source` filled in the background (read by task 3; marked `expect(dead_code)` until then); a link node at a soft wrap starts on its own line; no citation hover while a button is held for a drag; the preview hangs from the pointer's line (below, above, or inside the window) instead of the pointer; any press, Esc anywhere (a keystroke interceptor), leaving the window, `go_to`, scrolling by any route, zoom and the side panels close or reset the preview as `decisions.md` L3 says; a flow's marker has no hover gap between words.
- Corrects the first entry: the preview is no longer placed 16 px under the pointer, and "leaving the window" no longer needs the element to be hovered. Esc with a preview open now does nothing else. Files: `crates/app/src/citations.rs`, `crates/app/src/paper_view.rs`, `decisions.md`.
- Not verified: browser, VoiceOver, windows shorter than about 480 px (the card has no room on either side there).

### citations · fix round 2 (correction)

- Fixed after the second review, one commit each: the card's height is limited to the roomier side of its line less 12 px, with a one-line label and whole text lines, and no card when there is no room; a click on the citation that closed its card no longer reopens it; the hovered marker, the card's marker and the dismissed marker are followed by where their text is drawn, so a formula, a resize or similar resets the hover, wait and card after the frame; on the web a page-level Esc listener (`crates/app/web/shell.js`, `crates/app/web/escape.js`, tests in `crates/app/web/escape.test.js`) closes an open card through `PaperView::close_preview`. `crates/app/index.html` copies `escape.js` next to the page script.
- Corrects the first and second entries: the card no longer has a fixed 8-line height, and "leaving the window" and Esc work as `decisions.md` L3 now says. L4's reason for not using gpui's tooltip was wrong and is rewritten.
- Files: `crates/app/src/citations.rs`, `crates/app/src/paper_view.rs`, `crates/app/src/reader.rs`, `crates/app/src/web_shell.rs`, `crates/app/index.html`, `crates/app/web/`, `decisions.md`.
- Not verified: the web Esc path in Chrome or Safari (only the pure function under `node --test`, the Rust side natively, and that `trunk build --release` produces the page); VoiceOver; windows under about 130 px tall.

### citations · fix round 3 (correction)

- The hover, wait, card, grace and dismissal now follow one table, the doc comment of `Rules` in `crates/app/src/citations.rs`, which answers each event with timer actions; each row has a test. The hovered, card and dismissed markers are one `Option<Target>` each (the old `hover`/`hover_at`, `open`/`open_at`, `dismissed`/`dismissed_at` pairs are gone), which also ends a stale target after leaving the paper.
- Fixed, one commit each: a press with an empty hover keeps an earlier dismissal (double-click), and leaving the paper with no button held clears it; Esc with no card changes nothing; one `room` check for opening, drawing and keeping a card (height, and width of at most the window less 16 px, no card under 136 px wide), and a card that loses its room is cleared after the frame; the sizes test now points at a citation in every size; the web ignores Safari's composing Esc (`keyCode` 229) and Esc with a modifier.
- Corrects the earlier `decisions.md` L3 and L4 (what stays inside the window, when no card opens, IME, Esc, and the reasons gpui's tooltips don't fit, which I re-read in the pinned source). Files: `crates/app/src/citations.rs`, `crates/app/src/paper_view.rs`, `crates/app/web/escape.js`, `crates/app/web/escape.test.js`, `decisions.md`.
- Not verified: the web Esc path in Chrome or Safari; VoiceOver; the 120 px minimum card width is a choice.

## citations · try/phase-1 · click and double-click

- A click on a resolved citation opens its source in the browser after the system double-click time; a double-click jumps to its reference (`go_to(target + 1)`) and selects no word. Another press, a drag, a scroll, a zoom, a jump or another paper cancels the open. New `crates/app/src/system.rs` (the interval, `open_url` with an http(s) check; `window.open` with `noopener,noreferrer` on the web). `Citation` gained `target`; `source` is now used.
- **The preview was simplified because the user asked for it.** It is a text-only card that takes no mouse input and closes on leaving, a press, a drag, a scroll or a zoom. Removed: the state table (`Rules`, `Act`, `Timer`), grace time, moving into the card, the dismissal memory, the marker watcher and frame tracking, the room checks, the Esc interceptor and the web's Esc path (`escape.js`, its tests, `close_card`). L1 to L6 and the new L7, L8 in `decisions.md` describe what is left. The right-press and drag-from-outside fixes of an earlier commit now come from the same rule (a press or a held button clears the hover).
- Crates: none added; `objc2-app-kit` (already in the tree, same version) is now a direct dependency of `app` on non-wasm, and `web-sys` gets the `Window` feature.
- Files: `crates/app/src/citations.rs`, `system.rs`, `paper_view.rs`, `reader.rs`, `web_shell.rs`, `main.rs`, `crates/app/index.html`, `crates/app/web/shell.js`, `decisions.md`.
- Not verified: Chrome or Safari (the tab may be blocked as a popup), VoiceOver, anything on screen.
- Fix round 1: a drag in a table-cell citation (more than 4 px) no longer opens its source, a right press ends the preview and a pending open, and the Llama 2 and timer-lifetime tests were removed; decisions.md L4 and L7 updated.

## citations · try/phase-1 · jump, flash and return

- A double-click on a citation now scrolls to its reference in 250 ms (a third of the way down, or as near as the paper's ends allow) and flashes it. ⌘[, ‹ Back, the web page's Back button and a "Back to text" pill (10 s) return to where the jump started; with nothing to return to, Back works as before. With reduced motion, the jump is instant and the highlight stays 1 s. New `crates/app/src/jump.rs`; `decisions.md` L9 to L11, and L7 corrected (the 4 px drag limit is for every citation).
- `PaperView::text_moved` now ends a running jump as well as calling `Cites::text_moved`; call it, not the one on `Cites`, when text moves. During a jump, rows have no citation link nodes (`Paint::links`), because gpui lays them out twice (L9).
- Crates: none added. `objc2-app-kit` gets `NSWorkspace` and `NSAccessibility`, `web-sys` gets `MediaQueryList`; `cargo tree` is the same as before on both targets.
- Files: `crates/app/src/jump.rs`, `paper_view.rs`, `reader.rs`, `system.rs`, `main.rs`, `citations.rs` (tests), `crates/app/Cargo.toml`, `README.md`, `decisions.md`.
- Not verified: anything on screen (Mac, Chrome or Safari), VoiceOver, the system settings for reduced motion, frame times during a jump.

## coder · try/phase-2 · projects and saving (Phase 2 Task 1)

- Opening a link now opens the last opened project for that exact paper version, or makes one. Its marks and notes are saved, with undo and redo, autosave, ⌘S, retries, conflicts, a save status in the bar, and a question before anything unsaved is closed. Zoom, place and panels are kept apart from that.
- New crate `crates/project` (`ProjectDoc` and what the three JSON files hold). New `crates/store/src/projects.rs` (create, list, read, rename and edit, duplicate, size, Trash and restore) and `crates/app/src/saving.rs` (`OpenProject`, which does one read or write at a time). `Reader::leave(Next)` is the only way to close a project.
- `PaperView` no longer has `annotations`: it reads and changes an `Entity<ProjectDoc>`. Notes change with each key typed (S6).
- The app calls the web page through `arxivSave`, `arxivAsk` and `arxivDownload`, and the page calls `save` and `choose`. Task 2 replaces them (P2).
- Choices: S1 to S17 in `decisions.md`; P7, P9, P10 and P14 updated. No crate is new to the tree (S16).
- Not built, because they're Task 2: home, create dialog, card menu and the new bar. Nothing calls `projects`, `duplicate_project`, `trash_project`, `restore_project` or `project_folder` yet.
- Not verified: the real Trash and moving a project back out of it, the dialogs and the save panel on screen, the note field by hand, anything in a browser (saving, conflicts between two tabs, the warning before leaving, the download), and VoiceOver.

## coder · try/phase-2 · Home, dialogs and navbar (Phase 2 Task 2)

- The app starts on Home: project cards, a "New project" tile, the create dialog, a card menu with Trash and Undo, and the new navbar. The link field, the Open paper button, the empty page and `history.rs` are gone. ⌘[ goes back through jumps, then Home.
- New: `card.rs` (a card's text), `home.rs` (Home's state, changed only through `Command`), `home_view.rs` (its look on the Mac), `import_field.rs` (`ArxivImportField`), `web/home.js` and its test. `web_shell.rs` and `web/shell.js` are rewritten around one call each way (H1).
- `Reader::leave(Next)` is still the only way to close a project. `Next` is now `Home`, `Open(Target)`, `CloseWindow` or `Quit`.
- `TextField` is now a tab stop, and screen readers get its name. `Reader::tell_page` replaces `announce` and `announce_save`.
- Choices: H1 to H12 in `decisions.md`. No crates were added.
- Not verified: anything on screen or in a browser, VoiceOver, the real Trash, Show in Finder and a real menu key.

## coder · try/phase-4 · Claude Code's terminal (Phase 4 Task 1)

- The panel button or ⌃` opens a terminal that runs Claude Code in the project's folder. It covers the paper when it's made taller. It replaces the placeholder and ⌘J, and is never shown on Home. In the browser, it says "Claude Code needs the Mac app".
- New on the Mac, without gpui types: `session.rs` (the process, the emulator and pasting) and `claude.rs` (finding and starting `claude`, and the instruction files it must not read). `terminal.rs` (states and input), `terminal_grid.rs` (drawing) and `terminal_keys.rs` use gpui. `terminal_web.rs` takes the place of `terminal.rs` in the browser.
- `Reader::open_panel` opens the panel. `Reader::stop_terminal` runs whenever a project or window closes, and `session::stop_all` when the app quits. `Info` has `claude_started`, and `ViewState::panel_height` is optional. `main::bind_keys` has all the key bindings, and tests can use it.
- Tests never run the real `claude`: under `cfg(test)`, `claude::search_path` is empty. `terminal::tests::fake_terminal` uses a script in a temporary folder.
- Choices: C1 to C11 in `decisions.md`, and P17 is replaced. New crates: `alacritty_terminal` and `portable-pty`, only on the Mac.
- Not verified: the real Claude Code, and anything on screen or in a browser.

## coder · try/phase-4 · context and asking (Phase 4 Task 2)

- C, or "Ask Claude" in the paper's new menu, opens a composer under the selected text. A short answer comes in a card under the passage, and is saved. A long question goes to the terminal, and the passage gets a marker. In the browser, both open the panel, which says "Claude Code needs the Mac app".
- `CLAUDE.md`, `notes.md` and `qa-history.md` are written before Claude Code starts, and the last two again after each save (`crates/store/src/context.rs`). The first start in a project asks for a summary (`claude::first_prompt`).
- New: `ask.rs` (sending, cards and markers) and `composer.rs` (the composer and the menu). `session::run` runs a program without a terminal, and `claude::Asker` uses it. `Annotation` has `question`, and `ProjectDoc` has `answer` and `is_saved`.
- `Reader::open_panel` and `Terminal::open` take a question. `Reader::stop_terminal` is now `stop_claude`, and also stops short questions. `PaperView` tells `Reader` what it needs with `AskEvent`. `disk::put` never follows a link.
- Tests never run the real `claude`: `ask::tests::fake_asker` uses a script in a temporary folder.
- Choices: C12 to C21 in `decisions.md`. No crates were added.
- Not verified: the real Claude Code, and anything on screen or in a browser.

## coder · try/zoom · zoom (Phase 1 Task 7)

- Zooming never moves line breaks. The zoom keys, pinching and Ctrl + scroll zoom from 25 to 400 % and keep the point under the pointer (or the middle of the view, for keys) still. The paper scrolls sideways. Formulas are redrawn 100 ms after the last change, and are only cached at the zoom keys' levels.
- New: `scaled_text.rs` (text laid out at 100 % and scaled) and `viewport.rs` (the transform and the zoom steps, without gpui types). `Jumps::held` is the point that a zoom keeps in place. `ViewState` has `across`.
- A click on the zoom % in the navbar goes back to 100 %. On the web, `shell.js` sends that click, the zoom keys (only with a project open and no dialog) and Safari's pinch as `zoom` and `pinch` actions.
- Also fixed: the app comes to the front before it asks about unsaved work on quit, a click on a card that's being renamed no longer opens it, and the ⌘/ sheet says ⌘[ leads Home.
- Choices: Z1 to Z6 in `decisions.md`. No crates were added.
- Not verified: anything on screen or in a browser.

## coder · try/phase-3 · canvas data and maths (Phase 3 Task 1)

- No interface yet. Everything is in `crates/project`, without gpui types, and `viewport.rs` is there now too.
- `Work` has `items` and `arrows`, and `ProjectDoc` has commands to add, edit, type in and delete them. Deleting an item frees its arrows' ends in the same command. A command can now change several things, and typing is tracked by `Object`.
- New: `geometry.rs` (`Point`, `Size` and `Rect`), `canvas.rs` (items and arrows), `camera.rs` (`Camera`, the area and its limits, and zoom), `arrows.rs` (paths, the label's place and the hit test), `index.rs` (the R-tree) and `rows.rs` (where the paper's rows are, from their measured heights).
- Llama 2 is 82,996.5 units tall, so it needs the exception to the 50,000 cap (ruling 43).
- Choices: K1 to K13 in `decisions.md`. New crate: `rstar`. Its own dependencies were already in `Cargo.lock`, and none of them builds any C.
- Not verified: anything on screen, how long layout takes in a browser, and frame times.

## coder · try/phase-3 · canvas mode and items (Phase 3 Task 2)

- The canvas is part of `PaperView`, in `PaperView::board`. New files: `canvas_view.rs` (the mode, measuring, the camera, dragging and drawing), `canvas_notes.rs` (notes and questions, and places in the text), `canvas_items.rs` (items and their tools) and `canvas_images.rs`. In `store`, `images.rs` checks and keeps image files.
- `RowPainter` draws the paper's rows for the list and the canvas. Without `pictures`, it only lays them out, to measure them. `Held` can also be a length in a row, so switching modes ignores the answer cards under it.
- `render_formulas` calls `formulas_settled` when it's done. The rows are measured after that, about 4 ms in each frame.
- `TextField` can have several lines (`set_lines`), and `ScaledText` finds positions in all of its lines.
- Choices: K14 to K25 in `decisions.md`. No crates or features were added.
- Not verified: the app on screen with a real mouse, and anything in a browser. Offscreen screenshots with the Mac's fonts look right.

## coder · try/phase-3 · arrows, notes.md and speed (Phase 3 Task 3)
- `canvas_arrows.rs` has the arrows: drawing, pressing, dragging and labels. `board.paths` has each arrow's points, made again with the index after `board.moved`. Call `arrow_path` for one that's being dragged.
- A press or move on the canvas is heard before the text says what's under the pointer. So with the arrow tool, `press_canvas` and `drag_on_canvas` only handle it where something covers the paper. Elsewhere, `press` and `drag` do, after the text. `arrow_presses` goes over the objects and gets its presses before them.
- `board.item` is now `board.selected`, an `Object` (an item or an arrow). The text editor (`edit_text`, `text_editor`) and Delete work for both.
- `passage_ends` are the places that are noted for an end on a text range: its first and last char, not the end after it.
- Leaving the canvas only changes the mode, and `restore` puts the reading view back. `Held::above` is a plain part again. `formula_zoom` is the zoom that formulas are rendered for, or `None` on the canvas below 30 %.
- Choices: K14 (changed) and K26 to K32 in `decisions.md`. No crates or features were added.
- Not verified: the app on screen with a real mouse, and anything in a browser. Two offscreen screenshots with the Mac's fonts look right. The benchmark's numbers and limits are in K32.

## coder · try/phase-3 · fixes after the Phase 3 review (round 1)
- Tab is bound once, for `Reader` and `PaperView`, but not in text fields, the composer or the terminal. `PaperView` handles it first, if it has the keyboard, and `Reader` handles it anywhere else. A press anywhere in `PaperView` gives it the keyboard, unless something that was pressed took it or covers it.
- Use `select_mark` to select a mark. It also clears the canvas's selection.
- `OpenProject` emits `Reloaded` after it reads the work from disk again, and `PaperView::reloaded` ends what was being written or dragged.
- `check_image` looks at every valid size header in a JPEG, not just the first one. `free_images` runs when a project closes.
- Choices: P15, K22 and K23 (changed) and K33 in `decisions.md`. No crates or features were added.
- Not verified: the app on screen, and anything in a browser. Offscreen screenshots show the shortcut sheet in both views.

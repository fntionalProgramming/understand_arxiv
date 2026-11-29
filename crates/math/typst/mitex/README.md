mitex's Typst scope (specs/ of the `@preview/mitex:0.2.4` package, Apache-2.0, see LICENSE), which
defines the functions mitex's LaTeX→Typst output calls. One change: `latex/standard.typ` imports a
local `xarrow.typ` instead of `@preview/xarrow` (GPL-3.0).

Second change: the `\KaTeX` logo used the `kai` symbol, which Typst 0.15 no longer has; it is spelled
out instead.

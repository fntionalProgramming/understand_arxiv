// A stand-in for @preview/xarrow (GPL-3.0, not vendored): an arrow stretched under its label.
#let xarrow(sym: sym.arrow.r, body) = math.attach(
  math.limits(math.stretch(sym, size: 100% + 1.5em)),
  t: body,
)

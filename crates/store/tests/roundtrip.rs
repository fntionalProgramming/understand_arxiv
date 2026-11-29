//! Document → Markdown file → Document must be lossless, for every parser fixture.

use std::fs;

use arxiv::{Metadata, parse_id};
use document::{Align, Block, BlockKind, Cell, Document, Grid, Image, Rule, Span, parse_html};
use store::{Paper, Store};

const FIXTURES: &[&str] = &[
    "1706.03762v7",
    "2006.11239v2",
    "2307.09288v2",
    "2402.08954v1",
];

fn meta(id: &str) -> Metadata {
    Metadata {
        id: parse_id(id).unwrap(),
        title: "A title: with \"quotes\", ünïcode and a\nnewline".into(),
        authors: vec!["Ada Lovelace".into(), "Kurt Gödel".into()],
        abstract_text: "Abstract with $x$ and *stars*.".into(),
        categories: vec!["cs.LG".into(), "stat.ML".into()],
        published: "2017-06-12T17:57:34Z".into(),
        updated: "2023-08-02T00:41:18Z".into(),
    }
}

fn temp_store(name: &str) -> Store {
    let dir = std::env::temp_dir().join(format!("arxiv-roundtrip-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    Store::at(dir)
}

fn round_trip(store: &Store, paper: &Paper) -> Paper {
    pollster::block_on(async {
        store.write(paper).await.unwrap();
        store
            .read(&paper.meta.id)
            .await
            .unwrap_or_else(|e| panic!("{e}"))
    })
}

#[test]
fn every_fixture_round_trips_exactly() {
    let store = temp_store("fixtures");
    for name in FIXTURES {
        let path = format!(
            "{}/../document/tests/fixtures/{name}.html",
            env!("CARGO_MANIFEST_DIR")
        );
        let doc = parse_html(&fs::read_to_string(path).unwrap()).unwrap();
        let paper = Paper {
            meta: meta(name),
            doc,
        };
        let back = round_trip(&store, &paper);
        assert_eq!(back.meta, paper.meta, "{name}: metadata");
        // Compare block by block so a failure names the block instead of dumping the paper.
        assert_eq!(
            back.doc.blocks.len(),
            paper.doc.blocks.len(),
            "{name}: block count"
        );
        for (got, want) in back.doc.blocks.iter().zip(&paper.doc.blocks) {
            assert_eq!(got, want, "{name}: block {}", want.id);
        }
    }
    fs::remove_dir_all(store.cache().root()).unwrap();
}

fn text(s: &str) -> Span {
    Span::Text(s.into())
}

fn block(id: &str, kind: BlockKind) -> Block {
    Block {
        id: id.into(),
        kind,
    }
}

#[test]
fn awkward_content_round_trips() {
    let tricky = vec![
        text(r"Specials \ * _ $ [ ] | < > # ! ` ~ (and) -- 1. 50% "),
        Span::Emph(vec![text("emph "), Span::Strong(vec![text("both")])]),
        text(" "),
        Span::Strong(vec![text("a")]),
        Span::Strong(vec![text("b")]),
        Span::Math(r"\$5 + |x| \le \{a\} \\".into()),
        Span::Url {
            href: "https://en.wikipedia.org/wiki/Set_(mathematics)".into(),
            text: "sets [1] (wiki)".into(),
        },
        Span::Cite {
            target: "bib.bib3".into(),
            text: "Smith et al., 2020".into(),
        },
        Span::Ref {
            target: "footnote1".into(),
            text: "1".into(),
        },
    ];
    let blocks = vec![
        block(
            "S1",
            BlockKind::Heading {
                level: 1,
                number: None,
                spans: vec![text("# not a level")],
            },
        ),
        block(
            "S1.SS1",
            BlockKind::Heading {
                level: 2,
                number: Some("1.1".into()),
                spans: vec![],
            },
        ),
        block("S1.p1.1", BlockKind::Paragraph(tricky.clone())),
        block(
            "S1.I1.i1",
            BlockKind::ListItem {
                depth: 0,
                marker: "•".into(),
                spans: tricky.clone(),
            },
        ),
        block(
            "S1.I1.i1.I1.i1",
            BlockKind::ListItem {
                depth: 1,
                marker: "(a)".into(),
                spans: vec![],
            },
        ),
        block(
            "S1.F1",
            BlockKind::Figure {
                images: vec![
                    Image {
                        src: "https://arxiv.org/html/x/a b.png".into(),
                        width: Some(3),
                        height: None,
                    },
                    Image {
                        src: "https://arxiv.org/html/x/c.png".into(),
                        width: None,
                        height: None,
                    },
                ],
                caption: tricky.clone(),
            },
        ),
        block(
            "S1.F2",
            BlockKind::Figure {
                images: vec![],
                caption: vec![],
            },
        ),
        block(
            "S1.T1",
            BlockKind::Table {
                caption: vec![text("| leading pipe")],
                grids: vec![Grid {
                    rows: vec![
                        vec![
                            Cell {
                                spans: tricky.clone(),
                                header: true,
                                rule_above: Rule::Thick,
                                ..Cell::default()
                            },
                            Cell::default(),
                        ],
                        vec![
                            Cell {
                                spans: vec![Span::Math("p(a|b)".into())],
                                colspan: 2,
                                rowspan: 3,
                                align: Align::Center,
                                rule_below: Rule::Thin,
                                ..Cell::default()
                            },
                            Cell {
                                spans: vec![text("---")],
                                align: Align::Right,
                                ..Cell::default()
                            },
                        ],
                        vec![Cell {
                            spans: vec![text("ragged")],
                            ..Cell::default()
                        }],
                    ],
                }],
            },
        ),
        block(
            "S1.T2",
            BlockKind::Table {
                caption: vec![],
                grids: vec![
                    Grid {
                        rows: vec![vec![Cell {
                            spans: vec![text("left grid")],
                            ..Cell::default()
                        }]],
                    },
                    Grid {
                        rows: vec![vec![Cell {
                            spans: vec![text("right grid")],
                            colspan: 3,
                            ..Cell::default()
                        }]],
                    },
                ],
            },
        ),
        block(
            "S1.T3",
            BlockKind::Table {
                caption: vec![text("no grids")],
                grids: vec![],
            },
        ),
        block(
            "S1.E1",
            BlockKind::DisplayMath {
                latex: "a &= b \\\\\n\n<!-- c -->".into(),
                number: None,
            },
        ),
        block(
            "S1.E2",
            BlockKind::DisplayMath {
                latex: String::new(),
                number: Some("(2)".into()),
            },
        ),
        block(
            "footnote1",
            BlockKind::Footnote {
                mark: "*".into(),
                spans: tricky.clone(),
            },
        ),
        block(
            "bib.bib3",
            BlockKind::Reference {
                label: "[Smith et al., 2020]".into(),
                spans: tricky,
            },
        ),
        block("S1.p2.1", BlockKind::Paragraph(vec![text("## Notes")])),
    ];
    let store = temp_store("awkward");
    let paper = Paper {
        meta: meta("math/0601001v3"),
        doc: Document { blocks },
    };
    let back = round_trip(&store, &paper);
    for (got, want) in back.doc.blocks.iter().zip(&paper.doc.blocks) {
        assert_eq!(got, want, "block {}", want.id);
    }
    assert_eq!(back, paper);
    assert!(
        store
            .cache()
            .root()
            .join("v1/papers/math_0601001v3.md")
            .is_file()
    );
    fs::remove_dir_all(store.cache().root()).unwrap();
}

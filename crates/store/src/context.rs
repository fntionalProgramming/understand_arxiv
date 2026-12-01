//! What Claude Code reads about a project: three files in its folder, made from its own data.
//! `CLAUDE.md` holds the instructions, so the paper's title is in a code span there, where `@`
//! doesn't load a file. Text from the paper and the user is in blockquotes in the other two.

use std::{fs, io, io::Write as _, path::Path};

use document::{Anchor, Annotation, Length, Mark, Position, covered_text};
use project::{Content, Info, Work};

use crate::{Store, StoreError, projects::key};

impl Store {
    /// Writes the project's `CLAUDE.md`, unless there's one already.
    pub async fn write_instructions(&self, id: &str) -> Result<(), StoreError> {
        let _lock = self.lock.lock().await;
        let info = self.read_project(id).await?.info;
        let key = key(id, "CLAUDE.md");
        create(&self.cache.path(&key), &instructions(&info))
            .map_err(|source| StoreError::Cache { key, source })
    }

    /// Writes `notes.md` and `qa-history.md` again, from what is saved. `texts` holds the id and
    /// the plain text of each of the paper's blocks.
    pub async fn write_notes(
        &self,
        id: &str,
        texts: &[(String, String)],
    ) -> Result<(), StoreError> {
        let _lock = self.lock.lock().await;
        let work = self.read_project(id).await?.work;
        let (notes, history) = (notes(&work, texts), history(&work, texts));
        self.cache
            .put(&key(id, "notes.md"), notes.as_bytes())
            .await?;
        self.cache
            .put(&key(id, "qa-history.md"), history.as_bytes())
            .await
    }
}

/// Writes a new file. If anything is there, even a link that leads nowhere, it stays as it is.
fn create(path: &Path, text: &str) -> io::Result<()> {
    let mut file = match fs::File::create_new(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
        file => file?,
    };
    let written = file.write_all(text.as_bytes());
    if written.is_err() {
        fs::remove_file(path).ok(); // Half a file would never be replaced.
    }
    written
}

fn instructions(info: &Info) -> String {
    let paper = format!("papers/{}.md", info.arxiv_id.replace('/', "_"));
    format!(
        "# Paper\n\n\
         - Title: {}\n\
         - arXiv ID: {}\n\
         - The paper's text: {}\n\
         - The user's notes, canvas text and highlights with their passages: `notes.md`\n\
         - The user's earlier questions and the answers: `qa-history.md`\n\n\
         On start, give a 5-line summary of the paper and of the user's notes and past \
         questions.\n",
        code(&info.title),
        code(&info.arxiv_id),
        code(&paper),
    )
}

/// A code span on one line, which the text can't end early.
fn code(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut text = words.join(" ");
    text.retain(|c| c != '`' && !c.is_control());
    format!("`{text}`")
}

fn notes(work: &Work, texts: &[(String, String)]) -> String {
    let marks = work.annotations.iter().map(|a| {
        let kind = match a.mark {
            Mark::Highlight => "Highlight",
            Mark::Underline => "Underline",
        };
        let note = a.note.as_deref().map(|note| ("Note", note));
        (kind, passage(a, texts), note.into_iter().collect())
    });
    let items = work.items.iter().filter_map(|item| match &item.content {
        Content::Text(text) => Some(("Text on the canvas", text)),
        Content::Sticky(text) => Some(("Sticky note on the canvas", text)),
        Content::Image(_) => None,
    });
    let labels = work.arrows.iter().filter_map(|arrow| arrow.label.as_ref());
    let labels = labels.map(|label| ("Arrow label on the canvas", label));
    let canvas = items.chain(labels).filter(|(_, text)| !text.is_empty());
    let canvas = canvas.map(|(heading, text)| (heading, text.clone(), Vec::new()));
    sections("Notes and highlights", marks.chain(canvas))
}

fn history(work: &Work, texts: &[(String, String)]) -> String {
    let asked = work.annotations.iter().filter_map(|a| {
        let question = a.question.as_ref()?;
        let answer = match (&question.answer, question.length) {
            (Some(answer), _) => answer,
            (None, Length::Long) => "The answer is in the terminal.",
            (None, Length::Short) => "There's no answer yet.",
        };
        let parts = vec![("Question", question.text.as_str()), ("Answer", answer)];
        Some(("Passage", passage(a, texts), parts))
    });
    sections("Questions and answers", asked)
}

/// A section for each passage or text, with its heading, the passage, and more texts with their
/// names.
fn sections<'a>(
    title: &str,
    all: impl Iterator<Item = (&'a str, String, Vec<(&'a str, &'a str)>)>,
) -> String {
    let mut out = format!("# {title}\n");
    for (heading, passage, parts) in all {
        out += &format!("\n## {heading}\n\n{}", quoted(&passage));
        for (name, text) in parts {
            out += &format!("\n{name}:\n\n{}", quoted(text));
        }
    }
    out
}

/// A blockquote. Every kind of new line starts with `>`, so no text can look like a heading.
pub fn quoted(text: &str) -> String {
    let ends = |c: char| (c.is_control() && c != '\t') || matches!(c, '\u{2028}' | '\u{2029}');
    text.split(ends).map(|line| format!("> {line}\n")).collect()
}

/// The text that is marked; empty if it isn't in the paper.
fn passage(annotation: &Annotation, texts: &[(String, String)]) -> String {
    let position = |anchor: &Anchor| -> Option<Position> {
        let block = texts.iter().position(|(id, _)| *id == anchor.block)?;
        Some((block, anchor.offset))
    };
    let (from, to) = (position(&annotation.from), position(&annotation.to));
    let text = |block: usize| Some(texts.get(block)?.1.as_str());
    let parts = from.zip(to).map(|(from, to)| covered_text(from, to, text));
    parts.unwrap_or_default().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::tests::{with_paper, work};
    use document::Question;
    use pollster::block_on;
    use project::{Arrow, End, Item, Rect, Shape};

    #[test]
    fn the_instructions_are_written_once_and_a_title_cant_load_a_file() {
        let (store, mut meta) = with_paper("instructions");
        meta.title = "A `title`\n# with @~/secret.md".into();
        block_on(async {
            let id = store.create_project(&meta, "", "", 5).await.unwrap();
            let file = store.project_folder(&id).join("CLAUDE.md");
            store.write_instructions(&id).await.unwrap();
            let instructions = fs::read_to_string(&file).unwrap();
            for line in [
                "- Title: `A title # with @~/secret.md`",
                "- The paper's text: `papers/math_0601001v1.md`",
                "- The user's notes, canvas text and highlights with their passages: `notes.md`",
                "On start, give a 5-line summary of the paper and of the user's notes and past \
                 questions.",
            ] {
                assert!(instructions.lines().any(|l| l == line), "{instructions}");
            }
            assert!(file.with_file_name("papers/math_0601001v1.md").is_file());
            fs::write(&file, "mine").unwrap();
            store.write_instructions(&id).await.unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), "mine");

            // They're copied, counted, and moved to the Trash and back like the other files.
            store.write_notes(&id, &[]).await.unwrap();
            let size = store.refresh_size(&id).await.unwrap().size;
            fs::write(&file, "mine too").unwrap();
            let bigger = store.refresh_size(&id).await.unwrap().size;
            assert!(bigger > size);
            let copy = store.duplicate_project(&id, 6).await.unwrap();
            let trashed = store.trash_project(&id).await.unwrap();
            store.restore_project(&trashed).await.unwrap();
            for id in [&id, &copy] {
                let folder = store.project_folder(id);
                for name in ["CLAUDE.md", "notes.md", "qa-history.md"] {
                    assert!(folder.join(name).is_file(), "{name}");
                }
                assert!(store.write_notes(id, &[]).await.is_ok());
            }
        });
        fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[test]
    fn the_notes_and_questions_are_quoted_and_never_follow_a_link() {
        let (store, meta) = with_paper("notes");
        let mut work = work();
        work.annotations[0].note = Some("why\r# not a heading".into());
        let question = |length, answer: Option<&str>| Question {
            text: "What\n## is it?".into(),
            length,
            answer: answer.map(str::to_string),
        };
        for asked in [
            question(Length::Short, Some("A thing.")),
            question(Length::Long, None),
        ] {
            let mut mark = work.annotations[0].clone();
            mark.id += 1;
            mark.question = Some(asked);
            work.annotations.push(mark);
        }
        let place = Rect {
            x: 0.,
            y: 0.,
            width: 9.,
            height: 9.,
        };
        let contents = [
            Content::Text("One\r## Two\u{2028}- Three".into()),
            Content::Sticky("# Four".into()),
            Content::Text(String::new()),
            Content::Image(1),
        ];
        work.items = contents
            .into_iter()
            .map(|content| Item {
                id: 5,
                bounds: place,
                content,
            })
            .collect();
        work.arrows = vec![Arrow {
            id: 6,
            from: End::Free(place.center()),
            to: End::Free(place.center()),
            shape: Shape::Elbow,
            label: Some("so\n# Five".into()),
        }];
        let texts = [("S1.p1".to_string(), "Attention".to_string())];
        block_on(async {
            let id = store.create_project(&meta, "", "", 5).await.unwrap();
            store.write_work(&id, &work).await.unwrap();
            let folder = store.project_folder(&id);
            let outside = store.cache().root().join("outside");
            fs::write(&outside, "mine").unwrap();
            for link in ["notes.md", "notes.md.tmp", "qa-history.md.tmp"] {
                std::os::unix::fs::symlink(&outside, folder.join(link)).unwrap();
            }
            store.write_notes(&id, &texts).await.unwrap();
            assert_eq!(fs::read_to_string(outside).unwrap(), "mine");

            let notes = fs::read_to_string(folder.join("notes.md")).unwrap();
            let first = "## Underline\n\n> Atte\n\nNote:\n\n> why\n> # not a heading\n";
            assert!(notes.contains(first), "{notes}");
            let canvas = "\n## Text on the canvas\n\n> One\n> ## Two\n> - Three\n\
                \n## Sticky note on the canvas\n\n> # Four\n\
                \n## Arrow label on the canvas\n\n> so\n> # Five\n";
            assert!(notes.ends_with(canvas), "{notes}");
            let history = fs::read_to_string(folder.join("qa-history.md")).unwrap();
            let asked = "> Atte\n\nQuestion:\n\n> What\n> ## is it?\n\nAnswer:\n\n> ";
            for answer in ["A thing.", "The answer is in the terminal."] {
                assert!(history.contains(&format!("{asked}{answer}\n")), "{history}");
            }
        });
        fs::remove_dir_all(store.cache().root()).unwrap();
    }
}

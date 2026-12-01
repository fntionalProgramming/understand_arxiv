//! What Claude Code reads about a project: three files in its folder, made from its own data.
//! `CLAUDE.md` holds the instructions, so the paper's title is in a code span there, where `@`
//! doesn't load a file. Text from the paper and the user is in blockquotes in the other two.

use std::{fs, io, io::Write as _, path::Path};

use project::Info;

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
         - The user's notes and highlights: `notes.md`\n\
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::tests::with_paper;
    use pollster::block_on;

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
                "On start, give a 5-line summary of the paper and of the user's notes and past \
                 questions.",
            ] {
                assert!(instructions.lines().any(|l| l == line), "{instructions}");
            }
            assert!(file.with_file_name("papers/math_0601001v1.md").is_file());
            fs::write(&file, "mine").unwrap();
            store.write_instructions(&id).await.unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
        });
        fs::remove_dir_all(store.cache().root()).unwrap();
    }
}

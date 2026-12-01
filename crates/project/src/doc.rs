//! The user's work in memory, changed only through undoable commands.

use document::Annotation;

use crate::Work;

/// One undoable command: an annotation before and after it. `None` before adds it, `None` after
/// deletes it, and undo swaps the two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub before: Option<Annotation>,
    pub after: Option<Annotation>,
}

/// A command that was applied, and the version the document had on the other side of it.
#[derive(Debug)]
struct Step {
    change: Change,
    version: u64,
}

#[derive(Debug)]
pub struct ProjectDoc {
    work: Work,
    version: u64,
    /// The highest version so far. Numbers are never reused, so an undo followed by a new edit
    /// can't look like the saved version.
    last_version: u64,
    /// The highest id so far. An undone question's id must not be given to another one.
    last_id: u64,
    /// The version that is on disk, if it's one of ours.
    saved_version: Option<u64>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The annotation whose note is being typed, if typing it was the latest command.
    typing: Option<u64>,
}

impl ProjectDoc {
    /// `work` as it was read from disk.
    pub fn new(mut work: Work) -> Self {
        work.annotations.sort_by_key(|a| a.id);
        Self {
            last_id: work.annotations.last().map_or(0, |a| a.id),
            work,
            version: 0,
            last_version: 0,
            saved_version: Some(0),
            undo: Vec::new(),
            redo: Vec::new(),
            typing: None,
        }
    }

    pub fn work(&self) -> &Work {
        &self.work
    }

    /// The annotations, oldest first.
    pub fn annotations(&self) -> &[Annotation] {
        &self.work.annotations
    }

    pub fn annotation(&self, id: u64) -> Option<&Annotation> {
        self.work.annotations.iter().find(|a| a.id == id)
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_version != Some(self.version)
    }

    /// Whether this version, or one after it, is on disk.
    pub fn is_saved(&self, version: u64) -> bool {
        !self.is_dirty() || self.saved_version >= Some(version)
    }

    /// `version`, which may be older than the current one, was written to disk.
    pub fn saved(&mut self, version: u64) {
        self.saved_version = Some(version);
    }

    /// Something else is on disk now, so no version counts as saved.
    pub fn disk_changed(&mut self) {
        self.saved_version = None;
    }

    /// Adds an annotation, giving it its id, which is returned.
    pub fn add(&mut self, mut annotation: Annotation) -> u64 {
        self.last_id += 1;
        let id = self.last_id;
        annotation.id = id;
        self.apply(Change {
            before: None,
            after: Some(annotation),
        });
        id
    }

    pub fn delete(&mut self, id: u64) {
        let before = self.annotation(id).cloned();
        self.apply(Change {
            before,
            after: None,
        });
    }

    pub fn edit(&mut self, id: u64, edit: impl FnOnce(&mut Annotation)) {
        let before = self.annotation(id).cloned();
        let mut after = before.clone();
        if let Some(annotation) = &mut after {
            edit(annotation);
        }
        self.apply(Change { before, after });
    }

    /// Changes a note with each key typed, so it can be saved at any time. Until
    /// [`note_done`](Self::note_done) or another command, it's all one command.
    pub fn type_note(&mut self, id: u64, note: Option<String>) {
        let (same, steps) = (self.typing == Some(id), self.undo.len());
        self.edit(id, |a| a.note = note);
        if same
            && self.undo.len() > steps
            && let (Some(last), Some(first)) = (self.undo.pop(), self.undo.last_mut())
        {
            first.change.after = last.change.after;
        }
        self.typing = (self.undo.len() > steps || same).then_some(id);
    }

    /// The note is finished: typing in it again is a new command.
    pub fn note_done(&mut self) {
        self.typing = None;
    }

    /// Saves the answer to a question, unless the question is gone. It's part of the command
    /// that asked: undo can't take back only the answer, and redo brings both back.
    pub fn answer(&mut self, id: u64, answer: String) {
        if self.annotation(id).is_none_or(|a| a.question.is_none()) {
            return;
        }
        let steps = self.undo.iter_mut().chain(&mut self.redo);
        let mut all: Vec<_> = self.work.annotations.iter_mut().collect();
        for step in steps {
            // The document changes on the other side too, so its old version may not be reused.
            self.last_version += 1;
            step.version = self.last_version;
            all.extend(step.change.before.iter_mut().chain(&mut step.change.after));
        }
        for annotation in all.into_iter().filter(|a| a.id == id) {
            if let Some(question) = &mut annotation.question {
                question.answer = Some(answer.clone());
            }
        }
        self.last_version += 1;
        self.version = self.last_version;
    }

    /// Applies a command, unless it changes nothing.
    fn apply(&mut self, change: Change) {
        if change.before == change.after {
            return;
        }
        replace(&mut self.work, &change.before, &change.after);
        self.typing = None;
        self.redo.clear();
        self.undo.push(Step {
            change,
            version: self.version,
        });
        self.last_version += 1;
        self.version = self.last_version;
    }

    /// Takes back the latest command; false if there's none.
    pub fn undo(&mut self) -> bool {
        let Some(mut step) = self.undo.pop() else {
            return false;
        };
        self.typing = None;
        replace(&mut self.work, &step.change.after, &step.change.before);
        std::mem::swap(&mut self.version, &mut step.version);
        self.redo.push(step);
        true
    }

    /// Applies the latest undone command again; false if there's none.
    pub fn redo(&mut self) -> bool {
        let Some(mut step) = self.redo.pop() else {
            return false;
        };
        self.typing = None;
        replace(&mut self.work, &step.change.before, &step.change.after);
        std::mem::swap(&mut self.version, &mut step.version);
        self.undo.push(step);
        true
    }
}

/// Puts `new` where `old` is, keeping the annotations in the order of their ids.
fn replace(work: &mut Work, old: &Option<Annotation>, new: &Option<Annotation>) {
    let annotations = &mut work.annotations;
    if let Some(old) = old {
        annotations.retain(|a| a.id != old.id);
    }
    if let Some(new) = new {
        let at = annotations.partition_point(|a| a.id < new.id);
        annotations.insert(at, new.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::{Anchor, Color, Length, Mark, Question};

    fn mark() -> Annotation {
        let at = |offset| Anchor {
            block: "S1.p1".into(),
            offset,
        };
        Annotation {
            id: 0,
            from: at(2),
            to: at(9),
            mark: Mark::Highlight,
            color: Color::Yellow,
            note: None,
            question: None,
        }
    }

    fn question() -> Annotation {
        let question = Some(Question {
            text: "Why?".into(),
            length: Length::Short,
            answer: None,
        });
        Annotation { question, ..mark() }
    }

    #[test]
    fn an_answer_belongs_to_the_command_that_asked() {
        let mut doc = ProjectDoc::new(Work::default());
        let id = doc.add(question());
        let asked = doc.version();
        doc.edit(id, |a| a.color = Color::Blue);
        assert!(!doc.is_saved(asked));
        doc.saved(asked);
        assert!(doc.is_saved(asked) && doc.is_dirty());
        doc.add(mark());
        doc.undo();
        doc.answer(id, "Because".into());
        let answer = |doc: &ProjectDoc| doc.annotation(id)?.question.clone()?.answer;
        let because = Some("Because".to_string());
        assert_eq!(answer(&doc), because);

        doc.undo();
        assert_eq!(answer(&doc), because, "undoing a later edit keeps it");
        assert!(doc.is_dirty(), "it was saved without the answer");
        assert!(doc.undo() && doc.annotations().is_empty() && !doc.undo());
        // The question is gone, so another answer doesn't bring it back.
        doc.answer(id, "Late".into());
        assert!(doc.annotations().is_empty());
        doc.redo();
        assert_eq!(answer(&doc), because);
        assert!(doc.redo() && doc.redo(), "nothing was cleared");
        while doc.undo() {}
        assert_ne!(doc.add(question()), id, "an id isn't used again");
    }

    #[test]
    fn commands_can_be_undone_and_redone() {
        let mut doc = ProjectDoc::new(Work::default());
        let first = doc.add(mark());
        let second = doc.add(mark());
        doc.edit(first, |a| a.note = Some("why".into()));
        doc.delete(first);
        let end = doc.work().clone();
        assert_eq!(end.annotations.len(), 1);

        assert!(doc.undo());
        assert_eq!(doc.annotations()[0].note.as_deref(), Some("why"));
        assert_eq!(doc.annotations()[1].id, second, "back in its old place");
        while doc.undo() {}
        assert!(doc.annotations().is_empty());
        while doc.redo() {}
        assert_eq!(doc.work(), &end);
    }

    #[test]
    fn typing_a_note_is_one_command() {
        let mut doc = ProjectDoc::new(Work::default());
        let id = doc.add(mark());
        let note = |doc: &ProjectDoc| doc.annotations()[0].note.clone();
        for text in ["w", "wh", "why"] {
            doc.type_note(id, Some(text.into()));
            assert_eq!(note(&doc).as_deref(), Some(text));
            assert!(doc.is_dirty());
            doc.saved(doc.version());
        }
        doc.note_done();
        doc.type_note(id, Some("why?".into()));
        doc.undo();
        assert_eq!(note(&doc).as_deref(), Some("why"));
        doc.undo();
        assert_eq!(note(&doc), None);
        assert_eq!(doc.annotations().len(), 1);
    }

    #[test]
    fn undoing_to_the_save_is_clean_and_a_new_edit_after_that_is_dirty() {
        let mut doc = ProjectDoc::new(Work::default());
        doc.add(mark());
        doc.add(mark());
        doc.saved(doc.version());
        doc.add(mark());
        assert!(doc.is_dirty());
        doc.undo();
        assert!(!doc.is_dirty());
        // As many commands as at the save, but not the same ones.
        doc.undo();
        doc.add(mark());
        assert!(doc.is_dirty());
    }

    #[test]
    fn an_edit_made_during_a_save_stays_dirty() {
        let mut doc = ProjectDoc::new(Work::default());
        doc.add(mark());
        let written = doc.version();
        doc.add(mark());
        doc.saved(written);
        assert!(doc.is_dirty());
        doc.undo();
        assert!(!doc.is_dirty());
    }
}

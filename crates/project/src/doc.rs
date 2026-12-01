//! The user's work in memory, changed only through undoable commands.

use std::collections::HashSet;

use document::Annotation;

use crate::{Arrow, Item, Object, Work};

/// One undoable command: only the things it changes, before and after it. What's only in
/// `after` was added, what's only in `before` was deleted, and undo swaps the two.
#[derive(Debug)]
struct Change {
    before: Work,
    after: Work,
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
    /// What is being typed in, if typing was the latest command.
    typing: Option<Object>,
}

impl ProjectDoc {
    /// `work` as it was read from disk.
    pub fn new(mut work: Work) -> Self {
        let annotations = work.annotations.iter().map(|a| a.id);
        let items = work.items.iter().map(|i| i.id);
        let ids = annotations.chain(items);
        let ids = ids.chain(work.arrows.iter().map(|a| a.id));
        // Only a damaged file has ids this high. The new ones can't run out or reach them.
        let mut last_id = ids.filter(|id| *id < u64::MAX / 2).max().unwrap_or(0);
        let last = &mut last_id;
        sort(&mut work.annotations, last, |a| a.id, |a, id| a.id = id);
        sort(&mut work.items, last, |i| i.id, |i, id| i.id = id);
        sort(&mut work.arrows, last, |a| a.id, |a, id| a.id = id);
        Self {
            work,
            last_id,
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
        annotation.id = self.new_id();
        let id = annotation.id;
        self.apply(Work::default(), one_annotation(annotation));
        id
    }

    pub fn delete(&mut self, id: u64) {
        if let Some(annotation) = self.annotation(id).cloned() {
            self.apply(one_annotation(annotation), Work::default());
        }
    }

    pub fn edit(&mut self, id: u64, edit: impl FnOnce(&mut Annotation)) {
        if let Some(before) = self.annotation(id).cloned() {
            let mut after = before.clone();
            edit(&mut after);
            self.apply(one_annotation(before), one_annotation(after));
        }
    }

    /// The text blocks, sticky notes and images, oldest first.
    pub fn items(&self) -> &[Item] {
        &self.work.items
    }

    pub fn item(&self, id: u64) -> Option<&Item> {
        let at = self.work.items.binary_search_by_key(&id, |i| i.id).ok()?;
        self.work.items.get(at)
    }

    /// The arrows, oldest first.
    pub fn arrows(&self) -> &[Arrow] {
        &self.work.arrows
    }

    pub fn arrow(&self, id: u64) -> Option<&Arrow> {
        let at = self.work.arrows.binary_search_by_key(&id, |a| a.id).ok()?;
        self.work.arrows.get(at)
    }

    /// Adds an item, giving it its id, which is returned. Like every other change on the canvas,
    /// it's ignored if one of its numbers can't be a place or a size.
    pub fn add_item(&mut self, mut item: Item) -> u64 {
        item.id = self.new_id();
        let id = item.id;
        self.apply(Work::default(), one_item(item));
        id
    }

    /// Changes, moves or resizes an item. Arrows bound to it follow it without changing.
    pub fn edit_item(&mut self, id: u64, edit: impl FnOnce(&mut Item)) {
        if let Some(before) = self.item(id).cloned() {
            let mut after = before.clone();
            edit(&mut after);
            self.apply(one_item(before), one_item(after));
        }
    }

    /// Changes an item with each key typed, like [`type_note`](Self::type_note). Its size can
    /// change with its text.
    pub fn type_item(&mut self, id: u64, edit: impl FnOnce(&mut Item)) {
        self.type_in(Object::Item(id), |doc| doc.edit_item(id, edit));
    }

    /// Deletes an item. The arrow ends bound to it become free, where they are now.
    pub fn delete_item(&mut self, id: u64) {
        let Some(item) = self.item(id).cloned() else {
            return;
        };
        let (mut before, mut after) = (Work::default(), Work::default());
        for arrow in self.arrows() {
            let mut freed = arrow.clone();
            freed.from.free_from(&item);
            freed.to.free_from(&item);
            if freed != *arrow {
                before.arrows.push(arrow.clone());
                after.arrows.push(freed);
            }
        }
        before.items.push(item);
        self.apply(before, after);
    }

    /// Adds an arrow, giving it its id, which is returned.
    pub fn add_arrow(&mut self, mut arrow: Arrow) -> u64 {
        arrow.id = self.new_id();
        let id = arrow.id;
        self.apply(Work::default(), one_arrow(arrow));
        id
    }

    /// Changes an arrow's ends, shape or label.
    pub fn edit_arrow(&mut self, id: u64, edit: impl FnOnce(&mut Arrow)) {
        if let Some(before) = self.arrow(id).cloned() {
            let mut after = before.clone();
            edit(&mut after);
            self.apply(one_arrow(before), one_arrow(after));
        }
    }

    /// Changes an arrow with each key typed in its label, like [`type_note`](Self::type_note).
    pub fn type_arrow(&mut self, id: u64, edit: impl FnOnce(&mut Arrow)) {
        self.type_in(Object::Arrow(id), |doc| doc.edit_arrow(id, edit));
    }

    pub fn delete_arrow(&mut self, id: u64) {
        if let Some(arrow) = self.arrow(id).cloned() {
            self.apply(one_arrow(arrow), Work::default());
        }
    }

    fn new_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// Changes a note with each key typed, so it can be saved at any time. Until
    /// [`note_done`](Self::note_done) or another command, it's all one command.
    pub fn type_note(&mut self, id: u64, note: Option<String>) {
        self.type_in(Object::Annotation(id), |doc| {
            doc.edit(id, |a| a.note = note)
        });
    }

    fn type_in(&mut self, object: Object, edit: impl FnOnce(&mut Self)) {
        let (same, steps) = (self.typing == Some(object), self.undo.len());
        edit(self);
        if same
            && self.undo.len() > steps
            && let (Some(last), Some(first)) = (self.undo.pop(), self.undo.last_mut())
        {
            first.change.after = last.change.after;
        }
        self.typing = (self.undo.len() > steps || same).then_some(object);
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
            let Change { before, after } = &mut step.change;
            all.extend(before.annotations.iter_mut().chain(&mut after.annotations));
        }
        for annotation in all.into_iter().filter(|a| a.id == id) {
            if let Some(question) = &mut annotation.question {
                question.answer = Some(answer.clone());
            }
        }
        self.last_version += 1;
        self.version = self.last_version;
    }

    /// Applies a command, unless it changes nothing or couldn't be read again after a save.
    fn apply(&mut self, before: Work, after: Work) {
        let valid = after.items.iter().all(|item| item.bounds.is_valid())
            && after.arrows.iter().all(Arrow::is_valid);
        if before == after || !valid {
            return;
        }
        replace(&mut self.work, &before, &after);
        self.typing = None;
        self.redo.clear();
        self.undo.push(Step {
            change: Change { before, after },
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

/// Sorts things by their ids. If a damaged file uses one twice, the first keeps it, and the
/// others get new ones.
fn sort<T>(all: &mut [T], last_id: &mut u64, id: impl Fn(&T) -> u64, set_id: impl Fn(&mut T, u64)) {
    let mut used = HashSet::new();
    for one in all.iter_mut() {
        if !used.insert(id(one)) {
            *last_id += 1;
            set_id(one, *last_id);
        }
    }
    all.sort_by_key(id);
}

fn one_annotation(annotation: Annotation) -> Work {
    Work {
        annotations: vec![annotation],
        ..Work::default()
    }
}

fn one_item(item: Item) -> Work {
    Work {
        items: vec![item],
        ..Work::default()
    }
}

fn one_arrow(arrow: Arrow) -> Work {
    Work {
        arrows: vec![arrow],
        ..Work::default()
    }
}

/// Puts everything in `new` where everything in `old` is.
fn replace(work: &mut Work, old: &Work, new: &Work) {
    let annotations = (&old.annotations, &new.annotations);
    replace_in(&mut work.annotations, annotations, |a| a.id);
    replace_in(&mut work.items, (&old.items, &new.items), |i| i.id);
    replace_in(&mut work.arrows, (&old.arrows, &new.arrows), |a| a.id);
}

/// Keeps the things in the order of their ids.
fn replace_in<T: Clone>(all: &mut Vec<T>, (old, new): (&Vec<T>, &Vec<T>), id: impl Fn(&T) -> u64) {
    all.retain(|one| !old.iter().any(|old| id(old) == id(one)));
    for new in new {
        let at = all.partition_point(|one| id(one) < id(new));
        all.insert(at, new.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Content, End, Point, Rect, Shape, Side, Target};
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

    fn sticky() -> Item {
        let bounds = Rect {
            x: 700.,
            y: 100.,
            width: 200.,
            height: 80.,
        };
        Item {
            id: 0,
            bounds,
            content: Content::Sticky(String::new()),
        }
    }

    /// From an item's left side to a passage.
    fn arrow(item: u64) -> Arrow {
        let side = Side::Left;
        Arrow {
            id: 0,
            from: End::Bound(Target::Side { item, side }),
            to: End::Bound(Target::Text {
                from: mark().from,
                to: mark().to,
            }),
            shape: Shape::Straight,
            label: None,
        }
    }

    #[test]
    fn deleting_an_item_frees_its_arrows_and_one_undo_restores_both() {
        let mut doc = ProjectDoc::new(Work::default());
        let (note, other) = (doc.add_item(sticky()), doc.add_item(sticky()));
        let bound = doc.add_arrow(arrow(note));
        let unrelated = doc.add_arrow(arrow(other));
        doc.edit_item(note, |item| item.bounds.x = 900.);
        let before = doc.work().clone();

        doc.delete_item(note);
        assert_eq!(doc.item(note), None);
        let freed = doc.arrow(bound).unwrap();
        assert_eq!(freed.from, End::Free(Point { x: 900., y: 140. }));
        assert_eq!(freed.to, arrow(note).to, "the passage is still there");
        assert_eq!(doc.arrow(unrelated), before.arrows.get(1));
        let after = doc.work().clone();

        assert!(doc.undo());
        assert_eq!(doc.work(), &before);
        assert!(doc.redo());
        assert_eq!(doc.work(), &after);
        doc.edit_arrow(bound, |arrow| arrow.shape = Shape::Elbow);
        doc.delete_arrow(bound);
        assert_eq!(doc.arrow(bound), None);
        assert!(doc.undo() && doc.undo());
        assert_eq!(doc.work(), &after);
    }

    #[test]
    fn typing_in_an_item_is_one_command_and_impossible_places_are_ignored() {
        let mut doc = ProjectDoc::new(Work::default());
        let id = doc.add_item(sticky());
        for (text, height) in [("w", 80.), ("why", 100.)] {
            doc.type_item(id, |item| {
                item.content = Content::Sticky(text.into());
                item.bounds.height = height;
            });
        }
        assert_eq!(doc.items()[0].bounds.height, 100.);
        doc.undo();
        assert_eq!(doc.items(), [Item { id, ..sticky() }]);

        let version = doc.version();
        doc.edit_item(id, |item| item.bounds.x = f32::NAN);
        doc.edit_item(id, |item| item.bounds.width = -1.);
        let y = f32::INFINITY;
        doc.add_arrow(Arrow {
            to: End::Free(Point { x: 0., y }),
            ..arrow(id)
        });
        assert_eq!(doc.version(), version);
    }

    #[test]
    fn a_damaged_files_ids_are_made_unique() {
        let ids = [3, 1, 3, u64::MAX];
        let annotations = ids.map(|id| Annotation { id, ..mark() }).to_vec();
        let mut doc = ProjectDoc::new(Work {
            annotations,
            ..Work::default()
        });
        let ids = |doc: &ProjectDoc| doc.annotations().iter().map(|a| a.id).collect::<Vec<_>>();
        assert_eq!(ids(&doc), [1, 3, 4, u64::MAX]);
        assert_eq!(doc.add(mark()), 5);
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

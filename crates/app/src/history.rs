//! Back navigation between opened papers, like a browser's back button.

use arxiv::ArxivId;

/// Papers are recorded by versioned ID, so going back opens them from disk.
#[derive(Debug, Default)]
pub struct History {
    previous: Vec<ArxivId>,
    current: Option<ArxivId>,
}

impl History {
    /// A paper is now on screen.
    pub fn opened(&mut self, id: ArxivId) {
        if let Some(previous) = self.current.replace(id.clone())
            && previous != id
        {
            self.previous.push(previous);
        }
    }

    /// Where Back leads: the paper on screen before this one, or `None` for the start screen.
    /// While `showing_paper` is false (an error or a load in progress), Back returns to the paper
    /// that was on screen.
    pub fn back(&mut self, showing_paper: bool) -> Option<ArxivId> {
        let target = if showing_paper {
            self.previous.pop()
        } else {
            self.current.clone().or_else(|| self.previous.pop())
        };
        // Reopening the target must not record the page we're leaving as "previous".
        self.current = None;
        target
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arxiv::parse_id;

    fn id(s: &str) -> ArxivId {
        parse_id(s).unwrap()
    }

    #[test]
    fn back_walks_to_earlier_papers_then_the_start_screen() {
        let mut h = History::default();
        h.opened(id("1706.03762v7"));
        h.opened(id("2402.08954v1"));
        assert_eq!(h.back(true), Some(id("1706.03762v7")));
        h.opened(id("1706.03762v7"));
        assert_eq!(
            h.back(true),
            None,
            "first paper: back goes to the start screen"
        );
    }

    #[test]
    fn reopening_the_same_paper_adds_no_step() {
        let mut h = History::default();
        h.opened(id("2402.08954v1"));
        h.opened(id("2402.08954v1"));
        assert_eq!(h.back(true), None);
    }

    #[test]
    fn back_from_an_error_returns_to_the_paper_on_screen() {
        let mut h = History::default();
        h.opened(id("1706.03762v7"));
        h.opened(id("2402.08954v1"));
        // A bad link failed while 2402.08954v1 was on screen.
        assert_eq!(h.back(false), Some(id("2402.08954v1")));
        h.opened(id("2402.08954v1"));
        assert_eq!(h.back(true), Some(id("1706.03762v7")));
    }
}

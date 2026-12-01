//! What a project's card says.

use project::Info;

pub struct Card {
    pub id: String,
    pub name: String,
    /// The lines below the name.
    pub lines: Vec<String>,
    /// `table.loadError`: the project can't be opened.
    pub broken: bool,
}

impl Card {
    /// `now` is in ms since 1970. `info` is `None` if the project can't be read.
    pub fn new(id: &str, info: Option<&Info>, now: u64) -> Self {
        let Some(info) = info else {
            return Self {
                id: id.into(),
                name: "Can't open this project".into(),
                lines: vec![id.into()],
                broken: true,
            };
        };
        let mut lines = Vec::new();
        if info.title != info.name {
            lines.push(info.title.clone());
        }
        lines.push(info.arxiv_id.clone());
        let size = info.size.map_or("—".into(), size_text);
        lines.push(format!("{} · {size}", ago(info.last_opened, now)));
        Self {
            id: id.into(),
            name: info.name.clone(),
            lines,
            broken: false,
        }
    }

    /// The whole card, for screen readers.
    pub fn label(&self) -> String {
        format!("{}, {}", self.name, self.lines.join(", "))
    }
}

/// A size in decimal units, as in Finder.
fn size_text(bytes: u64) -> String {
    let size = bytes as f64;
    match bytes {
        0..1_000 => format!("{bytes} bytes"),
        1_000..999_500 => format!("{:.0} KB", size / 1e3),
        999_500..999_950_000 => format!("{:.1} MB", size / 1e6),
        _ => format!("{:.2} GB", size / 1e9),
    }
}

/// How long ago `then` was. Both times are in ms.
fn ago(then: u64, now: u64) -> String {
    let minutes = now.saturating_sub(then) / 60_000;
    let units = [
        ("year", 365 * 24 * 60),
        ("month", 30 * 24 * 60),
        ("day", 24 * 60),
        ("hour", 60),
        ("minute", 1),
    ];
    match units.iter().find(|(_, length)| minutes >= *length) {
        None => "Just now".into(),
        Some((unit, length)) => {
            let count = minutes / length;
            let plural = if count == 1 { "" } else { "s" };
            format!("{count} {unit}{plural} ago")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_dates_read_like_finder() {
        let sizes = [512, 840_000, 999_999, 2_400_000, 1_250_000_000].map(size_text);
        assert_eq!(
            sizes,
            ["512 bytes", "840 KB", "1.0 MB", "2.4 MB", "1.25 GB"]
        );
        let day = 24 * 60 * 60_000;
        let dates = [0, 60_000, 2 * day, 40 * day, 800 * day].map(|past| ago(0, past));
        assert_eq!(
            dates,
            [
                "Just now",
                "1 minute ago",
                "2 days ago",
                "1 month ago",
                "2 years ago"
            ]
        );
    }

    #[test]
    fn a_card_shows_the_title_only_if_it_is_not_the_name() {
        let mut info = Info {
            name: "Attention".into(),
            description: String::new(),
            title: "Attention".into(),
            arxiv_id: "1706.03762v7".into(),
            last_opened: 0,
            size: None,
            claude_started: false,
        };
        let lines = |info: &Info| Card::new("id", Some(info), 0).lines;
        assert_eq!(lines(&info), ["1706.03762v7", "Just now · —"]);
        info.name = "Mine".into();
        assert_eq!(lines(&info)[0], "Attention");
        assert!(Card::new("id", None, 0).broken);
    }
}

//! arXiv identifiers, parsed from any link or ID form a user may paste.

use std::fmt;

/// A validated arXiv identifier. Only built by [`parse_id`] or [`ArxivId::with_version`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArxivId {
    id: String,
    version: Option<u32>,
}

impl ArxivId {
    /// The identifier without version, e.g. `2402.08954` or `math/0601001`.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The explicit version, or `None` for "latest".
    pub fn version(&self) -> Option<u32> {
        self.version
    }

    /// The same paper pinned to `version` (e.g. once the latest version is known).
    pub fn with_version(&self, version: u32) -> Self {
        Self {
            id: self.id.clone(),
            version: Some(version),
        }
    }
}

impl fmt::Display for ArxivId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.version {
            Some(v) => write!(f, "{}v{v}", self.id),
            None => f.write_str(&self.id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    #[error("Nothing to open. Paste an arXiv link or ID.")]
    Empty,
    #[error("\u{201c}{0}\u{201d} is not an arXiv link or ID.")]
    Invalid(String),
}

/// Parses an arXiv link (`/abs/`, `/pdf/`, `/html/`) or a bare new- or old-style ID.
pub fn parse_id(input: &str) -> Result<ArxivId, IdError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(IdError::Empty);
    }
    let invalid = || IdError::Invalid(input.to_string());

    let raw = match url_path(input) {
        Some(path) => path,
        None if input.contains("://") => return Err(invalid()),
        None => input,
    };
    let raw = raw.trim_end_matches('/');
    let raw = raw.strip_suffix(".pdf").unwrap_or(raw);

    let (id, version) = split_version(raw).ok_or_else(invalid)?;
    if !is_new_style(id) && !is_old_style(id) {
        return Err(invalid());
    }
    Ok(ArxivId {
        id: id.to_string(),
        version,
    })
}

/// The ID part of an `arxiv.org/{abs,pdf,html}/…` URL.
fn url_path(input: &str) -> Option<&str> {
    let rest = input
        .strip_prefix("https://")
        .or_else(|| input.strip_prefix("http://"))?;
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let path = rest.strip_prefix("arxiv.org/")?;
    let path = path.split(['?', '#']).next().unwrap_or(path);
    ["abs/", "pdf/", "html/"]
        .iter()
        .find_map(|prefix| path.strip_prefix(prefix))
}

/// Splits a trailing `vN`. Returns `None` for an invalid version such as `v0`.
fn split_version(raw: &str) -> Option<(&str, Option<u32>)> {
    match raw.rsplit_once('v') {
        Some((id, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
            let v: u32 = n.parse().ok()?;
            (v >= 1).then_some((id, Some(v)))
        }
        _ => Some((raw, None)),
    }
}

fn all_digits(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit())
}

fn valid_month(yymm: &str) -> bool {
    matches!(yymm[2..4].parse::<u8>(), Ok(1..=12))
}

/// `YYMM.NNNN` (2007–2014) or `YYMM.NNNNN` (2015+).
fn is_new_style(id: &str) -> bool {
    let Some((yymm, num)) = id.split_once('.') else {
        return false;
    };
    all_digits(yymm, 4) && valid_month(yymm) && (all_digits(num, 4) || all_digits(num, 5))
}

/// `archive[.SC]/YYMMNNN`, e.g. `math/0601001`, `math.GT/0309136`, `hep-th/9901001`.
fn is_old_style(id: &str) -> bool {
    let Some((archive, num)) = id.split_once('/') else {
        return false;
    };
    let (name, class) = archive.split_once('.').unwrap_or((archive, "AA"));
    let name_ok = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
    let class_ok = class.len() == 2 && class.bytes().all(|b| b.is_ascii_uppercase());
    name_ok && class_ok && all_digits(num, 7) && valid_month(&num[..4])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(input: &str) -> (String, Option<u32>) {
        let id = parse_id(input).unwrap_or_else(|e| panic!("{input}: {e}"));
        (id.id().to_string(), id.version())
    }

    fn new(v: Option<u32>) -> (String, Option<u32>) {
        ("2402.08954".to_string(), v)
    }

    #[test]
    fn spec_forms() {
        assert_eq!(ok("https://arxiv.org/abs/2402.08954"), new(None));
        assert_eq!(ok("https://arxiv.org/abs/2402.08954v1"), new(Some(1)));
        assert_eq!(ok("https://arxiv.org/pdf/2402.08954"), new(None));
        assert_eq!(ok("https://arxiv.org/html/2402.08954v1"), new(Some(1)));
        assert_eq!(ok("2402.08954"), new(None));
        assert_eq!(ok("math/0601001"), ("math/0601001".into(), None));
    }

    #[test]
    fn url_variants() {
        assert_eq!(ok("  https://arxiv.org/abs/2402.08954\n"), new(None));
        assert_eq!(ok("http://www.arxiv.org/abs/2402.08954v3"), new(Some(3)));
        assert_eq!(ok("https://arxiv.org/pdf/2402.08954v2.pdf"), new(Some(2)));
        assert_eq!(ok("https://arxiv.org/html/2402.08954v1/"), new(Some(1)));
        assert_eq!(ok("https://arxiv.org/abs/2402.08954?context=cs"), new(None));
        assert_eq!(
            ok("https://arxiv.org/abs/math/0601001v2"),
            ("math/0601001".into(), Some(2))
        );
    }

    #[test]
    fn id_variants() {
        assert_eq!(ok("0704.0001"), ("0704.0001".into(), None));
        assert_eq!(ok("2402.08954v12"), new(Some(12)));
        assert_eq!(ok("math.GT/0309136"), ("math.GT/0309136".into(), None));
        assert_eq!(ok("hep-th/9901001v1"), ("hep-th/9901001".into(), Some(1)));
        // An archive name containing "v" is not mistaken for a version.
        assert_eq!(ok("solv-int/9901001"), ("solv-int/9901001".into(), None));
    }

    #[test]
    fn invalid_inputs() {
        assert_eq!(parse_id("   "), Err(IdError::Empty));
        for bad in [
            "foo",
            "2402.895",
            "2402.089541",
            "2413.08954",
            "2402.08954v0",
            "2402.08954v",
            "Math/0601001",
            "math/060100",
            "https://example.com/abs/2402.08954",
            "https://arxiv.org/list/cs.LG/recent",
            "ftp://arxiv.org/abs/2402.08954",
        ] {
            assert_eq!(parse_id(bad), Err(IdError::Invalid(bad.into())), "{bad}");
        }
    }

    #[test]
    fn display_and_with_version() {
        let id = parse_id("2402.08954").unwrap();
        assert_eq!(id.to_string(), "2402.08954");
        assert_eq!(id.with_version(2).to_string(), "2402.08954v2");
    }
}

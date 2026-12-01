//! Rendered formulas, cached: each LaTeX formula is laid out once per look (display or inline,
//! size, colour) and kept in the cache as `math/<hash>.svg`, so a reopened paper draws at once.

use math::{Rendered, Style};
use store::Store;

/// Cached render, or a fresh one (then cached, if `keep`). `None` when the formula can't be
/// rendered; the app then shows its LaTeX as text.
pub async fn render(store: &Store, latex: &str, style: &Style, keep: bool) -> Option<Rendered> {
    let key = cache_key(latex, style);
    if let Ok(Some(bytes)) = store.cache().get(&key).await
        && let Some(rendered) = decode(&bytes)
    {
        return Some(rendered);
    }
    let rendered = math::render(latex, style).ok()?;
    if keep {
        // A formula the cache can't keep is simply rendered again next time.
        let _ = store.cache().put(&key, &encode(&rendered)).await;
    }
    Some(rendered)
}

/// Bump when the renderer's output changes, so pictures cached by an older version are redrawn.
const RENDER_VERSION: &[u8] = b"3";

/// FNV-1a: stable across builds and platforms (std's hasher isn't), so cache keys stay valid.
fn cache_key(latex: &str, style: &Style) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let parts = [
        RENDER_VERSION,
        latex.as_bytes(),
        &[u8::from(style.display)],
        &style.size.to_bits().to_le_bytes(),
        &style.color.to_le_bytes(),
    ];
    for byte in parts.into_iter().flatten() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("math/{hash:016x}.svg")
}

/// `width height baseline` on the first line, then the SVG.
fn encode(r: &Rendered) -> Vec<u8> {
    format!("{} {} {}\n{}", r.width, r.height, r.baseline, r.svg).into_bytes()
}

fn decode(bytes: &[u8]) -> Option<Rendered> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (header, svg) = text.split_once('\n')?;
    let mut numbers = header.split(' ').map(|n| n.parse::<f32>().ok());
    Some(Rendered {
        width: numbers.next()??,
        height: numbers.next()??,
        baseline: numbers.next()??,
        svg: svg.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokio_bridge::block_on;

    const STYLE: Style = Style {
        display: true,
        size: 15.,
        color: 0x1d1d1f,
    };

    #[test]
    fn keys_are_stable_and_depend_on_the_look() {
        // A fixed value (computed independently): a change here would orphan every cached formula.
        assert_eq!(cache_key("x", &STYLE), "math/bc492698f6150f83.svg");
        assert_ne!(cache_key("x", &STYLE), cache_key("y", &STYLE));
        let dark = Style {
            color: 0xf2f2f7,
            ..STYLE
        };
        assert_ne!(cache_key("x", &STYLE), cache_key("x", &dark));
        let inline = Style {
            display: false,
            ..STYLE
        };
        assert_ne!(cache_key("x", &STYLE), cache_key("x", &inline));
    }

    #[test]
    fn rendered_formulas_come_back_from_the_cache() {
        let dir = std::env::temp_dir().join(format!("arxiv-formulas-{}", std::process::id()));
        let store = Store::at(&dir);
        let has = || block_on(store.cache().has(&cache_key(r"\frac{a}{b}", &STYLE)));
        let first = block_on(render(&store, r"\frac{a}{b}", &STYLE, false)).unwrap();
        assert!(!has());
        block_on(render(&store, r"\frac{a}{b}", &STYLE, true));
        assert!(has());
        let again = block_on(render(&store, r"\frac{a}{b}", &STYLE, true)).unwrap();
        assert_eq!(first, again);
        assert!(block_on(render(&store, r"\notacommand", &STYLE, true)).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn encoding_round_trips() {
        let r = Rendered {
            svg: "<svg>\n</svg>".into(),
            width: 12.5,
            height: 8.,
            baseline: 6.25,
        };
        assert_eq!(decode(&encode(&r)), Some(r));
        assert_eq!(decode(b"garbage"), None);
    }
}

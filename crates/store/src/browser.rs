//! The browser's `localStorage` (wasm builds): each path is a key, e.g. `cache/2402.08954v1.md`.

use std::{io, path::Path};

fn storage() -> io::Result<web_sys::Storage> {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .ok_or_else(|| io::Error::other("this browser doesn't allow storing data for the page"))
}

fn key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn exists(path: &Path) -> bool {
    storage().is_ok_and(|s| matches!(s.get_item(&key(path)), Ok(Some(_))))
}

pub fn read(path: &Path) -> io::Result<String> {
    storage()?
        .get_item(&key(path))
        .ok()
        .flatten()
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// `setItem` replaces a value in one step, so writes are atomic here too.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // shortcut: localStorage holds a few MB per site, so only the papers' .md files are kept;
    // raw HTML and figures (loaded straight from arXiv) are skipped. Move to IndexedDB to keep all.
    if path.extension().is_none_or(|ext| ext != "md") {
        return Ok(());
    }
    let text = std::str::from_utf8(bytes).map_err(io::Error::other)?;
    storage()?
        .set_item(&key(path), text)
        .map_err(|_| io::Error::other("the browser's storage for this page is full"))
}

//! The cache: raw bytes by key, the same keys on every target.
//!
//! Natively each entry is a file under `<root>/v1/`; in the browser it's a record in the IndexedDB
//! database named `<root>`, under `v1/<key>`. The `v1` layout version lets a future format change
//! start fresh instead of misreading old entries.

#[cfg_attr(not(target_family = "wasm"), path = "disk.rs")]
#[cfg_attr(target_family = "wasm", path = "browser.rs")]
mod backend;

use std::path::{Path, PathBuf};

use crate::StoreError;

const LAYOUT: &str = "v1";

pub struct Cache {
    root: PathBuf,
}

impl Cache {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Native only: the file that holds `key`.
    #[cfg(not(target_family = "wasm"))]
    pub fn file(&self, key: &str) -> PathBuf {
        self.root.join(LAYOUT).join(key)
    }

    pub async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let (base, key) = self.entry(key);
        backend::get(&base, &key)
            .await
            .map_err(|source| StoreError::Cache { key, source })
    }

    pub async fn has(&self, key: &str) -> bool {
        let (base, key) = self.entry(key);
        backend::has(&base, &key).await
    }

    pub async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StoreError> {
        let (base, key) = self.entry(key);
        backend::put(&base, &key, bytes)
            .await
            .map_err(|source| StoreError::Cache { key, source })
    }

    /// Where `key` lives: natively in the layout folder; in the browser the database keeps the
    /// root name and the layout goes into the key.
    fn entry(&self, key: &str) -> (PathBuf, String) {
        if cfg!(target_family = "wasm") {
            (self.root.clone(), format!("{LAYOUT}/{key}"))
        } else {
            (self.root.join(LAYOUT), key.to_string())
        }
    }
}

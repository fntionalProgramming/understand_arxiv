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
pub(crate) use backend::Stamp;

const LAYOUT: &str = "v1";

#[derive(Clone)]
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
        self.put_stamped(key, bytes).await.map(drop)
    }

    /// Like [`put`](Self::put), with what [`stamp`](Self::stamp) returns until the next change.
    pub(crate) async fn put_stamped(&self, key: &str, bytes: &[u8]) -> Result<Stamp, StoreError> {
        let (base, key) = self.entry(key);
        backend::put(&base, &key, bytes)
            .await
            .map_err(|source| StoreError::Cache { key, source })
    }

    /// Something that differs once anyone has changed the entry.
    pub(crate) async fn stamp(&self, key: &str) -> Result<Stamp, StoreError> {
        let (base, key) = self.entry(key);
        backend::stamp(&base, &key)
            .await
            .map_err(|source| StoreError::Cache { key, source })
    }

    /// Every key under `prefix`, which ends in `/`.
    pub(crate) async fn keys(&self, prefix: &str) -> Result<Vec<String>, StoreError> {
        let (base, key) = self.entry(prefix);
        let keys = backend::keys(&base, &key)
            .await
            .map_err(|source| StoreError::Cache {
                key: key.clone(),
                source,
            })?;
        // `key` is `prefix`, with the layout before it in the browser.
        let layout = key.len() - prefix.len();
        Ok(keys.iter().map(|k| k[layout..].to_string()).collect())
    }

    /// The size in bytes of everything under `prefix`, which ends in `/`.
    pub(crate) async fn size(&self, prefix: &str) -> Result<u64, StoreError> {
        let mut total = 0;
        for key in self.keys(prefix).await? {
            let (base, key) = self.entry(&key);
            total += backend::size(&base, &key)
                .await
                .map_err(|source| StoreError::Cache { key, source })?;
        }
        Ok(total)
    }

    /// Copies one entry.
    pub(crate) async fn copy(&self, from: &str, to: &str) -> Result<(), StoreError> {
        match self.get(from).await? {
            Some(bytes) => self.put(to, &bytes).await,
            None => Err(StoreError::Cache {
                key: from.into(),
                source: std::io::ErrorKind::NotFound.into(),
            }),
        }
    }

    /// Removes everything under `prefix`, which ends in `/`.
    pub(crate) async fn remove_all(&self, prefix: &str) -> Result<(), StoreError> {
        let (base, key) = self.entry(prefix);
        backend::remove_all(&base, &key)
            .await
            .map_err(|source| StoreError::Cache { key, source })
    }

    /// Where `key` is on the Mac.
    pub(crate) fn path(&self, key: &str) -> PathBuf {
        self.root.join(LAYOUT).join(key)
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

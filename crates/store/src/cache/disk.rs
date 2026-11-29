//! Native backend: one file per entry under the cache folder.

use std::{fs, io, io::Write as _, path::Path};

pub async fn get(root: &Path, key: &str) -> io::Result<Option<Vec<u8>>> {
    match fs::read(root.join(key)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub async fn has(root: &Path, key: &str) -> bool {
    root.join(key).is_file()
}

/// Write to `<path>.tmp`, flush to disk, then rename: a crash leaves the old entry or the new
/// one, never half of one.
pub async fn put(root: &Path, key: &str, bytes: &[u8]) -> io::Result<()> {
    let path = root.join(key);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let mut file = fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, &path)
}

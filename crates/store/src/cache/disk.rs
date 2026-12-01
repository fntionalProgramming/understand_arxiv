//! Native backend: one file per entry under the cache folder.

use std::{fs, io, io::Write as _, path::Path, time::SystemTime};

/// When the file was last changed.
pub type Stamp = SystemTime;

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

pub async fn stamp(root: &Path, key: &str) -> io::Result<Stamp> {
    fs::metadata(root.join(key))?.modified()
}

pub async fn size(root: &Path, key: &str) -> io::Result<u64> {
    Ok(fs::metadata(root.join(key))?.len())
}

/// Every key under `prefix`, which ends in `/`.
pub async fn keys(root: &Path, prefix: &str) -> io::Result<Vec<String>> {
    let mut keys = Vec::new();
    let mut folders = vec![prefix.to_string()];
    while let Some(folder) = folders.pop() {
        let entries = match fs::read_dir(root.join(&folder)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let key = format!("{folder}{}", entry.file_name().to_string_lossy());
            if entry.file_type()?.is_dir() {
                folders.push(key + "/");
            } else {
                keys.push(key);
            }
        }
    }
    Ok(keys)
}

/// Removes everything under `prefix`, which ends in `/`.
pub async fn remove_all(root: &Path, prefix: &str) -> io::Result<()> {
    fs::remove_dir_all(root.join(prefix))
}

/// Write to `<path>.tmp`, flush to disk, then rename: a crash leaves the old entry or the new
/// one, never half of one.
pub async fn put(root: &Path, key: &str, bytes: &[u8]) -> io::Result<Stamp> {
    let path = root.join(key);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    // Always a new file: opening one that's there could follow a link out of the folder.
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = fs::File::create_new(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    // Renaming keeps it, and after the rename another program could already have changed it.
    let stamp = file.metadata()?.modified()?;
    fs::rename(&tmp, &path)?;
    Ok(stamp)
}

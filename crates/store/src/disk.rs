//! Files on disk (native builds).

use std::{fs, io, io::Write as _, path::Path};

pub fn exists(path: &Path) -> bool {
    path.is_file()
}

pub fn read(path: &Path) -> io::Result<String> {
    fs::read_to_string(path)
}

/// Write to `<path>.tmp`, flush to disk, then rename: a crash leaves the old file or the new one,
/// never half of one.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let mut file = fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

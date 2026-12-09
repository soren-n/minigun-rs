//! Atomic file writes shared by stored-format modules.
//!
//! Writes go through a caller-supplied sibling temporary path and then replace
//! the target by rename, cleaning up the temporary file on any failure.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Failure stage of [`write`], so callers can preserve their own diagnostic
/// phrasing.
pub(crate) enum WriteError {
    CreateDir { dir: PathBuf, source: io::Error },
    Write(io::Error),
    Rename(io::Error),
}

/// Write `contents` to `temp_path` and atomically replace `path`.
///
/// Creates missing parent directories (skipping empty parent paths such as
/// bare relative filenames) and removes `temp_path` if writing or renaming
/// fails.
pub(crate) fn write(
    path: &Path,
    temp_path: &Path,
    contents: &[u8],
) -> Result<(), WriteError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| WriteError::CreateDir {
            dir: parent.to_path_buf(),
            source,
        })?;
    }
    if let Err(source) = fs::write(temp_path, contents) {
        let _ = fs::remove_file(temp_path);
        return Err(WriteError::Write(source));
    }
    if let Err(source) = fs::rename(temp_path, path) {
        #[cfg(windows)]
        {
            let _ = fs::remove_file(path);
            if fs::rename(temp_path, path).is_ok() {
                return Ok(());
            }
        }
        let _ = fs::remove_file(temp_path);
        return Err(WriteError::Rename(source));
    }
    Ok(())
}

//! The Trash of the Mac, from which things can be put back.

use std::io;
use std::path::Path;

#[cfg(all(target_os = "macos", not(test)))]
pub fn put(path: &Path) -> io::Result<()> {
    use objc2_foundation::{NSFileManager, NSURL};

    let url = NSURL::from_file_path(path)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a full path"))?;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| io::Error::other(e.localizedDescription().to_string()))
}

/// Tests leave the person's Trash alone.
#[cfg(any(not(target_os = "macos"), test))]
pub fn put(path: &Path) -> io::Result<()> {
    std::fs::remove_dir_all(path)
}

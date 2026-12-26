//! The files with the whole output of a command whose shown output was cut.
//!
//! A command's text says where its file is, and so may a text that the command
//! printed itself. So whoever opens such a file asks here: only a file that this
//! process made is one, and only while it is still that file.

use std::collections::HashMap;
use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// What tells a file from another one that was put in its place.
type Identity = Option<(u64, u64)>;

static MADE: LazyLock<Mutex<HashMap<PathBuf, Identity>>> = LazyLock::new(Mutex::default);

#[cfg(unix)]
fn identity(of: &std::fs::Metadata) -> Identity {
    use std::os::unix::fs::MetadataExt;
    Some((of.dev(), of.ino()))
}

#[cfg(not(unix))]
fn identity(_: &std::fs::Metadata) -> Identity {
    None
}

/// Say that `path` was made for the output of a command, right after it was.
pub fn remember(path: &Path) {
    let identity = std::fs::symlink_metadata(path)
        .ok()
        .and_then(|of| identity(&of));
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    made.insert(path.to_owned(), identity);
}

/// Whether `path` was made for the output of a command.
pub fn is_one(path: &Path) -> bool {
    let made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    made.contains_key(path)
}

/// The file's text, or its first and last halves of `most` bytes with a word on
/// what is left out; and whether it was cut.
pub fn read(path: &Path, most: usize) -> Result<(String, bool)> {
    let made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    let known = made.get(path).copied();
    drop(made);
    let other = || Error::new(ErrorKind::NotFound, "it is not the output of a command");
    let known = known.ok_or_else(other)?;
    if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(other());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        // A pipe in its place must not hold this up.
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    let of = file.metadata()?;
    if !of.is_file() || identity(&of) != known {
        return Err(other());
    }
    let size = usize::try_from(of.len()).unwrap_or(usize::MAX);
    if size <= most {
        let mut whole = Vec::with_capacity(size);
        file.take(most as u64).read_to_end(&mut whole)?;
        return Ok((String::from_utf8_lossy(&whole).into_owned(), false));
    }
    let half = most / 2;
    let mut start = vec![0; half];
    file.read_exact(&mut start)?;
    file.seek(SeekFrom::Start((size - half) as u64))?;
    let mut end = Vec::with_capacity(half);
    file.take(half as u64).read_to_end(&mut end)?;
    let text = format!(
        "{}\n\n…{} bytes omitted…\n\n{}",
        String::from_utf8_lossy(&start),
        size - 2 * half,
        String::from_utf8_lossy(&end)
    );
    Ok((text, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_file_that_was_made_for_an_output_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let (own, other) = (dir.path().join("own.log"), dir.path().join("other"));
        std::fs::write(&own, "0123456789").unwrap();
        std::fs::write(&other, "private").unwrap();
        assert!(read(&own, 100).is_err());
        remember(&own);
        assert_eq!(read(&own, 100).unwrap(), ("0123456789".into(), false));
        let (text, cut) = read(&own, 4).unwrap();
        assert!(
            cut && text.starts_with("01\n") && text.ends_with("\n89"),
            "{text}"
        );
        assert!(text.contains("6 bytes omitted"), "{text}");
        assert!(read(&other, 100).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_put_in_its_place_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other");
        std::fs::write(&other, "private").unwrap();
        for by in ["symlink", "hard link", "folder"] {
            let folder = dir.path().join(by);
            std::fs::create_dir(&folder).unwrap();
            let own = folder.join("own.log");
            std::fs::write(&own, "mine").unwrap();
            remember(&own);
            match by {
                "symlink" => {
                    std::fs::remove_file(&own).unwrap();
                    std::os::unix::fs::symlink(&other, &own).unwrap();
                }
                "hard link" => {
                    std::fs::rename(&own, folder.join("gone")).unwrap();
                    std::fs::hard_link(&other, &own).unwrap();
                }
                _ => {
                    std::fs::rename(&folder, dir.path().join("moved")).unwrap();
                    let fake = dir.path().join("fake");
                    std::fs::create_dir(&fake).unwrap();
                    std::fs::hard_link(&other, fake.join("own.log")).unwrap();
                    std::os::unix::fs::symlink(&fake, &folder).unwrap();
                }
            }
            assert!(read(&own, 100).is_err(), "{by}");
        }
    }
}

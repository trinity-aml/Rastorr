//! Pieces on disk: `<TorrentsSavePath>/<hash>/<piece>`, as the Go server keeps them.

use crate::config::InfoHash;
use bytes::Bytes;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Ends the name of a piece that is being written.
const UNFINISHED: &str = ".tmp";

/// The directories in use, with the number of the [`PieceDir`]. A torrent that ends must not delete the
/// pieces of the same one that was started again, so directories are opened and deleted one at a time.
static IN_USE: Mutex<BTreeMap<PathBuf, usize>> = Mutex::new(BTreeMap::new());
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn in_use() -> MutexGuard<'static, BTreeMap<PathBuf, usize>> {
    IN_USE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The directory with the pieces of one torrent.
pub struct PieceDir {
    path: PathBuf,
    number: usize,
}

impl PieceDir {
    /// Creates the directory if needed. Returns the pieces in it with their sizes.
    pub fn open(base: &Path, hash: InfoHash) -> io::Result<(Self, Vec<(u32, u64)>)> {
        let path = base.join(hash.to_string());
        let mut in_use = in_use();
        fs::create_dir_all(&path)?;
        let mut pieces = Vec::new();
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.strip_suffix(UNFINISHED).is_some_and(|name| name.parse::<u32>().is_ok()) {
                // left by a crash
                let _ = fs::remove_file(entry.path());
            } else if let (Ok(piece), Ok(meta)) = (name.parse(), entry.metadata())
                && meta.is_file()
            {
                pieces.push((piece, meta.len()));
            }
        }
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        in_use.insert(path.clone(), number);
        Ok((Self { path, number }, pieces))
    }

    /// From now on the directory may be deleted.
    pub fn release(&self) {
        let mut in_use = in_use();
        if in_use.get(&self.path) == Some(&self.number) {
            in_use.remove(&self.path);
        }
    }

    fn file(&self, piece: u32) -> PathBuf {
        self.path.join(piece.to_string())
    }

    /// Writes a piece. Its file appears only when it is complete.
    pub fn save(&self, piece: u32, data: &[u8]) -> io::Result<()> {
        let unfinished = self.path.join(format!("{piece}{UNFINISHED}"));
        let result = fs::write(&unfinished, data).and_then(|()| fs::rename(&unfinished, self.file(piece)));
        if result.is_err() {
            let _ = fs::remove_file(&unfinished);
        }
        result
    }

    pub fn load(&self, piece: u32) -> io::Result<Vec<u8>> {
        fs::read(self.file(piece))
    }

    /// Reads a part of a piece.
    pub fn read(&self, piece: u32, range: Range<u64>) -> io::Result<Bytes> {
        let mut file = File::open(self.file(piece))?;
        file.seek(SeekFrom::Start(range.start))?;
        let mut data = vec![0; (range.end - range.start) as usize];
        file.read_exact(&mut data)?;
        Ok(data.into())
    }

    pub fn delete(&self, piece: u32) {
        if let Err(err) = fs::remove_file(self.file(piece))
            && err.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!("Cannot delete {}: {err}", self.file(piece).display());
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PieceDir {
    fn drop(&mut self) {
        self.release();
    }
}

/// Deletes the pieces of a torrent that does not run. Files that are not pieces stay, and so does
/// their directory.
pub fn remove(base: &Path, hash: InfoHash) {
    let path = base.join(hash.to_string());
    let in_use = in_use();
    if in_use.contains_key(&path) {
        return;
    }
    let Ok(entries) = fs::read_dir(&path) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_piece = name.to_str().is_some_and(|name| name.strip_suffix(UNFINISHED).unwrap_or(name).parse::<u32>().is_ok());
        if is_piece && let Err(err) = fs::remove_file(entry.path()) {
            tracing::warn!("Cannot delete {}: {err}", entry.path().display());
        }
    }
    if let Err(err) = fs::remove_dir(&path) {
        tracing::warn!("Cannot delete {}: {err}", path.display());
    }
}

/// The torrents that have a directory with pieces.
pub fn torrents(base: &Path) -> Vec<InfoHash> {
    let entries = fs::read_dir(base).into_iter().flatten().flatten();
    entries.filter(|entry| entry.path().is_dir()).filter_map(|entry| entry.file_name().to_str()?.parse().ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_are_found_again_and_foreign_files_stay() {
        let base = tempfile::tempdir().unwrap();
        let hash = InfoHash([7; 20]);
        let (dir, pieces) = PieceDir::open(base.path(), hash).unwrap();
        assert!(pieces.is_empty());
        dir.save(3, b"hello").unwrap();
        fs::write(dir.path().join("4.tmp"), "half").unwrap();
        assert_eq!(dir.read(3, 1..3).unwrap(), &b"el"[..]);
        assert!(dir.read(3, 1..9).is_err() && dir.read(4, 0..1).is_err());
        dir.delete(9);
        fs::write(dir.path().join("notes.txt"), "mine").unwrap();
        fs::create_dir(base.path().join("other")).unwrap();

        let (dir, pieces) = PieceDir::open(base.path(), hash).unwrap();
        assert_eq!(pieces, [(3, 5)]);
        assert!(!dir.path().join("4.tmp").exists());
        assert_eq!(torrents(base.path()), [hash]);
        remove(base.path(), hash);
        assert!(dir.path().join("3").exists(), "it is in use");
        let path = dir.path().to_owned();
        drop(dir);
        remove(base.path(), hash);
        assert!(!path.join("3").exists() && path.join("notes.txt").exists());
        fs::remove_file(path.join("notes.txt")).unwrap();
        remove(base.path(), hash);
        assert!(!path.exists());
    }
}

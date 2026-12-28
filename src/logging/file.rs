//! A log file that does not grow without end.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long to go on with a full file that could not be moved, for example in a read-only folder.
const RETRY: Duration = Duration::from_secs(60);

/// How much of the logs is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Bytes
    pub size: u64,
    /// How many older files are kept as `<name>.1`, `<name>.2` and so on
    pub keep: u8,
}

impl Default for Limits {
    fn default() -> Self {
        Self { size: 50 << 20, keep: 3 }
    }
}

pub struct LogFile {
    path: PathBuf,
    limits: Limits,
    /// Whether stdout and stderr go into it as well
    takes_std_streams: bool,
    current: Mutex<Current>,
}

struct Current {
    file: File,
    failed: Option<Instant>,
}

impl LogFile {
    pub fn open(path: &Path, limits: Limits, takes_std_streams: bool) -> io::Result<Self> {
        let file = append_to(path)?;
        // if it is a link, the file it leads to is the one to move
        let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        let log = Self { path, limits, takes_std_streams, current: Mutex::new(Current { file, failed: None }) };
        log.take_std_streams(&log.current.lock().unwrap_or_else(PoisonError::into_inner).file);
        Ok(log)
    }

    /// Writes whole lines with one call, so they stay whole if others write to the file too.
    pub fn write(&self, lines: &[u8]) {
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        // asked every time, as others may write to the file or empty it; devices and pipes have no size
        let is_full = current.file.metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0 && meta.len() + lines.len() as u64 > self.limits.size);
        if is_full && current.failed.is_none_or(|time| time.elapsed() > RETRY) {
            current.failed = match self.start_anew() {
                Ok(file) => {
                    self.take_std_streams(&file);
                    current.file = file;
                    None
                }
                Err(err) => {
                    let _ = writeln!(current.file, "The log is full, but cannot be moved: {err}");
                    Some(Instant::now())
                }
            };
        }
        let _ = current.file.write_all(lines);
    }

    fn start_anew(&self) -> io::Result<File> {
        let older = |number: u8| {
            let mut name = self.path.clone().into_os_string();
            name.push(format!(".{number}"));
            PathBuf::from(name)
        };
        let unless_missing = |result: io::Result<()>| result.or_else(|err| if err.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(err) });
        match self.limits.keep {
            0 => unless_missing(std::fs::remove_file(&self.path))?,
            keep => {
                // the last one is replaced
                for number in (1..keep).rev() {
                    unless_missing(std::fs::rename(older(number), older(number + 1)))?;
                }
                unless_missing(std::fs::rename(&self.path, older(1)))?;
            }
        }
        append_to(&self.path)
    }

    fn take_std_streams(&self, file: &File) {
        if self.takes_std_streams
            && let Err(err) = redirect_std_streams(file)
        {
            eprintln!("Error redirect stdout/stderr: {err}");
        }
    }
}

fn append_to(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

/// Sends stdout and stderr to the log as well, so panics and messages of native libraries are
/// not lost.
#[cfg(unix)]
fn redirect_std_streams(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    for target in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // SAFETY: both descriptors are open, and dup2 leaves `file` usable
        if unsafe { libc::dup2(file.as_raw_fd(), target) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn redirect_std_streams(_: &File) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_moves_aside_and_the_oldest_goes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        // full since the last start
        std::fs::write(&path, "0".repeat(20)).unwrap();
        let log = LogFile::open(&path, Limits { size: 10, keep: 2 }, false).unwrap();
        let files = || {
            let text = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap_or_default();
            [text("server.log"), text("server.log.1"), text("server.log.2"), text("server.log.3")]
        };
        log.write(b"one\n");
        assert_eq!(files(), ["one\n", &"0".repeat(20), "", ""]);
        log.write(b"two\n");
        log.write(b"three\n");
        assert_eq!(files(), ["three\n", "one\ntwo\n", &"0".repeat(20), ""]);
        // longer than the limit: it is written nevertheless
        log.write(b"a very long line\n");
        log.write(b"end\n");
        assert_eq!(files(), ["end\n", "a very long line\n", "three\n", ""]);
        // emptied by somebody else
        std::fs::write(&path, "").unwrap();
        log.write(b"12345678\n");
        assert_eq!(files()[..2], ["12345678\n", "a very long line\n"]);
    }

    #[test]
    fn nothing_is_kept_if_so_wished() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let log = LogFile::open(&path, Limits { size: 10, keep: 0 }, false).unwrap();
        log.write(b"12345678\n");
        log.write(b"next\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "next\n");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn logging_goes_on_if_the_file_cannot_be_moved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        // a folder with something in it cannot be replaced by a file
        std::fs::create_dir_all(dir.path().join("server.log.1/x")).unwrap();
        let log = LogFile::open(&path, Limits { size: 10, keep: 1 }, false).unwrap();
        ["12345678\n", "next\n", "last\n"].iter().for_each(|line| log.write(line.as_bytes()));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("12345678\nThe log is full, but cannot be moved: ") && text.ends_with("\nnext\nlast\n"), "{text}");
        assert_eq!(text.lines().count(), 4);

        // the target of a link is moved, the link stays
        let (target, link) = (dir.path().join("target.log"), dir.path().join("link.log"));
        std::fs::write(&target, "old, more than the limit\n").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        LogFile::open(&link, Limits { size: 10, keep: 1 }, false).unwrap().write(b"new\n");
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "new\n");
        assert!(link.is_symlink() && dir.path().join("target.log.1").is_file());
    }
}

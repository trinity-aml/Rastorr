//! Torrents as files of this computer. Needs `/dev/fuse` and `fusermount3`; without them nothing
//! is tested.
//!
//! The server runs in a process of its own: one that waits for its own files could not even be
//! killed.
#![cfg(all(feature = "fuse", target_os = "linux"))]

mod common;

use common::{TestServer, request};
use sha1::{Digest, Sha1};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::net::SocketAddr;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PIECE: usize = 1 << 16;
const DIR: &str = "TORRSERVER_TEST_DIR";

/// Serves the folder in `TORRSERVER_TEST_DIR` until its input ends.
#[test]
#[ignore = "started by the other test"]
fn server() {
    let Ok(dir) = std::env::var(DIR) else { return };
    let server = TestServer::start(Path::new(&dir), &["--fusepath", &format!("{dir}/mount")]);
    fs::write(format!("{dir}/address.new"), server.http().to_string()).unwrap();
    fs::rename(format!("{dir}/address.new"), format!("{dir}/address")).unwrap();
    std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
    server.stop();
}

fn start_server(dir: &Path) -> (Child, SocketAddr) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "server", "--ignored", "--nocapture"]).env(DIR, dir).stdin(Stdio::piped());
    let mut server = command.spawn().unwrap();
    let address = dir.join("address");
    wait_for("the server does not start", || address.exists() || server.try_wait().unwrap().is_some());
    (server, fs::read_to_string(address).expect("the server has failed").parse().unwrap())
}

/// A torrent of files in a folder, and its hash.
fn torrent(name: &str, files: &[(&str, &[u8])]) -> (Vec<u8>, String) {
    let data: Vec<u8> = files.iter().flat_map(|(_, data)| data.iter().copied()).collect();
    let hashes: Vec<u8> = data.chunks(PIECE).flat_map(Sha1::digest).collect();
    let mut info = b"d5:filesl".to_vec();
    for (path, data) in files {
        let parts: String = path.split('/').map(|part| format!("{}:{part}", part.len())).collect();
        info.extend(format!("d6:lengthi{}e4:pathl{parts}ee", data.len()).into_bytes());
    }
    info.extend(format!("e4:name{}:{name}12:piece lengthi{PIECE}e6:pieces{}:", name.len(), hashes.len()).into_bytes());
    info.extend(hashes);
    info.push(b'e');
    let hash = hex::encode(Sha1::digest(&info));
    ([b"d4:info", &info[..], b"e"].concat(), hash)
}

fn add(server: SocketAddr, torrent: &[u8], title: &str, category: &str) {
    let mut form = Vec::new();
    for (name, value) in [("save", "1"), ("title", title), ("category", category)] {
        form.extend(format!("--X\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").into_bytes());
    }
    form.extend(b"--X\r\nContent-Disposition: form-data; name=\"f\"; filename=\"f\"\r\n\r\n");
    form.extend(torrent);
    form.extend(b"\r\n--X--\r\n");
    let answer = request(server, "POST", "/torrent/upload", &[("Content-Type", "multipart/form-data; boundary=X")], &form);
    assert_eq!(answer.status, 200);
}

fn names(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(path).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(15), "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn is_mounted(path: &Path) -> bool {
    fs::read_to_string("/proc/self/mounts").unwrap().lines().any(|line| line.split(' ').nth(1) == path.to_str())
}

#[test]
fn torrents_are_files() {
    let can_mount = Path::new("/dev/fuse").exists() && Command::new("fusermount3").arg("-V").stdout(Stdio::null()).status().is_ok();
    if !can_mount {
        eprintln!("not tested: FUSE is not available");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mount = dir.path().join("mount");
    let film: Vec<u8> = (0u32..).flat_map(|i| Sha1::digest(i.to_be_bytes())).take(20 * PIECE + 1234).collect();
    let (show, hash) = torrent("Show", &[("one.mkv", &film), ("more/two.srt", b"subtitles")]);
    let (lost, _) = torrent("Lost", &[("lost.mkv", &film[1..])]);
    let cache = dir.path().join("cache");
    let sets = format!(r#"{{"BitTorr":{{"CacheSize":67108864,"UseDisk":true,"TorrentsSavePath":{cache:?},"RetrackersMode":0}}}}"#);
    fs::write(dir.path().join("settings.json"), sets).unwrap();
    let (mut server, address) = start_server(dir.path());
    // when it starts, it removes what belongs to no torrent
    fs::create_dir_all(cache.join(&hash)).unwrap();
    let all = [&film[..], b"subtitles"].concat();
    for (i, piece) in all.chunks(PIECE).enumerate() {
        fs::write(cache.join(&hash).join(i.to_string()), piece).unwrap();
    }
    add(address, &show, "The Show / 1", "tv");
    add(address, &lost, "Lost", "");

    // a list is remembered for a second, and the desktop may have asked for one before the second torrent
    wait_for("the folders are missing", || names(&mount) == ["other", "tv"]);
    assert_eq!(names(&mount.join("tv")), ["The Show _ 1"]);
    let folder = mount.join("tv/The Show _ 1");
    assert_eq!(names(&folder), ["more", "one.mkv"]);
    assert_eq!(fs::read(folder.join("more/two.srt")).unwrap(), b"subtitles");
    assert_eq!(fs::metadata(mount.join("tv/nope")).unwrap_err().kind(), ErrorKind::NotFound);

    let path = folder.join("one.mkv");
    let meta = fs::metadata(&path).unwrap();
    assert_eq!((meta.len(), meta.mode() & 0o777, meta.is_file()), (film.len() as u64, 0o444, true));
    assert_eq!(fs::metadata(&folder).unwrap().mode() & 0o777, 0o555);
    assert_eq!(OpenOptions::new().write(true).open(&path).unwrap_err().kind(), ErrorKind::ReadOnlyFilesystem);
    assert_eq!(Command::new(&path).spawn().unwrap_err().kind(), ErrorKind::PermissionDenied);
    assert_eq!(fs::create_dir(mount.join("new")).unwrap_err().kind(), ErrorKind::ReadOnlyFilesystem);

    assert!(fs::read(&path).unwrap() == film);
    let mut file = File::open(&path).unwrap();
    let mut data = vec![0; 100_000];
    for offset in [700_000, 5, 1_000_000, 100_005] {
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.read_exact(&mut data).unwrap();
        assert!(data == film[offset as usize..][..data.len()], "{offset}");
    }
    // at the end there is less, behind it nothing
    let end = film.len() as u64;
    assert_eq!((file.read_at(&mut data, end - 10).unwrap(), file.read_at(&mut data, end).unwrap()), (10, 0));
    // several at once
    std::thread::scope(|scope| {
        for start in 0..4 {
            let (path, film) = (&path, &film);
            scope.spawn(move || {
                let file = File::open(path).unwrap();
                for offset in (start * 1000..film.len() - 50_000).step_by(150_000) {
                    let mut data = vec![0; 50_000];
                    file.read_exact_at(&mut data, offset as u64).unwrap();
                    assert!(data == film[offset..][..data.len()]);
                }
            });
        }
    });

    // nobody has this one, but the program that waits for it can be ended
    let mut reader = Command::new("cat").arg(mount.join("other/Lost/lost.mkv")).stdout(Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(reader.try_wait().unwrap().is_none());
    reader.kill().unwrap();
    wait_for("cat goes on", || reader.try_wait().unwrap().is_some());

    // a file that is still open does not hold up the server
    let mut reader = Command::new("cat").arg(mount.join("other/Lost/lost.mkv")).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    drop(file);
    drop(server.stdin.take());
    wait_for("the server does not stop", || server.try_wait().unwrap().is_some());
    wait_for("cat gets no error", || reader.try_wait().unwrap().is_some());
    assert!(server.wait().unwrap().success() && !is_mounted(&mount));
}

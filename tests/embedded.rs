//! The server inside another program, as an app on iOS uses it. There is one server for the whole
//! program, so only one test starts it.

mod common;

use common::request;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;
use torrserver::embedded;

fn start(port: u16, dir: &Path) -> Result<(), String> {
    let mut args = embedded::args(port.into(), dir.to_owned());
    args.ips = vec!["127.0.0.1".to_owned()];
    args.offline = true;
    embedded::start(args)
}

/// A web server that keeps its connections open. Gives its address.
fn page() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().map_while(Result::ok) {
            std::thread::spawn(move || {
                while matches!(stream.read(&mut [0; 4096]), Ok(1..)) {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
                }
            });
        }
    });
    address
}

#[test]
fn server_in_another_program_starts_and_stops_again_and_again() {
    let root = tempfile::tempdir().unwrap();
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let other = page();
    assert_eq!(embedded::stop(), Ok(()));

    for name in ["first", "second"] {
        // the folder does not exist yet
        let dir = root.path().join(name).join("data");
        assert!(!embedded::is_running());
        assert_eq!(start(port, &dir), Ok(()));
        assert!(embedded::is_running());
        assert_eq!(start(port, &dir), Err("server is already running".to_owned()));
        assert_eq!(request(address, "GET", "/echo", &[], b"").text(), torrserver::VERSION);
        // connections to others that the last server has left must not disturb this one
        for _ in 0..2 {
            let answer = request(address, "GET", &format!("/msx/proxy?url=http://{other}/"), &[], b"");
            assert_eq!((answer.status, answer.text()), (200, "hello"), "{name}");
        }
        assert_eq!(embedded::stop(), Ok(()));
        assert!(!embedded::is_running());
        assert!(TcpStream::connect(address).is_err(), "the port is still open");
        let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap();
        let log = read("torrserver.log");
        assert_eq!((log.matches("START").count(), log.matches("Server stopped").count()), (1, 1), "{log}");
        assert_eq!(read("web.log").matches("/echo").count(), 1);
    }

    // a client can stop it too
    let dir = root.path().join("first/data");
    assert_eq!(start(port, &dir), Ok(()));
    assert_eq!(request(address, "GET", "/shutdown", &[], b"").status, 200);
    let has_stopped = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        !embedded::is_running()
    });
    assert!(has_stopped);

    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let error = start(taken.local_addr().unwrap().port(), &dir).unwrap_err();
    assert!(error.contains("is already in use"), "{error}");
    assert!(!embedded::is_running());
    std::fs::write(root.path().join("file"), "").unwrap();
    let error = start(port, &root.path().join("file")).unwrap_err();
    assert!(error.starts_with("failed to create data directory"), "{error}");
    assert_eq!(start(port, &dir), Ok(()));
    assert_eq!(embedded::stop(), Ok(()));
}

#[test]
fn options_are_those_of_the_library_of_torrserver() {
    let args = embedded::args(0, "/data".into());
    assert_eq!(args.port.as_deref(), Some("8090"));
    assert!(args.search_wa && args.ips.is_empty() && !args.rdb && !args.http_auth);
    assert_eq!(args.log_path.as_deref(), Some(Path::new("/data/torrserver.log")));
    assert_eq!(embedded::args(9000, "/data".into()).port.as_deref(), Some("9000"));
    assert_eq!(embedded::args(0, "".into()).path, std::env::current_dir().ok());
}

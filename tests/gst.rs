//! Films that GStreamer converts. The tests need it with its usual plugins; without it they do
//! nothing, unless `TS_REQUIRE_GST` is set.
//!
//! The films have 300 pictures in 30 seconds and a key frame every 4 seconds. `film.mkv` has
//! H.264, AAC, AC-3 and subtitles, `film.webm` has VP9 and Vorbis.
#![cfg(feature = "gst")]

mod common;

use common::{Answer, TestServer, request};
use sha1::{Digest, Sha1};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

const PIECE: usize = 1 << 14;
/// Pictures are decoded up to three before they are shown.
const MAX_SHIFT: f64 = 0.35;
const SRT: &[u8] = b"1\n00:00:05,000 --> 00:00:06,000\nFrom a file\n";

struct Cinema {
    server: TestServer,
    dir: tempfile::TempDir,
    hash: String,
    upload: Vec<u8>,
}

/// Starts a server that has a film, with subtitles next to it, in its cache.
fn open(film: &str, config: &str) -> Option<Cinema> {
    open_for(film, config, 60)
}

/// The same with a time after which torrents nobody uses are closed, in seconds
fn open_for(film: &str, config: &str, timeout: u32) -> Option<Cinema> {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let sets = format!(
        r#"{{"BitTorr":{{"CacheSize":67108864,"UseDisk":true,"TorrentsSavePath":{cache:?},"RetrackersMode":0,"EnableDebug":true,"ReaderReadAHead":5,"TorrentDisconnectTimeout":{timeout}}},"gstreamer":{config}}}"#
    );
    std::fs::write(dir.path().join("settings.json"), sets).unwrap();

    let data = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/gst").join(film)).unwrap();
    let files = [(film, data.len()), ("film.ru.srt", SRT.len())];
    let list: String = files.map(|(name, size)| format!("d6:lengthi{size}e4:pathl{}:{name}ee", name.len())).concat();
    let data = [&data, SRT].concat();
    let hashes: Vec<u8> = data.chunks(PIECE).flat_map(Sha1::digest).collect();
    let mut info = format!("d5:filesl{list}e4:name4:Film12:piece lengthi{PIECE}e6:pieces{}:", hashes.len()).into_bytes();
    info.extend(hashes);
    info.push(b'e');
    let hash = hex::encode(Sha1::digest(&info));

    let server = TestServer::start(dir.path(), &[]);
    let echo = server.get("/gst/echo").json();
    if echo["gst_discoverer"]["works"] != true || echo["gstreamer"]["works"] != true {
        assert!(std::env::var_os("TS_REQUIRE_GST").is_none(), "GStreamer does not work: {echo}");
        eprintln!("skipped, GStreamer does not work: {echo}");
        return None;
    }
    std::fs::create_dir_all(cache.join(&hash)).unwrap();
    for (i, piece) in data.chunks(PIECE).enumerate() {
        std::fs::write(cache.join(&hash).join(i.to_string()), piece).unwrap();
    }
    let head = b"--X\r\nContent-Disposition: form-data; name=\"file\"; filename=\"t\"\r\n\r\nd4:info";
    let cinema = Cinema { server, dir, hash, upload: [&head[..], &info, b"e\r\n--X--\r\n"].concat() };
    cinema.add();
    Some(cinema)
}

impl Cinema {
    fn add(&self) {
        let headers = [("Content-Type", "multipart/form-data; boundary=X")];
        assert_eq!(request(self.server.http(), "POST", "/torrent/upload", &headers, &self.upload).status, 200);
    }

    fn drop_torrent(&self) {
        let body = format!(r#"{{"action":"drop","hash":"{}"}}"#, self.hash.to_uppercase());
        assert_eq!(self.server.post("/torrents", &body).status, 200);
    }

    /// Whether the torrent runs
    fn has_torrent(&self) -> bool {
        !self.server.post("/torrents", r#"{"action":"list"}"#).json().as_array().unwrap().is_empty()
    }

    /// Takes away the middle of the film once it is known what is in it, and asks for a segment
    /// that is there.
    fn lose_data(&self) {
        self.ok("/probe?index=1");
        self.drop_torrent();
        (5..9).for_each(|i| std::fs::remove_file(self.dir.path().join("cache").join(&self.hash).join(i.to_string())).unwrap());
        self.add();
        self.ok("/master.m3u8?index=1");
        self.ok("/seg/0.m4s");
    }

    /// Asks for a segment that will not come. This would take 45 seconds.
    fn wait_in_vain(&self) -> TcpStream {
        let mut stream = TcpStream::connect(self.server.http()).unwrap();
        write!(stream, "GET /gst/{}/seg/4.m4s HTTP/1.1\r\nHost: x\r\n\r\n", self.hash).unwrap();
        stream.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        assert!(stream.read(&mut [0]).is_err(), "there is an answer");
        stream
    }

    fn get(&self, path: &str) -> Answer {
        self.server.get(&format!("/gst/{}{path}", self.hash))
    }

    fn ok(&self, path: &str) -> Vec<u8> {
        let answer = self.get(path);
        assert_eq!(answer.status, 200, "{path}: {}", String::from_utf8_lossy(&answer.body));
        assert_eq!(answer.header("Cache-Control"), Some("no-store, no-cache, must-revalidate, max-age=0"), "{path}");
        answer.body
    }

    fn text(&self, path: &str) -> String {
        String::from_utf8(self.ok(path)).unwrap()
    }
}

/// The boxes in a part of an MP4 file: names and contents
fn boxes(mut data: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut result = Vec::new();
    while !data.is_empty() {
        let size = number(data, 0, 4) as usize;
        result.push((&data[4..8], &data[8..size]));
        data = &data[size..];
    }
    result
}

fn number(data: &[u8], at: usize, len: usize) -> u64 {
    data[at..at + len].iter().fold(0, |number, byte| number << 8 | u64::from(*byte))
}

fn find<'a>(data: &'a [u8], path: &[&[u8]]) -> &'a [u8] {
    path.iter().fold(data, |data, name| boxes(data).into_iter().find(|(other, _)| other == name).expect("the box is there").1)
}

/// How many parts of a second the time of the video is measured in
fn timescale(init: &[u8]) -> f64 {
    let header = find(init, &[b"moov", b"trak", b"mdia", b"mdhd"]);
    number(header, if header[0] == 1 { 20 } else { 12 }, 4) as f64
}

/// When the video of a segment starts, and how many pictures and pieces of audio it has
fn contents(segment: &[u8]) -> (u64, u64, u64) {
    let parts = boxes(segment);
    assert_eq!(parts.iter().map(|(name, _)| *name).collect::<Vec<_>>(), [b"moof", b"mdat"]);
    let tracks: Vec<_> = boxes(parts[0].1).into_iter().filter(|(name, _)| name == b"traf").map(|(_, track)| track).collect();
    let samples = |track: &[u8]| -> u64 { boxes(track).iter().filter(|(name, _)| name == b"trun").map(|(_, run)| number(run, 4, 4)).sum() };
    let time = find(tracks[0], &[b"tfdt"]);
    (number(time, 4, if time[0] == 1 { 8 } else { 4 }), samples(tracks[0]), samples(tracks[1]))
}

/// Gets all segments and checks that the whole film is in them.
fn play(cinema: &Cinema, task: &str, init: &[u8]) -> Vec<Vec<u8>> {
    let list = cinema.text(&format!("{task}/video.m3u8"));
    let (scale, mut start, mut pictures) = (timescale(init), 0.0, 0);
    let lines: Vec<&str> = list.lines().collect();
    let segments = lines.windows(2).filter_map(|pair| Some((pair[0].strip_prefix("#EXTINF:")?.trim_end_matches(',').parse::<f64>().unwrap(), pair[1])));
    let segments: Vec<_> = segments.map(|(duration, name)| {
        let segment = cinema.ok(&format!("{task}/{name}"));
        let (time, count, audio) = contents(&segment);
        assert!((time as f64 / scale - start).abs() < MAX_SHIFT, "{name} starts at {} instead of {start}", time as f64 / scale);
        assert!(count > 0 && audio > 0, "{name} has {count} pictures and {audio} pieces of audio");
        start += duration;
        pictures += count;
        segment
    }).collect();
    assert_eq!(pictures, 300);
    assert!((29.9..30.2).contains(&start), "it lasts {start} seconds");
    segments
}

#[test]
fn a_film_from_the_start_to_the_end() {
    let Some(cinema) = open("film.mkv", "{}") else { return };
    let probe = cinema.server.get(&format!("/gst/{}/probe?fileID=1", cinema.hash)).json();
    let kinds: Vec<_> = probe["Tracks"].as_array().unwrap().iter().map(|track| track["PadName"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["video_0", "audio_0", "audio_1", "subtitle_0"]);

    let master = cinema.text("/master.m3u8?index=1");
    let hash = &cinema.hash;
    for part in [
        "RESOLUTION=160x90,FRAME-RATE=10,CODECS=\"avc1.".to_owned(),
        ",mp4a.40.2\"".to_owned(),
        format!("NAME=\"Subtitle 0\",LANGUAGE=\"en\",DEFAULT=NO,AUTOSELECT=YES,FORCED=NO,URI=\"/gst/{hash}/subs/0.m3u8\""),
        format!("NAME=\"film.ru.srt\",LANGUAGE=\"ru\",DEFAULT=NO,AUTOSELECT=YES,FORCED=NO,URI=\"/gst/{hash}/subs/1000.m3u8\""),
        format!("\n/gst/{hash}/video.m3u8?audio=0\n"),
    ] {
        assert!(master.contains(&part), "{part} is not in\n{master}");
    }
    let init = cinema.ok("/init.mp4");
    assert_eq!(boxes(&init).iter().take(2).map(|(name, _)| *name).collect::<Vec<_>>(), [b"ftyp", b"moov"]);
    let segments = play(&cinema, "", &init);
    assert_eq!(segments.len(), 8);
    assert_eq!(cinema.get("/seg/8.m4s").status, 502, "after the end");
    assert_eq!(cinema.get("/seg/x.m4s").status, 400);

    // back, and a part of a segment
    let again: Vec<_> = [2, 2, 3].iter().map(|i| cinema.ok(&format!("/seg/{i}.m4s"))).collect();
    let is_same = |segment: &[u8], other: &[u8]| (contents(segment).0, contents(segment).1) == (contents(other).0, contents(other).1);
    assert!(again[0] == again[1] && is_same(&again[0], &segments[2]) && is_same(&again[2], &segments[3]));
    let segment = &again[2];
    let path = format!("/gst/{hash}/seg/3.m4s");
    let part = request(cinema.server.http(), "GET", &path, &[("Range", "bytes=10-19")], b"");
    assert_eq!((part.status, &part.body[..]), (206, &segment[10..20]));
    assert_eq!(part.header("Content-Range").unwrap(), format!("bytes 10-19/{}", segment.len()));
    let part = request(cinema.server.http(), "GET", &path, &[("Range", "bytes=99999999-")], b"");
    assert_eq!((part.status, part.header("Content-Range").unwrap().to_owned()), (416, format!("bytes */{}", segment.len())));

    // subtitles from the film and from the file, in the segments they are shown in
    assert_eq!(cinema.text("/subs/1000.m3u8").lines().filter(|line| line.starts_with("1000/")).count(), 8);
    let vtt = "WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:";
    assert_eq!(cinema.text("/subs/0/1.vtt"), format!("{vtt}360000\n\n00:00:03.000 --> 00:00:04.000\nSecond line\n\n"));
    assert_eq!(cinema.text("/subs/1000/1.vtt"), format!("{vtt}360000\n\n00:00:01.000 --> 00:00:02.000\nFrom a file\n\n"));
    assert_eq!(cinema.text("/subs/7/1.vtt"), format!("{vtt}360000\n\n"), "there is no such track");
    cinema.server.stop();
}

/// The Go server ends with a segmentation fault here: `mp4mux` of GStreamer 1.24 cannot bear what
/// VP9 looks like. And it takes Vorbis for AAC.
#[test]
fn webm_with_vp9_and_vorbis() {
    let Some(cinema) = open("film.webm", "{}") else { return };
    let master = cinema.text("/master.m3u8?index=2");
    assert!(master.contains("CODECS=\"vp09.00."), "{master}");
    let init = cinema.ok("/init.mp4");
    play(&cinema, "", &init);
    cinema.server.stop();
}

#[test]
fn encoding_with_the_processor() {
    let config = r#"{"TranscodeH264":true,"HardwareAcceleration":false,"X264Ultrafast":true,"SegmentSeconds":5,"VideoBitrate":300}"#;
    let Some(cinema) = open("film.mkv", config) else { return };
    let master = cinema.text("/master.m3u8?index=1&audio=1");
    assert!(master.contains("CODECS=\"avc1.42") && master.contains("BANDWIDTH=695000,"), "{master}");
    let init = cinema.ok("/init.mp4");
    // the film is a little longer than its pictures: that is no segment of its own
    let list = cinema.text("/video.m3u8");
    assert!(list.contains("#EXTINF:5.064,\nseg/5.m4s\n#EXT-X-ENDLIST"), "{list}");
    let count = list.matches("#EXTINF:").count();
    let segments: Vec<_> = (0..count).map(|i| contents(&cinema.ok(&format!("/seg/{i}.m4s")))).collect();
    assert_eq!((count, segments.iter().map(|(_, pictures, _)| pictures).sum::<u64>()), (6, 300));
    let scale = timescale(&init) as u64;
    assert!(segments.iter().enumerate().all(|(i, (time, ..))| *time == i as u64 * 5 * scale), "{segments:?}");
    // key frames of the film are at 12 and 16 seconds, but the encoder can start anywhere
    let (time, pictures, _) = contents(&cinema.ok("/seg/3.m4s"));
    assert_eq!((time, pictures), (15 * scale, 50));
    cinema.server.stop();
}

#[test]
fn viewers_do_not_disturb_each_other() {
    let Some(cinema) = open("film.mkv", r#"{"MaxTasks":2,"Subtitles":false}"#) else { return };
    let hash = &cinema.hash;
    assert!(cinema.text("/master.m3u8?index=1&sid=tv").ends_with(&format!("/gst/{hash}.tv/video.m3u8?audio=0\n")));
    let master = cinema.text("/master.m3u8?index=1&sid=phone&audio=1&seconds=13");
    assert!(master.ends_with(&format!("/gst/{hash}.phone/video.m3u8?audio=1&seconds=13\n")) && !master.contains("SUBTITLES"));
    let list = cinema.text(".phone/video.m3u8?audio=1&seconds=13");
    assert!(list.contains("#EXT-X-MEDIA-SEQUENCE:3\n#EXT-X-MAP:URI=\"init.mp4?audio=1&seconds=12\"\n#EXTINF:4,\nseg/3.m4s\n"), "{list}");

    // both go on where they are
    let scales = [timescale(&cinema.ok(".tv/init.mp4")), timescale(&cinema.ok(".phone/init.mp4"))];
    let start = |task: &str, index: usize| contents(&cinema.ok(&format!("{task}/seg/{index}.m4s"))).0 as f64;
    for i in 0..3 {
        let (tv, phone) = (start(".tv", i) / scales[0], start(".phone", i + 3) / scales[1]);
        let wanted = 4.0 * i as f64;
        assert!((tv - wanted).abs() < MAX_SHIFT && (phone - wanted - 12.0).abs() < MAX_SHIFT, "{i}: {tv} {phone}");
    }

    // a heartbeat with the hash alone counts for all viewers
    for id in ["", ".tv", ".phone"] {
        let answer = cinema.get(&format!("{id}/heartbeat"));
        assert_eq!((answer.status, answer.json()["Hash"].as_str()), (200, Some(hash.as_str())));
    }
    assert_eq!(cinema.get(".radio/heartbeat").status, 404);

    // a third one takes the place of the one that has not asked for the longest time
    cinema.ok(".tv/video.m3u8");
    cinema.ok("/master.m3u8?index=1&sid=tablet");
    let status = |id: &str| cinema.get(&format!("{id}/video.m3u8")).status;
    assert_eq!([status(".tv"), status(".phone"), status(".tablet")], [200, 404, 200]);

    // the torrent stays as long as somebody watches it
    let remove = |id: &str| cinema.server.get(&format!("/gst/remove?hash={hash}{id}"));
    assert_eq!((remove(".tablet").text(), cinema.has_torrent()), (r#"{"success":true}"#, true));
    assert_eq!((remove(".tablet").status, status(".tablet")), (404, 404));
    assert_eq!((remove(".tv").status, cinema.has_torrent()), (200, false));

    // and everything ends with the torrent
    cinema.add();
    cinema.ok("/master.m3u8?index=1&sid=tv");
    cinema.ok("/master.m3u8?index=1");
    cinema.drop_torrent();
    assert_eq!((status(".tv"), status("")), (404, 404));
    cinema.server.stop();
}

#[test]
fn a_closed_player_leaves_nothing_but_the_torrent() {
    let Some(cinema) = open("film.mkv", "{}") else { return };
    let hash = &cinema.hash;
    let close = || cinema.server.get(&format!("/gst/remove?hash={hash}.tv&drop=false")).status;
    let has_task = || cinema.get(".tv/video.m3u8").status == 200;

    // the film is closed while it is still being opened
    cinema.ok("/probe?index=1");
    let mut stream = TcpStream::connect(cinema.server.http()).unwrap();
    write!(stream, "GET /gst/{hash}/master.m3u8?index=1&sid=tv HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(20));
    drop(stream);
    close();
    std::thread::sleep(Duration::from_secs(1));
    assert!(!has_task());

    cinema.ok("/master.m3u8?index=1&sid=tv");
    cinema.ok(".tv/seg/0.m4s");
    assert!(has_task());
    assert_eq!((close(), has_task(), cinema.has_torrent()), (200, false, true));
    cinema.server.stop();
}

#[test]
fn a_closed_player_does_not_disturb_others_who_read_the_file() {
    let config = r#"{"TranscodeH264":true,"HardwareAcceleration":false,"X264Ultrafast":true}"#;
    let Some(cinema) = open("film.mkv", config) else { return };
    cinema.lose_data();
    let mut stream = TcpStream::connect(cinema.server.http()).unwrap();
    let start = 5 * PIECE - 64;
    write!(stream, "GET /play/{}/1 HTTP/1.1\r\nHost: x\r\nRange: bytes={start}-\r\n\r\n", cinema.hash).unwrap();
    stream.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
    // what comes after these bytes is not there yet, so the request stays open
    let mut received = Vec::new();
    let mut read = |stream: &mut TcpStream| {
        let mut part = [0; 1024];
        loop {
            match stream.read(&mut part) {
                Ok(0) => return false,
                Ok(count) => received.extend_from_slice(&part[..count]),
                Err(err) => return matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut),
            }
        }
    };
    assert!(read(&mut stream));
    let remove = || cinema.server.get(&format!("/gst/remove?hash={}", cinema.hash)).status;
    assert_eq!(remove(), 200);
    assert!(read(&mut stream), "the other one was cut off");
    assert!(received.starts_with(b"HTTP/1.1 206") && cinema.has_torrent());
    // nobody is left
    drop(stream);
    cinema.ok("/master.m3u8?index=1");
    assert_eq!(remove(), 200);
    assert!(!cinema.has_torrent());
    cinema.server.stop();
}

#[test]
fn a_viewer_who_does_not_ask_any_more_does_not_hold_the_torrent() {
    let config = r#"{"TranscodeH264":true,"HardwareAcceleration":false,"X264Ultrafast":true}"#;
    let Some(cinema) = open_for("film.mkv", config, 10) else { return };
    // the pipeline waits for data
    cinema.lose_data();
    for _ in 0..3 {
        std::thread::sleep(Duration::from_secs(4));
        assert_eq!(cinema.get("/heartbeat").status, 200);
        assert!(cinema.has_torrent());
    }
    let start = Instant::now();
    while cinema.has_torrent() {
        assert!(start.elapsed() < Duration::from_secs(20), "the torrent stays");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(start.elapsed() > Duration::from_secs(10), "it has taken {:?}", start.elapsed());
    // the viewer comes back
    cinema.add();
    cinema.ok("/seg/0.m4s");
    cinema.server.stop();
}

#[test]
fn playlists_link_to_converted_films() {
    let Some(cinema) = open("film.mkv", r#"{"Proxy":true,"AudioLang":"Russian"}"#) else { return };
    let languages: Vec<String> = cinema.server.get(&format!("/gst/{}/probe?index=1", cinema.hash)).json()["Tracks"].as_array().unwrap().iter()
        .filter(|track| track["Type"] == "audio").map(|track| track["Language"].as_str().unwrap_or_default().to_owned()).collect();
    let russian = languages.iter().position(|language| language.starts_with("ru")).unwrap_or(0);
    let answer = cinema.server.get(&format!("/playlist?hash={}", cinema.hash));
    let list = answer.text();
    let link = list.lines().find(|line| line.contains("/gst/")).unwrap_or_else(|| panic!("{list}"));
    assert!(link.ends_with(&format!("/gst/{}/master.m3u8?index=1", cinema.hash)) && !list.contains("/stream/film.mkv"), "{list}");
    let path = &link[link.find("/gst/").unwrap()..];
    let master = cinema.server.get(path);
    assert_eq!(master.status, 200);
    assert!(master.text().contains(&format!("video.m3u8?audio={russian}")), "{languages:?}\n{}", master.text());
    // the choice of the viewer counts more
    let other = 1 - russian;
    assert!(cinema.text(&format!("/master.m3u8?index=1&audio={other}")).contains(&format!("video.m3u8?audio={other}")));
    cinema.server.stop();
}

#[test]
fn nobody_waits_for_a_viewer_who_has_left() {
    let config = r#"{"TranscodeH264":true,"HardwareAcceleration":false,"X264Ultrafast":true}"#;
    let Some(cinema) = open("film.mkv", config) else { return };
    cinema.lose_data();
    drop(cinema.wait_in_vain());
    let start = Instant::now();
    assert_eq!(cinema.get("/seg/0.m4s").status, 200, "another request can go on");
    let _waiting = cinema.wait_in_vain();
    assert_eq!(cinema.server.get(&format!("/gst/remove?hash={}", cinema.hash)).status, 200);
    assert!(start.elapsed() < Duration::from_secs(8), "it has taken {:?}", start.elapsed());

    // panics if it takes more than 5 seconds
    let cinema = open("film.mkv", config).unwrap();
    cinema.lose_data();
    let _waiting = cinema.wait_in_vain();
    cinema.server.stop();
}

/// A slow torrent may need more than 10 seconds for a place that has not been loaded yet.
#[test]
fn a_jump_waits_for_data() {
    let config = r#"{"TranscodeH264":true,"HardwareAcceleration":false,"X264Ultrafast":true}"#;
    let Some(cinema) = open("film.mkv", config) else { return };
    cinema.lose_data();
    let mut jumping = cinema.wait_in_vain();
    jumping.set_read_timeout(Some(Duration::from_secs(22))).unwrap();
    assert!(jumping.read(&mut [0]).is_err(), "it has been given up");
    let start = Instant::now();
    drop(jumping);
    assert_eq!(cinema.get("/seg/0.m4s").status, 200, "nobody waits for it any more");
    assert!(start.elapsed() < Duration::from_secs(5), "it has taken {:?}", start.elapsed());
}

#[test]
fn films_that_cannot_be_played() {
    let Some(cinema) = open("film.mkv", r#"{"HDRToSDR":true}"#) else { return };
    // the subtitles are not a film, and there is no file with the number 9
    for index in [2, 9] {
        let answer = cinema.get(&format!("/master.m3u8?index={index}"));
        assert_eq!(answer.status, 502);
        assert_eq!(answer.header("Content-Type"), Some("text/plain; charset=utf-8"));
        assert!(!answer.body.is_empty());
        assert_eq!(cinema.get(&format!("/probe?id={index}")).status, 502);
    }
    // settings are used by the next film, and saved
    let answer = cinema.server.post("/gst/settings", r#"{"config":{"SegmentSeconds":9,"TranscodeH264":true,"X264Ultrafast":true}}"#);
    assert_eq!(answer.text(), r#"{"status":"ok"}"#);
    cinema.ok("/master.m3u8?index=1");
    assert!(cinema.text("/video.m3u8").contains("#EXT-X-TARGETDURATION:9\n"));
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(cinema.dir.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!((&saved["gstreamer"]["SegmentSeconds"], &saved["gstreamer"]["VideoBitrate"]), (&9.into(), &10_000.into()));
}

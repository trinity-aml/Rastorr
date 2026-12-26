//! Answers with content that can be read from any position, by the rules of Go's
//! `http.ServeContent`: ranges, validators and conditional requests.

use super::sniff;
use crate::engine::names;
use crate::engine::torrent::TorrentStreamReader;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use chrono::{DateTime, NaiveDateTime, Utc};
use futures_util::Stream;
use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

/// Largest piece of a body passed to the connection at once
const CHUNK: usize = 256 << 10;

/// Content of a known size.
pub trait Source: Send + Unpin + 'static {
    fn size(&self) -> u64;
    fn seek(&mut self, position: u64);
    /// Returns the next bytes, at most `max`; nothing at the end.
    fn poll_next(&mut self, cx: &mut Context<'_>, max: usize) -> Poll<io::Result<Bytes>>;
}

impl Source for TorrentStreamReader {
    fn size(&self) -> u64 {
        self.len()
    }

    fn seek(&mut self, position: u64) {
        self.seek_to(position);
    }

    fn poll_next(&mut self, cx: &mut Context<'_>, max: usize) -> Poll<io::Result<Bytes>> {
        self.poll_chunk(cx, max)
    }
}

/// Content that is already in memory.
pub struct InMemory {
    data: Bytes,
    position: usize,
}

impl InMemory {
    pub fn new(data: impl Into<Bytes>) -> Self {
        Self { data: data.into(), position: 0 }
    }
}

impl Source for InMemory {
    fn size(&self) -> u64 {
        self.data.len() as u64
    }

    fn seek(&mut self, position: u64) {
        self.position = self.data.len().min(usize::try_from(position).unwrap_or(usize::MAX));
    }

    fn poll_next(&mut self, _: &mut Context<'_>, max: usize) -> Poll<io::Result<Bytes>> {
        let end = self.data.len().min(self.position.saturating_add(max));
        let part = self.data.slice(self.position..end);
        self.position = end;
        Poll::Ready(Ok(part))
    }
}

/// What to answer besides the content.
pub struct Meta<'a> {
    /// Its extension tells the type if there is no `Content-Type` in the headers
    pub name: &'a str,
    /// Unix time; 0 if unknown
    pub modified: i64,
    /// Headers of the answer, `ETag` among them
    pub headers: HeaderMap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range {
    start: u64,
    length: u64,
}

impl Range {
    fn header(self, size: u64) -> String {
        format!("bytes {}-{}/{size}", self.start, self.start + self.length - 1)
    }
}

pub async fn serve<S: Source>(method: &Method, request: &HeaderMap, meta: Meta<'_>, mut source: S) -> Response {
    let Meta { name, modified, mut headers } = meta;
    if modified != 0
        && let Some(date) = http_date(modified)
    {
        headers.insert(header::LAST_MODIFIED, date);
    }
    let etag = headers.get(header::ETAG).cloned();
    let etag = etag.as_ref().map(HeaderValue::as_bytes).unwrap_or_default();
    if let Some(status) = unmet_condition(request, etag, modified) {
        if status == StatusCode::NOT_MODIFIED {
            headers.remove(header::CONTENT_TYPE);
            if !etag.is_empty() {
                headers.remove(header::LAST_MODIFIED);
            }
        }
        return (status, headers).into_response();
    }
    if !headers.contains_key(header::CONTENT_TYPE) {
        let kind = match names::mime_type(name) {
            Some(kind) => with_charset(kind),
            None => match guess_type(&mut source).await {
                Ok(kind) => HeaderValue::from_static(kind),
                Err(err) => return failure(headers, StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
            },
        };
        headers.insert(header::CONTENT_TYPE, kind);
    }

    let size = source.size();
    let wanted = request.get(header::RANGE).filter(|_| range_applies(request, etag, modified));
    let ranges = match parse_ranges(wanted.map(HeaderValue::as_bytes).unwrap_or_default(), size) {
        // more than the whole content, or an empty one
        Ok(ranges) if ranges.iter().fold(0_u64, |sum, range| sum.saturating_add(range.length)) > size => Vec::new(),
        Err(RangeError::NoOverlap) if size == 0 => Vec::new(),
        Ok(ranges) => ranges,
        Err(err) => {
            if err == RangeError::NoOverlap {
                headers.insert(header::CONTENT_RANGE, text_header(&format!("bytes */{size}")));
            }
            return failure(headers, StatusCode::RANGE_NOT_SATISFIABLE, &err.to_string());
        }
    };
    let mut body = RangeBody { source, parts: VecDeque::new(), remaining: 0 };
    let status = if ranges.is_empty() { StatusCode::OK } else { StatusCode::PARTIAL_CONTENT };
    match &ranges[..] {
        [] => body.parts.push_back(Part::Content(Range { start: 0, length: size })),
        [range] => {
            headers.insert(header::CONTENT_RANGE, text_header(&range.header(size)));
            body.parts.push_back(Part::Content(*range));
        }
        ranges => {
            let boundary = hex::encode(rand::random::<[u8; 30]>());
            let kind = headers.get(header::CONTENT_TYPE).and_then(|kind| kind.to_str().ok()).unwrap_or_default();
            let mut line = "";
            for range in ranges {
                let head = format!(
                    "{line}--{boundary}\r\nContent-Range: {}\r\nContent-Type: {kind}\r\n\r\n",
                    range.header(size)
                );
                body.parts.extend([Part::Text(head.into()), Part::Content(*range)]);
                line = "\r\n";
            }
            body.parts.push_back(Part::Text(format!("\r\n--{boundary}--\r\n").into()));
            headers.insert(header::CONTENT_TYPE, text_header(&format!("multipart/byteranges; boundary={boundary}")));
        }
    }
    let length: u64 = body.parts.iter().map(Part::length).sum();
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    let body = if *method == Method::HEAD { Body::empty() } else { Body::from_stream(body) };
    (status, headers, body).into_response()
}

/// Like Go's `http.Error` within `ServeContent`.
fn failure(mut headers: HeaderMap, status: StatusCode, message: &str) -> Response {
    for name in [header::ETAG, header::LAST_MODIFIED, header::CACHE_CONTROL, header::CONTENT_ENCODING] {
        headers.remove(name);
    }
    plain_error(headers, status, message)
}

/// Like Go's `http.Error`.
pub fn plain_error(mut headers: HeaderMap, status: StatusCode, message: &str) -> Response {
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    (status, headers, format!("{message}\n")).into_response()
}

/// A header with any text: bytes outside of ASCII are sent as they are, as Go does.
pub fn text_header(text: &str) -> HeaderValue {
    let clean: Vec<u8> = text.bytes().map(|byte| if byte < b' ' || byte == 0x7f { b' ' } else { byte }).collect();
    HeaderValue::from_bytes(&clean).unwrap_or(HeaderValue::from_static(""))
}

pub fn with_charset(kind: &'static str) -> HeaderValue {
    match kind.starts_with("text/") && !kind.contains("charset") {
        true => text_header(&format!("{kind}; charset=utf-8")),
        false => HeaderValue::from_static(kind),
    }
}

/// Guesses the type from the start of the content.
pub async fn guess_type(source: &mut impl Source) -> io::Result<&'static str> {
    let mut start = Vec::new();
    while start.len() < sniff::LENGTH {
        let part = std::future::poll_fn(|cx| source.poll_next(cx, sniff::LENGTH - start.len())).await?;
        if part.is_empty() {
            break;
        }
        start.extend_from_slice(&part);
    }
    source.seek(0);
    Ok(sniff::content_type(&start))
}

// ---- conditions ----

pub fn http_date(time: i64) -> Option<HeaderValue> {
    let date = DateTime::<Utc>::from_timestamp(time, 0)?;
    HeaderValue::try_from(date.format("%a, %d %b %Y %H:%M:%S GMT").to_string()).ok()
}

fn parse_date(value: &HeaderValue) -> Option<i64> {
    let text = value.to_str().ok()?.trim();
    ["%a, %d %b %Y %H:%M:%S GMT", "%A, %d-%b-%y %H:%M:%S GMT", "%a %b %e %H:%M:%S %Y"]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
        .map(|date| date.and_utc().timestamp())
}

/// Whether the client has a page of this time already.
pub fn is_unchanged(request: &HeaderMap, modified: i64) -> bool {
    modified != 0 && request.get(header::IF_MODIFIED_SINCE).and_then(parse_date).is_some_and(|date| modified <= date)
}

/// The status to answer with if the client does not need the content.
fn unmet_condition(request: &HeaderMap, etag: &[u8], modified: i64) -> Option<StatusCode> {
    let given = |name: HeaderName| request.get(name).filter(|value| !value.is_empty());
    let date = |name: HeaderName| given(name).filter(|_| modified != 0).and_then(parse_date);
    let is_changed = match given(header::IF_MATCH) {
        Some(tags) => !lists_tag(tags.as_bytes(), |tag| is_strong(tag) && tag == etag),
        None => date(header::IF_UNMODIFIED_SINCE).is_some_and(|date| modified > date),
    };
    if is_changed {
        return Some(StatusCode::PRECONDITION_FAILED);
    }
    let is_known = match given(header::IF_NONE_MATCH) {
        Some(tags) => {
            let weak = |tag: &[u8]| tag.strip_prefix(b"W/").unwrap_or(tag).to_vec();
            lists_tag(tags.as_bytes(), |tag| weak(tag) == weak(etag))
        }
        None => date(header::IF_MODIFIED_SINCE).is_some_and(|date| modified <= date),
    };
    is_known.then_some(StatusCode::NOT_MODIFIED)
}

fn is_strong(tag: &[u8]) -> bool {
    tag.starts_with(b"\"")
}

/// Looks through a list of tags, or `*`.
fn lists_tag(mut list: &[u8], matches: impl Fn(&[u8]) -> bool) -> bool {
    loop {
        list = list.trim_ascii_start();
        if let Some(rest) = list.strip_prefix(b",") {
            list = rest;
            continue;
        }
        if list.starts_with(b"*") {
            return true;
        }
        let Some((tag, rest)) = split_tag(list) else { return false };
        if matches(tag) {
            return true;
        }
        list = rest;
    }
}

/// Splits `"…"` or `W/"…"` off the start.
fn split_tag(text: &[u8]) -> Option<(&[u8], &[u8])> {
    let start = if text.starts_with(b"W/") { 2 } else { 0 };
    let inside = text.get(start..)?.strip_prefix(b"\"")?;
    let length = inside.iter().position(|byte| *byte == b'"')?;
    let is_valid = |byte: &u8| *byte == 0x21 || (0x23..=0x7e).contains(byte) || *byte >= 0x80;
    inside[..length].iter().all(is_valid).then(|| text.split_at(start + length + 2))
}

/// `If-Range`: a range of content that has changed would not fit to what the client has.
fn range_applies(request: &HeaderMap, etag: &[u8], modified: i64) -> bool {
    let Some(condition) = request.get(header::IF_RANGE).filter(|value| !value.is_empty()) else { return true };
    match split_tag(condition.as_bytes().trim_ascii_start()) {
        Some((tag, _)) => is_strong(tag) && tag == etag,
        None => parse_date(condition) == Some(modified),
    }
}

// ---- ranges ----

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
enum RangeError {
    #[error("invalid range")]
    Invalid,
    #[error("invalid range: failed to overlap")]
    NoOverlap,
}

fn parse_ranges(text: &[u8], size: u64) -> Result<Vec<Range>, RangeError> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let list = std::str::from_utf8(text).ok().and_then(|text| text.strip_prefix("bytes=")).ok_or(RangeError::Invalid)?;
    // Go's `ParseInt` accepts a plus sign, as Rust's `parse` does
    let number = |text: &str| text.parse::<i64>().ok().and_then(|number| u64::try_from(number).ok()).ok_or(RangeError::Invalid);
    let (mut ranges, mut is_beyond) = (Vec::new(), false);
    for range in list.split(',').map(str::trim).filter(|range| !range.is_empty()) {
        let (start, end) = range.split_once('-').ok_or(RangeError::Invalid)?;
        let (start, end) = (start.trim(), end.trim());
        if start.is_empty() {
            let length = number(end)?.min(size);
            ranges.push(Range { start: size - length, length });
            continue;
        }
        let start = number(start)?;
        if start >= size {
            is_beyond = true;
            continue;
        }
        let last = if end.is_empty() { size - 1 } else { number(end)? };
        if last < start {
            return Err(RangeError::Invalid);
        }
        ranges.push(Range { start, length: last.min(size - 1) - start + 1 });
    }
    if is_beyond && ranges.is_empty() { Err(RangeError::NoOverlap) } else { Ok(ranges) }
}

enum Part {
    Text(Bytes),
    Content(Range),
}

impl Part {
    fn length(&self) -> u64 {
        match self {
            Self::Text(text) => text.len() as u64,
            Self::Content(range) => range.length,
        }
    }
}

struct RangeBody<S> {
    source: S,
    parts: VecDeque<Part>,
    /// Bytes left of the part being sent
    remaining: u64,
}

impl<S: Source> Stream for RangeBody<S> {
    type Item = io::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        while this.remaining == 0 {
            match this.parts.pop_front() {
                None => return Poll::Ready(None),
                Some(Part::Text(text)) => return Poll::Ready(Some(Ok(text))),
                Some(Part::Content(range)) => {
                    this.source.seek(range.start);
                    this.remaining = range.length;
                }
            }
        }
        let max = usize::try_from(this.remaining).unwrap_or(usize::MAX).min(CHUNK);
        let data = ready!(this.source.poll_next(cx, max))?;
        if data.is_empty() {
            return Poll::Ready(Some(Err(io::ErrorKind::UnexpectedEof.into())));
        }
        this.remaining = this.remaining.saturating_sub(data.len() as u64);
        Poll::Ready(Some(Ok(data)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODIFIED: i64 = 1_700_000_000;

    async fn get(request: &[(HeaderName, &str)]) -> (u16, HeaderMap, String) {
        let request = request.iter().map(|(name, value)| (name.clone(), HeaderValue::try_from(*value).unwrap())).collect();
        let headers = HeaderMap::from_iter([(header::ETAG, HeaderValue::from_static("\"tag\""))]);
        let meta = Meta { name: "a.mkv", modified: MODIFIED, headers };
        let answer = serve(&Method::GET, &request, meta, InMemory::new("0123456789")).await;
        let (parts, body) = answer.into_parts();
        let body = axum::body::to_bytes(body, 10_000).await.unwrap();
        (parts.status.as_u16(), parts.headers, String::from_utf8(body.into()).unwrap())
    }

    #[tokio::test]
    async fn ranges() {
        for (range, status, content_range, body) in [
            ("bytes=2-4", 206, "bytes 2-4/10", "234"),
            ("bytes=7-", 206, "bytes 7-9/10", "789"),
            ("bytes=-3", 206, "bytes 7-9/10", "789"),
            ("bytes=5-99", 206, "bytes 5-9/10", "56789"),
            ("bytes=0-,0-", 200, "", "0123456789"),
            ("bytes=10-", 416, "bytes */10", "invalid range: failed to overlap\n"),
            ("bytes=5-3", 416, "", "invalid range\n"),
            ("items=0-1", 416, "", "invalid range\n"),
        ] {
            let (got, headers, text) = get(&[(header::RANGE, range)]).await;
            let got_range = headers.get(header::CONTENT_RANGE).map_or("", |value| value.to_str().unwrap());
            assert_eq!((got, got_range, &*text), (status, content_range, body), "{range}");
        }
        let (status, headers, text) = get(&[(header::RANGE, "bytes=0-1, 8-")]).await;
        let kind = headers[header::CONTENT_TYPE].to_str().unwrap();
        let boundary = kind.strip_prefix("multipart/byteranges; boundary=").unwrap();
        let part = |range: &str| format!("--{boundary}\r\nContent-Range: bytes {range}/10\r\nContent-Type: video/x-matroska\r\n\r\n");
        let want = format!("{}01\r\n{}89\r\n--{boundary}--\r\n", part("0-1"), part("8-9"));
        assert_eq!((status, text), (206, want.clone()));
        assert_eq!(headers[header::CONTENT_LENGTH], want.len().to_string());
    }

    #[tokio::test]
    async fn conditions() {
        const DATE: &str = "Tue, 14 Nov 2023 22:13:20 GMT";
        const BEFORE: &str = "Tue, 14 Nov 2023 22:13:19 GMT";
        let range = (header::RANGE, "bytes=0-0");
        assert_eq!(get(&[]).await.1[header::LAST_MODIFIED], DATE);
        for (name, value, status) in [
            (header::IF_NONE_MATCH, "\"x\", W/\"tag\"", 304),
            (header::IF_NONE_MATCH, "\"x\"", 206),
            (header::IF_NONE_MATCH, "*", 304),
            (header::IF_MATCH, "\"tag\"", 206),
            (header::IF_MATCH, "W/\"tag\"", 412),
            (header::IF_MODIFIED_SINCE, DATE, 304),
            (header::IF_MODIFIED_SINCE, BEFORE, 206),
            (header::IF_UNMODIFIED_SINCE, BEFORE, 412),
            (header::IF_RANGE, "\"tag\"", 206),
            (header::IF_RANGE, "\"x\"", 200),
            (header::IF_RANGE, DATE, 206),
            (header::IF_RANGE, BEFORE, 200),
        ] {
            assert_eq!(get(&[range.clone(), (name.clone(), value)]).await.0, status, "{name}: {value}");
        }
    }
}

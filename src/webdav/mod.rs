//! `/dav`: the torrents as a WebDAV share that can only be read.
//!
//! The answers are those of Go's `x/net/webdav`, also to requests that would change something.

mod locks;

use crate::app::App;
use crate::engine::names;
use crate::torrfs::{File, Node, Tree};
use crate::web::content::{self, Meta};
use crate::web::middleware::request_host;
use crate::web::routes::{Access, Routes, not_found};
use crate::xml::{self, Element, Name, escape};
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use chrono::DateTime;
use futures_util::{Stream, StreamExt, stream};
use locks::{Lock, Locks, parse_if, parse_timeout};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

const PREFIX: &str = "/dav";
const DAV: &str = "DAV:";
/// What a lock may say about its owner; it is kept as long as the lock
const MAX_OWNER: usize = 4 << 10;
/// How long a listing waits for data that tells the type of a file
const SNIFF_TIMEOUT: Duration = Duration::from_secs(2);

/// What Go leaves as it is in a path
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-').remove(b'_').remove(b'.').remove(b'~').remove(b'/')
    .remove(b'$').remove(b'&').remove(b'+').remove(b',').remove(b':').remove(b';').remove(b'=').remove(b'@');

const START: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><D:multistatus xmlns:D=\"DAV:\">";
const END: &str = "</D:multistatus>";

/// Properties with a value, and whether folders have them
const PROPERTIES: [(&str, bool); 7] = [
    ("resourcetype", true), ("displayname", true), ("getcontentlength", false), ("getlastmodified", true),
    ("getcontenttype", false), ("getetag", false), ("supportedlock", true),
];
/// Known, but without a value
const HIDDEN_PROPERTIES: [&str; 3] = ["creationdate", "getcontentlanguage", "lockdiscovery"];

pub fn add_routes(routes: Routes) -> Routes {
    let args = &routes.app().args;
    if !args.webdav {
        return routes;
    }
    tracing::info!("Starting WebDAV at {PREFIX}");
    if args.http_auth {
        tracing::warn!("WebDAV does not ask for a password, --httpauth does not cover {PREFIX}");
    }
    let locks = Arc::new(Locks::default());
    let handler = move |State(app): State<Arc<App>>, request: Request| answer(app, Arc::clone(&locks), request);
    let paths = [PREFIX, "/dav/", "/dav/{*path}"];
    paths.into_iter().fold(routes, |routes, path| routes.any(path, Access::Open, handler.clone()))
}

async fn answer(app: Arc<App>, locks: Arc<Locks>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let full_path = percent_decode_str(parts.uri.path()).decode_utf8_lossy().into_owned();
    let path = clean(full_path.strip_prefix(PREFIX).unwrap_or_default());
    let dav = Dav { tree: Tree::new(Arc::clone(&app.library)), app, locks, request: parts, full_path, path };
    let answer = match dav.request.method.as_str() {
        "OPTIONS" => Ok(dav.options().await),
        "GET" | "HEAD" | "POST" => dav.read().await,
        "PROPFIND" => dav.list(body).await,
        "PROPPATCH" => dav.change_properties(body).await,
        "LOCK" => dav.lock(body).await,
        "UNLOCK" => dav.unlock(),
        "PUT" => dav.confirm(&[&dav.path]).and(Err(StatusCode::NOT_FOUND)),
        "MKCOL" => dav.create_folder(),
        "DELETE" => dav.delete().await,
        "COPY" | "MOVE" => dav.copy_or_move().await,
        "PATCH" | "CONNECT" | "TRACE" => Err(StatusCode::BAD_REQUEST),
        _ => Ok(not_found()),
    };
    answer.unwrap_or_else(|status| match status {
        StatusCode::NO_CONTENT => status.into_response(),
        _ => (status, status.canonical_reason().unwrap_or_default()).into_response(),
    })
}

struct Dav {
    app: Arc<App>,
    tree: Tree,
    locks: Arc<Locks>,
    request: Parts,
    /// The path of the request, decoded
    full_path: String,
    /// Within the share, clean
    path: String,
}

impl Dav {
    fn header(&self, name: impl axum::http::header::AsHeaderName) -> &str {
        self.request.headers.get(name).and_then(|value| std::str::from_utf8(value.as_bytes()).ok()).unwrap_or_default()
    }

    async fn node(&self) -> Result<Node, StatusCode> {
        self.tree.open(&self.path).await.ok_or(StatusCode::NOT_FOUND)
    }

    async fn options(&self) -> Response {
        let allow = match self.node().await {
            Ok(Node::File(_)) => "OPTIONS, LOCK, GET, HEAD, POST, DELETE, PROPPATCH, COPY, MOVE, UNLOCK, PROPFIND, PUT",
            Ok(_) => "OPTIONS, LOCK, DELETE, PROPPATCH, COPY, MOVE, UNLOCK, PROPFIND",
            Err(_) => "OPTIONS, LOCK, PUT, MKCOL",
        };
        let name = HeaderName::from_static;
        [(header::ALLOW, allow), (name("dav"), "1, 2"), (name("ms-author-via"), "DAV")].into_response()
    }

    async fn read(&self) -> Result<Response, StatusCode> {
        let Node::File(file) = self.node().await? else { return Err(StatusCode::METHOD_NOT_ALLOWED) };
        let stream = file.open(self.app.store.sets().responsive_mode).ok_or(StatusCode::NOT_FOUND)?;
        let headers = HeaderMap::from_iter([(header::ETAG, content::text_header(&etag(&file)))]);
        let meta = Meta { name: &self.path, modified: file.modified(), headers };
        Ok(content::serve(&self.request.method, &self.request.headers, meta, stream).await)
    }

    async fn list(&self, body: Body) -> Result<Response, StatusCode> {
        let node = self.node().await?;
        let depth = match self.header("depth") {
            "0" => 0,
            "1" => 1,
            "" | "infinity" => usize::MAX,
            _ => return Err(StatusCode::BAD_REQUEST),
        };
        let wanted = Wanted::parse(&read_body(body).await?).ok_or(StatusCode::BAD_REQUEST)?;
        let walk = Walk {
            tree: self.tree.clone(),
            wanted,
            to_answer: vec![(self.path.clone(), node, depth)],
            to_open: None,
            may_sniff: true,
        };
        let parts = stream::once(async { START.to_owned() }).chain(walk.answers()).chain(stream::once(async { END.to_owned() }));
        // all torrents may have to be started for a whole tree, so it is sent as it is read
        let body = match depth {
            usize::MAX => Body::from_stream(parts.map(Ok::<_, Infallible>)),
            _ => Body::from(parts.collect::<String>().await),
        };
        Ok(multi_status(body))
    }

    /// The properties cannot be changed; tells so for each.
    async fn change_properties(&self, body: Body) -> Result<Response, StatusCode> {
        self.confirm(&[&self.path])?;
        self.node().await?;
        let text = read_body(body).await?;
        let names = changed_properties(&text).ok_or(StatusCode::BAD_REQUEST)?;
        let is_protected = |name: &Name| {
            name.as_dav().is_some_and(|name| HIDDEN_PROPERTIES.contains(&name) || PROPERTIES.iter().any(|(known, _)| *known == name))
        };
        let (protected, others): (Vec<Name>, Vec<Name>) = names.into_iter().partition(is_protected);
        if protected.is_empty() {
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        let groups = [
            (StatusCode::FORBIDDEN, protected, "<D:error><D:cannot-modify-protected-property xmlns:D=\"DAV:\"/></D:error>"),
            (StatusCode::FAILED_DEPENDENCY, others, ""),
        ];
        let mut answer = format!("{START}{}", response_start(&self.full_path));
        for (status, names, error) in groups {
            let mut properties = String::new();
            names.iter().for_each(|name| name.write(&mut properties, ""));
            write_group(&mut answer, status, &properties, error);
        }
        Ok(multi_status(Body::from(answer + "</D:response>" + END)))
    }

    // ---- locks ----

    /// Checks that no other client has locked what the request is about.
    fn confirm(&self, paths: &[&str]) -> Result<(), StatusCode> {
        let header = self.header("if");
        if header.is_empty() {
            let is_free = paths.iter().all(|path| self.locks.is_free(path)) && (paths.len() < 2 || paths[0] != paths[1]);
            return if is_free { Ok(()) } else { Err(StatusCode::LOCKED) };
        }
        for list in parse_if(header).ok_or(StatusCode::BAD_REQUEST)? {
            // the resource stands for the first path
            let first = match &list.resource {
                None => None,
                Some(url) => match self.local_path(url) {
                    Some(path) => Some(path.ok_or(StatusCode::NOT_FOUND)?),
                    None => continue,
                },
            };
            let paths = paths.iter().enumerate().map(|(i, path)| first.as_deref().filter(|_| i == 0).unwrap_or(path));
            if paths.into_iter().all(|path| self.locks.is_held(path, &list.tokens)) {
                return Ok(());
            }
        }
        Err(StatusCode::PRECONDITION_FAILED)
    }

    /// The path of a URL within the share; `None` if it is that of another server, `Some(None)`
    /// if it is outside of the share.
    fn local_path(&self, url: &str) -> Option<Option<String>> {
        let uri: Uri = url.parse().ok()?;
        if uri.authority()?.as_str() != request_host(&self.request.uri, &self.request.headers) {
            return None;
        }
        let path = percent_decode_str(uri.path()).decode_utf8_lossy();
        Some(path.strip_prefix(PREFIX).map(clean))
    }

    async fn lock(&self, body: Body) -> Result<Response, StatusCode> {
        let bad = StatusCode::BAD_REQUEST;
        let duration = parse_timeout(self.header("timeout")).ok_or(bad)?;
        let body = read_body(body).await?;
        if body.is_empty() {
            let lists = parse_if(self.header("if")).ok_or(bad)?;
            let token = match &lists[..] {
                [list] if list.tokens.len() == 1 && !list.tokens[0].is_empty() => &list.tokens[0],
                _ => return Err(bad),
            };
            let lock = self.locks.refresh(token, duration).ok_or(StatusCode::PRECONDITION_FAILED)?;
            return Ok(lock_info(token, &lock).into_response());
        }
        let info = xml::parse(&body).filter(|info| info.name.local == "lockinfo").ok_or(bad)?;
        let has = |group: &str, kind: &str| info.child(group).is_some_and(|group| group.child(kind).is_some());
        if !has("lockscope", "exclusive") || has("lockscope", "shared") || !has("locktype", "write") {
            return Err(StatusCode::NOT_IMPLEMENTED);
        }
        let is_shallow = match self.header("depth") {
            "0" => true,
            "" | "infinity" => false,
            _ => return Err(bad),
        };
        let owner = info.child("owner").map(|owner| owner.inner.to_owned()).unwrap_or_default();
        if owner.len() > MAX_OWNER {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        let lock = Lock { root: self.path.clone(), is_shallow, duration, owner };
        if !self.locks.is_free(&self.path) {
            return Err(StatusCode::LOCKED);
        }
        // a lock creates a new file, which is not possible here
        self.node().await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        // nothing to wait for after this: a client that has gone away could not remove the lock
        let token = self.locks.create(lock.clone()).ok_or(StatusCode::LOCKED)?;
        let header = (HeaderName::from_static("lock-token"), format!("<{token}>"));
        Ok(([header], lock_info(&token, &lock)).into_response())
    }

    fn unlock(&self) -> Result<Response, StatusCode> {
        let token = self.header("lock-token").strip_prefix('<').and_then(|token| token.strip_suffix('>'));
        let is_removed = self.locks.remove(token.ok_or(StatusCode::BAD_REQUEST)?);
        Err(if is_removed { StatusCode::NO_CONTENT } else { StatusCode::CONFLICT })
    }

    // ---- changes, which are refused ----

    fn create_folder(&self) -> Result<Response, StatusCode> {
        self.confirm(&[&self.path])?;
        let has_body = !matches!(self.header(header::CONTENT_LENGTH), "" | "0");
        Err(if has_body { StatusCode::UNSUPPORTED_MEDIA_TYPE } else { StatusCode::METHOD_NOT_ALLOWED })
    }

    async fn delete(&self) -> Result<Response, StatusCode> {
        self.confirm(&[&self.path])?;
        self.node().await?;
        Err(StatusCode::METHOD_NOT_ALLOWED)
    }

    async fn copy_or_move(&self) -> Result<Response, StatusCode> {
        let is_copy = self.request.method.as_str() == "COPY";
        let target: Uri = self.header("destination").parse().map_err(|_| StatusCode::BAD_REQUEST)?;
        let host = request_host(&self.request.uri, &self.request.headers);
        if target.authority().is_some_and(|authority| authority.as_str() != host) {
            return Err(StatusCode::BAD_GATEWAY);
        }
        let target = percent_decode_str(target.path()).decode_utf8_lossy();
        let target = match target.strip_prefix(PREFIX) {
            None => return Err(StatusCode::NOT_FOUND),
            Some("") => return Err(StatusCode::BAD_GATEWAY),
            Some(target) => clean(target),
        };
        if target == self.path {
            return Err(StatusCode::FORBIDDEN);
        }
        if is_copy { self.confirm(&[&target]) } else { self.confirm(&[&self.path, &target]) }?;
        if !matches!((self.header("depth"), is_copy), ("" | "infinity", _) | ("0", true)) {
            return Err(StatusCode::BAD_REQUEST);
        }
        if is_copy {
            self.node().await?;
        }
        let may_replace = if is_copy { self.header("overwrite") != "F" } else { self.header("overwrite") == "T" };
        let is_taken = !may_replace && self.tree.open(&target).await.is_some();
        Err(if is_taken { StatusCode::PRECONDITION_FAILED } else { StatusCode::FORBIDDEN })
    }
}

/// Which properties a client asks for.
enum Wanted {
    Names,
    All,
    Some(Vec<Name>),
}

impl Wanted {
    /// `None` if the request is wrong.
    fn parse(body: &str) -> Option<Self> {
        if body.is_empty() {
            return Some(Self::All);
        }
        let root = xml::parse(body)?;
        if root.name.as_dav() != Some("propfind") {
            return None;
        }
        let (mut all, mut names) = (false, false);
        let (mut wanted, mut included) = (Vec::new(), Vec::new());
        for child in &root.children {
            match child.name.as_dav() {
                Some("allprop") => all = true,
                Some("propname") => names = true,
                Some("prop") => wanted.extend(property_names(child)?),
                Some("include") => included.extend(property_names(child)?),
                _ => {}
            }
        }
        match (all, names, !wanted.is_empty(), !included.is_empty()) {
            // Go does not give more than usual for `include` either
            (true, false, false, _) => Some(Self::All),
            (false, true, false, false) => Some(Self::Names),
            (false, false, true, false) => Some(Self::Some(wanted)),
            _ => None,
        }
    }
}

/// The names in `<prop>`: at least one, and none with a value.
fn property_names(list: &Element<'_>) -> Option<Vec<Name>> {
    let is_right = !list.children.is_empty() && list.children.iter().all(Element::is_empty);
    is_right.then(|| list.children.iter().map(|property| property.name.clone()).collect())
}

/// The names of the properties a client wants to set or remove.
fn changed_properties(body: &str) -> Option<Vec<Name>> {
    let root = xml::parse(body).filter(|root| root.name.as_dav() == Some("propertyupdate"))?;
    let mut names = Vec::new();
    for change in &root.children {
        let is_removal = match change.name.as_dav() {
            Some("set") => false,
            Some("remove") => true,
            _ => return None,
        };
        for list in change.children.iter().filter(|list| list.name.as_dav() == Some("prop")) {
            if list.children.is_empty() || (is_removal && !list.children.iter().all(Element::is_empty)) {
                return None;
            }
            names.extend(list.children.iter().map(|property| property.name.clone()));
        }
    }
    Some(names)
}

/// Goes through a part of the tree and describes every node.
struct Walk {
    tree: Tree,
    wanted: Wanted,
    /// Path, node and how many levels below it are wanted; the last one is next
    to_answer: Vec<(String, Node, usize)>,
    /// A folder whose content has not been read yet
    to_open: Option<(String, Node, usize)>,
    /// Off as soon as data has not come in time
    may_sniff: bool,
}

impl Walk {
    fn answers(self) -> impl Stream<Item = String> + Send + 'static {
        stream::unfold(self, async |mut walk| walk.next().await.map(|answer| (answer, walk)))
    }

    async fn next(&mut self) -> Option<String> {
        if let Some((path, folder, depth)) = self.to_open.take() {
            // a torrent whose files nobody knows is skipped
            for child in self.tree.children(&folder).await.unwrap_or_default().into_iter().rev() {
                let path = format!("{}/{}", path.trim_end_matches('/'), child.name());
                self.to_answer.push((path, child, depth - 1));
            }
        }
        let (path, node, depth) = self.to_answer.pop()?;
        let answer = self.describe(&path, &node).await;
        if depth > 0 && node.is_folder() {
            self.to_open = Some((path, node, depth));
        }
        Some(answer)
    }

    async fn describe(&mut self, path: &str, node: &Node) -> String {
        let names: Vec<Name> = match &self.wanted {
            Wanted::Some(names) => names.clone(),
            Wanted::Names | Wanted::All => {
                let known = PROPERTIES.iter().filter(|(_, on_folders)| *on_folders || !node.is_folder());
                known.map(|(name, _)| Name::dav(name)).collect()
            }
        };
        let only_names = matches!(self.wanted, Wanted::Names);
        let (mut found, mut missing) = (String::new(), String::new());
        for name in &names {
            let value = match name.as_dav() {
                Some(_) if only_names => Some(String::new()),
                Some(name) => self.property(path, node, name).await,
                None => None,
            };
            match value {
                Some(value) => name.write(&mut found, &value),
                None => name.write(&mut missing, ""),
            }
        }
        let slash = if node.is_folder() && path != "/" { "/" } else { "" };
        let mut answer = response_start(&format!("{PREFIX}{path}{slash}"));
        write_group(&mut answer, StatusCode::OK, &found, "");
        write_group(&mut answer, StatusCode::NOT_FOUND, &missing, "");
        answer + "</D:response>"
    }

    /// The value as XML; `None` if the node has no such property.
    async fn property(&mut self, path: &str, node: &Node, name: &str) -> Option<String> {
        let value = match (name, node) {
            ("resourcetype", Node::File(_)) => String::new(),
            ("resourcetype", _) => "<D:collection xmlns:D=\"DAV:\"/>".to_owned(),
            ("displayname", Node::Root) => String::new(),
            ("displayname", _) => escape(node.name()),
            ("getlastmodified", _) => {
                let date = DateTime::from_timestamp(node.modified(), 0).unwrap_or_default();
                date.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
            }
            ("getcontentlength", Node::File(file)) => file.size().to_string(),
            ("getcontenttype", Node::File(file)) => self.content_type(path, file).await,
            ("getetag", Node::File(file)) => etag(file),
            ("supportedlock", _) => "<D:lockentry xmlns:D=\"DAV:\"><D:lockscope><D:exclusive/></D:lockscope>\
                                     <D:locktype><D:write/></D:locktype></D:lockentry>"
                .to_owned(),
            _ => return None,
        };
        Some(value)
    }

    async fn content_type(&mut self, path: &str, file: &File) -> String {
        const UNKNOWN: &str = "application/octet-stream";
        if let Some(kind) = names::mime_type(path) {
            return content::with_charset(kind).to_str().unwrap_or(UNKNOWN).to_owned();
        }
        let Some(mut stream) = file.open(true).filter(|_| self.may_sniff) else { return UNKNOWN.to_owned() };
        let kind = tokio::time::timeout(SNIFF_TIMEOUT, content::guess_type(&mut stream)).await;
        self.may_sniff = kind.is_ok();
        kind.ok().and_then(Result::ok).unwrap_or(UNKNOWN).to_owned()
    }
}

fn etag(file: &File) -> String {
    let nanoseconds = i128::from(file.modified()) * 1_000_000_000;
    format!("\"{nanoseconds:x}{:x}\"", file.size())
}

fn response_start(path: &str) -> String {
    let path = utf8_percent_encode(path, PATH).to_string();
    format!("<D:response><D:href>{}</D:href>", escape(&path))
}

/// Writes the properties that have the same status, if there are any.
fn write_group(out: &mut String, status: StatusCode, properties: &str, error: &str) {
    if !properties.is_empty() {
        *out += &format!("<D:propstat><D:prop>{properties}</D:prop><D:status>HTTP/1.1 {status}</D:status>{error}</D:propstat>");
    }
}

fn multi_status(body: Body) -> Response {
    (StatusCode::MULTI_STATUS, [(header::CONTENT_TYPE, "text/xml; charset=utf-8")], body).into_response()
}

fn lock_info(token: &str, lock: &Lock) -> Response {
    let depth = if lock.is_shallow { "0" } else { "infinity" };
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <D:prop xmlns:D=\"{DAV}\"><D:lockdiscovery><D:activelock>\n\
         \t<D:locktype><D:write/></D:locktype>\n\
         \t<D:lockscope><D:exclusive/></D:lockscope>\n\
         \t<D:depth>{depth}</D:depth>\n\
         \t<D:owner>{}</D:owner>\n\
         \t<D:timeout>Second-{}</D:timeout>\n\
         \t<D:locktoken><D:href>{token}</D:href></D:locktoken>\n\
         \t<D:lockroot><D:href>{}</D:href></D:lockroot>\n\
         </D:activelock></D:lockdiscovery></D:prop>",
        lock.owner,
        lock.duration.unwrap_or_default().as_secs(),
        escape(&lock.root),
    );
    ([(header::CONTENT_TYPE, HeaderValue::from_static("application/xml; charset=utf-8"))], body).into_response()
}

async fn read_body(body: Body) -> Result<String, StatusCode> {
    let body = to_bytes(body, xml::MAX_TEXT).await.map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    String::from_utf8(body.into()).map_err(|_| StatusCode::BAD_REQUEST)
}

/// Resolves `.` and `..`; the result starts with a slash and has none at the end.
fn clean(path: &str) -> String {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

impl Name {
    pub fn dav(local: &str) -> Self {
        Self { space: DAV.to_owned(), local: local.to_owned() }
    }

    /// The name if it is one of those from the standard.
    pub fn as_dav(&self) -> Option<&str> {
        (self.space == DAV).then_some(&self.local)
    }

    /// Writes an element of an answer, in which the prefix `D` stands for `DAV:`.
    pub fn write(&self, out: &mut String, content: &str) {
        let Self { space, local } = self;
        *out += &match space.as_str() {
            DAV => format!("<D:{local}>{content}</D:{local}>"),
            "" => format!("<{local}>{content}</{local}>"),
            space => format!("<{local} xmlns=\"{}\">{content}</{local}>", escape(space)),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_are_written() {
        let mut out = String::new();
        for (space, content) in [("DAV:", "1"), ("", ""), ("a&b", "")] {
            Name { space: space.to_owned(), local: "x".to_owned() }.write(&mut out, content);
        }
        assert_eq!(out, "<D:x>1</D:x><x></x><x xmlns=\"a&amp;b\"></x>");
    }

    #[test]
    fn requests_for_properties_are_read() {
        let parse = |inner: &str| Wanted::parse(&format!("<propfind xmlns='DAV:' xmlns:n='n:'>{inner}</propfind>"));
        assert!(matches!(Wanted::parse(""), Some(Wanted::All)));
        assert!(matches!(parse("<allprop/><include><n:a/></include>"), Some(Wanted::All)));
        assert!(matches!(parse("<propname/><n:x/>"), Some(Wanted::Names)));
        assert!(matches!(parse("<prop><a/> <!-- --><n:b></n:b></prop>"), Some(Wanted::Some(names)) if names[0] == Name::dav("a") && names[1].space == "n:"));
        for wrong in ["", "<prop/>", "<prop><a>1</a></prop>", "<prop><a><b/></a></prop>", "<allprop/><prop><a/></prop>", "<allprop/><propname/>",
                      "<include><a/></include>", "<n:prop><a/></n:prop>"] {
            assert!(parse(wrong).is_none(), "{wrong}");
        }
        assert!(Wanted::parse("<propfind><allprop/></propfind>").is_none());
    }

    #[test]
    fn paths_are_cleaned_and_escaped() {
        assert_eq!(["", "/", "//a/./b/../c/", "/../x"].map(clean), ["/", "/", "/a/c", "/x"]);
        assert_eq!(response_start("/dav/a b&[ё]+'"), "<D:response><D:href>/dav/a%20b&amp;%5B%D1%91%5D+%27</D:href>");
    }
}

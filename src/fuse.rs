//! The torrents as a file system of this computer (`--fusepath`), for players that only know
//! files.

use crate::library::Library;
use crate::torrfs::{Node, Tree};
use crate::web::api::stream::OpenStream;
use crate::web::content::Source;
use fuser::{
    BackgroundSession, Config, Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags, Generation, INodeNo, LockOwner, MountOption,
    OpenAccMode, OpenFlags, ReplyAttr, ReplyData, ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyOpen, Request, RequestId, SessionACL,
};
use portable_atomic::AtomicU64;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::future::poll_fn;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

/// How long the system may remember names and attributes
const REMEMBER: Duration = Duration::from_secs(1);
/// Unmounting takes longer if a program still uses a file
const UNMOUNT_TIMEOUT: Duration = Duration::from_secs(2);
const BLOCK: u32 = 4096;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The mounted file system, if there is one.
#[derive(Default)]
pub struct Mount(Mutex<Option<Mounted>>);

struct Mounted {
    session: BackgroundSession,
    stop: CancellationToken,
}

impl Mount {
    /// Must run inside a Tokio runtime.
    pub fn start(&self, library: &Arc<Library>, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)?;
        let stop = CancellationToken::new();
        let mount = |acl| {
            let mut config = Config::default();
            let (name, kind) = ("torrserver-fuse".to_owned(), "torrserver".to_owned());
            config.mount_options = vec![MountOption::RO, MountOption::DefaultPermissions, MountOption::FSName(name), MountOption::Subtype(kind)];
            config.acl = acl;
            fuser::spawn_mount(Files(Arc::new(Shared::new(library, stop.clone()))), path, &config)
        };
        let session = mount(SessionACL::All).or_else(|err| {
            // SAFETY: it only returns a number
            if unsafe { libc::getuid() } == 0 {
                return Err(err);
            }
            let session = mount(SessionACL::Owner)?;
            tracing::warn!("FUSE: only the user of the server can see the files. For others put user_allow_other into /etc/fuse.conf");
            Ok(session)
        })?;
        tracing::info!("FUSE filesystem mounted at {}", path.display());
        *lock(&self.0) = Some(Mounted { session, stop });
        Ok(())
    }

    pub async fn stop(&self) {
        let Some(Mounted { session, stop }) = lock(&self.0).take() else { return };
        // programs that wait for data would keep it mounted
        stop.cancel();
        let unmounted = tokio::task::spawn_blocking(move || session.umount_and_join());
        match tokio::time::timeout(UNMOUNT_TIMEOUT, unmounted).await {
            Ok(Ok(Ok(()))) => tracing::info!("FUSE filesystem unmounted"),
            Ok(Ok(Err(err))) => tracing::warn!("FUSE: cannot unmount: {err}"),
            Ok(Err(err)) => tracing::warn!("FUSE: cannot unmount: {err}"),
            Err(_) => tracing::warn!("FUSE: files are still open, the filesystem goes with the server"),
        }
    }
}

struct Files(Arc<Shared>);

struct Shared {
    library: Arc<Library>,
    tree: Tree,
    runtime: Handle,
    stop: CancellationToken,
    /// By number
    nodes: Mutex<HashMap<u64, Known>>,
    /// What is in folders, by path. The system asks for every file by its name after it has read
    /// the folder
    listed: Mutex<HashMap<String, Arc<Vec<Node>>>>,
    opened: Mutex<HashMap<u64, Opened>>,
    last_opened: AtomicU64,
    /// Requests that have no answer yet. The program that waits for it may be stopped
    pending: Mutex<HashMap<RequestId, CancellationToken>>,
    owner: (u32, u32),
}

/// A file or folder that the system knows.
struct Known {
    /// From the root, with a slash in front; empty for the root
    path: String,
    /// How often it has been looked up. The system tells when it forgets it
    count: u64,
}

#[derive(Clone)]
enum Opened {
    Folder(Arc<[Child]>),
    File(Arc<tokio::sync::Mutex<Reading>>),
}

struct Child {
    number: u64,
    kind: FileType,
    name: String,
}

struct Reading {
    stream: OpenStream,
    position: u64,
}

impl Reading {
    /// Returns less than `size` only at the end, as programs expect of files.
    async fn read(&mut self, offset: u64, size: usize) -> io::Result<Vec<u8>> {
        if offset >= self.stream.size() {
            return Ok(Vec::new());
        }
        if self.position != offset {
            self.stream.seek(offset);
            self.position = offset;
        }
        let mut data = Vec::with_capacity(size);
        while data.len() < size {
            let chunk = poll_fn(|cx| self.stream.poll_next(cx, size - data.len())).await?;
            if chunk.is_empty() {
                break;
            }
            data.extend_from_slice(&chunk);
            self.position += chunk.len() as u64;
        }
        Ok(data)
    }
}

/// The same for as long as the path is.
fn number_of(path: &str) -> u64 {
    if path.is_empty() {
        return INodeNo::ROOT.0;
    }
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish().max(INodeNo::ROOT.0 + 1)
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn kind_of(node: &Node) -> FileType {
    if node.is_folder() { FileType::Directory } else { FileType::RegularFile }
}

impl Shared {
    fn new(library: &Arc<Library>, stop: CancellationToken) -> Self {
        let root = Known { path: String::new(), count: 1 };
        Self {
            library: Arc::clone(library),
            tree: Tree::new(Arc::clone(library)),
            runtime: Handle::current(),
            stop,
            nodes: Mutex::new(HashMap::from([(INodeNo::ROOT.0, root)])),
            listed: Mutex::default(),
            opened: Mutex::default(),
            last_opened: AtomicU64::new(0),
            pending: Mutex::default(),
            // SAFETY: they only return numbers
            owner: unsafe { (libc::getuid(), libc::getgid()) },
        }
    }

    fn path(&self, node: INodeNo) -> Result<String, Errno> {
        lock(&self.nodes).get(&node.0).map(|known| known.path.clone()).ok_or(Errno::ENOENT)
    }

    async fn node(self: &Arc<Self>, path: &str) -> Result<Node, Errno> {
        let (mut node, mut length) = (Node::Root, 0);
        for name in path.split('/').skip(1) {
            let children = self.children(&path[..length], &node).await.ok_or(Errno::ENOENT)?;
            node = children.iter().find(|child| child.name() == name).ok_or(Errno::ENOENT)?.clone();
            length += 1 + name.len();
        }
        Ok(node)
    }

    /// `None` if it is a file, or nobody has the info of the torrent.
    async fn children(self: &Arc<Self>, path: &str, node: &Node) -> Option<Arc<Vec<Node>>> {
        if let Some(children) = lock(&self.listed).get(path) {
            return Some(Arc::clone(children));
        }
        let children = Arc::new(self.tree.children(node).await?);
        lock(&self.listed).insert(path.to_owned(), Arc::clone(&children));
        let (shared, path) = (Arc::clone(self), path.to_owned());
        tokio::spawn(async move {
            tokio::time::sleep(REMEMBER).await;
            lock(&shared.listed).remove(&path);
        });
        Some(children)
    }

    fn attributes(&self, path: &str, node: &Node) -> FileAttr {
        let (size, perm) = match node {
            Node::File(file) => (file.size(), 0o444),
            _ => (u64::from(BLOCK), 0o555),
        };
        let time = match u64::try_from(node.modified()) {
            Ok(time) if time > 0 => SystemTime::UNIX_EPOCH + Duration::from_secs(time),
            _ => SystemTime::now(),
        };
        FileAttr {
            ino: INodeNo(number_of(path)),
            size,
            blocks: size.div_ceil(512),
            atime: time,
            mtime: time,
            ctime: time,
            crtime: time,
            kind: kind_of(node),
            perm,
            nlink: 1,
            uid: self.owner.0,
            gid: self.owner.1,
            rdev: 0,
            blksize: BLOCK,
            flags: 0,
        }
    }

    async fn look_up(self: &Arc<Self>, path: String) -> Result<FileAttr, Errno> {
        let attributes = self.attributes(&path, &self.node(&path).await?);
        lock(&self.nodes).entry(attributes.ino.0).or_insert(Known { path, count: 0 }).count += 1;
        Ok(attributes)
    }

    async fn list(self: &Arc<Self>, path: &str) -> Result<Opened, Errno> {
        let node = self.node(path).await?;
        if !node.is_folder() {
            return Err(Errno::ENOTDIR);
        }
        let folder = |name: &str, path: &str| Child { number: number_of(path), kind: FileType::Directory, name: name.to_owned() };
        let mut children = vec![folder(".", path), folder("..", parent_of(path))];
        let nodes = self.children(path, &node).await.ok_or(Errno::EIO)?;
        children.extend(nodes.iter().map(|child| {
            let name = child.name().to_owned();
            Child { number: number_of(&format!("{path}/{name}")), kind: kind_of(child), name }
        }));
        Ok(Opened::Folder(children.into()))
    }

    async fn open(self: &Arc<Self>, path: &str) -> Result<Opened, Errno> {
        let responsive = self.library.store.sets().responsive_mode;
        let file = async || match self.node(path).await? {
            Node::File(file) => Ok(file),
            _ => Err(Errno::EISDIR),
        };
        let mut stream = file().await?.open(responsive);
        if stream.is_none() {
            // the torrent has been closed since the folder was read
            lock(&self.listed).clear();
            stream = file().await?.open(responsive);
        }
        let stream = stream.ok_or(Errno::EIO)?;
        Ok(Opened::File(Arc::new(tokio::sync::Mutex::new(Reading { stream, position: 0 }))))
    }

    fn keep(&self, opened: Opened) -> FileHandle {
        let number = self.last_opened.fetch_add(1, Ordering::Relaxed) + 1;
        lock(&self.opened).insert(number, opened);
        FileHandle(number)
    }

    fn opened(&self, handle: FileHandle) -> Option<Opened> {
        lock(&self.opened).get(&handle.0).cloned()
    }
}

impl Files {
    /// Works on a request in the background, until its program does not want the answer any more.
    fn run<T, W>(&self, request: &Request, work: impl FnOnce(Arc<Shared>) -> W, answer: impl FnOnce(Result<T, Errno>) + Send + 'static)
    where
        T: Send,
        W: Future<Output = Result<T, Errno>> + Send + 'static,
    {
        let (id, stop) = (request.request_id(), self.0.stop.child_token());
        lock(&self.0.pending).insert(id, stop.clone());
        let (shared, work) = (Arc::clone(&self.0), work(Arc::clone(&self.0)));
        self.0.runtime.spawn(async move {
            let interrupted = || if shared.stop.is_cancelled() { Errno::EIO } else { Errno::EINTR };
            let result = stop.run_until_cancelled(work).await.unwrap_or_else(|| Err(interrupted()));
            lock(&shared.pending).remove(&id);
            answer(result);
        });
    }
}

impl Filesystem for Files {
    fn interrupt(&self, _: &Request, id: RequestId) -> Result<(), Errno> {
        if let Some(stop) = lock(&self.0.pending).get(&id) {
            stop.cancel();
        }
        Ok(())
    }

    fn lookup(&self, request: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let path = self.0.path(parent).and_then(|parent| Ok(format!("{parent}/{}", name.to_str().ok_or(Errno::ENOENT)?)));
        let work = async |shared: Arc<Shared>, path: Result<String, Errno>| shared.look_up(path?).await;
        self.run(request, |shared| work(shared, path), |result| match result {
            Ok(attributes) => reply.entry(&REMEMBER, &attributes, Generation(0)),
            Err(err) => reply.error(err),
        });
    }

    fn forget(&self, _: &Request, node: INodeNo, count: u64) {
        let mut nodes = lock(&self.0.nodes);
        let Some(known) = nodes.get_mut(&node.0).filter(|_| node != INodeNo::ROOT) else { return };
        known.count = known.count.saturating_sub(count);
        if known.count == 0 {
            nodes.remove(&node.0);
        }
    }

    fn getattr(&self, request: &Request, node: INodeNo, _: Option<FileHandle>, reply: ReplyAttr) {
        let path = self.0.path(node);
        let work = async |shared: Arc<Shared>, path: Result<String, Errno>| {
            let path = path?;
            Ok(shared.attributes(&path, &shared.node(&path).await?))
        };
        self.run(request, |shared| work(shared, path), |result| match result {
            Ok(attributes) => reply.attr(&REMEMBER, &attributes),
            Err(err) => reply.error(err),
        });
    }

    fn opendir(&self, request: &Request, node: INodeNo, _: OpenFlags, reply: ReplyOpen) {
        let path = self.0.path(node);
        let work = async |shared: Arc<Shared>, path: Result<String, Errno>| Ok(shared.keep(shared.list(&path?).await?));
        self.run(request, |shared| work(shared, path), |result| match result {
            Ok(handle) => reply.opened(handle, FopenFlags::empty()),
            Err(err) => reply.error(err),
        });
    }

    fn readdir(&self, _: &Request, _: INodeNo, handle: FileHandle, offset: u64, mut reply: ReplyDirectory) {
        let Some(Opened::Folder(children)) = self.0.opened(handle) else { return reply.error(Errno::EBADF) };
        for (next, child) in (1..).zip(&*children).skip(usize::try_from(offset).unwrap_or(usize::MAX)) {
            if reply.add(INodeNo(child.number), next, child.kind, &child.name) {
                break;
            }
        }
        reply.ok();
    }

    fn releasedir(&self, _: &Request, _: INodeNo, handle: FileHandle, _: OpenFlags, reply: ReplyEmpty) {
        lock(&self.0.opened).remove(&handle.0);
        reply.ok();
    }

    fn open(&self, request: &Request, node: INodeNo, flags: OpenFlags, _: bool, reply: ReplyOpen) {
        if flags.acc_mode() != OpenAccMode::O_RDONLY {
            return reply.error(Errno::EROFS);
        }
        let path = self.0.path(node);
        let work = async |shared: Arc<Shared>, path: Result<String, Errno>| Ok(shared.keep(shared.open(&path?).await?));
        self.run(request, |shared| work(shared, path), |result| match result {
            // the cache of the server is enough
            Ok(handle) => reply.opened(handle, FopenFlags::FOPEN_DIRECT_IO),
            Err(err) => reply.error(err),
        });
    }

    fn read(&self, request: &Request, _: INodeNo, handle: FileHandle, offset: u64, size: u32, _: OpenFlags, _: Option<LockOwner>, reply: ReplyData) {
        let Some(Opened::File(file)) = self.0.opened(handle) else { return reply.error(Errno::EBADF) };
        let work = async move {
            file.lock().await.read(offset, size as usize).await.map_err(|err| {
                tracing::debug!("FUSE: read: {err}");
                Errno::EIO
            })
        };
        self.run(request, |_| work, |result| match result {
            Ok(data) => reply.data(&data),
            Err(err) => reply.error(err),
        });
    }

    fn release(&self, _: &Request, _: INodeNo, handle: FileHandle, _: OpenFlags, _: Option<LockOwner>, _: bool, reply: ReplyEmpty) {
        lock(&self.0.opened).remove(&handle.0);
        reply.ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_belong_to_paths() {
        assert_eq!(number_of(""), 1);
        assert_eq!(number_of("/a"), number_of("/a"));
        assert_ne!(number_of("/a"), number_of("/b"));
        assert_eq!([parent_of("/a/b"), parent_of("/a"), parent_of("")], ["/a", "", ""]);
    }
}

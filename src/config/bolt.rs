//! Reader and writer for the bbolt file format, so `config.db` can be shared with the Go server.
//!
//! The database is small (one record per torrent), so this is a deliberately plain
//! implementation: pages are read with ordinary file reads, one lock covers all access, and
//! buckets are not merged after deletions. What it does keep is bbolt's crash safety: a commit
//! only writes to free pages, syncs, and then switches one of the two meta pages over.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const MAGIC: u32 = 0xED0C_DAED;
const VERSION: u32 = 2;
const NO_FREELIST: u64 = u64::MAX;

const PAGE_HEADER: usize = 16;
const ELEMENT: usize = 16;
const BUCKET_HEADER: usize = 16;
const META_SIZE: usize = 64;
const MIN_KEYS_PER_PAGE: usize = 2;
const MAX_KEY_SIZE: usize = 32768;

const FLAG_BRANCH: u16 = 0x01;
const FLAG_LEAF: u16 = 0x02;
const FLAG_META: u16 = 0x04;
const FLAG_FREELIST: u16 = 0x10;
/// Leaf element flag: the value is a nested bucket.
const BUCKET_LEAF: u32 = 0x01;

#[derive(Debug, thiserror::Error)]
pub enum BoltError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("timeout: the database is used by another process")]
    Timeout,
    #[error("invalid database")]
    Invalid,
    #[error("damaged database: {0}")]
    Corrupt(&'static str),
    #[error("key required")]
    KeyRequired,
    #[error("key or value too large")]
    TooLarge,
    #[error("incompatible value: {0:?} is not a bucket")]
    NotABucket(String),
}

type Result<T> = std::result::Result<T, BoltError>;

pub struct Bolt {
    inner: Mutex<Inner>,
}

struct Inner {
    file: File,
    meta: Meta,
    /// Pages that neither the current nor the previous meta page refers to.
    free: BTreeSet<u64>,
    /// Pages the last commit replaced: the previous meta page still refers to them, so they
    /// become free only with the next commit.
    pending: Vec<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Meta {
    page_size: u32,
    flags: u32,
    root: u64,
    sequence: u64,
    freelist: u64,
    /// High water mark: the first page id that was never allocated.
    pgid: u64,
    txid: u64,
}

impl Bolt {
    /// Opens or creates a database, waiting up to `timeout` for another process to release it.
    pub fn open(path: &Path, timeout: Duration) -> Result<Self> {
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        let deadline = Instant::now() + timeout;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(TryLockError::WouldBlock) => return Err(BoltError::Timeout),
                Err(TryLockError::Error(err)) => return Err(err.into()),
            }
        }
        if file.metadata()?.len() == 0 {
            init(&mut file)?;
        }
        let meta = read_meta(&mut file)?;
        let mut inner = Inner { file, meta, free: BTreeSet::new(), pending: Vec::new() };
        inner.free = inner.load_freelist()?;
        Ok(Self { inner: Mutex::new(inner) })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // `update` never leaves `Inner` half-changed, so a poisoned lock is still usable
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The value of `key` in the bucket at `path`, or `None` if there is no such bucket or key.
    pub fn get(&self, path: &[&str], key: &str) -> Result<Option<Vec<u8>>> {
        let mut inner = self.lock();
        let Some(node) = inner.find_bucket(path)? else { return Ok(None) };
        Ok(match inner.seek(node, key.as_bytes())? {
            Some(item) if item.flags & BUCKET_LEAF == 0 => Some(item.value),
            _ => None,
        })
    }

    /// All keys of the bucket at `path` in byte order, nested buckets included.
    pub fn keys(&self, path: &[&str]) -> Result<Vec<Vec<u8>>> {
        let mut inner = self.lock();
        let Some(node) = inner.find_bucket(path)? else { return Ok(Vec::new()) };
        let mut keys = Vec::new();
        inner.for_each_leaf(node, 0, &mut |item| keys.push(item.key))?;
        Ok(keys)
    }

    pub fn put(&self, path: &[&str], key: &str, value: &[u8]) -> Result<()> {
        self.put_all(path, &[(key.to_owned(), value.to_vec())])
    }

    /// Stores many values at once, which is much faster than one after the other.
    pub fn put_all(&self, path: &[&str], items: &[(String, Vec<u8>)]) -> Result<()> {
        if path.iter().any(|name| name.is_empty()) || items.iter().any(|(key, _)| key.is_empty()) {
            return Err(BoltError::KeyRequired);
        }
        if items.iter().any(|(key, value)| key.len() > MAX_KEY_SIZE || value.len() > i32::MAX as usize) {
            return Err(BoltError::TooLarge);
        }
        self.update(path, true, |tx, bucket| {
            items.iter().try_for_each(|(key, value)| {
                let item = LeafItem { flags: 0, key: key.as_bytes().to_vec(), value: value.clone() };
                tx.insert(&mut bucket.root, item)
            })
        })
    }

    pub fn delete(&self, path: &[&str], key: &str) -> Result<()> {
        self.update(path, false, |tx, bucket| tx.remove(&mut bucket.root, key.as_bytes()))
    }

    /// Deletes all plain values of a bucket; the bucket itself stays.
    pub fn clear(&self, path: &[&str]) -> Result<()> {
        self.update(path, false, |tx, bucket| {
            let mut nested = Vec::new();
            tx.drain(&mut bucket.root, &mut nested)?;
            bucket.root = Child::Node(Node { leaf: true, items: Items::Leaf(nested) });
            Ok(())
        })
    }

    fn update(
        &self,
        path: &[&str],
        create: bool,
        change: impl FnOnce(&mut Tx<'_>, &mut Bucket) -> Result<()>,
    ) -> Result<()> {
        let mut inner = self.lock();
        // On an error the in-memory state goes back to what the current meta page describes.
        // Pages written so far were free, so the file is still consistent.
        let saved = (inner.meta, inner.free.clone(), inner.pending.clone());
        let result = inner.update(path, create, change);
        if result.is_err() {
            (inner.meta, inner.free, inner.pending) = saved;
        }
        result
    }
}

// ---------------------------------------------------------------------------------------------
// Pages

#[derive(Clone, Debug)]
struct LeafItem {
    flags: u32,
    key: Vec<u8>,
    value: Vec<u8>,
}

#[derive(Clone, Debug)]
struct BranchItem {
    key: Vec<u8>,
    child: Child,
}

#[derive(Clone, Debug)]
enum Items {
    Leaf(Vec<LeafItem>),
    Branch(Vec<BranchItem>),
}

/// A page taken into memory.
#[derive(Clone, Debug)]
struct Node {
    leaf: bool,
    items: Items,
}

#[derive(Clone, Debug)]
enum Child {
    /// Unchanged, still on disk.
    Page(u64),
    /// Read or changed by the current transaction, or an inline bucket.
    Node(Node),
}

struct Bucket {
    root: Child,
    sequence: u64,
}

impl Node {
    fn empty_leaf() -> Self {
        Self { leaf: true, items: Items::Leaf(Vec::new()) }
    }

    fn len(&self) -> usize {
        match &self.items {
            Items::Leaf(items) => items.len(),
            Items::Branch(items) => items.len(),
        }
    }

    fn first_key(&self) -> Option<&[u8]> {
        match &self.items {
            Items::Leaf(items) => items.first().map(|item| item.key.as_slice()),
            Items::Branch(items) => items.first().map(|item| item.key.as_slice()),
        }
    }

    fn item_size(&self, index: usize) -> usize {
        ELEMENT
            + match &self.items {
                Items::Leaf(items) => items[index].key.len() + items[index].value.len(),
                Items::Branch(items) => items[index].key.len(),
            }
    }

    fn size(&self) -> usize {
        PAGE_HEADER + (0..self.len()).map(|i| self.item_size(i)).sum::<usize>()
    }

    /// Splits the way bbolt does: pages are filled to half, with at least two keys each.
    fn split(mut self, page_size: usize) -> Vec<Node> {
        let mut out = Vec::new();
        while self.len() > MIN_KEYS_PER_PAGE * 2 && self.size() >= page_size {
            let mut size = PAGE_HEADER;
            let mut index = 0;
            for i in 0..self.len() - MIN_KEYS_PER_PAGE {
                index = i;
                let item = self.item_size(i);
                if i >= MIN_KEYS_PER_PAGE && size + item > page_size / 2 {
                    break;
                }
                size += item;
            }
            let tail = match &mut self.items {
                Items::Leaf(items) => Items::Leaf(items.split_off(index)),
                Items::Branch(items) => Items::Branch(items.split_off(index)),
            };
            let next = Node { leaf: self.leaf, items: tail };
            out.push(std::mem::replace(&mut self, next));
        }
        out.push(self);
        out
    }

    /// Encodes the node as a page image of exactly `size()` bytes. All children must be on disk.
    fn encode(&self, id: u64, overflow: u32) -> Result<Vec<u8>> {
        let count = u16::try_from(self.len()).ok().filter(|n| *n < u16::MAX);
        let count = count.ok_or(BoltError::Corrupt("too many keys in a page"))?;
        let mut page = Vec::with_capacity(self.size());
        let flags = if self.leaf { FLAG_LEAF } else { FLAG_BRANCH };
        push_header(&mut page, id, flags, count, overflow);

        let mut data = PAGE_HEADER + ELEMENT * self.len();
        for index in 0..self.len() {
            let pos = to_u32(data - (PAGE_HEADER + ELEMENT * index))?;
            match &self.items {
                Items::Leaf(items) => {
                    let item = &items[index];
                    page.extend(item.flags.to_ne_bytes());
                    page.extend(pos.to_ne_bytes());
                    page.extend(to_u32(item.key.len())?.to_ne_bytes());
                    page.extend(to_u32(item.value.len())?.to_ne_bytes());
                }
                Items::Branch(items) => {
                    let item = &items[index];
                    let Child::Page(child) = item.child else {
                        return Err(BoltError::Corrupt("child page is not written"));
                    };
                    page.extend(pos.to_ne_bytes());
                    page.extend(to_u32(item.key.len())?.to_ne_bytes());
                    page.extend(child.to_ne_bytes());
                }
            }
            data += self.item_size(index) - ELEMENT;
        }
        match &self.items {
            Items::Leaf(items) => {
                for item in items {
                    page.extend(&item.key);
                    page.extend(&item.value);
                }
            }
            Items::Branch(items) => items.iter().for_each(|item| page.extend(&item.key)),
        }
        Ok(page)
    }

    fn decode(page: &[u8]) -> Result<Self> {
        let flags = u16_at(page, 8)?;
        let count = usize::from(u16_at(page, 10)?);
        let slice = |start: usize, len: usize| {
            start.checked_add(len).and_then(|end| page.get(start..end)).ok_or(BoltError::Corrupt("item outside its page"))
        };
        let elements = (0..count).map(|i| PAGE_HEADER + ELEMENT * i);
        if flags & FLAG_LEAF != 0 {
            let items = elements.map(|at| {
                let key_at = at + u32_at(page, at + 4)? as usize;
                let key_len = u32_at(page, at + 8)? as usize;
                let value_len = u32_at(page, at + 12)? as usize;
                Ok(LeafItem {
                    flags: u32_at(page, at)?,
                    key: slice(key_at, key_len)?.to_vec(),
                    value: slice(key_at + key_len, value_len)?.to_vec(),
                })
            });
            return Ok(Self { leaf: true, items: Items::Leaf(items.collect::<Result<_>>()?) });
        }
        if flags & FLAG_BRANCH == 0 {
            return Err(BoltError::Corrupt("unexpected page type"));
        }
        let items = elements.map(|at| {
            let key_at = at + u32_at(page, at)? as usize;
            let key_len = u32_at(page, at + 4)? as usize;
            Ok(BranchItem { key: slice(key_at, key_len)?.to_vec(), child: Child::Page(u64_at(page, at + 8)?) })
        });
        let items: Vec<BranchItem> = items.collect::<Result<_>>()?;
        if items.is_empty() {
            return Err(BoltError::Corrupt("empty branch page"));
        }
        Ok(Self { leaf: false, items: Items::Branch(items) })
    }
}

/// The child of a branch that covers `key`.
fn branch_index(items: &[BranchItem], key: &[u8]) -> usize {
    items.partition_point(|item| item.key.as_slice() <= key).saturating_sub(1)
}

fn push_header(page: &mut Vec<u8>, id: u64, flags: u16, count: u16, overflow: u32) {
    page.extend(id.to_ne_bytes());
    page.extend(flags.to_ne_bytes());
    page.extend(count.to_ne_bytes());
    page.extend(overflow.to_ne_bytes());
}

fn to_u32(value: usize) -> Result<u32> {
    u32::try_from(value).map_err(|_| BoltError::TooLarge)
}

macro_rules! read_int {
    ($name:ident, $int:ty) => {
        fn $name(data: &[u8], at: usize) -> Result<$int> {
            let bytes = data.get(at..at + size_of::<$int>()).ok_or(BoltError::Corrupt("truncated page"))?;
            Ok(<$int>::from_ne_bytes(bytes.try_into().expect("the slice has the size of the integer")))
        }
    };
}
read_int!(u16_at, u16);
read_int!(u32_at, u32);
read_int!(u64_at, u64);

// ---------------------------------------------------------------------------------------------
// Meta pages

impl Meta {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(META_SIZE);
        for value in [MAGIC, VERSION, self.page_size, self.flags] {
            out.extend(value.to_ne_bytes());
        }
        for value in [self.root, self.sequence, self.freelist, self.pgid, self.txid] {
            out.extend(value.to_ne_bytes());
        }
        out.extend(fnv64a(&out).to_ne_bytes());
        out
    }

    fn decode(data: &[u8]) -> Result<Self> {
        if u32_at(data, 0)? != MAGIC || u32_at(data, 4)? != VERSION {
            return Err(BoltError::Invalid);
        }
        if u64_at(data, META_SIZE - 8)? != fnv64a(&data[..META_SIZE - 8]) {
            return Err(BoltError::Invalid);
        }
        let page_size = u32_at(data, 8)?;
        if !page_size.is_power_of_two() || page_size < 1024 {
            return Err(BoltError::Invalid);
        }
        Ok(Self {
            page_size,
            flags: u32_at(data, 12)?,
            root: u64_at(data, 16)?,
            sequence: u64_at(data, 24)?,
            freelist: u64_at(data, 32)?,
            pgid: u64_at(data, 40)?,
            txid: u64_at(data, 48)?,
        })
    }

    fn page(&self) -> Vec<u8> {
        let mut page = Vec::with_capacity(self.page_size as usize);
        push_header(&mut page, self.txid % 2, FLAG_META, 0, 0);
        page.extend(self.encode());
        page.resize(self.page_size as usize, 0);
        page
    }
}

fn fnv64a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3))
}

fn read_at(file: &mut File, pos: u64, len: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0; len];
    file.seek(SeekFrom::Start(pos))?;
    file.read_exact(&mut buf)?;
    Ok(buf)
}

/// The newer valid meta page. The second one is looked for at every possible page size, as the
/// size is not known if the first one is damaged.
fn read_meta(file: &mut File) -> Result<Meta> {
    let mut read = |pos: u64| {
        let page = read_at(file, pos, PAGE_HEADER + META_SIZE).ok()?;
        Meta::decode(&page[PAGE_HEADER..]).ok()
    };
    let first = read(0);
    let second = match first {
        Some(meta) => read(u64::from(meta.page_size)),
        None => (0..=14).map(|i| 1024 << i).find_map(|pos| read(pos).filter(|m| u64::from(m.page_size) == pos)),
    };
    [first, second].into_iter().flatten().max_by_key(|meta| meta.txid).ok_or(BoltError::Invalid)
}

fn init(file: &mut File) -> Result<()> {
    let page_size = os_page_size();
    let meta = |txid| Meta { page_size, flags: 0, root: 3, sequence: 0, freelist: 2, pgid: 4, txid };
    let size = page_size as usize;
    let mut buf = Vec::with_capacity(size * 4);
    buf.extend(meta(0).page());
    buf.extend(meta(1).page());
    push_header(&mut buf, 2, FLAG_FREELIST, 0, 0);
    buf.resize(size * 3, 0);
    push_header(&mut buf, 3, FLAG_LEAF, 0, 0);
    buf.resize(size * 4, 0);
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&buf)?;
    file.sync_all()?;
    Ok(())
}

fn os_page_size() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: sysconf has no preconditions
        let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if let Ok(size) = u32::try_from(size)
            && size.is_power_of_two()
        {
            return size;
        }
    }
    4096
}

// ---------------------------------------------------------------------------------------------
// Reading

impl Inner {
    fn page_size(&self) -> usize {
        self.meta.page_size as usize
    }

    /// Reads a page with its overflow pages.
    fn read_page(&mut self, id: u64) -> Result<Vec<u8>> {
        if id < 2 || id >= self.meta.pgid {
            return Err(BoltError::Corrupt("page id out of range"));
        }
        let size = self.page_size();
        let pos = id * size as u64;
        let mut page = read_at(&mut self.file, pos, size)?;
        if u64_at(&page, 0)? != id {
            return Err(BoltError::Corrupt("page id mismatch"));
        }
        let overflow = u64::from(u32_at(&page, 12)?);
        if overflow > 0 {
            if id + overflow >= self.meta.pgid {
                return Err(BoltError::Corrupt("overflow out of range"));
            }
            page.extend(read_at(&mut self.file, pos + size as u64, overflow as usize * size)?);
        }
        Ok(page)
    }

    fn read_node(&mut self, id: u64) -> Result<Node> {
        Node::decode(&self.read_page(id)?)
    }

    fn load(&mut self, child: Child) -> Result<Node> {
        match child {
            Child::Page(id) => self.read_node(id),
            Child::Node(node) => Ok(node),
        }
    }

    fn find_bucket(&mut self, path: &[&str]) -> Result<Option<Child>> {
        let mut root = Child::Page(self.meta.root);
        for name in path {
            root = match self.seek(root, name.as_bytes())? {
                Some(item) if item.flags & BUCKET_LEAF != 0 => decode_bucket(&item.value)?.root,
                _ => return Ok(None),
            };
        }
        Ok(Some(root))
    }

    fn seek(&mut self, mut child: Child, key: &[u8]) -> Result<Option<LeafItem>> {
        for _ in 0..64 {
            match self.load(child)?.items {
                Items::Leaf(mut items) => {
                    return Ok(match items.binary_search_by(|item| item.key.as_slice().cmp(key)) {
                        Ok(index) => Some(items.swap_remove(index)),
                        Err(_) => None,
                    });
                }
                Items::Branch(mut items) => child = items.swap_remove(branch_index(&items, key)).child,
            }
        }
        Err(BoltError::Corrupt("page cycle"))
    }

    fn for_each_leaf(&mut self, child: Child, depth: u32, visit: &mut dyn FnMut(LeafItem)) -> Result<()> {
        if depth > 64 {
            return Err(BoltError::Corrupt("page cycle"));
        }
        match self.load(child)?.items {
            Items::Leaf(items) => items.into_iter().for_each(visit),
            Items::Branch(items) => {
                for item in items {
                    self.for_each_leaf(item.child, depth + 1, visit)?;
                }
            }
        }
        Ok(())
    }

    fn load_freelist(&mut self) -> Result<BTreeSet<u64>> {
        if self.meta.freelist == NO_FREELIST {
            let mut used = BTreeSet::from([0, 1]);
            self.mark_used(self.meta.root, 0, &mut used)?;
            return Ok((2..self.meta.pgid).filter(|id| !used.contains(id)).collect());
        }
        let page = self.read_page(self.meta.freelist)?;
        if u16_at(&page, 8)? & FLAG_FREELIST == 0 {
            return Err(BoltError::Corrupt("unexpected freelist page type"));
        }
        // more than 65534 ids do not fit the header, then the first element is the count
        let (start, count) = match u16_at(&page, 10)? {
            u16::MAX => (1, u64_at(&page, PAGE_HEADER)? as usize),
            count => (0, usize::from(count)),
        };
        let ids = (start..start + count).map(|i| u64_at(&page, PAGE_HEADER + i * 8));
        let ids = ids.collect::<Result<BTreeSet<_>>>()?;
        if ids.iter().any(|id| *id < 2 || *id >= self.meta.pgid) {
            return Err(BoltError::Corrupt("freelist entry out of range"));
        }
        Ok(ids)
    }

    /// Collects the pages reachable from `id`, for files written without a freelist.
    fn mark_used(&mut self, id: u64, depth: u32, used: &mut BTreeSet<u64>) -> Result<()> {
        if depth > 64 {
            return Err(BoltError::Corrupt("page cycle"));
        }
        let page = self.read_page(id)?;
        used.extend(id..=id + u64::from(u32_at(&page, 12)?));
        self.mark_node(Node::decode(&page)?, depth, used)
    }

    fn mark_node(&mut self, node: Node, depth: u32, used: &mut BTreeSet<u64>) -> Result<()> {
        let mut children = Vec::new();
        match node.items {
            Items::Branch(items) => children.extend(items.into_iter().map(|item| item.child)),
            Items::Leaf(items) => {
                for item in items.iter().filter(|item| item.flags & BUCKET_LEAF != 0) {
                    children.push(decode_bucket(&item.value)?.root);
                }
            }
        }
        for child in children {
            match child {
                Child::Page(id) => self.mark_used(id, depth + 1, used)?,
                Child::Node(node) => self.mark_node(node, depth + 1, used)?,
            }
        }
        Ok(())
    }
}

/// A nested bucket's value: its header and, for a small bucket, the root page itself.
fn decode_bucket(value: &[u8]) -> Result<Bucket> {
    let root = match u64_at(value, 0)? {
        0 => Child::Node(Node::decode(value.get(BUCKET_HEADER..).ok_or(BoltError::Corrupt("truncated bucket"))?)?),
        id => Child::Page(id),
    };
    Ok(Bucket { root, sequence: u64_at(value, 8)? })
}

// ---------------------------------------------------------------------------------------------
// Writing

struct Tx<'a> {
    db: &'a mut Inner,
    /// Pages replaced by this transaction.
    freed: Vec<u64>,
}

impl Tx<'_> {
    /// Takes a page into memory for a change; its old copy on disk becomes unused.
    fn materialize<'c>(&mut self, child: &'c mut Child) -> Result<&'c mut Node> {
        if let Child::Page(id) = *child {
            let page = self.db.read_page(id)?;
            let node = Node::decode(&page)?;
            self.freed.extend(id..=id + u64::from(u32_at(&page, 12)?));
            *child = Child::Node(node);
        }
        match child {
            Child::Node(node) => Ok(node),
            Child::Page(_) => unreachable!("replaced by a node above"),
        }
    }

    /// Runs `change` on the bucket at `path` and stores the changed bucket headers on the way
    /// back. Returns false if a bucket is missing and `create` is not set.
    fn with_bucket(
        &mut self,
        bucket: &mut Bucket,
        path: &[&str],
        create: bool,
        change: impl FnOnce(&mut Tx<'_>, &mut Bucket) -> Result<()>,
    ) -> Result<bool> {
        let Some((name, rest)) = path.split_first() else {
            change(self, bucket)?;
            return Ok(true);
        };
        let found = self.db.seek(bucket.root.clone(), name.as_bytes())?;
        let mut child = match found {
            Some(item) if item.flags & BUCKET_LEAF == 0 => return Err(BoltError::NotABucket((*name).to_owned())),
            Some(item) => decode_bucket(&item.value)?,
            None if create => Bucket { root: Child::Node(Node::empty_leaf()), sequence: 0 },
            None => return Ok(false),
        };
        if !self.with_bucket(&mut child, rest, create, change)? {
            return Ok(false);
        }
        let value = self.store_bucket(child)?;
        let item = LeafItem { flags: BUCKET_LEAF, key: name.as_bytes().to_vec(), value };
        self.insert(&mut bucket.root, item)?;
        Ok(true)
    }

    /// Writes a nested bucket: inline if it is small and has no buckets of its own.
    fn store_bucket(&mut self, bucket: Bucket) -> Result<Vec<u8>> {
        let mut value = Vec::with_capacity(BUCKET_HEADER);
        if let Child::Node(node) = &bucket.root
            && let Items::Leaf(items) = &node.items
            && items.iter().all(|item| item.flags & BUCKET_LEAF == 0)
            && node.size() <= self.db.page_size() / 4
        {
            value.extend(0u64.to_ne_bytes());
            value.extend(bucket.sequence.to_ne_bytes());
            value.extend(node.encode(0, 0)?);
            return Ok(value);
        }
        let root = self.db.write_tree(bucket.root)?;
        value.extend(root.to_ne_bytes());
        value.extend(bucket.sequence.to_ne_bytes());
        Ok(value)
    }

    fn insert(&mut self, child: &mut Child, item: LeafItem) -> Result<()> {
        match &mut self.materialize(child)?.items {
            Items::Leaf(items) => match items.binary_search_by(|have| have.key.cmp(&item.key)) {
                Ok(index) => items[index] = item,
                Err(index) => items.insert(index, item),
            },
            Items::Branch(items) => {
                let index = branch_index(items, &item.key);
                if item.key < items[index].key {
                    items[index].key.clone_from(&item.key);
                }
                self.insert(&mut items[index].child, item)?;
            }
        }
        Ok(())
    }

    fn remove(&mut self, child: &mut Child, key: &[u8]) -> Result<()> {
        if self.db.seek(child.clone(), key)?.is_none_or(|item| item.flags & BUCKET_LEAF != 0) {
            return Ok(());
        }
        self.remove_existing(child, key)?;
        // a root branch with one child is replaced by that child
        loop {
            let node = self.materialize(child)?;
            let Items::Branch(items) = &mut node.items else { return Ok(()) };
            match items.len() {
                0 => *node = Node::empty_leaf(),
                1 => {
                    let only = items.remove(0).child;
                    *child = only;
                    if matches!(child, Child::Page(_)) {
                        return Ok(());
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn remove_existing(&mut self, child: &mut Child, key: &[u8]) -> Result<()> {
        match &mut self.materialize(child)?.items {
            Items::Leaf(items) => items.retain(|item| item.key != key),
            Items::Branch(items) => {
                let index = branch_index(items, key);
                self.remove_existing(&mut items[index].child, key)?;
                if matches!(&items[index].child, Child::Node(node) if node.len() == 0) {
                    items.remove(index);
                }
            }
        }
        Ok(())
    }

    /// Frees a whole tree, keeping the entries of nested buckets.
    fn drain(&mut self, child: &mut Child, nested: &mut Vec<LeafItem>) -> Result<()> {
        match &mut self.materialize(child)?.items {
            Items::Leaf(items) => nested.extend(items.drain(..).filter(|item| item.flags & BUCKET_LEAF != 0)),
            Items::Branch(items) => {
                for item in items {
                    self.drain(&mut item.child, nested)?;
                }
            }
        }
        Ok(())
    }
}

impl Inner {
    fn update(
        &mut self,
        path: &[&str],
        create: bool,
        change: impl FnOnce(&mut Tx<'_>, &mut Bucket) -> Result<()>,
    ) -> Result<()> {
        let mut root = Bucket { root: Child::Page(self.meta.root), sequence: self.meta.sequence };
        let mut tx = Tx { db: self, freed: Vec::new() };
        if !tx.with_bucket(&mut root, path, create, change)? {
            return Ok(());
        }
        let freed = std::mem::take(&mut tx.freed);
        self.commit(root, freed)
    }

    /// Allocates consecutive pages: from the free ones if possible, otherwise at the end.
    fn allocate(&mut self, count: u64) -> u64 {
        let mut start = 0;
        let mut previous = 0;
        for id in &self.free {
            if previous == 0 || *id != previous + 1 {
                start = *id;
            }
            if id - start + 1 == count {
                for used in start..start + count {
                    self.free.remove(&used);
                }
                return start;
            }
            previous = *id;
        }
        let id = self.meta.pgid;
        self.meta.pgid += count;
        id
    }

    fn write_at(&mut self, page: u64, data: &[u8]) -> Result<()> {
        self.file.seek(SeekFrom::Start(page * u64::from(self.meta.page_size)))?;
        self.file.write_all(data)?;
        Ok(())
    }

    /// Writes changed nodes bottom-up, splitting large ones, and returns the root page.
    fn write_tree(&mut self, child: Child) -> Result<u64> {
        let mut nodes = match child {
            Child::Page(id) => return Ok(id),
            Child::Node(node) => self.write_node(node)?,
        };
        while nodes.len() > 1 {
            let parent = Node { leaf: false, items: Items::Branch(nodes) };
            nodes = self.write_split(parent)?;
        }
        match nodes.pop().map(|item| item.child) {
            Some(Child::Page(id)) => Ok(id),
            _ => Err(BoltError::Corrupt("child page is not written")),
        }
    }

    /// Writes a node's changed children and then the node, as one or more pages.
    fn write_node(&mut self, mut node: Node) -> Result<Vec<BranchItem>> {
        if let Items::Branch(items) = &mut node.items {
            let mut written = Vec::with_capacity(items.len());
            for item in items.drain(..) {
                match item.child {
                    Child::Page(_) => written.push(item),
                    Child::Node(child) => written.extend(self.write_node(child)?),
                }
            }
            *items = written;
        }
        self.write_split(node)
    }

    fn write_split(&mut self, node: Node) -> Result<Vec<BranchItem>> {
        let size = self.page_size();
        let mut out = Vec::new();
        for part in node.split(size) {
            let pages = part.size().div_ceil(size);
            let id = self.allocate(pages as u64);
            let mut page = part.encode(id, to_u32(pages - 1)?)?;
            page.resize(pages * size, 0);
            self.write_at(id, &page)?;
            let key = part.first_key().unwrap_or_default().to_vec();
            out.push(BranchItem { key, child: Child::Page(id) });
        }
        Ok(out)
    }

    fn commit(&mut self, root: Bucket, mut freed: Vec<u64>) -> Result<()> {
        self.meta.root = self.write_tree(root.root)?;
        self.meta.sequence = root.sequence;
        if self.meta.freelist != NO_FREELIST {
            let page = self.read_page(self.meta.freelist)?;
            freed.extend(self.meta.freelist..=self.meta.freelist + u64::from(u32_at(&page, 12)?));
        }

        // The freelist may shrink by its own pages, so sizing it first leaves enough room
        let listed = self.free.len() + self.pending.len() + freed.len();
        let bytes = PAGE_HEADER + 8 * (listed + usize::from(listed >= usize::from(u16::MAX)));
        let pages = bytes.div_ceil(self.page_size());
        let id = self.allocate(pages as u64);
        let mut ids: Vec<u64> = self.free.iter().chain(&self.pending).chain(&freed).copied().collect();
        ids.sort_unstable();
        ids.dedup();
        let mut page = Vec::with_capacity(pages * self.page_size());
        let count = u16::try_from(ids.len()).unwrap_or(u16::MAX);
        push_header(&mut page, id, FLAG_FREELIST, count, to_u32(pages - 1)?);
        if count == u16::MAX {
            page.extend((ids.len() as u64).to_ne_bytes());
        }
        ids.iter().for_each(|id| page.extend(id.to_ne_bytes()));
        page.resize(pages * self.page_size(), 0);
        self.write_at(id, &page)?;
        self.meta.freelist = id;

        // Go maps the file into memory and expects every page below the mark to be in it
        let needed = self.meta.pgid * u64::from(self.meta.page_size);
        if self.file.metadata()?.len() < needed {
            self.file.set_len(needed)?;
        }
        self.file.sync_all()?;

        self.meta.txid += 1;
        let meta = self.meta.page();
        self.write_at(self.meta.txid % 2, &meta)?;
        self.file.sync_data()?;

        self.free.extend(std::mem::replace(&mut self.pending, freed));
        Ok(())
    }
}

/// Everything in a database, for tests and tools: bucket path -> key -> value.
pub type Dump = BTreeMap<Vec<String>, BTreeMap<Vec<u8>, Vec<u8>>>;

impl Bolt {
    pub fn dump(&self) -> Result<Dump> {
        let mut inner = self.lock();
        let mut out = Dump::new();
        let mut queue = vec![(Vec::<String>::new(), Child::Page(inner.meta.root))];
        while let Some((path, root)) = queue.pop() {
            let mut items = Vec::new();
            inner.for_each_leaf(root, 0, &mut |item| items.push(item))?;
            let values = out.entry(path.clone()).or_default();
            for item in items {
                if item.flags & BUCKET_LEAF == 0 {
                    values.insert(item.key, item.value);
                    continue;
                }
                let mut child = path.clone();
                child.push(String::from_utf8_lossy(&item.key).into_owned());
                queue.push((child, decode_bucket(&item.value)?.root));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_millis(100);

    fn open(path: &Path) -> Bolt {
        Bolt::open(path, WAIT).unwrap()
    }

    /// Every page must be exactly one of: used by the tree, freelist, free, pending.
    fn check(db: &Bolt) {
        let mut inner = db.lock();
        let mut used = BTreeSet::from([0, 1]);
        let root = inner.meta.root;
        inner.mark_used(root, 0, &mut used).unwrap();
        let list = inner.meta.freelist;
        let page = inner.read_page(list).unwrap();
        for id in list..=list + u64::from(u32_at(&page, 12).unwrap()) {
            assert!(used.insert(id), "freelist page {id} is used by the tree");
        }
        for id in inner.free.iter().chain(&inner.pending) {
            assert!(used.insert(*id), "page {id} is both free and used");
        }
        assert_eq!(used.len() as u64, inner.meta.pgid, "lost pages");
    }

    #[test]
    fn matches_a_map_through_random_changes() {
        // thousands of synced writes: keep them in memory where that is possible
        let dir = tempfile::tempdir_in("/dev/shm").or_else(|_| tempfile::tempdir()).unwrap();
        let path = dir.path().join("t.db");
        let mut model: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut db = open(&path);
        let mut seed = 42u64;
        let mut random = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        for step in 0..1500 {
            let key = format!("{:040x}", random(120));
            if random(3) == 0 {
                db.delete(&["Torrents"], &key).unwrap();
                model.remove(&key);
            } else {
                // from tiny values to ones that need overflow pages
                let len = [3, 200, 1500, 30_000][random(4) as usize];
                let value = vec![step as u8; len + random(50) as usize];
                db.put(&["Torrents"], &key, &value).unwrap();
                model.insert(key, value);
            }
            if step % 100 == 0 {
                check(&db);
                drop(db);
                db = open(&path);
                check(&db);
            }
        }
        let keys: Vec<Vec<u8>> = model.keys().map(|k| k.as_bytes().to_vec()).collect();
        assert_eq!(db.keys(&["Torrents"]).unwrap(), keys);
        for (key, value) in &model {
            assert_eq!(db.get(&["Torrents"], key).unwrap().as_ref(), Some(value));
        }
        for key in model.keys() {
            db.delete(&["Torrents"], key).unwrap();
        }
        assert!(db.keys(&["Torrents"]).unwrap().is_empty());
        check(&db);
    }

    #[test]
    fn failed_writes_lose_no_pages() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let db = open(&path);
        db.put(&["a"], "small", b"1").unwrap();
        let state = || {
            let inner = db.lock();
            (inner.meta.pgid, inner.free.clone(), inner.pending.clone())
        };
        let before = state();
        let file = std::mem::replace(&mut db.lock().file, File::open(&path).unwrap());
        for _ in 0..3 {
            assert!(db.put(&["a"], "large", &[7; 30_000]).is_err());
        }
        assert_eq!(state(), before);
        db.lock().file = file;
        let items: Vec<_> = (0..500).map(|i| (format!("{i}"), vec![7; 100])).collect();
        db.put_all(&["a"], &items).unwrap();
        check(&db);
        assert_eq!(db.keys(&["a"]).unwrap().len(), 501);
        assert_eq!(db.get(&["a"], "77").unwrap().unwrap(), [7; 100]);
        assert!(matches!(db.put_all(&["a"], &[(String::new(), Vec::new())]), Err(BoltError::KeyRequired)));
    }

    #[test]
    fn nested_buckets_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(&dir.path().join("t.db"));
        assert_eq!(db.get(&["a", "b"], "k").unwrap(), None);
        db.delete(&["a", "b"], "k").unwrap();
        db.put(&["a", "b"], "k", b"nested").unwrap();
        db.put(&["a"], "k", b"plain").unwrap();
        db.put(&["other"], "k", b"other").unwrap();
        db.clear(&["a"]).unwrap();
        assert_eq!(db.get(&["a"], "k").unwrap(), None);
        assert_eq!(db.get(&["a", "b"], "k").unwrap().unwrap(), b"nested");
        assert_eq!(db.get(&["other"], "k").unwrap().unwrap(), b"other");
        assert!(matches!(db.put(&["other", "k"], "x", b""), Err(BoltError::NotABucket(_))));
        assert!(matches!(db.put(&["other"], "", b""), Err(BoltError::KeyRequired)));
        check(&db);
    }

    #[test]
    fn a_torn_commit_falls_back_to_the_previous_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let db = open(&path);
        db.put(&["b"], "k", b"old").unwrap();
        db.put(&["b"], "k", b"new").unwrap();
        let meta = db.lock().meta;
        drop(db);
        // damage the meta page of the last commit, as a power loss in the middle of it would
        let mut file = OpenOptions::new().write(true).open(&path).unwrap();
        file.seek(SeekFrom::Start((meta.txid % 2) * u64::from(meta.page_size) + 40)).unwrap();
        file.write_all(&[0xff; 16]).unwrap();
        drop(file);
        let db = open(&path);
        assert_eq!(db.get(&["b"], "k").unwrap().unwrap(), b"old");
        db.put(&["b"], "k", b"again").unwrap();
        check(&db);
    }

    #[test]
    fn second_open_times_out_and_garbage_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let _db = open(&path);
        assert!(matches!(Bolt::open(&path, WAIT), Err(BoltError::Timeout)));

        let bad = dir.path().join("bad.db");
        std::fs::write(&bad, vec![7u8; 20_000]).unwrap();
        assert!(matches!(Bolt::open(&bad, WAIT), Err(BoltError::Invalid)));
        assert_eq!(std::fs::read(&bad).unwrap(), vec![7u8; 20_000], "a foreign file must not be changed");
    }
}

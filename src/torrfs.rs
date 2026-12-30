//! The torrents as a tree of files that can only be read: category, torrent, its folders and files.

use crate::engine::cache::ReaderKind;
use crate::engine::metainfo::TorrentFile;
use crate::library::entry::Entry;
use crate::library::{Found, Library};
use crate::web::api::stream::OpenStream;
use std::collections::HashMap;
use std::sync::Arc;

/// Go gives the folders without a date of their own these, in February 1985
const ROOT_TIME: i64 = 477_033_600;
const CATEGORY_TIME: i64 = 477_033_666;
const NO_CATEGORY: &str = "other";

#[derive(Clone)]
pub struct Tree(Arc<Library>);

#[derive(Clone)]
pub enum Node {
    Root,
    Category(String),
    Folder(Folder),
    File(File),
}

/// A torrent or a folder in it.
#[derive(Clone)]
pub struct Folder {
    torrent: Arc<Found>,
    name: String,
    /// Where it is in the torrent: empty, or a path with a slash at the end
    prefix: String,
}

#[derive(Clone)]
pub struct File {
    entry: Arc<Entry>,
    name: String,
    file: TorrentFile,
}

impl Node {
    pub fn name(&self) -> &str {
        match self {
            Self::Root => "/",
            Self::Category(name) => name,
            Self::Folder(folder) => &folder.name,
            Self::File(file) => &file.name,
        }
    }

    pub fn is_folder(&self) -> bool {
        !matches!(self, Self::File(_))
    }

    /// Unix time
    pub fn modified(&self) -> i64 {
        match self {
            Self::Root => ROOT_TIME,
            Self::Category(_) => CATEGORY_TIME,
            Self::Folder(folder) => folder.torrent.timestamp(),
            Self::File(file) => file.modified(),
        }
    }
}

impl File {
    pub fn size(&self) -> u64 {
        self.file.length
    }

    pub fn modified(&self) -> i64 {
        self.entry.timestamp()
    }

    /// `None` if the torrent has been closed.
    pub fn open(&self, responsive: bool) -> Option<OpenStream> {
        let reader = self.entry.torrent.reader(&self.file, ReaderKind::Stream { responsive })?;
        Some(OpenStream::new(reader, Arc::clone(&self.entry), None))
    }
}

impl Tree {
    pub fn new(library: Arc<Library>) -> Self {
        Self(library)
    }

    /// Finds a node by its path from the root.
    pub async fn open(&self, path: &str) -> Option<Node> {
        let mut node = Node::Root;
        for name in path.split('/').filter(|name| !name.is_empty()) {
            node = self.children(&node).await?.into_iter().find(|child| child.name() == name)?;
        }
        Some(node)
    }

    /// What is in a folder. `None` if it is a file, or nobody has the info of the torrent.
    pub async fn children(&self, node: &Node) -> Option<Vec<Node>> {
        match node {
            Node::Root => Some(self.categories().await),
            Node::Category(name) => Some(self.torrents(name).await),
            Node::Folder(folder) => self.files(folder).await,
            Node::File(_) => None,
        }
    }

    async fn categories(&self) -> Vec<Node> {
        let mut names: Vec<String> = self.0.list().await.iter().map(category).collect();
        names.sort();
        names.dedup();
        names.into_iter().map(Node::Category).collect()
    }

    async fn torrents(&self, name: &str) -> Vec<Node> {
        let only_active = self.0.store.sets().show_fs_active_torr;
        let is_shown = |found: &Found| {
            let is_active = matches!(found, Found::Live(entry) if entry.info().is_some());
            category(found) == name && (is_active || !only_active)
        };
        let torrents: Vec<Found> = self.0.list().await.into_iter().filter(is_shown).collect();
        let titles = torrents.iter().map(|found| (found.details().title, found.hash().to_string()));
        let names = torrent_names(&titles.collect::<Vec<_>>());
        let nodes = torrents.into_iter().zip(names);
        nodes.map(|(found, name)| Node::Folder(Folder { torrent: Arc::new(found), name, prefix: String::new() })).collect()
    }

    /// Starts the torrent if it does not run.
    async fn files(&self, folder: &Folder) -> Option<Vec<Node>> {
        let entry = match &*folder.torrent {
            Found::Live(entry) => Arc::clone(entry),
            Found::Saved(record) => self.0.load(Found::Saved(record.clone())).await?,
        };
        // it goes on in the background if this takes too long
        let is_ready = tokio::time::timeout(self.0.disconnect_timeout(), entry.ready()).await;
        let info = entry.info().filter(|_| is_ready == Ok(true))?;
        let torrent = Arc::new(Found::Live(Arc::clone(&entry)));
        let top = format!("{}/", info.name);
        let mut nodes: Vec<Node> = Vec::new();
        let mut known: HashMap<&str, usize> = HashMap::new();
        for file in &info.files {
            let path = file.path.strip_prefix(&top).unwrap_or(&file.path);
            let Some(path) = path.strip_prefix(&folder.prefix) else { continue };
            let (name, is_folder) = path.split_once('/').map_or((path, false), |(name, _)| (name, true));
            if name.is_empty() {
                continue;
            }
            let node = || match is_folder {
                true => Node::Folder(Folder {
                    torrent: Arc::clone(&torrent),
                    name: name.to_owned(),
                    prefix: format!("{}{name}/", folder.prefix),
                }),
                false => Node::File(File { entry: Arc::clone(&entry), name: name.to_owned(), file: file.clone() }),
            };
            match known.get(name) {
                None => {
                    known.insert(name, nodes.len());
                    nodes.push(node());
                }
                // the last of several files with the same name counts
                Some(at) if !is_folder => nodes[*at] = node(),
                Some(_) => {}
            }
        }
        Some(nodes)
    }
}

fn category(found: &Found) -> String {
    let name = clean_name(&found.details().category);
    if name.is_empty() { NO_CATEGORY.to_owned() } else { name }
}

/// Names for the folders of torrents, given their titles and hashes. Those with the same title are
/// told apart by the hash.
fn torrent_names(torrents: &[(String, String)]) -> Vec<String> {
    let mut names: Vec<String> = torrents.iter().map(|(title, _)| clean_name(title)).collect();
    for (name, (_, hash)) in names.iter_mut().zip(torrents) {
        if name.is_empty() {
            name.clone_from(hash);
        }
    }
    let mut has_hash = vec![false; names.len()];
    loop {
        let mut count: HashMap<&str, usize> = HashMap::new();
        for name in &names {
            *count.entry(name).or_default() += 1;
        }
        // a title can also be the same as a name that has been made here
        let same: Vec<usize> = (0..names.len()).filter(|index| !has_hash[*index] && count[names[*index].as_str()] > 1).collect();
        if same.is_empty() {
            return names;
        }
        for index in same {
            has_hash[index] = true;
            names[index] += &format!(" [{}]", &torrents[index].1[..8]);
        }
    }
}

/// Makes a title fit for a name of a file. The result may be empty.
fn clean_name(name: &str) -> String {
    let name: String = name.chars().filter(|char| !char.is_ascii_control()).collect();
    let name = name.replace(['/', '\\'], "_");
    match name.trim() {
        "." | ".." => String::new(),
        name => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_titles_are_told_apart() {
        let torrents = [("Same", "1"), ("Other", "2"), ("Same", "3"), ("a/b", "4"), ("a_b", "5"), (" ..\n", "6")];
        let torrents = torrents.map(|(title, digit)| (title.to_owned(), digit.repeat(40)));
        let want = ["Same [11111111]", "Other", "Same [33333333]", "a_b [44444444]", "a_b [55555555]", &"6".repeat(40)];
        assert_eq!(torrent_names(&torrents), want);
        let torrents = [("Film", "1"), ("Film", "2"), ("Film [11111111]", "3")].map(|(title, digit)| (title.to_owned(), digit.repeat(40)));
        assert_eq!(torrent_names(&torrents), ["Film [11111111]", "Film [22222222]", "Film [11111111] [33333333]"]);
    }
}

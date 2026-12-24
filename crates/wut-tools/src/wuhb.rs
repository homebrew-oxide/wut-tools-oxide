// SPDX-License-Identifier: GPL-2.0-or-later

//! Writes a WUHB bundle: a RomFS with the program, its metadata and its files.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::elf::put_u32;

const PARTITION_OFFSET: u64 = 0x200;
const EMPTY: u32 = u32::MAX;
const HEADER_SIZE: usize = 80;
const DIR_ENTRY_SIZE: u32 = 0x18;
const FILE_ENTRY_SIZE: u32 = 0x20;
/// The longest path that the original can hold.
const MAX_PATH: usize = 0x300;
/// Offsets within the two tables are 32 bit, and the tables are built in memory.
const MAX_TABLE: u64 = 1 << 28;

/// Where the contents of a file come from.
pub enum Source {
    Bytes(Vec<u8>),
    /// A file and its size when it was listed.
    File(PathBuf, u64),
}

pub enum Node {
    File(Vec<u8>, Source),
    Dir(Vec<u8>, Vec<Node>),
}

impl Node {
    fn name(&self) -> &[u8] {
        let (Self::File(name, _) | Self::Dir(name, _)) = self;
        name
    }
}

/// An error with the message of the original.
pub type Error = String;

fn name_bytes(name: std::ffi::OsString) -> Vec<u8> {
    name.into_encoded_bytes()
}

/// A file of the bundle that is read from disk when the bundle is written.
pub fn file_from_disk(path: &Path, name: &str) -> Result<Node, Error> {
    let size = fs::metadata(path)
        .map_err(|_| format!("Failed to stat {}", path.display()))?
        .len();
    Ok(Node::File(
        name.as_bytes().to_vec(),
        Source::File(path.to_owned(), size),
    ))
}

/// The directory at `path` with everything below it, in the order the system lists it.
pub fn folder_from_path(path: &Path, name: &str) -> Result<Vec<Node>, Error> {
    if path.as_os_str().len() >= MAX_PATH {
        return Err(format!("Path too long: {}", path.display()));
    }
    let mut ancestors = Vec::new();
    let mut entries = 0;
    walk(path, &mut ancestors, &mut entries).map_err(|e| {
        if e.is_empty() {
            format!("Failed to open directory {name}!")
        } else {
            e
        }
    })
}

#[cfg(unix)]
fn identity(metadata: &fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn identity(_: &fs::Metadata) -> Option<(u64, u64)> {
    None
}

fn walk(
    path: &Path,
    ancestors: &mut Vec<(u64, u64)>,
    entries: &mut u64,
) -> Result<Vec<Node>, Error> {
    let failed = || format!("Failed to open directory {}!", path.display());
    let id = fs::metadata(path).ok().as_ref().and_then(identity);
    if let Some(id) = id {
        // Links that lead back up would never end.
        if ancestors.contains(&id) {
            return Err(format!("Directory loop at {}", path.display()));
        }
        ancestors.push(id);
    }
    let mut nodes = Vec::new();
    for entry in fs::read_dir(path).map_err(|_| failed())? {
        let entry = entry.map_err(|_| failed())?;
        let name = entry.file_name();
        // Joined with a slash, as the paths in messages of the original are.
        let mut full = path.as_os_str().to_owned();
        full.push("/");
        full.push(&name);
        if full.len() >= MAX_PATH {
            return Err(format!("Path too long: {}", full.to_string_lossy()));
        }
        let full = PathBuf::from(full);
        *entries += 1;
        if *entries * u64::from(FILE_ENTRY_SIZE) > MAX_TABLE {
            return Err("Too many files".to_owned());
        }
        let metadata =
            fs::metadata(&full).map_err(|_| format!("Failed to stat {}", full.display()))?;
        if metadata.is_dir() {
            let children = walk(&full, ancestors, entries)?;
            nodes.push(Node::Dir(name_bytes(name), children));
        } else if metadata.is_file() {
            let source = Source::File(full, metadata.len());
            nodes.push(Node::File(name_bytes(name), source));
        } else {
            return Err(format!(
                "Invalid FS object type for {}!",
                name.to_string_lossy()
            ));
        }
    }
    if id.is_some() {
        ancestors.pop();
    }
    Ok(nodes)
}

fn align(value: u64, to: u64) -> u64 {
    value.next_multiple_of(to)
}

fn entry_size(base: u32, name: &[u8]) -> u64 {
    u64::from(base) + align(name.len() as u64, 4)
}

#[derive(Default)]
struct Sizes {
    dirs: u32,
    files: u32,
    dir_table: u64,
    file_table: u64,
}

impl Sizes {
    fn add(&mut self, node: &Node) {
        match node {
            Node::File(name, _) => {
                self.files += 1;
                self.file_table += entry_size(FILE_ENTRY_SIZE, name);
            }
            Node::Dir(name, children) => {
                self.dirs += 1;
                self.dir_table += entry_size(DIR_ENTRY_SIZE, name);
                children.iter().for_each(|child| self.add(child));
            }
        }
    }
}

fn hash_table_count(entries: u32) -> u32 {
    if entries < 3 {
        return 3;
    } else if entries < 19 {
        return entries | 1;
    }
    let mut count = entries;
    while [2, 3, 5, 7, 11, 13, 17]
        .iter()
        .any(|p| count.is_multiple_of(*p))
    {
        count += 1;
    }
    count
}

/// The hash of a name below the directory whose entry is at `parent`, ignoring the case of ASCII.
fn path_hash(parent: u32, name: &[u8]) -> u32 {
    name.iter().fold(parent ^ 123_456_789, |hash, c| {
        hash.rotate_right(5) ^ u32::from(c.to_ascii_uppercase())
    })
}

/// A node with its place in the tables.
struct Placed<'a> {
    node: &'a Node,
    entry: u32,
    /// Where the contents of a file stand in the file partition.
    data: u64,
    children: Vec<Placed<'a>>,
}

impl<'a> Placed<'a> {
    fn new(node: &'a Node) -> Self {
        let children = match node {
            Node::Dir(_, children) => children.iter().map(Self::new).collect(),
            Node::File(..) => Vec::new(),
        };
        Self {
            node,
            entry: 0,
            data: 0,
            children,
        }
    }

    fn is_dir(&self) -> bool {
        matches!(self.node, Node::Dir(..))
    }

    /// Directory entries follow each other in the order a tree is walked from the top.
    fn place_dirs(&mut self, offset: &mut u32) {
        self.entry = *offset;
        *offset += entry_size(DIR_ENTRY_SIZE, self.node.name()) as u32;
        for child in self.children.iter_mut().filter(|c| c.is_dir()) {
            child.place_dirs(offset);
        }
    }

    /// The files of all subdirectories come before the files of a directory.
    fn place_files(&mut self, offset: &mut u32, partition: &mut u64) {
        for child in self.children.iter_mut().filter(|c| c.is_dir()) {
            child.place_files(offset, partition);
        }
        for child in &mut self.children {
            if let Node::File(name, source) = child.node {
                *partition = align(*partition, 0x10);
                child.data = *partition;
                *partition += match source {
                    Source::Bytes(bytes) => bytes.len() as u64,
                    Source::File(_, size) => *size,
                };
                child.entry = *offset;
                *offset += entry_size(FILE_ENTRY_SIZE, name) as u32;
            }
        }
    }
}

struct Table {
    hashes: Vec<u32>,
    entries: Vec<u8>,
}

impl Table {
    fn new(count: u32, size: u64) -> Self {
        Self {
            hashes: vec![EMPTY; count as usize],
            entries: vec![0; size as usize],
        }
    }

    /// Puts an entry at the head of the chain of its hash and returns the former head.
    fn chain(&mut self, hash: u32, entry: u32) -> u32 {
        let bucket = (hash % self.hashes.len() as u32) as usize;
        std::mem::replace(&mut self.hashes[bucket], entry)
    }

    fn put(&mut self, at: u32, words: &[u32], name: &[u8]) {
        let entry = &mut self.entries[at as usize..];
        for (i, &word) in words.iter().chain([&(name.len() as u32)]).enumerate() {
            put_u32(entry, i * 4, word);
        }
        let start = words.len() * 4 + 4;
        entry[start..start + name.len()].copy_from_slice(name);
    }
}

fn populate(node: &Placed, parent: u32, sibling: u32, dirs: &mut Table, files: &mut Table) {
    let name = node.node.name();
    match node.node {
        Node::File(_, source) => {
            let next = files.chain(path_hash(parent, name), node.entry);
            let size = match source {
                Source::Bytes(bytes) => bytes.len() as u64,
                Source::File(_, size) => *size,
            };
            let words = [
                parent,
                sibling,
                (node.data >> 32) as u32,
                node.data as u32,
                (size >> 32) as u32,
                size as u32,
                next,
            ];
            files.put(node.entry, &words, name);
        }
        Node::Dir(..) => {
            let next = dirs.chain(path_hash(parent, name), node.entry);
            let first = |dir| {
                node.children
                    .iter()
                    .find(|c| c.is_dir() == dir)
                    .map_or(EMPTY, |c| c.entry)
            };
            dirs.put(
                node.entry,
                &[parent, sibling, first(true), first(false), next],
                name,
            );
            populate_children(node, dirs, files);
        }
    }
}

fn populate_children(node: &Placed, dirs: &mut Table, files: &mut Table) {
    // The next child of the same kind.
    let mut siblings = vec![EMPTY; node.children.len()];
    let mut next = [EMPTY; 2];
    for (i, child) in node.children.iter().enumerate().rev() {
        let kind = usize::from(child.is_dir());
        siblings[i] = next[kind];
        next[kind] = child.entry;
    }
    for (child, sibling) in node.children.iter().zip(siblings) {
        populate(child, node.entry, sibling, dirs, files);
    }
}

/// The path of each file in the order they are written, with its place and contents.
fn file_list<'a>(
    node: &Placed<'a>,
    path: &mut Vec<u8>,
    list: &mut Vec<(Vec<u8>, u64, &'a Source)>,
) {
    for child in &node.children {
        let len = path.len();
        path.push(b'/');
        path.extend_from_slice(child.node.name());
        match child.node {
            Node::File(_, source) => list.push((path.clone(), child.data, source)),
            Node::Dir(..) => file_list(child, path, list),
        }
        path.truncate(len);
    }
}

/// Writes the bundle of the tree under `children` to `output`, and the progress to `log`.
pub fn write(children: Vec<Node>, output: &Path, log: &mut dyn Write) -> Result<(), Error> {
    let root = Node::Dir(Vec::new(), children);
    // The original counts the root twice, which leaves an empty entry at the end of the table.
    let mut sizes = Sizes {
        dirs: 1,
        dir_table: u64::from(DIR_ENTRY_SIZE),
        ..Sizes::default()
    };
    sizes.add(&root);
    if sizes.dir_table > MAX_TABLE || sizes.file_table > MAX_TABLE {
        return Err("Too many files".to_owned());
    }
    let mut dirs = Table::new(hash_table_count(sizes.dirs), sizes.dir_table);
    let mut files = Table::new(hash_table_count(sizes.files), sizes.file_table);

    let _ = writeln!(log, "Calculating metadata...");
    let mut placed = Placed::new(&root);
    placed.place_dirs(&mut 0);
    let mut partition = 0;
    placed.place_files(&mut 0, &mut partition);
    let _ = writeln!(log, "Updating sibling and child entries...");
    let _ = writeln!(log, "Populating data...");
    // The root has no name, is its own parent and hashes as if below nothing.
    let next = dirs.chain(path_hash(0, b""), 0);
    let first = |dir| {
        placed
            .children
            .iter()
            .find(|c| c.is_dir() == dir)
            .map_or(EMPTY, |c| c.entry)
    };
    dirs.put(0, &[0, EMPTY, first(true), first(false), next], b"");
    populate_children(&placed, &mut dirs, &mut files);

    let tables = align(partition + PARTITION_OFFSET, 4);
    let dir_hash_size = 4 * dirs.hashes.len() as u64;
    let file_hash_size = 4 * files.hashes.len() as u64;
    let mut header = b"WUHB".to_vec();
    header.extend_from_slice(&(HEADER_SIZE as u32).to_be_bytes());
    let dir_table_at = tables + dir_hash_size;
    let file_hash_at = dir_table_at + sizes.dir_table;
    for value in [
        tables,
        dir_hash_size,
        dir_table_at,
        sizes.dir_table,
        file_hash_at,
        file_hash_size,
        file_hash_at + file_hash_size,
        sizes.file_table,
        PARTITION_OFFSET,
    ] {
        header.extend_from_slice(&value.to_be_bytes());
    }

    let mut out =
        File::create(output).map_err(|_| format!("Failed to open {}!", output.display()))?;
    let failed = |_: io::Error| "Failed to write to output!".to_owned();
    let _ = writeln!(log, "Writing header...");
    out.write_all(&header).map_err(failed)?;

    let mut list = Vec::new();
    file_list(&placed, &mut Vec::new(), &mut list);
    for (name, data, source) in list {
        let _ = log.write_all(b"Writing ");
        let _ = log.write_all(&name);
        let _ = log.write_all(b"...\n");
        out.seek(SeekFrom::Start(PARTITION_OFFSET + data))
            .map_err(failed)?;
        match source {
            Source::Bytes(bytes) => out.write_all(bytes).map_err(failed)?,
            Source::File(path, size) => {
                let input = File::open(path)
                    .map_err(|_| format!("Failed to open {}!", String::from_utf8_lossy(&name)))?;
                let copied = io::copy(&mut input.take(*size), &mut out).map_err(failed)?;
                if copied != *size {
                    return Err(format!("Failed to read from {}!", path.display()));
                }
            }
        }
    }

    out.seek(SeekFrom::Start(tables)).map_err(failed)?;
    for (name, table) in [("dir", &dirs), ("file", &files)] {
        let hashes: Vec<u8> = table.hashes.iter().flat_map(|h| h.to_be_bytes()).collect();
        for (part, bytes) in [("hash_table", &hashes), ("table", &table.entries)] {
            let _ = writeln!(log, "Writing {name}_{part}...");
            out.write_all(bytes).map_err(failed)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // The expected values are those of the bundle the original writes.
    #[test]
    fn writes_the_bundle_of_the_original() {
        let bytes = |name: &str, data: &[u8]| Node::File(name.into(), Source::Bytes(data.to_vec()));
        let dir = |name: &str, children| Node::Dir(name.into(), children);
        let ini = b"[menu]\nlongname=Long\nshortname=S\nauthor=me\n";
        let tree = vec![
            dir("code", vec![bytes("root.rpx", b"rpx")]),
            dir("meta", vec![bytes("meta.ini", ini)]),
            dir(
                "content",
                vec![dir("sub", vec![bytes("Data.bin", b"0123456789abcdefg")])],
            ),
        ];
        let path = std::env::temp_dir().join(format!("wuhb-test-{}", std::process::id()));
        write(tree, &path, &mut io::sink()).unwrap();
        let bundle = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!((bundle.len(), crc32fast::hash(&bundle)), (920, 0x407b_3b92));
    }
}

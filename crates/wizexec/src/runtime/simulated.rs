use std::collections::BTreeMap;
use std::io;

use super::files::{
    ENTRY_IS_LINK, FsFailure, FsOutcome, FsReply, FsRequest, Handle, HostPath, Kind, Metadata,
    OpenMode, Removal, bound_remainder, parts, split_leaf,
};
use super::{READ_CHUNK, SimulationDriver, gone};

const MAX_LINKS: usize = 40;

#[derive(Debug)]
enum Open {
    Dir(String),
    File {
        path: String,
        node: Option<u64>,
        at: usize,
        readable: bool,
        writable: bool,
        append: bool,
        locked: bool,
    },
}

#[derive(Debug)]
struct Node {
    modified_ms: i64,
    read_only: bool,
}

#[derive(Debug, Default)]
pub(super) struct Handles {
    next: Handle,
    open: BTreeMap<Handle, Open>,
    nodes: BTreeMap<String, u64>,
    metadata: BTreeMap<u64, Node>,
    live_files: BTreeMap<u64, String>,
    unlinked_files: BTreeMap<u64, Vec<u8>>,
    last_node: u64,
    initial_ms: Option<i64>,
}

impl Handles {
    pub(super) fn open_files(&self) -> usize {
        self.open
            .values()
            .filter(|open| matches!(open, Open::File { .. }))
            .count()
    }

    pub(super) fn release_directory(&mut self, handle: Handle) {
        if matches!(self.open.get(&handle), Some(Open::Dir(_))) {
            self.open.remove(&handle);
        }
    }

    pub(super) fn release_directories(&mut self) {
        self.open
            .retain(|_, open| matches!(open, Open::File { .. }));
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir == "/" {
        format!("/{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn parent(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) | None => "/",
        Some((parent, _)) => parent,
    }
}

fn failure(kind: io::ErrorKind, message: impl Into<String>) -> FsFailure {
    FsFailure::Io(io::Error::new(kind, message.into()))
}

impl SimulationDriver {
    pub(super) fn begin_simulation(&mut self) {
        self.handles.initial_ms.get_or_insert(self.now_ms);
    }

    #[expect(clippy::too_many_lines, reason = "one arm per driver request")]
    pub(super) fn sim_fs(&mut self, request: &FsRequest) -> FsOutcome {
        match request {
            FsRequest::OpenDir {
                parent,
                path,
                bounds,
            } => {
                let target = match parent {
                    Some(parent) => {
                        let root = self.dir_path(*parent)?;
                        self.resolve(&root, path.to_str()?)?
                    }
                    None => self.ambient(path, bounds)?,
                };
                if !self.is_directory(&target) {
                    return Err(self.not_a_directory(&target));
                }
                Ok(FsReply::Handle(self.adopt(Open::Dir(target))))
            }
            FsRequest::ReadFile { dir, path } => {
                let target = self.beneath(*dir, path)?;
                Ok(FsReply::Bytes(self.load(&target)?))
            }
            FsRequest::WriteFile { dir, path, bytes } => {
                let target = self.beneath(*dir, path)?;
                self.store(target, bytes)?;
                Ok(FsReply::Done)
            }
            FsRequest::ListDir { dir, path } => {
                let target = self.beneath(*dir, path)?;
                Ok(FsReply::Names(self.list_directory(&target)?))
            }
            FsRequest::Open { dir, path, mode } => {
                let reads = matches!(mode, OpenMode::Read | OpenMode::Entry);
                let target = if matches!(mode, OpenMode::Entry | OpenMode::CreateNew) {
                    self.entry(*dir, path)?
                } else {
                    self.beneath(*dir, path)?
                };
                let exists = self.files.contains_key(&target);
                match mode {
                    OpenMode::Read => {
                        self.load(&target)?;
                    }
                    OpenMode::Entry if self.links.contains_key(&target) => {
                        return Err(failure(io::ErrorKind::Other, ENTRY_IS_LINK));
                    }
                    OpenMode::Entry => {
                        if !exists && !self.others.contains(&target) && !self.is_directory(&target)
                        {
                            return Err(failure(io::ErrorKind::NotFound, target));
                        }
                    }
                    OpenMode::CreateNew
                        if exists
                            || self.links.contains_key(&target)
                            || self.others.contains(&target)
                            || self.is_directory(&target) =>
                    {
                        return Err(failure(io::ErrorKind::AlreadyExists, target));
                    }
                    OpenMode::Truncate | OpenMode::CreateNew => self.store(target.clone(), &[])?,
                    OpenMode::Append if !exists => self.store(target.clone(), &[])?,
                    OpenMode::Append => {}
                }
                let node = self.files.contains_key(&target).then(|| self.node(&target));
                Ok(FsReply::Handle(self.adopt(Open::File {
                    path: target,
                    node,
                    at: 0,
                    readable: reads,
                    writable: !reads,
                    append: *mode == OpenMode::Append,
                    locked: false,
                })))
            }
            FsRequest::CreatePrivate { dir, path } => {
                let target = self.entry(*dir, path)?;
                if self.files.contains_key(&target)
                    || self.links.contains_key(&target)
                    || self.others.contains(&target)
                    || self.is_directory(&target)
                {
                    return Err(failure(io::ErrorKind::AlreadyExists, target));
                }
                self.store(target.clone(), &[])?;
                let node = Some(self.node(&target));
                Ok(FsReply::Handle(self.adopt(Open::File {
                    path: target,
                    node,
                    at: 0,
                    readable: false,
                    writable: true,
                    append: false,
                    locked: false,
                })))
            }
            FsRequest::Read { file, max } => {
                let (path, node, at, readable) = match self.handles.open.get(file) {
                    Some(Open::File {
                        path,
                        node,
                        at,
                        readable,
                        ..
                    }) => (path.clone(), *node, *at, *readable),
                    _ => return Err(Self::unknown(*file)),
                };
                if !readable {
                    return Err(failure(
                        io::ErrorKind::PermissionDenied,
                        "not open for reading",
                    ));
                }
                let data = match node {
                    Some(node) => self.file_bytes(node)?.to_vec(),
                    None => self.load(&path)?,
                };
                let end = data
                    .len()
                    .min(at.saturating_add((*max).min(READ_CHUNK) as usize));
                let chunk = data[at.min(end)..end].to_vec();
                if let Some(Open::File { at, .. }) = self.handles.open.get_mut(file) {
                    *at = end;
                }
                Ok(FsReply::Bytes(chunk))
            }
            FsRequest::Write { file, bytes } => {
                let (node, at, writable, append) = match self.handles.open.get(file) {
                    Some(Open::File {
                        node,
                        at,
                        writable,
                        append,
                        ..
                    }) => (*node, *at, *writable, *append),
                    _ => return Err(Self::unknown(*file)),
                };
                if !writable {
                    return Err(failure(
                        io::ErrorKind::PermissionDenied,
                        "not open for writing",
                    ));
                }
                let node = node.ok_or_else(|| failure(io::ErrorKind::NotFound, "file"))?;
                let mut data = self.file_bytes(node)?.to_vec();
                let start = if append { data.len() } else { at };
                if data.len() < start + bytes.len() {
                    data.resize(start + bytes.len(), 0);
                }
                data[start..start + bytes.len()].copy_from_slice(bytes);
                self.write_node(node, &data)?;
                if let Some(Open::File { at, .. }) = self.handles.open.get_mut(file) {
                    *at = start + bytes.len();
                }
                Ok(FsReply::Count(bytes.len() as u64))
            }
            FsRequest::Sync { file } => match self.handles.open.get(file) {
                Some(Open::File { .. }) => Ok(FsReply::Done),
                _ => Err(Self::unknown(*file)),
            },
            FsRequest::FileStat { file } => match self.handles.open.get(file) {
                Some(Open::File {
                    node: Some(node), ..
                }) => self.file_metadata(*node).map(FsReply::Metadata),
                Some(Open::File { path, .. }) => self.describe(path.clone()),
                _ => Err(Self::unknown(*file)),
            },
            FsRequest::Stat { dir, path, follow } => {
                let target = if *follow {
                    self.beneath(*dir, path)?
                } else {
                    self.entry(*dir, path)?
                };
                self.describe(target)
            }
            FsRequest::Canonical { dir, path, follow } => {
                let root = match dir {
                    Some(dir) => self.dir_path(*dir)?,
                    None => "/".to_string(),
                };
                let text = path.to_str()?;
                let target = if let Some((above, name)) = split_leaf(text).filter(|_| !follow) {
                    let target = join(&self.walk(&root, above, dir.is_some())?, name);
                    if !self.is_directory(parent(&target)) {
                        return Err(self.not_a_directory(parent(&target)));
                    }
                    target
                } else {
                    let target = self.walk(&root, text, dir.is_some())?;
                    if !self.files.contains_key(&target)
                        && !self.others.contains(&target)
                        && !self.is_directory(&target)
                    {
                        return Err(failure(io::ErrorKind::NotFound, target));
                    }
                    target
                };
                Ok(FsReply::Path(match dir {
                    Some(_) if target == root => ".".to_string(),
                    Some(_) => target[root.len()..].trim_start_matches('/').to_string(),
                    None => target,
                }))
            }
            FsRequest::Mkdir {
                dir,
                path,
                all: false,
            } => {
                let target = self.entry(*dir, path)?;
                if self.files.contains_key(&target)
                    || self.is_directory(&target)
                    || self.links.contains_key(&target)
                    || self.others.contains(&target)
                {
                    return Err(failure(io::ErrorKind::AlreadyExists, target));
                }
                if !self.is_directory(parent(&target)) {
                    return Err(self.not_a_directory(parent(&target)));
                }
                self.directories.insert(target.clone());
                let node = self.node(&target);
                self.handles.metadata.get_mut(&node).unwrap().modified_ms = self.now_ms;
                Ok(FsReply::Done)
            }
            FsRequest::Mkdir {
                dir,
                path,
                all: true,
            } => {
                let target = self.beneath(*dir, path)?;
                if self.files.contains_key(&target) {
                    return Err(failure(io::ErrorKind::AlreadyExists, target));
                }
                self.refuse_non_file(&target).or_else(|error| {
                    if error.kind() == io::ErrorKind::IsADirectory {
                        Ok(())
                    } else {
                        Err(error)
                    }
                })?;
                let mut built = String::new();
                for part in target.split('/').filter(|part| !part.is_empty()) {
                    built = format!("{built}/{part}");
                    if !self.is_directory(&built) {
                        self.directories.insert(built.clone());
                        let node = self.node(&built);
                        self.handles.metadata.get_mut(&node).unwrap().modified_ms = self.now_ms;
                    }
                }
                Ok(FsReply::Done)
            }
            FsRequest::Remove { dir, path, what } => {
                let target = self.named_entry(*dir, path)?;
                if *what == Removal::Dir {
                    if self.files.contains_key(&target)
                        || self.links.contains_key(&target)
                        || self.others.contains(&target)
                    {
                        return Err(failure(io::ErrorKind::NotADirectory, target));
                    }
                    if !self.list_directory(&target)?.is_empty() {
                        return Err(failure(io::ErrorKind::DirectoryNotEmpty, target));
                    }
                    self.directories.remove(&target);
                    self.forget_entry(&target);
                    return Ok(FsReply::Done);
                }
                if self.links.contains_key(&target)
                    || (*what == Removal::File && self.others.contains(&target))
                {
                    self.forget_entry(&target);
                    return Ok(FsReply::Done);
                }
                if *what == Removal::Tree {
                    if self.files.contains_key(&target) || self.others.contains(&target) {
                        return Err(failure(io::ErrorKind::NotADirectory, target));
                    }
                    if !self.is_directory(&target) {
                        return Err(failure(io::ErrorKind::NotFound, target));
                    }
                    self.keep_parent(&target);
                    let prefix = format!("{target}/");
                    let removed: Vec<_> = self
                        .files
                        .keys()
                        .filter(|name| name.starts_with(&prefix))
                        .cloned()
                        .collect();
                    for name in &removed {
                        self.retire_file(name);
                    }
                    self.files
                        .retain(|name, _| name != &target && !name.starts_with(&prefix));
                    self.directories
                        .retain(|name| name != &target && !name.starts_with(&prefix));
                    self.links.retain(|name, _| !name.starts_with(&prefix));
                    self.others.retain(|name| !name.starts_with(&prefix));
                    let removed_nodes: Vec<_> = self
                        .handles
                        .nodes
                        .iter()
                        .filter(|(name, _)| name.starts_with(&prefix) || name.as_str() == target)
                        .map(|(name, node)| (name.clone(), *node))
                        .collect();
                    for (name, node) in removed_nodes {
                        self.handles.nodes.remove(&name);
                        if !self.handles.unlinked_files.contains_key(&node) {
                            self.handles.metadata.remove(&node);
                        }
                    }
                    self.read_only
                        .retain(|name| !name.starts_with(&prefix) && name != &target);
                    return Ok(FsReply::Done);
                }
                if self.is_directory(&target) {
                    return Err(failure(io::ErrorKind::IsADirectory, target));
                }
                if !self.files.contains_key(&target) {
                    return Err(failure(io::ErrorKind::NotFound, target));
                }
                self.retire_file(&target);
                self.files.remove(&target);
                self.read_only.remove(&target);
                Ok(FsReply::Done)
            }
            FsRequest::Replace {
                dir,
                path,
                bytes,
                expected,
            } => {
                let target = self.entry(*dir, path)?;
                let found = match self.measure(target.clone()) {
                    Ok(found) => Some(found),
                    Err(FsFailure::Io(error)) if error.kind() == io::ErrorKind::NotFound => None,
                    Err(other) => return Err(other),
                };
                super::files::check_replacement(&target, found.as_ref(), expected.as_ref())?;
                if found.is_some() {
                    self.retire_file(&target);
                    self.files.remove(&target);
                }
                self.store(target, bytes)?;
                Ok(FsReply::Done)
            }
            FsRequest::Rename { dir, from, to } => {
                let source = self.named_entry(*dir, from)?;
                let target = self.named_entry(*dir, to)?;
                let kind = self.measure(source.clone())?.kind;
                if source == target {
                    return Ok(FsReply::Done);
                }
                if kind == Kind::Dir {
                    return self.rename_directory(&source, &target);
                }
                if self.is_directory(&target) {
                    return Err(failure(io::ErrorKind::IsADirectory, target));
                }
                if !self.is_directory(parent(&target)) {
                    return Err(self.not_a_directory(parent(&target)));
                }
                if self.files.contains_key(&target) {
                    self.retire_file(&target);
                    self.files.remove(&target);
                }
                self.forget_entry(&target);
                self.keep_parent(&source);
                let node = self.handles.nodes.remove(&source).expect("measured entry");
                self.handles.nodes.insert(target.clone(), node);
                if self.read_only.remove(&source) {
                    self.read_only.insert(target.clone());
                }
                match kind {
                    Kind::File => {
                        let bytes = self.files.remove(&source).expect("measured file");
                        self.handles.live_files.insert(node, target.clone());
                        self.files.insert(target, bytes);
                    }
                    Kind::Link => {
                        let link = self.links.remove(&source).expect("measured link");
                        self.links.insert(target, link);
                    }
                    Kind::Other => {
                        self.others.remove(&source);
                        self.others.insert(target);
                    }
                    Kind::Dir => unreachable!(),
                }
                Ok(FsReply::Done)
            }
            FsRequest::Lock { file } => {
                let Some(Open::File { path, node, .. }) = self.handles.open.get(file) else {
                    return Err(Self::unknown(*file));
                };
                let held = self.handles.open.iter().any(|(other, open)| {
                    other != file
                        && matches!(open, Open::File { path: held_path, node: held_node, locked: true, .. }
                            if node.map_or(held_node.is_none() && held_path == path, |node| *held_node == Some(node)))
                });
                if !held && let Some(Open::File { locked, .. }) = self.handles.open.get_mut(file) {
                    *locked = true;
                }
                Ok(FsReply::Flag(!held))
            }
            FsRequest::Close { handle } => {
                let closed = self.handles.open.remove(handle);
                if let Some(Open::File {
                    node: Some(node), ..
                }) = closed
                    && !self.handles.open.values().any(
                        |open| matches!(open, Open::File { node: Some(held), .. } if *held == node),
                    )
                {
                    self.handles.unlinked_files.remove(&node);
                    if !self.handles.live_files.contains_key(&node) {
                        self.handles.metadata.remove(&node);
                    }
                }
                Ok(FsReply::Done)
            }
        }
    }

    /// Moves a directory and everything below it; the target may be absent or an empty directory.
    fn rename_directory(&mut self, source: &str, target: &str) -> FsOutcome {
        let inside = format!("{source}/");
        if source == "/" || target.starts_with(&inside) {
            return Err(failure(io::ErrorKind::InvalidInput, target));
        }
        if self.files.contains_key(target)
            || self.links.contains_key(target)
            || self.others.contains(target)
        {
            return Err(failure(io::ErrorKind::NotADirectory, target));
        }
        if self
            .list_directory(target)
            .is_ok_and(|names| !names.is_empty())
        {
            return Err(failure(io::ErrorKind::DirectoryNotEmpty, target));
        }
        if !self.is_directory(parent(target)) {
            return Err(failure(io::ErrorKind::NotFound, target));
        }
        self.forget_entry(target);
        self.keep_parent(source);
        let moved = |name: String| -> String {
            if name == source {
                target.to_string()
            } else if let Some(rest) = name.strip_prefix(&inside) {
                format!("{target}/{rest}")
            } else {
                name
            }
        };
        self.files = std::mem::take(&mut self.files)
            .into_iter()
            .map(|(name, bytes)| (moved(name), bytes))
            .collect();
        self.directories = std::mem::take(&mut self.directories)
            .into_iter()
            .map(&moved)
            .collect();
        self.links = std::mem::take(&mut self.links)
            .into_iter()
            .map(|(name, link)| (moved(name), link))
            .collect();
        self.others = std::mem::take(&mut self.others)
            .into_iter()
            .map(&moved)
            .collect();
        self.handles.nodes = std::mem::take(&mut self.handles.nodes)
            .into_iter()
            .map(|(name, node)| (moved(name), node))
            .collect();
        for open in self.handles.open.values_mut() {
            if let Open::Dir(path) = open {
                *path = moved(std::mem::take(path));
            }
        }
        for path in self.handles.live_files.values_mut() {
            *path = moved(std::mem::take(path));
        }
        self.read_only = std::mem::take(&mut self.read_only)
            .into_iter()
            .map(moved)
            .collect();
        Ok(FsReply::Done)
    }

    fn describe(&mut self, target: String) -> FsOutcome {
        self.measure(target).map(FsReply::Metadata)
    }

    fn measure(&mut self, target: String) -> Result<Metadata, FsFailure> {
        let (kind, size) = if let Some(link) = self.links.get(&target) {
            (Kind::Link, link.len())
        } else if self.others.contains(&target) {
            (Kind::Other, 0)
        } else if self.is_directory(&target) {
            (Kind::Dir, 0)
        } else if let Some(bytes) = self.files.get(&target) {
            (Kind::File, bytes.len())
        } else {
            return Err(failure(io::ErrorKind::NotFound, target));
        };
        let identity = self.node(&target);
        let modified_ms = self.handles.metadata[&identity].modified_ms;
        Ok(Metadata {
            kind,
            size: size as u64,
            modified_ms,
            identity: format!("sim:{identity}"),
            read_only: self.read_only.contains(&target),
        })
    }

    fn adopt(&mut self, open: Open) -> Handle {
        self.handles.next += 1;
        self.handles.open.insert(self.handles.next, open);
        self.handles.next
    }

    fn unknown(handle: Handle) -> FsFailure {
        FsFailure::Io(gone(handle))
    }

    fn dir_path(&self, handle: Handle) -> Result<String, FsFailure> {
        match self.handles.open.get(&handle) {
            Some(Open::Dir(path)) => Ok(path.clone()),
            _ => Err(Self::unknown(handle)),
        }
    }

    fn beneath(&self, dir: Handle, path: &HostPath) -> Result<String, FsFailure> {
        let root = self.dir_path(dir)?;
        self.resolve(&root, path.to_str()?)
    }

    /// The entry `path` names beneath `dir`, a link at its last name not followed.
    fn entry(&self, dir: Handle, path: &HostPath) -> Result<String, FsFailure> {
        let root = self.dir_path(dir)?;
        let text = path.to_str()?;
        let (parent, last) = text.rsplit_once('/').unwrap_or(("", text));
        if matches!(last, "" | "." | "..") {
            return self.resolve(&root, text);
        }
        Ok(join(&self.resolve(&root, parent)?, last))
    }

    fn named_entry(&self, dir: Handle, path: &HostPath) -> Result<String, FsFailure> {
        let text = path.to_str()?.trim_end_matches('/');
        let target = self.entry(dir, &HostPath::from(text))?;
        if matches!(text.rsplit('/').next(), Some("" | "." | "..")) {
            return Err(failure(io::ErrorKind::InvalidInput, target));
        }
        Ok(target)
    }

    fn keep_parent(&mut self, path: &str) {
        let directory = parent(path);
        if directory != "/" {
            self.directories.insert(directory.to_string());
        }
    }

    fn forget_entry(&mut self, path: &str) {
        self.keep_parent(path);
        self.links.remove(path);
        self.others.remove(path);
        self.read_only.remove(path);
        if let Some(node) = self.handles.nodes.remove(path) {
            self.handles.metadata.remove(&node);
        }
    }

    fn node(&mut self, path: &str) -> u64 {
        if let Some(&node) = self.handles.nodes.get(path) {
            return node;
        }
        self.handles.last_node += 1;
        let node = self.handles.last_node;
        self.handles.nodes.insert(path.to_string(), node);
        self.handles.metadata.insert(
            node,
            Node {
                modified_ms: self.handles.initial_ms.unwrap_or(self.now_ms),
                read_only: self.read_only.contains(path),
            },
        );
        if self.files.contains_key(path) {
            self.handles.live_files.insert(node, path.to_string());
        }
        node
    }

    fn file_bytes(&self, node: u64) -> io::Result<&[u8]> {
        if let Some(path) = self.handles.live_files.get(&node) {
            self.files.get(path).map(Vec::as_slice)
        } else {
            self.handles.unlinked_files.get(&node).map(Vec::as_slice)
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("file identity {node}")))
    }

    fn file_metadata(&self, node: u64) -> Result<Metadata, FsFailure> {
        let bytes = self.file_bytes(node)?;
        let found = &self.handles.metadata[&node];
        Ok(Metadata {
            kind: Kind::File,
            size: bytes.len() as u64,
            modified_ms: found.modified_ms,
            identity: format!("sim:{node}"),
            read_only: found.read_only,
        })
    }

    fn retire_file(&mut self, path: &str) {
        self.keep_parent(path);
        let node = self.node(path);
        self.handles.nodes.remove(path);
        self.handles.live_files.remove(&node);
        if self
            .handles
            .open
            .values()
            .any(|open| matches!(open, Open::File { node: Some(held), .. } if *held == node))
        {
            self.handles
                .unlinked_files
                .insert(node, self.files[path].clone());
        } else {
            self.handles.metadata.remove(&node);
        }
    }

    fn write_node(&mut self, node: u64, bytes: &[u8]) -> io::Result<()> {
        if self.handles.metadata[&node].read_only {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "file"));
        }
        if let Some(path) = self.handles.live_files.get(&node).cloned() {
            self.store(path, bytes)
        } else {
            self.handles.unlinked_files.insert(node, bytes.to_vec());
            self.handles.metadata.get_mut(&node).unwrap().modified_ms = self.now_ms;
            Ok(())
        }
    }

    fn not_a_directory(&self, path: &str) -> FsFailure {
        if self.files.contains_key(path) {
            failure(io::ErrorKind::NotADirectory, path)
        } else {
            failure(io::ErrorKind::NotFound, path)
        }
    }

    fn ambient(&self, path: &HostPath, bounds: &[String]) -> Result<String, FsFailure> {
        let path = path.to_str()?;
        let opened = if bounds.is_empty() {
            let wanted = parts("/", path).ok_or_else(|| FsFailure::Escape(path.to_string()))?;
            self.resolve("/", &wanted.join("/"))?
        } else {
            self.within_bounds(path, bounds)?
        };
        self.ambient_root(&opened)?;
        Ok(opened)
    }

    fn within_bounds(&self, path: &str, bounds: &[String]) -> Result<String, FsFailure> {
        let mut first = None;
        for bound in bounds {
            let Some(rest) = bound_remainder("/", bound, path) else {
                continue;
            };
            let named = parts("/", bound).ok_or_else(|| FsFailure::Escape(bound.clone()))?;
            let beneath = self
                .resolve("/", &named.join("/"))
                .and_then(|root| self.ambient_root(&root).map(|()| root))
                .and_then(|root| self.resolve(&root, &rest));
            match beneath {
                Ok(opened) => return Ok(opened),
                Err(failure) => {
                    first.get_or_insert(failure);
                }
            }
        }
        Err(first.unwrap_or_else(|| {
            FsFailure::Escape(format!("{path:?} is outside every granted directory"))
        }))
    }

    fn ambient_root(&self, path: &str) -> Result<(), FsFailure> {
        let allowed = self
            .roots
            .iter()
            .any(|root| root == "/" || path == root || path.starts_with(&format!("{root}/")));
        if allowed {
            Ok(())
        } else {
            Err(failure(
                io::ErrorKind::PermissionDenied,
                format!("{path}: the simulated host grants no access there"),
            ))
        }
    }

    fn resolve(&self, root: &str, relative: &str) -> Result<String, FsFailure> {
        self.walk(root, relative, true)
    }

    /// `relative` resolved from `root`; `confined`, a `..` that would leave `root` escapes, and otherwise, as at
    /// a host's own root, the root is its own parent.
    fn walk(&self, root: &str, relative: &str, confined: bool) -> Result<String, FsFailure> {
        let mut pending: Vec<String> = relative.split('/').rev().map(str::to_string).collect();
        let mut current = root.to_string();
        let mut hops = 0;
        while let Some(part) = pending.pop() {
            match part.as_str() {
                "" | "." => continue,
                ".." => {
                    if current == root && !confined {
                        continue;
                    }
                    if current == root {
                        return Err(FsFailure::Escape(format!("{relative:?} leaves {root}")));
                    }
                    current = parent(&current).to_string();
                    continue;
                }
                _ => {}
            }
            let next = join(&current, &part);
            let Some(target) = self.links.get(&next) else {
                current = next;
                continue;
            };
            hops += 1;
            if hops > MAX_LINKS {
                return Err(failure(
                    io::ErrorKind::Other,
                    "too many levels of symbolic links",
                ));
            }
            if target.starts_with('/') {
                if root != "/" {
                    return Err(FsFailure::Escape(format!(
                        "{next} leads outside the directory"
                    )));
                }
                current = "/".to_string();
            }
            pending.extend(target.split('/').rev().map(str::to_string));
        }
        Ok(current)
    }

    /// A file's bytes; a simulated pipe or device has no end to read to, so reading one fails.
    pub(super) fn load(&self, path: &str) -> io::Result<Vec<u8>> {
        self.refuse_non_file(path)?;
        if self.others.contains(path) {
            return Err(io::Error::other(format!(
                "{path} is neither a file nor a directory"
            )));
        }
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path))
    }

    pub(super) fn store(&mut self, path: String, bytes: &[u8]) -> io::Result<()> {
        self.refuse_non_file(&path)?;
        if self.read_only.contains(&path) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, path));
        }
        let parent_missing = path
            .rsplit_once('/')
            .is_some_and(|(parent, _)| !parent.is_empty() && !self.is_directory(parent));
        if parent_missing {
            return Err(io::Error::new(io::ErrorKind::NotFound, path));
        }
        let node = self.node(&path);
        self.handles.metadata.get_mut(&node).unwrap().modified_ms = self.now_ms;
        self.files.insert(path.clone(), bytes.to_vec());
        self.handles.live_files.insert(node, path);
        Ok(())
    }
}

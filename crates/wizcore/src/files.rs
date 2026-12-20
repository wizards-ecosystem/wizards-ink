use crate::HostError;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenMode {
    Read,
    Entry,
    Truncate,
    Append,
    CreateNew,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Removal {
    File,
    Dir,
    Tree,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Dir,
    Link,
    Other,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Metadata {
    pub kind: Kind,
    pub size: u64,
    pub modified_ms: i64,
    pub identity: String,
    pub read_only: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Request {
    OpenDir {
        parent: Option<u64>,
        path: String,
        bounds: Vec<String>,
    },
    ReadFile {
        dir: u64,
        path: String,
    },
    WriteFile {
        dir: u64,
        path: String,
        bytes: Vec<u8>,
    },
    ListDir {
        dir: u64,
        path: String,
    },
    Open {
        dir: u64,
        path: String,
        mode: OpenMode,
    },
    CreatePrivate {
        dir: u64,
        path: String,
    },
    Read {
        file: u64,
        max: u64,
    },
    Write {
        file: u64,
        bytes: Vec<u8>,
    },
    Sync {
        file: u64,
    },
    FileStat {
        file: u64,
    },
    Stat {
        dir: u64,
        path: String,
        follow: bool,
    },
    Canonical {
        dir: Option<u64>,
        path: String,
        follow: bool,
    },
    Mkdir {
        dir: u64,
        path: String,
        all: bool,
    },
    Remove {
        dir: u64,
        path: String,
        what: Removal,
    },
    Replace {
        dir: u64,
        path: String,
        bytes: Vec<u8>,
        expected: Option<Metadata>,
    },
    Rename {
        dir: u64,
        from: String,
        to: String,
    },
    Lock {
        file: u64,
    },
    Close {
        handle: u64,
    },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Reply {
    Handle(u64),
    Bytes(Vec<u8>),
    Names(Vec<String>),
    Count(u64),
    Flag(bool),
    Metadata(Metadata),
    Path(String),
    Done,
}

#[derive(Clone, Debug)]
pub enum Failure {
    Io(HostError),
    Escape(String),
    Unsupported(String),
    Changed(String),
    Unsynced(String),
}

pub trait Files {
    fn fs(&mut self, request: Request) -> Result<Reply, Failure>;
    fn release_directory(&mut self, handle: u64);
}

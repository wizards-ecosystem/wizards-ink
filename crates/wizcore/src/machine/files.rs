use std::path::{Component, Path};
use std::rc::Rc;

use super::{Machine, Stepped, Stuck};
use crate::files::{Failure, Kind, Metadata, OpenMode, Removal, Reply, Request};
use crate::prim::{Fail, Outcome, fs_result};
use crate::rule::Rule;
use crate::term::{Closer, FileOp as Op, FileTypes, Program};
use crate::value::{Capability, Datum, Value};

#[derive(Clone, Copy)]
enum Access {
    Read,
    Write,
    Inspect,
}

#[derive(Clone, Copy)]
struct Held {
    read: bool,
    write: bool,
}

impl Held {
    fn grants(self) -> &'static str {
        match (self.read, self.write) {
            (true, true) => "fs.read, fs.write",
            (true, false) => "fs.read",
            (false, true) => "fs.write",
            (false, false) => "nothing",
        }
    }

    fn permits(self, access: Access) -> bool {
        match access {
            Access::Read => self.read,
            Access::Write => self.write,
            Access::Inspect => true,
        }
    }
}

impl Access {
    fn effect(self) -> &'static str {
        match self {
            Self::Read => "fs.read",
            Self::Write => "fs.write",
            Self::Inspect => "nothing",
        }
    }
}

fn operation(op: Op) -> (&'static str, Access) {
    use Access::{Inspect, Read, Write};
    match op {
        Op::Revocable | Op::Revoke => unreachable!("revocation does not access a file"),
        Op::OpenDir { write: false } => ("fs.read_only", Read),
        Op::OpenDir { write: true } => ("fs.read_write", Write),
        Op::ReadText => ("fs.read_text", Read),
        Op::ReadBytes => ("fs.read_bytes", Read),
        Op::Exists => ("fs.exists", Read),
        Op::ListDir => ("fs.list_dir", Read),
        Op::Stat => ("fs.stat", Read),
        Op::Lstat => ("fs.lstat", Read),
        Op::OpenRead => ("fs.open_read", Read),
        Op::OpenEntry => ("fs.open_entry", Read),
        Op::WriteText => ("fs.write_text", Write),
        Op::WriteBytes => ("fs.write_bytes", Write),
        Op::Mkdir => ("fs.mkdir", Write),
        Op::MkdirAll => ("fs.mkdir_all", Write),
        Op::RemoveFile => ("fs.remove_file", Write),
        Op::RemoveDir => ("fs.remove_dir", Write),
        Op::RemoveDirAll => ("fs.remove_dir_all", Write),
        Op::RenameReplace => ("fs.rename_replace", Write),
        Op::Replace => ("fs.replace", Write),
        Op::OpenWrite => ("fs.open_write", Write),
        Op::OpenAppend => ("fs.open_append", Write),
        Op::CreateNew => ("fs.create_new", Write),
        Op::CreatePrivate => ("fs.create_private", Write),
        Op::FileRead => ("fs.read", Read),
        Op::FileWrite => ("fs.write", Write),
        Op::FileSync => ("fs.sync", Write),
        Op::FileStat => ("fs.stat", Inspect),
        Op::TryLock => ("fs.try_lock_exclusive", Write),
        Op::FileRelease => ("fs.close", Inspect),
    }
}

fn beneath(path: &str) -> bool {
    Path::new(path).components().all(|part| match part {
        Component::CurDir => true,
        Component::Normal(segment) => !cfg!(windows) || !device(&segment.to_string_lossy()),
        _ => false,
    })
}

fn device(name: &str) -> bool {
    let stem = name
        .split(['.', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|number| {
            let mut digits = number.chars();
            matches!(
                digits.next(),
                Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}')
            ) && digits.next().is_none()
        })
}

fn result(program: &Program, value: Value) -> Outcome {
    fs_result(program, "", Ok(value))
}

fn error(program: &Program, name: &str, payload: Value) -> Outcome {
    let Some(index) = program.data[program.fs_error as usize]
        .ctors
        .iter()
        .position(|ctor| &*ctor.name == name)
    else {
        return Outcome::Undefined("missing member of fs.Error");
    };
    let failure = Value::datum(program.fs_error, index as u32, vec![payload]);
    Outcome::Done {
        value: Value::datum(program.result, 1, vec![failure]),
        inout: vec![],
        rest: vec![],
    }
}

fn denied(program: &Program, name: &str, required: &str, granted: &str, enforcer: &str) -> Outcome {
    let types = program.files;
    let Some(index) = program.data[types.enforcer as usize]
        .ctors
        .iter()
        .position(|ctor| &*ctor.name == enforcer)
    else {
        return Outcome::Undefined("missing member of Enforcer");
    };
    let denial = Value::datum(
        types.denial,
        0,
        vec![
            Value::str(name),
            Value::str(required),
            Value::str(granted),
            Value::datum(types.enforcer, index as u32, vec![]),
        ],
    );
    error(program, "Denied", denial)
}

fn outside(program: &Program, op: Op, path: &str, held: Held, scope: &str) -> Outcome {
    let (name, access) = operation(op);
    denied(
        program,
        &format!("{name} {path:?}"),
        access.effect(),
        &format!("{} {scope}, which does not hold {path:?}", held.grants()),
        "HostEnforcement",
    )
}

fn failed(
    program: &Program,
    op: Op,
    path: &str,
    held: Held,
    scope: &str,
    failure: Failure,
) -> Outcome {
    match failure {
        Failure::Io(cause) if op == Op::Exists && cause.kind == crate::HostErrorKind::NotFound => {
            result(program, Value::Bool(false))
        }
        Failure::Io(cause) => fs_result(program, path, Err(cause)),
        Failure::Changed(reason) => error(program, "Changed", Value::str(&reason)),
        Failure::Unsynced(reason) => error(program, "Unsynced", Value::str(&reason)),
        Failure::Escape(_) => outside(program, op, path, held, scope),
        Failure::Unsupported(why) => {
            let (name, access) = operation(op);
            denied(
                program,
                &format!("{name} {path:?}"),
                access.effect(),
                &format!("nothing on this host: {why}"),
                "Unsupported",
            )
        }
    }
}

fn metadata(types: FileTypes, found: &Metadata) -> Value {
    let kind = match found.kind {
        Kind::File => 0,
        Kind::Dir => 1,
        Kind::Link => 2,
        Kind::Other => 3,
    };
    Value::datum(
        types.metadata,
        0,
        vec![
            Value::datum(types.kind, kind, vec![]),
            Value::Int(found.size as i64),
            Value::Int(found.modified_ms),
            Value::str(&found.identity),
            Value::Bool(found.read_only),
        ],
    )
}

fn observed(found: &Datum) -> Option<Metadata> {
    let [
        Value::Datum(kind),
        Value::Int(size),
        Value::Int(modified_ms),
        Value::Str(identity),
        Value::Bool(read_only),
    ] = found.fields.as_slice()
    else {
        return None;
    };
    Some(Metadata {
        kind: match kind.ctor {
            0 => Kind::File,
            1 => Kind::Dir,
            2 => Kind::Link,
            3 => Kind::Other,
            _ => return None,
        },
        size: *size as u64,
        modified_ms: *modified_ms,
        identity: identity.to_string(),
        read_only: *read_only,
    })
}

fn request(op: Op, dir: u64, path: &str, rest: &[Value]) -> Option<Request> {
    let path = path.to_owned();
    let open = |mode| Request::Open {
        dir,
        path: path.clone(),
        mode,
    };
    Some(match (op, rest) {
        (Op::ReadText | Op::ReadBytes, []) => Request::ReadFile { dir, path },
        (Op::WriteText, [Value::Str(text)]) => Request::WriteFile {
            dir,
            path,
            bytes: text.as_bytes().to_vec(),
        },
        (Op::WriteBytes, [Value::Bytes(bytes)]) => Request::WriteFile {
            dir,
            path,
            bytes: bytes.to_vec(),
        },
        (Op::ListDir, []) => Request::ListDir { dir, path },
        (Op::Stat | Op::Lstat | Op::Exists, []) => Request::Stat {
            dir,
            path,
            follow: op != Op::Lstat,
        },
        (Op::Mkdir | Op::MkdirAll, []) => Request::Mkdir {
            dir,
            path,
            all: op == Op::MkdirAll,
        },
        (Op::RemoveFile, []) => Request::Remove {
            dir,
            path,
            what: Removal::File,
        },
        (Op::RemoveDir, []) => Request::Remove {
            dir,
            path,
            what: Removal::Dir,
        },
        (Op::RemoveDirAll, []) => Request::Remove {
            dir,
            path,
            what: Removal::Tree,
        },
        (Op::RenameReplace, [Value::Str(to)]) => Request::Rename {
            dir,
            from: path,
            to: to.to_string(),
        },
        (Op::Replace, [Value::Bytes(bytes), Value::Datum(expected)]) => Request::Replace {
            dir,
            path,
            bytes: bytes.to_vec(),
            expected: match (expected.ctor, expected.fields.as_slice()) {
                (0, [Value::Datum(found)]) => Some(observed(found)?),
                (1, []) => None,
                _ => return None,
            },
        },
        (Op::OpenRead, []) => open(OpenMode::Read),
        (Op::OpenEntry, []) => open(OpenMode::Entry),
        (Op::OpenWrite, []) => open(OpenMode::Truncate),
        (Op::OpenAppend, []) => open(OpenMode::Append),
        (Op::CreateNew, []) => open(OpenMode::CreateNew),
        (Op::CreatePrivate, []) => Request::CreatePrivate { dir, path },
        _ => return None,
    })
}

const BENEATH: &str = "beneath its directory";

impl Machine<'_> {
    pub(super) fn release_directories(&mut self) {
        self.directories.retain(|(handle, lease)| {
            if lease.strong_count() > 0 {
                return true;
            }
            self.driver.release_directory(*handle);
            false
        });
    }

    pub(super) fn close_handle(&mut self, datum: &Datum, closer: Closer) -> Stepped {
        let Some(tag) = datum.tag else {
            return Err(self.no_rule(Rule::RClean, "a resource without a live owner"));
        };
        self.retire(tag)?;
        match (closer, datum.fields.as_slice()) {
            (Closer::File, [Value::Capability(Capability::File { handle, .. })]) => {
                self.fire(Rule::PDriver);
                let _ = self.driver.fs(Request::Close { handle: *handle });
            }
            (Closer::Revoker, [Value::Int(id)])
                if *id > 0 && *id as usize <= self.revoked.len() =>
            {
                if !std::mem::replace(&mut self.revoked[*id as usize - 1], true) {
                    self.fire(Rule::PDriver);
                    self.driver.revoke(*id);
                }
            }
            _ => return Err(self.no_rule(Rule::RClean, "a resource without its handle")),
        }
        Ok(())
    }

    fn revocable(&mut self, value: &Value) -> Outcome {
        let mut view = value.clone();
        let Value::Capability(Capability::Directory { chain, .. }) = &mut view else {
            return Outcome::Undefined("a revocable view without a directory");
        };
        let mut ids = chain.to_vec();
        ids.push(self.revoked.len());
        *chain = ids.into();
        self.revoked.push(false);
        let revoker = Value::Datum(Rc::new(Datum {
            data: self.program.files.revoker,
            ctor: 0,
            fields: vec![Value::Int(self.revoked.len() as i64)],
            tag: Some(self.fresh_tag()),
        }));
        Outcome::Done {
            value: Value::Tuple(Rc::new(vec![view, revoker])),
            inout: vec![],
            rest: vec![],
        }
    }

    fn revoked_view(&self, op: Op, chain: &[usize]) -> Option<Outcome> {
        if !chain.iter().any(|&id| self.revoked[id]) {
            return None;
        }
        let (name, access) = operation(op);
        Some(denied(
            self.program,
            name,
            access.effect(),
            "nothing: it was revoked",
            "HostEnforcement",
        ))
    }

    pub(super) fn file_operation(&mut self, op: Op, values: &[Value]) -> Result<Outcome, Stuck> {
        if let (Op::Revocable, [held]) = (op, values) {
            return Ok(self.revocable(held));
        }
        if let (Op::Revoke | Op::FileRelease, [Value::Datum(resource)]) = (op, values) {
            self.close_handle(
                resource,
                if op == Op::Revoke {
                    Closer::Revoker
                } else {
                    Closer::File
                },
            )?;
            return Ok(Outcome::Done {
                value: Value::unit(),
                inout: vec![],
                rest: vec![],
            });
        }
        self.fire(Rule::PHost);
        match values {
            [
                Value::Capability(Capability::Root(effects)),
                Value::Str(path),
            ] if matches!(op, Op::OpenDir { .. }) => {
                let held = Held {
                    read: effects.iter().any(|name| name == "fs.read"),
                    write: effects.iter().any(|name| name == "fs.write"),
                };
                Ok(self.open_directory(op, held, None, path, &Rc::default()))
            }
            [
                Value::Capability(Capability::Directory {
                    lease,
                    read,
                    write,
                    chain,
                }),
                Value::Str(path),
                rest @ ..,
            ] => {
                if let Some(refused) = self.revoked_view(op, chain) {
                    return Ok(refused);
                }
                let held = Held {
                    read: *read,
                    write: *write,
                };
                if matches!(op, Op::OpenDir { .. }) {
                    Ok(self.open_directory(op, held, Some(**lease), path, chain))
                } else {
                    Ok(self.in_directory(op, held, **lease, path, rest, chain))
                }
            }
            [Value::Datum(file), rest @ ..] if file.data == self.program.files.file => {
                let [
                    Value::Capability(Capability::File {
                        handle,
                        write,
                        chain,
                    }),
                ] = file.fields.as_slice()
                else {
                    return Err(self.no_rule(Rule::PCap, "a file without its handle"));
                };
                let mut outcome = if let Some(refused) = self.revoked_view(op, chain) {
                    refused
                } else {
                    self.on_file(
                        op,
                        Held {
                            read: !*write,
                            write: *write,
                        },
                        *handle,
                        rest,
                    )
                };
                if op != Op::FileStat {
                    match &mut outcome {
                        Outcome::Done { inout, .. } => inout.push(values[0].clone()),
                        Outcome::Failed { rest, .. } => rest.push(values[0].clone()),
                        Outcome::Undefined(_) => {}
                    }
                }
                Ok(outcome)
            }
            _ => Err(self.no_rule(Rule::PCap, "a filesystem operation without its capability")),
        }
    }

    fn open_directory(
        &mut self,
        op: Op,
        held: Held,
        parent: Option<u64>,
        path: &str,
        chain: &Rc<[usize]>,
    ) -> Outcome {
        let (name, access) = operation(op);
        if !held.permits(access) {
            return denied(
                self.program,
                name,
                access.effect(),
                held.grants(),
                "HostEnforcement",
            );
        }
        if parent.is_some() && !beneath(path) {
            return outside(self.program, op, path, held, BENEATH);
        }
        let rights = Held {
            read: held.read,
            write: matches!(access, Access::Write),
        };
        let scope_of = |effect: &str| {
            self.program
                .bounds
                .iter()
                .filter(|(grant, _)| grant == effect)
                .map(|(_, target)| target.clone())
                .collect::<Vec<_>>()
        };
        let mut bounds = Vec::new();
        if parent.is_none() {
            bounds = scope_of(access.effect());
            if rights.write {
                let reads = scope_of("fs.read");
                if bounds.is_empty() {
                    bounds = reads;
                } else if !reads.is_empty() && reads != bounds {
                    return denied(
                        self.program,
                        name,
                        "fs.read and fs.write within one directory",
                        &format!("fs.read within {reads:?}, fs.write within {bounds:?}"),
                        "HostEnforcement",
                    );
                }
            }
        }
        let scope = if bounds.is_empty() {
            BENEATH.to_owned()
        } else {
            format!(
                "within {}",
                bounds
                    .iter()
                    .map(|path| format!("{path:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        self.fire(Rule::PDriver);
        match self.driver.fs(Request::OpenDir {
            parent,
            path: path.to_owned(),
            bounds,
        }) {
            Ok(Reply::Handle(handle)) => {
                let lease = Rc::new(handle);
                self.directories.push((handle, Rc::downgrade(&lease)));
                result(
                    self.program,
                    Value::Capability(Capability::Directory {
                        lease,
                        chain: Rc::clone(chain),
                        read: rights.read,
                        write: rights.write,
                    }),
                )
            }
            Err(failure) => failed(self.program, op, path, rights, &scope, failure),
            Ok(_) => Outcome::Undefined("a directory request answered without a handle"),
        }
    }

    fn in_directory(
        &mut self,
        op: Op,
        held: Held,
        dir: u64,
        path: &str,
        rest: &[Value],
        chain: &Rc<[usize]>,
    ) -> Outcome {
        let (name, access) = operation(op);
        if !held.permits(access) {
            return denied(
                self.program,
                name,
                access.effect(),
                held.grants(),
                "HostEnforcement",
            );
        }
        if !beneath(path) {
            return outside(self.program, op, path, held, BENEATH);
        }
        let Some(request) = request(op, dir, path, rest) else {
            return Outcome::Undefined("a directory operation with the wrong arguments");
        };
        if let Request::Rename { to, .. } = &request
            && !beneath(to)
        {
            return outside(self.program, op, to, held, BENEATH);
        }
        self.fire(Rule::PDriver);
        let reply = match self.driver.fs(request) {
            Ok(reply) => reply,
            Err(failure) => return failed(self.program, op, path, held, BENEATH, failure),
        };
        let value = match (op, reply) {
            (Op::ReadText, Reply::Bytes(bytes)) => match String::from_utf8(bytes) {
                Ok(text) => Value::str(&text),
                Err(_) => {
                    return error(
                        self.program,
                        "Other",
                        Value::str(&format!("{path}: stream did not contain valid UTF-8")),
                    );
                }
            },
            (Op::ReadBytes, Reply::Bytes(bytes)) => Value::Bytes(Rc::new(bytes)),
            (Op::ListDir, Reply::Names(names)) => {
                Value::List(names.iter().map(|name| Value::str(name)).collect())
            }
            (Op::Exists, Reply::Metadata(_)) => Value::Bool(true),
            (Op::Stat | Op::Lstat, Reply::Metadata(found)) => metadata(self.program.files, &found),
            (
                Op::OpenRead
                | Op::OpenEntry
                | Op::OpenWrite
                | Op::OpenAppend
                | Op::CreateNew
                | Op::CreatePrivate,
                Reply::Handle(handle),
            ) => {
                let file = Capability::File {
                    handle,
                    chain: Rc::clone(chain),
                    write: matches!(access, Access::Write),
                };
                Value::Datum(Rc::new(Datum {
                    data: self.program.files.file,
                    ctor: 0,
                    fields: vec![Value::Capability(file)],
                    tag: Some(self.fresh_tag()),
                }))
            }
            (_, Reply::Done) => Value::unit(),
            _ => return Outcome::Undefined("a directory operation answered with the wrong reply"),
        };
        result(self.program, value)
    }

    fn on_file(&mut self, op: Op, held: Held, file: u64, rest: &[Value]) -> Outcome {
        let (name, access) = operation(op);
        let request = match (op, rest) {
            (Op::FileRead, [Value::Int(max)]) if *max < 0 => {
                return Outcome::Failed {
                    fail: Fail::Panic("fs.read needs max >= 0".to_string()),
                    rest: vec![],
                };
            }
            (Op::FileRead, [Value::Int(max)]) => Request::Read {
                file,
                max: *max as u64,
            },
            (Op::FileWrite, [Value::Bytes(bytes)]) => Request::Write {
                file,
                bytes: bytes.to_vec(),
            },
            (Op::FileSync, []) => Request::Sync { file },
            (Op::FileStat, []) => Request::FileStat { file },
            (Op::TryLock, []) => Request::Lock { file },
            _ => return Outcome::Undefined("a file operation with the wrong arguments"),
        };
        if !held.permits(access) {
            return denied(
                self.program,
                name,
                access.effect(),
                held.grants(),
                "HostEnforcement",
            );
        }
        self.fire(Rule::PDriver);
        let value = match self.driver.fs(request) {
            Ok(Reply::Bytes(bytes)) => Value::Bytes(Rc::new(bytes)),
            Ok(Reply::Count(count)) => Value::Int(count as i64),
            Ok(Reply::Flag(flag)) => Value::Bool(flag),
            Ok(Reply::Metadata(found)) => metadata(self.program.files, &found),
            Ok(Reply::Done) => Value::unit(),
            Ok(_) => return Outcome::Undefined("a file operation answered with the wrong reply"),
            Err(failure) => return failed(self.program, op, "", held, BENEATH, failure),
        };
        result(self.program, value)
    }
}

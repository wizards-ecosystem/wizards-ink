use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use crate::authority::Enforcer;
use crate::authority::audit::{CapabilityEvent, EventKind};
use crate::interp::value::{HostValue, Lease, Value, WzBytes, WzList, ZeroedBytes};
use crate::runtime::files::{self, FsFailure, FsReply, FsRequest, Metadata, OpenMode, Removal};
use wizir::builtin::CapOp;
use wizir::ids::{EnumId, ModuleId};
use wizir::prelude::{DENIAL, ENFORCER, FS_KIND, METADATA, capability};
use wizir::span::Span;

use super::{BuiltinArgs, Host, RawOutcome};

const READ: i64 = 1;
const WRITE: i64 = 2;
/// The places of `Changed` and `Unsynced` in `fs.Error`.
const FS_CHANGED: u32 = 5;
const FS_UNSYNCED: u32 = 6;

type ChildIdentity = (i64, i64, String);

#[derive(Default, Debug)]
pub struct CapabilityState {
    next: i64,
    issued: BTreeMap<i64, String>,
    revoked: BTreeSet<i64>,
    released: Rc<RefCell<Vec<u64>>>,
    texts: VecDeque<ZeroedBytes>,
    runners: i64,
    children: BTreeMap<u64, (i64, Option<ChildIdentity>)>,
}

/// The shortest text a report redacts: `<redacted>` itself is ten bytes, so nothing shorter is told from its own mark.
const MIN_REDACTED: usize = 12;
/// ADR-0139 redacts a `Secret` value; text given to `wrap` or taken by `expose` is ordinary text, so remembering it is bounded and the oldest is forgotten first.
const MAX_REMEMBERED: usize = 1024;

impl CapabilityState {
    pub(crate) fn take_directories(&mut self) -> Vec<u64> {
        std::mem::take(&mut *self.released.borrow_mut())
    }
    /// Remembers text a secret was made from or turned into, so a failure report can leave it out.
    pub(super) fn remember_text(&mut self, text: &str) {
        if text.len() < MIN_REDACTED
            || self
                .texts
                .iter()
                .any(|known| known.as_slice() == text.as_bytes())
        {
            return;
        }
        if self.texts.len() == MAX_REMEMBERED {
            self.texts.pop_front();
        }
        self.texts
            .push_back(ZeroedBytes::new(text.as_bytes().to_vec()));
    }

    /// `message` with every remembered secret text replaced by `<redacted>`, the longest first.
    pub fn redact(&self, message: String) -> String {
        let mut known: Vec<&str> = self
            .texts
            .iter()
            .filter_map(|text| std::str::from_utf8(text.as_slice()).ok())
            .filter(|text| message.contains(text))
            .collect();
        known.sort_by_key(|text| std::cmp::Reverse(text.len()));
        known
            .into_iter()
            .fold(message, |message, text| message.replace(text, "<redacted>"))
    }

    fn issue(&mut self, effect: String) -> i64 {
        self.next += 1;
        self.issued.insert(self.next, effect);
        self.next
    }

    /// The effect the revoker's capability held, the first time it is revoked.
    fn revoke(&mut self, id: i64) -> Option<String> {
        let effect = self.issued.remove(&id)?;
        self.revoked.insert(id);
        Some(effect)
    }

    pub(super) fn revoked(&self, chain: &[i64]) -> bool {
        chain.iter().any(|id| self.revoked.contains(id))
    }

    pub(super) fn mint_runner(&mut self) -> i64 {
        self.runners += 1;
        self.runners
    }

    pub(super) fn spawned(&mut self, child: u64, runner: i64) {
        self.children.insert(child, (runner, None));
    }

    /// A closed child is forgotten with its identity, so what a runner holds stays bounded by its live children.
    pub(super) fn forget_child(&mut self, child: u64) {
        self.children.remove(&child);
    }

    /// Remembers the identity of a live child, the only kind its runner may probe or terminate.
    pub(super) fn named(&mut self, child: u64, pid: i64, start: i64, token: String) {
        if let Some((_, identity)) = self.children.get_mut(&child) {
            *identity = Some((pid, start, token));
        }
    }

    pub(super) fn started_by(&self, runner: i64, pid: i64, start: i64, token: &str) -> bool {
        self.children.values().any(|(owner, identity)| {
            *owner == runner
                && identity
                    .as_ref()
                    .is_some_and(|(p, s, t)| *p == pid && *s == start && t == token)
        })
    }
}

const BENEATH_ITS_DIRECTORY: &str = "beneath its directory";

#[derive(Clone, Copy)]
struct Held<'scope> {
    needs: i64,
    rights: i64,
    capability: &'static str,
    scope: &'scope str,
}

impl Held<'_> {
    fn outside(self, operation: &str, path: &str, enforcer: Enforcer) -> Denial {
        Denial {
            capability: self.capability,
            operation: format!("{operation} {path:?}"),
            required: rights_text(self.needs),
            granted: format!(
                "{} {}, which does not hold {path:?}",
                rights_text(self.rights),
                self.scope
            ),
            enforcer,
        }
    }
}

fn within(bounds: &[String]) -> String {
    let named: Vec<String> = bounds.iter().map(|bound| format!("{bound:?}")).collect();
    format!("within {}", named.join(", "))
}

pub(super) struct Denial {
    pub(super) capability: &'static str,
    pub(super) operation: String,
    pub(super) required: String,
    pub(super) granted: String,
    pub(super) enforcer: Enforcer,
}

pub(super) fn field(value: &Value, index: usize) -> &Value {
    let Value::Struct(fields) = value else {
        unreachable!("a public record")
    };
    &fields[index]
}

pub(super) fn int(value: &Value) -> i64 {
    let Value::Int(value) = value else {
        unreachable!("a capability field that holds an Int")
    };
    *value
}

/// The elements of a list of text or tuples.
pub(super) fn items(value: &Value) -> &[Value] {
    let Value::List(items) = value else {
        unreachable!("a capability field that holds a List")
    };
    items.general()
}

pub(super) fn text(value: &Value) -> &str {
    let Value::Str(text) = value else {
        unreachable!("a checked String")
    };
    text.as_ref()
}

fn rights_text(rights: i64) -> String {
    match (rights & READ != 0, rights & WRITE != 0) {
        (true, true) => "fs.read, fs.write",
        (true, false) => "fs.read",
        (false, true) => "fs.write",
        (false, false) => "nothing",
    }
    .to_string()
}

fn capability_name(value: &Value) -> &'static str {
    let Some(id) = value.struct_id() else {
        unreachable!("a checked capability argument")
    };
    // An `fs.File` is admitted like the directory that opened it and is the one such value that is no capability.
    capability(id).map_or("fs.File", |held| held.name)
}

fn capability_effect(value: &Value) -> String {
    match value.held() {
        HostValue::Dir { rights, .. } | HostValue::File { rights, .. } => rights_text(*rights),
        HostValue::Root(root) => root.effects().join(", "),
        _ => value
            .struct_id()
            .and_then(capability)
            .expect("a capability")
            .effect
            .to_string(),
    }
}

fn root(caps: &Value) -> &crate::authority::RootGrant {
    let HostValue::Root(root) = caps.held() else {
        unreachable!("a checked Caps")
    };
    root
}

/// The effects a root `Caps` holds.
pub(super) fn root_grants(caps: &Value) -> impl Iterator<Item = &str> {
    root(caps).effects().iter().map(String::as_str)
}

/// Whether `grant` covers `effect`: the effect itself, or the namespace it belongs to.
pub(super) fn covers(grant: &str, effect: &str) -> bool {
    effect
        .strip_prefix(grant)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// The targets a launch bounded `effect` to on a root `Caps`; none when the grant is whole.
pub(super) fn root_bounds<'caps>(
    caps: &'caps Value,
    effect: &'caps str,
) -> impl Iterator<Item = &'caps str> {
    root(caps)
        .bounds()
        .iter()
        .filter(move |bound| bound.effect == effect)
        .map(|bound| bound.target.as_str())
}

impl dyn Host + '_ {
    fn read_through_console(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        self.driver().through("io.Console");
        self.driver().read_line()
    }

    pub(super) fn audit(&mut self, event: CapabilityEvent) {
        self.driver().capability(event);
    }

    fn language_checked(&mut self, kind: EventKind, value: &Value, operation: &str) {
        let event = CapabilityEvent {
            kind,
            effect: capability_effect(value),
            capability: capability_name(value),
            from: None,
            target: None,
            operation: operation.to_string(),
            enforcer: Enforcer::LanguageCheck,
            boundary: None,
        };
        self.audit(event);
    }

    pub(super) fn narrowed_from_root(
        &mut self,
        capability: &'static str,
        effect: &str,
        target: Option<String>,
        operation: &str,
    ) {
        self.audit(CapabilityEvent {
            kind: EventKind::Attenuated,
            effect: effect.to_string(),
            capability,
            from: Some("Caps"),
            target,
            operation: operation.to_string(),
            enforcer: Enforcer::HostEnforcement,
            boundary: None,
        });
    }

    #[expect(clippy::too_many_lines, reason = "one arm per capability operation")]
    pub(super) fn capability_builtin(
        &mut self,
        op: CapOp,
        args: &mut BuiltinArgs,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        use CapOp as C;
        let plain = |value: Value| Ok((value, None));
        let released = self.capability_state().take_directories();
        for handle in released {
            self.driver().release_directory(handle);
        }
        match op {
            C::OpenDir { write } => plain(self.open_dir(write, args)),
            C::ReadText
            | C::ReadBytes
            | C::WriteText
            | C::WriteBytes
            | C::Exists
            | C::ListDir
            | C::Stat
            | C::Lstat
            | C::Canonical
            | C::CanonicalEntry
            | C::Mkdir
            | C::MkdirAll
            | C::RemoveFile
            | C::RemoveDir
            | C::RemoveDirAll
            | C::RenameReplace
            | C::Replace
            | C::OpenRead
            | C::OpenEntry
            | C::OpenWrite
            | C::OpenAppend
            | C::CreateNew
            | C::CreatePrivate => plain(self.directory_operation(op, args)),
            C::FileStat => plain(self.file_operation(op, args)),
            C::FileRead | C::FileWrite | C::FileSync | C::TryLock => {
                if matches!(op, C::FileRead) && args.int(1) < 0 {
                    return Err(self.panic_at(module, span, "fs.read needs max >= 0"));
                }
                let reply = self.file_operation(op, args);
                Ok((reply, Some(args.swap_remove(0))))
            }
            C::FileRelease => {
                let HostValue::File { handle, .. } = *args[0].held() else {
                    unreachable!("a checked fs.File")
                };
                args.swap_remove(0);
                let _ = self.driver().fs(FsRequest::Close { handle });
                plain(Value::unit())
            }
            C::EnvVars => {
                let vars = Self::env_vars(args);
                let target = variable_names(&vars).map(|names| names.join(","));
                self.narrowed_from_root(
                    "env.Vars",
                    "env",
                    target.filter(|names| !names.is_empty()),
                    "env.vars",
                );
                plain(vars)
            }
            C::EnvOnly => {
                let vars = Self::env_only(args);
                let names = variable_names(&vars)
                    .expect("env.only always restricts its result")
                    .join(",");
                self.audit(CapabilityEvent {
                    kind: EventKind::Attenuated,
                    effect: "env".to_string(),
                    capability: "env.Vars",
                    from: Some("env.Vars"),
                    target: Some(names),
                    operation: "env.only".to_string(),
                    enforcer: Enforcer::HostEnforcement,
                    boundary: None,
                });
                plain(vars)
            }
            C::EnvGet => {
                self.driver().through("env.Vars");
                let name = args.text(1);
                let value = if visible(&args[0], name.as_ref()) {
                    self.driver().env_var(name.as_ref())
                } else {
                    None
                };
                plain(self.option_value(value.map(Value::str)))
            }
            C::EnvNames => {
                self.driver().through("env.Vars");
                let names = self.driver().env_names(&|name| visible(&args[0], name));
                plain(Value::List(WzList::new(
                    names.into_iter().map(Value::str).collect(),
                )))
            }
            C::TimeClock => {
                self.narrowed_from_root("time.Clock", "time", None, "time.clock");
                plain(Value::hold(HostValue::Clock))
            }
            C::TimeNow => {
                self.driver().through("time.Clock");
                plain(Value::Int(self.driver().now_ms()))
            }
            C::TimeMonotonic => {
                self.driver().through("time.Clock");
                plain(Value::Int(self.driver().monotonic_ms()))
            }
            C::TimeSleep => {
                self.driver().through("time.Clock");
                self.sleep_blocking(args.int(1), module, span)
            }
            C::RandomSource => {
                self.narrowed_from_root("random.Source", "random", None, "random.source");
                plain(Value::hold(HostValue::Random))
            }
            C::RandomInt => {
                self.driver().through("random.Source");
                self.random_between(args.int(1), args.int(2), module, span)
            }
            C::RandomFloat => {
                self.driver().through("random.Source");
                plain(self.random_unit())
            }
            C::SecretsSource
            | C::SecretToken { .. }
            | C::SecretBytes { .. }
            | C::SecretInt { .. }
            | C::SecretWrap
            | C::SecretWrapBytes
            | C::SecretEqual
            | C::SecretExpose
            | C::SecretExposeBytes => self.secrets_builtin(op, args, module, span),
            C::IoConsole => {
                self.narrowed_from_root("io.Console", "io", None, "io.console");
                plain(Value::hold(HostValue::Console))
            }
            C::IoPrint => {
                self.driver().through("io.Console");
                self.output(super::Output::Line(args.text(1)), module, span)
            }
            C::IoEprint => {
                self.driver().through("io.Console");
                self.output(super::Output::Error(args.text(1)), module, span)
            }
            C::IoReadLine => {
                let read = self.read_through_console();
                self.line_read(read, module, span)
            }
            C::IoWrite => {
                self.driver().through("io.Console");
                self.output(super::Output::Bytes(args.text(1).as_bytes()), module, span)
            }
            C::IoWriteBytes => {
                self.driver().through("io.Console");
                self.output(super::Output::Bytes(args.bytes(1).as_slice()), module, span)
            }
            C::IoFlush => {
                self.driver().through("io.Console");
                self.output(super::Output::Flush, module, span)
            }
            C::IoReadBytes => {
                self.driver().through("io.Console");
                self.read_in(args.int(1), None, module, span)
            }
            C::IoReadUntil => {
                self.driver().through("io.Console");
                self.read_in(args.int(2), Some(args[1].as_byte()), module, span)
            }
            C::IoIsTerminal => {
                self.driver().through("io.Console");
                let stream = crate::runtime::host::Stream::of_variant(args.variant(1));
                plain(Value::Bool(self.driver().is_terminal(stream)))
            }
            C::ProcRunner
            | C::ProcSpawn
            | C::ProcTakeStdin
            | C::ProcTakeStdout
            | C::ProcTakeStderr
            | C::ProcIdentity
            | C::ProcLiveness
            | C::ProcTerminate
            | C::PipeRelease
            | C::ChildRelease => self.process_builtin(op, args, module, span),
            C::ProcRead | C::ProcWrite | C::ProcWait => {
                Err(self.panic_at(module, span, crate::interp::VM_ONLY))
            }
            C::NetHost
            | C::NetName
            | C::NetConnect
            | C::NetListen
            | C::NetAccept
            | C::NetRead
            | C::NetWrite
            | C::NetShutdown
            | C::NetLocalPort
            | C::ListenerRelease
            | C::SocketRelease => self.net_builtin(op, args, module, span),
            C::Delegate => {
                self.language_checked(EventKind::Delegated, &args[0], "delegate");
                plain(Value::hold(HostValue::Delegated(args.swap_remove(0))))
            }
            C::Receive => {
                let HostValue::Delegated(received) = args[0].held() else {
                    unreachable!("a checked Delegated")
                };
                self.language_checked(EventKind::Received, received, "receive");
                plain(received.clone())
            }
            C::Revocable => {
                let name = capability_name(&args[0]);
                let effect = capability_effect(&args[0]);
                self.audit(CapabilityEvent {
                    kind: EventKind::Attenuated,
                    effect: effect.clone(),
                    capability: name,
                    from: Some(name),
                    target: None,
                    operation: "revocable".to_string(),
                    enforcer: Enforcer::HostEnforcement,
                    boundary: None,
                });
                let id = self.capability_state().issue(effect);
                let narrowed = match args[0].held() {
                    HostValue::Dir {
                        lease,
                        rights,
                        chain,
                    } => {
                        let mut chain = chain.clone();
                        chain.push(id);
                        HostValue::Dir {
                            lease: lease.clone(),
                            rights: *rights,
                            chain,
                        }
                    }
                    HostValue::Net(host) => {
                        let mut host = host.clone();
                        host.chain.push(id);
                        HostValue::Net(host)
                    }
                    _ => unreachable!("a revocable capability"),
                };
                let revoker = Value::hold(HostValue::Revoker(id));
                plain(Value::new_tuple([Value::hold(narrowed), revoker]))
            }
            C::TestRoot => match self.root() {
                Some(root) => plain(root),
                None => Err(self.panic_at(
                    module,
                    span,
                    "the test root exists only inside a `test` block",
                )),
            },
            C::Revoke => {
                let HostValue::Revoker(id) = *args[0].held() else {
                    unreachable!("a checked Revoker")
                };
                args.swap_remove(0);
                if let Some(effect) = self.capability_state().revoke(id) {
                    self.audit(CapabilityEvent {
                        kind: EventKind::Revoked,
                        effect,
                        capability: "Revoker",
                        from: None,
                        target: Some(format!("#{id}")),
                        operation: "revoke".to_string(),
                        enforcer: Enforcer::HostEnforcement,
                        boundary: None,
                    });
                    self.driver().revoked(id);
                }
                plain(Value::unit())
            }
        }
    }

    fn enforcer(enforcer: Enforcer) -> Value {
        Value::new_enum(ENFORCER, enforcer.variant(), [])
    }

    fn denied(&mut self, denial: Denial) -> Value {
        let error = self.world().fs_error;
        self.denial_value(error, 3, denial)
    }

    pub(super) fn denial_value(&mut self, error: EnumId, variant: u32, denial: Denial) -> Value {
        self.audit(CapabilityEvent {
            kind: EventKind::Denied,
            effect: denial.required.clone(),
            capability: denial.capability,
            from: None,
            target: None,
            operation: denial.operation.clone(),
            enforcer: denial.enforcer,
            boundary: None,
        });
        let denial = Value::new_struct(
            DENIAL,
            [
                Value::str(denial.operation),
                Value::str(denial.required),
                Value::str(denial.granted),
                Self::enforcer(denial.enforcer),
            ],
        );
        self.err_value(Value::new_enum(error, variant, [denial]))
    }

    fn admit(&mut self, operation: &str, held: &Value, needs: i64) -> Result<(), Value> {
        let (rights, chain) = match held.held() {
            HostValue::Dir { rights, chain, .. } | HostValue::File { rights, chain, .. } => {
                (*rights, chain)
            }
            _ => unreachable!("a filesystem capability"),
        };
        let (required, granted) = if self.capability_state().revoked(chain) {
            (rights_text(needs), "nothing: it was revoked".to_string())
        } else if rights & needs == needs {
            return Ok(());
        } else {
            (rights_text(needs & !rights), rights_text(rights))
        };
        Err(self.denied(Denial {
            capability: capability_name(held),
            operation: operation.to_string(),
            required,
            granted,
            enforcer: Enforcer::HostEnforcement,
        }))
    }

    fn beneath(&mut self, operation: &str, path: &str, held: Held<'_>) -> Result<(), Value> {
        if files::lexically_beneath(path) {
            return Ok(());
        }
        Err(self.denied(held.outside(operation, path, Enforcer::HostEnforcement)))
    }

    fn failed(&mut self, operation: &str, path: &str, held: Held<'_>, failure: FsFailure) -> Value {
        match failure {
            FsFailure::Io(error) => self.err_value(self.fs_error(&error, path)),
            FsFailure::Escape(_) => {
                self.denied(held.outside(operation, path, Enforcer::HostEnforcement))
            }
            FsFailure::Unsupported(what) => self.denied(Denial {
                capability: held.capability,
                operation: format!("{operation} {path:?}"),
                required: rights_text(held.needs),
                granted: format!("nothing on this host: {what}"),
                enforcer: Enforcer::Unsupported,
            }),
            FsFailure::Changed(message) => self.err_value(Value::new_enum(
                self.world().fs_error,
                FS_CHANGED,
                [Value::str(message)],
            )),
            FsFailure::Unsynced(message) => self.err_value(Value::new_enum(
                self.world().fs_error,
                FS_UNSYNCED,
                [Value::str(message)],
            )),
        }
    }

    #[expect(clippy::too_many_lines, reason = "one branch per narrowing source")]
    fn open_dir(&mut self, write: bool, args: &BuiltinArgs) -> Value {
        let operation = if write {
            "fs.read_write"
        } else {
            "fs.read_only"
        };
        let path = args.text(1).to_string();
        let wanted = if write { WRITE } else { READ };
        let (parent, bounds, rights, chain) = if let HostValue::Dir {
            lease,
            rights,
            chain,
        } = args[0].held()
        {
            let held = &args[0];
            if let Err(denial) = self.admit(operation, held, wanted) {
                return denial;
            }
            let held_rights = Held {
                needs: wanted,
                rights: *rights,
                capability: "fs.Dir",
                scope: BENEATH_ITS_DIRECTORY,
            };
            if let Err(denial) = self.beneath(operation, &path, held_rights) {
                return denial;
            }
            let rights = wanted | (*rights & READ);
            (Some(lease.handle()), Vec::new(), rights, chain.clone())
        } else {
            let granted: Vec<&str> = root_grants(&args[0]).collect();
            let effect = if write { "fs.write" } else { "fs.read" };
            if !granted.contains(&effect) {
                let held = ["fs.read", "fs.write"]
                    .into_iter()
                    .filter(|effect| granted.contains(effect))
                    .collect::<Vec<_>>();
                return self.denied(Denial {
                    capability: "fs.Dir",
                    operation: operation.to_string(),
                    required: effect.to_string(),
                    granted: if held.is_empty() {
                        "nothing".to_string()
                    } else {
                        held.join(", ")
                    },
                    enforcer: Enforcer::HostEnforcement,
                });
            }
            let rights = wanted
                | if granted.contains(&"fs.read") {
                    READ
                } else {
                    0
                };
            let bound = |effect: &str| -> Vec<String> {
                root_bounds(&args[0], effect).map(str::to_string).collect()
            };
            let mut bounds = bound(effect);
            if write {
                let reads = bound("fs.read");
                if !bounds.is_empty() && !reads.is_empty() && bounds != reads {
                    return self.denied(Denial {
                        capability: "fs.Dir",
                        operation: operation.to_string(),
                        required: "fs.read and fs.write within one directory".to_string(),
                        granted: format!("fs.read within {reads:?}, fs.write within {bounds:?}"),
                        enforcer: Enforcer::HostEnforcement,
                    });
                }
                if bounds.is_empty() {
                    bounds = reads;
                }
            }
            (None, bounds, rights, Vec::new())
        };
        let from = if parent.is_some() { "fs.Dir" } else { "Caps" };
        let scope = if bounds.is_empty() {
            BENEATH_ITS_DIRECTORY.to_string()
        } else {
            within(&bounds)
        };
        let request = FsRequest::OpenDir {
            parent,
            path: path.clone().into(),
            bounds,
        };
        match self.driver().fs(request) {
            Ok(FsReply::Handle(handle)) => {
                self.audit(CapabilityEvent {
                    kind: EventKind::Attenuated,
                    effect: rights_text(rights),
                    capability: "fs.Dir",
                    from: Some(from),
                    target: Some(path.clone()),
                    operation: operation.to_string(),
                    enforcer: Enforcer::HostEnforcement,
                    boundary: None,
                });
                let released = Rc::clone(&self.capability_state().released);
                self.ok_value(Value::hold(HostValue::Dir {
                    lease: Lease::open(handle, released),
                    rights,
                    chain,
                }))
            }
            Ok(_) => unreachable!("opening a directory answers a handle"),
            Err(failure) => self.failed(
                operation,
                &path,
                Held {
                    needs: wanted,
                    rights,
                    capability: "fs.Dir",
                    scope: &scope,
                },
                failure,
            ),
        }
    }

    #[expect(clippy::too_many_lines, reason = "one arm per directory operation")]
    fn directory_operation(&mut self, op: CapOp, args: &BuiltinArgs) -> Value {
        use CapOp as C;
        let (operation, needs) = match op {
            C::ReadText => ("fs.read_text", READ),
            C::ReadBytes => ("fs.read_bytes", READ),
            C::Exists => ("fs.exists", READ),
            C::ListDir => ("fs.list_dir", READ),
            C::Stat => ("fs.stat", READ),
            C::Lstat => ("fs.lstat", READ),
            C::Canonical => ("fs.canonical", READ),
            C::CanonicalEntry => ("fs.canonical_entry", READ),
            C::OpenRead => ("fs.open_read", READ),
            C::OpenEntry => ("fs.open_entry", READ),
            C::WriteText => ("fs.write_text", WRITE),
            C::WriteBytes => ("fs.write_bytes", WRITE),
            C::Mkdir => ("fs.mkdir", WRITE),
            C::MkdirAll => ("fs.mkdir_all", WRITE),
            C::RemoveFile => ("fs.remove_file", WRITE),
            C::RemoveDir => ("fs.remove_dir", WRITE),
            C::RemoveDirAll => ("fs.remove_dir_all", WRITE),
            C::RenameReplace => ("fs.rename_replace", WRITE),
            C::Replace => ("fs.replace", WRITE),
            C::OpenWrite => ("fs.open_write", WRITE),
            C::OpenAppend => ("fs.open_append", WRITE),
            C::CreateNew => ("fs.create_new", WRITE),
            C::CreatePrivate => ("fs.create_private", WRITE),
            _ => unreachable!("a directory operation"),
        };
        let held = &args[0];
        if let Err(denial) = self.admit(operation, held, needs) {
            return denial;
        }
        let HostValue::Dir {
            lease,
            rights,
            chain,
        } = held.held()
        else {
            unreachable!("a checked fs.Dir")
        };
        let held_rights = Held {
            needs,
            rights: *rights,
            capability: "fs.Dir",
            scope: BENEATH_ITS_DIRECTORY,
        };
        let path = args.text(1).to_string();
        let mut paths = vec![path.as_str()];
        if matches!(op, C::RenameReplace) {
            paths.push(args.text(2));
        }
        for path in paths {
            if let Err(denial) = self.beneath(operation, path, held_rights) {
                return denial;
            }
        }
        let dir = lease.handle();
        let request = match op {
            C::ReadText | C::ReadBytes => FsRequest::ReadFile {
                dir,
                path: path.clone().into(),
            },
            C::WriteText => FsRequest::WriteFile {
                dir,
                path: path.clone().into(),
                bytes: args.text(2).as_bytes().to_vec(),
            },
            C::WriteBytes => FsRequest::WriteFile {
                dir,
                path: path.clone().into(),
                bytes: args.bytes(2).as_slice().to_vec(),
            },
            C::ListDir => FsRequest::ListDir {
                dir,
                path: path.clone().into(),
            },
            C::Exists | C::Stat | C::Lstat => FsRequest::Stat {
                dir,
                path: path.clone().into(),
                follow: !matches!(op, C::Lstat),
            },
            C::Canonical | C::CanonicalEntry => FsRequest::Canonical {
                dir: Some(dir),
                path: path.clone().into(),
                follow: matches!(op, C::Canonical),
            },
            C::Mkdir | C::MkdirAll => FsRequest::Mkdir {
                dir,
                path: path.clone().into(),
                all: matches!(op, C::MkdirAll),
            },
            C::RemoveFile => FsRequest::Remove {
                dir,
                path: path.clone().into(),
                what: Removal::File,
            },
            C::RemoveDir => FsRequest::Remove {
                dir,
                path: path.clone().into(),
                what: Removal::Dir,
            },
            C::RemoveDirAll => FsRequest::Remove {
                dir,
                path: path.clone().into(),
                what: Removal::Tree,
            },
            C::Replace => FsRequest::Replace {
                dir,
                path: path.clone().into(),
                bytes: args.bytes(2).as_slice().to_vec(),
                expected: observed(&args[3]),
            },
            C::RenameReplace => FsRequest::Rename {
                dir,
                from: path.clone().into(),
                to: args.text(2).to_string().into(),
            },
            C::OpenRead => open(dir, &path, OpenMode::Read),
            C::OpenEntry => open(dir, &path, OpenMode::Entry),
            C::OpenWrite => open(dir, &path, OpenMode::Truncate),
            C::OpenAppend => open(dir, &path, OpenMode::Append),
            C::CreateNew => open(dir, &path, OpenMode::CreateNew),
            C::CreatePrivate => FsRequest::CreatePrivate {
                dir,
                path: path.clone().into(),
            },
            _ => unreachable!("a directory operation"),
        };
        let reply = match self.driver().fs(request) {
            Ok(reply) => reply,
            Err(FsFailure::Io(error))
                if matches!(op, C::Exists) && error.kind() == std::io::ErrorKind::NotFound =>
            {
                return self.ok_value(Value::Bool(false));
            }
            Err(failure) => return self.failed(operation, &path, held_rights, failure),
        };
        match (op, reply) {
            (C::ReadText, FsReply::Bytes(bytes)) => match String::from_utf8(bytes) {
                Ok(text) => self.ok_value(Value::str(text)),
                Err(_) => self.err_value(self.fs_error(
                    &std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "stream did not contain valid UTF-8",
                    ),
                    &path,
                )),
            },
            (C::ReadBytes, FsReply::Bytes(bytes)) => {
                self.ok_value(Value::Bytes(WzBytes::new(bytes)))
            }
            (C::ListDir, FsReply::Names(names)) => self.ok_value(Value::List(WzList::new(
                names.into_iter().map(Value::str).collect(),
            ))),
            (C::Exists, _) => self.ok_value(Value::Bool(true)),
            (C::Stat | C::Lstat, FsReply::Metadata(found)) => self.ok_value(metadata(found)),
            (C::Canonical | C::CanonicalEntry, FsReply::Path(found)) => {
                self.ok_value(Value::str(found))
            }
            (
                C::OpenRead
                | C::OpenEntry
                | C::OpenWrite
                | C::OpenAppend
                | C::CreateNew
                | C::CreatePrivate,
                FsReply::Handle(handle),
            ) => {
                let rights = if matches!(op, C::OpenRead | C::OpenEntry) {
                    READ
                } else {
                    WRITE
                };
                self.ok_value(Value::hold(HostValue::File {
                    handle,
                    rights,
                    chain: chain.clone(),
                }))
            }
            (_, FsReply::Done) => self.ok_value(Value::unit()),
            _ => unreachable!("a request answers its own reply"),
        }
    }

    fn file_operation(&mut self, op: CapOp, args: &BuiltinArgs) -> Value {
        use CapOp as C;
        let (operation, needs) = match op {
            C::FileRead => ("fs.read", READ),
            C::FileWrite => ("fs.write", WRITE),
            C::FileSync => ("fs.sync", WRITE),
            C::FileStat => ("fs.stat", 0),
            _ => ("fs.try_lock_exclusive", WRITE),
        };
        let held = &args[0];
        if let Err(denial) = self.admit(operation, held, needs) {
            return denial;
        }
        let HostValue::File {
            handle: file,
            rights,
            ..
        } = *held.held()
        else {
            unreachable!("a checked fs.File")
        };
        let request = match op {
            C::FileRead => FsRequest::Read {
                file,
                max: args.int(1) as u64,
            },
            C::FileWrite => FsRequest::Write {
                file,
                bytes: args.bytes(1).as_slice().to_vec(),
            },
            C::FileSync => FsRequest::Sync { file },
            C::FileStat => FsRequest::FileStat { file },
            _ => FsRequest::Lock { file },
        };
        match self.driver().fs(request) {
            Ok(FsReply::Bytes(bytes)) => self.ok_value(Value::Bytes(WzBytes::new(bytes))),
            Ok(FsReply::Metadata(found)) => self.ok_value(metadata(found)),
            Ok(FsReply::Count(count)) => self.ok_value(Value::Int(count as i64)),
            Ok(FsReply::Flag(flag)) => self.ok_value(Value::Bool(flag)),
            Ok(_) => self.ok_value(Value::unit()),
            Err(failure) => self.failed(
                operation,
                "",
                Held {
                    needs,
                    rights,
                    capability: "fs.File",
                    scope: BENEATH_ITS_DIRECTORY,
                },
                failure,
            ),
        }
    }

    fn env_vars(args: &BuiltinArgs) -> Value {
        let granted = root_grants(&args[0]).any(|effect| effect == "env");
        let names: Vec<String> = root_bounds(&args[0], "env")
            .flat_map(|list| list.split(',').map(str::to_owned))
            .collect();
        let restricted = !granted || !names.is_empty();
        Value::hold(HostValue::Vars(restricted.then_some(names)))
    }

    fn env_only(args: &BuiltinArgs) -> Value {
        let kept = items(&args[1])
            .iter()
            .map(text)
            .filter(|name| visible(&args[0], name))
            .map(str::to_owned)
            .collect();
        Value::hold(HostValue::Vars(Some(kept)))
    }
}

fn variable_names(vars: &Value) -> Option<&[String]> {
    let HostValue::Vars(names) = vars.held() else {
        unreachable!("a checked env.Vars")
    };
    names.as_deref()
}

fn visible(vars: &Value, name: &str) -> bool {
    variable_names(vars).is_none_or(|names| names.iter().any(|allowed| allowed == name))
}

fn metadata(found: Metadata) -> Value {
    Value::new_struct(
        METADATA,
        [
            Value::new_enum(FS_KIND, found.kind.variant(), []),
            Value::Int(found.size as i64),
            Value::Int(found.modified_ms),
            Value::str(found.identity),
            Value::Bool(found.read_only),
        ],
    )
}

/// The `fs.Metadata?` a guest passed, as the host compares it.
fn observed(value: &Value) -> Option<Metadata> {
    let Value::Enum(payload) = value else {
        unreachable!("a checked fs.Metadata? argument")
    };
    if payload.variant() != 0 {
        return None;
    }
    let found = &payload[0];
    let Some((_, kind)) = field(found, 0).variant_of() else {
        unreachable!("a checked fs.Kind field")
    };
    let Value::Bool(read_only) = field(found, 4) else {
        unreachable!("a checked Bool field")
    };
    Some(Metadata {
        kind: files::Kind::of_variant(kind),
        size: int(field(found, 1)) as u64,
        modified_ms: int(field(found, 2)),
        identity: text(field(found, 3)).to_string(),
        read_only: *read_only,
    })
}

fn open(dir: u64, path: &str, mode: OpenMode) -> FsRequest {
    FsRequest::Open {
        dir,
        path: path.into(),
        mode,
    }
}

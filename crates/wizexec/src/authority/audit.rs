//! The run report of [ADR-0187]: what a launch minted, narrowed, handed on, exercised and was refused.
//! A driver that records admissions fills it; it changes what is observed, never what is permitted.

use std::collections::VecDeque;
use std::io;

use crate::execution::{ConfigurationError, ExecutionProfile};
use crate::interp::LoadedModule;
use crate::runtime::files::{FsOutcome, FsRequest, HostPath, OpenMode};
use crate::runtime::host::{Completion, HostOp, OpId, ProcOutcome, ProcRequest, Reply, Stream};
use crate::runtime::observations::{Observation, SourceSite, Task};
use crate::runtime::{EffectEvent, NativeAnswer, NetOutcome, NetRequest, RuntimeDriver};
use wizir::foreign::evidence::EvidenceClass;
use wizir::ids::ModuleId;
use wizir::language::std_modules;

use super::Launch;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum Mode {
    Open,
    Restricted,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum EventKind {
    Minted,
    Attenuated,
    Delegated,
    Received,
    Revoked,
    Exercised,
    Denied,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum Boundary {
    Package,
    Task,
    ExternalChild,
    Native,
    Component,
}

/// Who held the line for an operation; the variants are the prelude `Enforcer` enum in its order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum Enforcer {
    LanguageCheck,
    HostEnforcement,
    ComponentIsolation,
    TrustedNative,
    Unsupported,
}

impl Enforcer {
    pub fn variant(self) -> u32 {
        self as u32
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct RootEntry {
    pub effect: String,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub target: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct AuditEvent {
    pub index: u64,
    pub kind: EventKind,
    pub effect: String,
    pub capability: Option<String>,
    pub from: Option<String>,
    pub target: Option<String>,
    pub operation: String,
    pub module: String,
    pub boundary: Boundary,
    pub enforcer: Enforcer,
    /// The class of a foreign reach; `None` for an event no binding or component caused.
    #[cfg_attr(
        feature = "serde",
        serde(
            skip_serializing_if = "Option::is_none",
            serialize_with = "optional_class"
        )
    )]
    pub evidence: Option<EvidenceClass>,
}

/// What the runtime tells the driver about a capability value; the driver adds where and by whom.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CapabilityEvent {
    pub kind: EventKind,
    pub effect: String,
    pub capability: &'static str,
    pub from: Option<&'static str>,
    pub target: Option<String>,
    pub operation: String,
    pub enforcer: Enforcer,
    /// A foreign boundary the runtime crossed; `None` is the running task's own, which the driver knows.
    pub boundary: Option<Boundary>,
}

/// A test block's slice of the events, which carry one index space across the run.
#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct AuditBlock {
    pub test: String,
    pub first: u64,
    pub events: u64,
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Summary {
    pub events: u64,
    pub minted: u64,
    pub attenuated: u64,
    pub delegated: u64,
    pub received: u64,
    pub revoked: u64,
    pub exercised: u64,
    pub denied: u64,
    /// The opaque-native bindings that ran and no `[audit]` acknowledgment names.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub unacknowledged: Vec<String>,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub blocks: Vec<AuditBlock>,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct AuditReport<Manifest> {
    pub mode: Mode,
    pub root: Vec<RootEntry>,
    pub events: Vec<AuditEvent>,
    pub summary: Summary,
    #[cfg_attr(feature = "serde", serde(rename = "static"))]
    pub manifest: Manifest,
}

#[derive(Debug)]
pub struct AuditLog {
    mode: Mode,
    root: Vec<RootEntry>,
    events: Vec<AuditEvent>,
    blocks: Vec<AuditBlock>,
    modules: Vec<String>,
    acknowledged: Vec<String>,
}

impl AuditLog {
    pub fn new(mode: Mode, units: &[impl LoadedModule]) -> Self {
        let mut log = Self {
            mode,
            root: Vec::new(),
            events: Vec::new(),
            blocks: Vec::new(),
            modules: Vec::new(),
            acknowledged: Vec::new(),
        };
        log.learn(units);
        log
    }

    /// The opaque-native bindings the manifest's `[audit]` table acknowledges.
    #[must_use]
    pub fn acknowledging(mut self, names: Vec<String>) -> Self {
        self.acknowledged = names;
        self
    }

    /// Names the modules events will point at; a session whose modules change calls it again.
    pub fn learn(&mut self, units: &[impl LoadedModule]) {
        self.modules = units.iter().map(|unit| unit.name().to_string()).collect();
    }

    /// Opens a test block's slice; the events until the next block belong to it.
    pub fn block(&mut self, test: &str) {
        self.blocks.push(AuditBlock {
            test: test.to_string(),
            first: self.events.len() as u64,
            events: 0,
        });
    }

    /// Records the root a launch minted: one entry per effect, or per bound when the effect has bounds.
    pub fn minted(&mut self, launch: &Launch, module: ModuleId) {
        self.mint(root_entries(launch), module);
    }

    /// Records what a session's root gained: an entry that runs under a grant already minted mints nothing.
    pub fn grown(&mut self, launch: &Launch, module: ModuleId) {
        let mut entries = root_entries(launch);
        entries.retain(|entry| !self.root.contains(entry));
        self.mint(entries, module);
    }

    fn mint(&mut self, entries: Vec<RootEntry>, module: ModuleId) {
        let module = self.module(Some(module.0));
        for entry in &entries {
            self.push(AuditEvent {
                index: 0,
                kind: EventKind::Minted,
                effect: entry.effect.clone(),
                capability: Some("Caps".to_string()),
                from: None,
                target: entry.target.clone(),
                operation: "launch".to_string(),
                module: module.clone(),
                boundary: Boundary::Package,
                enforcer: Enforcer::LanguageCheck,
                evidence: None,
            });
        }
        self.root.extend(entries);
        self.root.sort();
        self.root.dedup();
    }

    fn push(&mut self, mut event: AuditEvent) {
        event.index = self.events.len() as u64;
        self.events.push(event);
        if let Some(block) = self.blocks.last_mut() {
            block.events += 1;
        }
    }

    fn module(&self, id: Option<u32>) -> String {
        id.and_then(|id| (id as usize).checked_sub(std_modules()))
            .and_then(|index| self.modules.get(index))
            .map_or_else(|| "std".to_string(), Clone::clone)
    }

    /// The report of this log beside the static manifest the frontend derived for the program.
    pub fn report<Manifest>(self, manifest: Manifest) -> AuditReport<Manifest> {
        let mut summary = Summary {
            events: self.events.len() as u64,
            blocks: self.blocks,
            ..Summary::default()
        };
        for event in &self.events {
            *match event.kind {
                EventKind::Minted => &mut summary.minted,
                EventKind::Attenuated => &mut summary.attenuated,
                EventKind::Delegated => &mut summary.delegated,
                EventKind::Received => &mut summary.received,
                EventKind::Revoked => &mut summary.revoked,
                EventKind::Exercised => &mut summary.exercised,
                EventKind::Denied => &mut summary.denied,
            } += 1;
        }
        summary.unacknowledged = self
            .events
            .iter()
            .filter(|event| event.evidence == Some(EvidenceClass::OpaqueNative))
            .filter_map(|event| event.operation.split('.').next())
            .filter(|name| !self.acknowledged.iter().any(|held| held.as_str() == *name))
            .map(str::to_string)
            .collect();
        summary.unacknowledged.sort_unstable();
        summary.unacknowledged.dedup();
        AuditReport {
            mode: self.mode,
            root: self.root,
            events: self.events,
            summary,
            manifest,
        }
    }
}

fn root_entries(launch: &Launch) -> Vec<RootEntry> {
    let root = launch.root();
    let mut entries = Vec::new();
    for effect in root.effects() {
        let bounds: Vec<_> = root
            .bounds()
            .iter()
            .filter(|bound| &bound.effect == effect)
            .collect();
        if bounds.is_empty() {
            entries.push(RootEntry {
                effect: effect.clone(),
                target: None,
            });
        }
        entries.extend(bounds.into_iter().map(|bound| RootEntry {
            effect: effect.clone(),
            target: Some(bound.target.clone()),
        }));
    }
    entries
}

/// Wraps a driver and records every admission it sees; the wrapped driver decides, unchanged.
pub struct AuditDriver<'inner> {
    inner: &'inner mut dyn RuntimeDriver,
    log: &'inner mut AuditLog,
    site: Option<SourceSite>,
    task: Option<Task>,
    through: Option<&'static str>,
    reaching: Vec<(OpId, Reaching)>,
}

struct Reaching {
    effect: &'static str,
    operation: &'static str,
    capability: &'static str,
    host: Option<String>,
    site: Option<SourceSite>,
    task: Option<Task>,
}

impl std::fmt::Debug for AuditDriver<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AuditDriver")
            .finish_non_exhaustive()
    }
}

impl<'inner> AuditDriver<'inner> {
    pub fn new(inner: &'inner mut dyn RuntimeDriver, log: &'inner mut AuditLog) -> Self {
        Self {
            inner,
            log,
            site: None,
            task: None,
            through: None,
            reaching: Vec::new(),
        }
    }

    fn boundary(&self) -> Boundary {
        match self.task {
            Some(task) if task.slot != 0 => Boundary::Task,
            _ => Boundary::Package,
        }
    }

    fn record(&mut self, event: CapabilityEvent) {
        let entry = AuditEvent {
            index: 0,
            kind: event.kind,
            effect: event.effect,
            capability: Some(event.capability.to_string()),
            from: event.from.map(str::to_string),
            target: event.target,
            operation: event.operation,
            module: self.log.module(self.site.map(|site| site.module)),
            boundary: event.boundary.unwrap_or_else(|| self.boundary()),
            enforcer: event.enforcer,
            evidence: (event.boundary == Some(Boundary::Component))
                .then_some(EvidenceClass::ComponentEnforced),
        };
        self.log.push(entry);
    }

    fn record_external_child(&mut self, exe: &str) {
        let entry = AuditEvent {
            index: 0,
            kind: EventKind::Exercised,
            effect: "process".to_string(),
            capability: None,
            from: None,
            target: Some(exe.to_string()),
            operation: "process.spawn".to_string(),
            module: self.log.module(self.site.map(|site| site.module)),
            boundary: Boundary::ExternalChild,
            enforcer: Enforcer::Unsupported,
            evidence: None,
        };
        self.log.push(entry);
    }

    fn exercised(&mut self, effect: &str, operation: &str, target: Option<String>) {
        let capability = self.through.take();
        let entry = AuditEvent {
            index: 0,
            kind: EventKind::Exercised,
            effect: effect.to_string(),
            capability: capability.map(str::to_string),
            from: None,
            target,
            operation: operation.to_string(),
            module: self.log.module(self.site.map(|site| site.module)),
            boundary: self.boundary(),
            enforcer: if capability.is_some() {
                Enforcer::HostEnforcement
            } else {
                Enforcer::LanguageCheck
            },
            evidence: None,
        };
        self.log.push(entry);
    }
}

/// Runs `run` on the driver, recording its admissions into `audit` when there is a log.
pub fn audited<R>(
    driver: &mut dyn RuntimeDriver,
    audit: Option<&mut AuditLog>,
    run: impl FnOnce(&mut dyn RuntimeDriver) -> R,
) -> R {
    match audit {
        Some(log) => run(&mut AuditDriver::new(driver, log)),
        None => run(driver),
    }
}

fn write_effect(mode: OpenMode) -> &'static str {
    if matches!(mode, OpenMode::Read | OpenMode::Entry) {
        "fs.read"
    } else {
        "fs.write"
    }
}

impl RuntimeDriver for AuditDriver<'_> {
    fn observing(&self) -> bool {
        self.inner.observing()
    }
    fn observe(&mut self, event: Observation) {
        self.inner.observe(event);
    }
    fn observation_site(&mut self, site: Option<SourceSite>) {
        self.site = site;
        self.through = None;
        self.inner.observation_site(site);
    }
    fn observation_task(&mut self, task: Option<Task>) {
        self.task = task;
        self.inner.observation_task(task);
    }
    fn begin_execution(&mut self, profile: ExecutionProfile) -> Result<(), ConfigurationError> {
        self.inner.begin_execution(profile)
    }
    fn stdout(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.exercised("io", "stdout", None);
        self.inner.stdout(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.exercised("io", "stdout.flush", None);
        self.inner.flush()
    }
    fn read_bytes(&mut self, count: usize, until: Option<u8>) -> io::Result<Option<Vec<u8>>> {
        let operation = if until.is_some() {
            "stdin.read_until"
        } else {
            "stdin.read_bytes"
        };
        self.exercised("io", operation, None);
        self.inner.read_bytes(count, until)
    }
    fn stderr(&mut self, text: &str) -> io::Result<()> {
        self.exercised("io", "stderr", None);
        self.inner.stderr(text)
    }
    fn read_line(&mut self) -> io::Result<Option<Vec<u8>>> {
        self.exercised("io", "stdin.read_line", None);
        self.inner.read_line()
    }
    fn is_terminal(&mut self, stream: Stream) -> bool {
        self.exercised("io", "io.is_terminal", Some(stream.name().to_string()));
        self.inner.is_terminal(stream)
    }
    fn args(&mut self) -> &[String] {
        self.exercised("env", "env.args", None);
        self.inner.args()
    }
    fn executable(&mut self) -> Option<String> {
        self.exercised("env", "env.executable", None);
        self.inner.executable()
    }
    fn env_var(&mut self, name: &str) -> Option<String> {
        self.exercised("env", "env.var", Some(name.to_string()));
        self.inner.env_var(name)
    }
    fn env_names(&mut self, allowed: &dyn Fn(&str) -> bool) -> Vec<String> {
        self.exercised("env", "env.names", None);
        self.inner.env_names(allowed)
    }
    fn fs(&mut self, request: FsRequest) -> FsOutcome {
        let operation = request.operation();
        let name = operation.split(':').next().unwrap_or_default();
        match &request {
            FsRequest::OpenDir { .. } | FsRequest::Close { .. } => {}
            FsRequest::Canonical {
                dir: None, path, ..
            } => self.exercised("fs.read", name, Some(path.to_string())),
            FsRequest::ReadFile { path, .. }
            | FsRequest::ListDir { path, .. }
            | FsRequest::Stat { path, .. }
            | FsRequest::Canonical { path, .. } => {
                self.through = Some("fs.Dir");
                self.exercised("fs.read", name, Some(path.to_string()));
            }
            FsRequest::Open { path, mode, .. } => {
                self.through = Some("fs.Dir");
                self.exercised(write_effect(*mode), name, Some(path.to_string()));
            }
            FsRequest::WriteFile { path, .. }
            | FsRequest::Replace { path, .. }
            | FsRequest::CreatePrivate { path, .. }
            | FsRequest::Mkdir { path, .. }
            | FsRequest::Remove { path, .. } => {
                self.through = Some("fs.Dir");
                self.exercised("fs.write", name, Some(path.to_string()));
            }
            FsRequest::Rename { from, to, .. } => {
                self.through = Some("fs.Dir");
                self.exercised("fs.write", name, Some(format!("{from} -> {to}")));
            }
            FsRequest::Read { .. } | FsRequest::FileStat { .. } => {
                self.through = Some("fs.File");
                self.exercised("fs.read", name, None);
            }
            FsRequest::Write { .. } | FsRequest::Sync { .. } | FsRequest::Lock { .. } => {
                self.through = Some("fs.File");
                self.exercised("fs.write", name, None);
            }
        }
        self.inner.fs(request)
    }
    fn revoked(&mut self, revoker: i64) {
        self.inner.revoked(revoker);
    }
    fn capability(&mut self, event: CapabilityEvent) {
        self.record(event.clone());
        self.inner.capability(event);
    }
    fn through(&mut self, capability: &'static str) {
        self.through = Some(capability);
        self.inner.through(capability);
    }
    fn release_directory(&mut self, handle: u64) {
        self.inner.release_directory(handle);
    }
    fn fs_read_text(&mut self, path: &HostPath) -> io::Result<String> {
        self.exercised("fs.read", "fs.read_text", Some(path.to_string()));
        self.inner.fs_read_text(path)
    }
    fn fs_write_text(&mut self, path: &HostPath, text: &str) -> io::Result<()> {
        self.exercised("fs.write", "fs.write_text", Some(path.to_string()));
        self.inner.fs_write_text(path, text)
    }
    fn fs_read_bytes(&mut self, path: &HostPath) -> io::Result<Vec<u8>> {
        self.exercised("fs.read", "fs.read_bytes", Some(path.to_string()));
        self.inner.fs_read_bytes(path)
    }
    fn fs_write_bytes(&mut self, path: &HostPath, bytes: &[u8]) -> io::Result<()> {
        self.exercised("fs.write", "fs.write_bytes", Some(path.to_string()));
        self.inner.fs_write_bytes(path, bytes)
    }
    fn fs_exists(&mut self, path: &HostPath) -> bool {
        self.exercised("fs.read", "fs.exists", Some(path.to_string()));
        self.inner.fs_exists(path)
    }
    fn fs_list_dir(&mut self, path: &HostPath) -> io::Result<Vec<String>> {
        self.exercised("fs.read", "fs.list_dir", Some(path.to_string()));
        self.inner.fs_list_dir(path)
    }
    fn now_ms(&mut self) -> i64 {
        self.exercised("time", "time.now", None);
        self.inner.now_ms()
    }
    fn monotonic_ms(&mut self) -> i64 {
        self.exercised("time", "time.monotonic", None);
        self.inner.monotonic_ms()
    }
    fn submit(&mut self, op: HostOp) -> OpId {
        let reaching = match &op {
            HostOp::Sleep { .. } => {
                self.exercised("time", "time.sleep", None);
                None
            }
            HostOp::Stdin { .. } => {
                self.exercised("io", &op.operation(), None);
                None
            }
            HostOp::Read { .. } | HostOp::Write { .. } | HostOp::Wait { .. } => {
                self.exercised("process", &op.operation(), None);
                None
            }
            HostOp::Connect { .. } => Some(("net.connect", "net.connect", "net.Host", None)),
            HostOp::Listen { host, .. } => {
                Some(("net.listen", "net.listen", "net.Host", Some(host.clone())))
            }
            HostOp::Accept { .. } => Some(("net.listen", "net.accept", "net.Listener", None)),
            HostOp::Recv { .. } => {
                self.exercised("net", "net.read", None);
                None
            }
            HostOp::Send { .. } => {
                self.exercised("net", "net.write", None);
                None
            }
        };
        let id = self.inner.submit(op);
        if let Some((effect, operation, capability, host)) = reaching {
            self.reaching.push((
                id,
                Reaching {
                    effect,
                    operation,
                    capability,
                    host,
                    site: self.site,
                    task: self.task,
                },
            ));
        }
        id
    }
    fn complete(&mut self, block: bool) -> Vec<Completion> {
        let completions = self.inner.complete(block);
        for completion in &completions {
            let Some(at) = self
                .reaching
                .iter()
                .position(|(id, _)| *id == completion.op)
            else {
                continue;
            };
            let (_, reaching) = self.reaching.swap_remove(at);
            let target = match (&completion.result, &reaching.host) {
                (Ok(Reply::Socket { peer, .. }), _) => peer.clone(),
                (Ok(Reply::Listening { port, .. }), Some(host)) => format!("{host}:{port}"),
                _ => continue,
            };
            let (site, task) = (self.site, self.task);
            (self.site, self.task) = (reaching.site, reaching.task);
            self.through = Some(reaching.capability);
            self.exercised(reaching.effect, reaching.operation, Some(target));
            (self.site, self.task) = (site, task);
        }
        completions
    }
    fn abandon(&mut self, op: OpId) {
        self.reaching.retain(|(id, _)| *id != op);
        self.inner.abandon(op);
    }
    fn can_complete(&self) -> bool {
        self.inner.can_complete()
    }
    fn restore_stdin(&mut self, runs: &[(u64, usize)], bytes: Vec<u8>) {
        self.inner.restore_stdin(runs, bytes);
    }
    fn signal(&mut self) -> Option<crate::runtime::host::HostSignal> {
        self.inner.signal()
    }
    fn process(&mut self, request: ProcRequest) -> ProcOutcome {
        if let ProcRequest::Spawn(spec) = &request {
            self.through = Some("process.Runner");
            self.exercised("process", "process.spawn", Some(spec.exe.clone()));
            self.record_external_child(&spec.exe);
        } else {
            self.exercised("process", &request.operation(), None);
        }
        self.inner.process(request)
    }
    fn network(&mut self, request: NetRequest) -> NetOutcome {
        self.inner.network(request)
    }
    fn secret_bytes(&mut self, count: usize) -> io::Result<Vec<u8>> {
        self.exercised("secrets", "secrets.draw", None);
        self.inner.secret_bytes(count)
    }
    fn entropy(&mut self) -> u64 {
        self.exercised("random", "random.entropy", None);
        self.inner.entropy()
    }
    fn loads_native(&self) -> bool {
        self.inner.loads_native()
    }
    fn takes_host_signals(&self) -> bool {
        self.inner.takes_host_signals()
    }
    fn native(
        &mut self,
        call: &str,
        class: EvidenceClass,
        digest: &dyn Fn() -> String,
    ) -> io::Result<NativeAnswer> {
        let entry = AuditEvent {
            index: 0,
            kind: EventKind::Exercised,
            effect: "native".to_string(),
            capability: None,
            from: None,
            target: None,
            operation: call.to_string(),
            module: self.log.module(self.site.map(|site| site.module)),
            boundary: Boundary::Native,
            enforcer: if class == EvidenceClass::TrustedNative {
                Enforcer::TrustedNative
            } else {
                Enforcer::Unsupported
            },
            evidence: Some(class),
        };
        self.log.push(entry);
        self.inner.native(call, class, digest)
    }
    fn request_exit(&mut self, code: u8) {
        self.exercised("proc", "exit", None);
        self.inner.request_exit(code);
    }
    fn choose_task(&mut self, runnable: &[usize], event: u64) -> usize {
        self.inner.choose_task(runnable, event)
    }
    fn choose_queued_task(&mut self, runnable: &VecDeque<usize>, event: u64) -> usize {
        self.inner.choose_queued_task(runnable, event)
    }
    fn effect_trace(&self) -> &[EffectEvent] {
        self.inner.effect_trace()
    }
    fn requested_exits(&self) -> &[u8] {
        self.inner.requested_exits()
    }
    fn finish(&mut self) -> std::io::Result<()> {
        self.site = None;
        self.task = None;
        self.inner.finish()
    }
}

/// An optional class as every report shows it: its name.
#[cfg(feature = "serde")]
#[expect(
    clippy::ref_option,
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's `serialize_with` passes the field by reference"
)]
fn optional_class<S: serde::Serializer>(
    class: &Option<EvidenceClass>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serde::Serialize::serialize(&class.map(EvidenceClass::name), serializer)
}

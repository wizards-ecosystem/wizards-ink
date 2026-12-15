use std::collections::{BTreeMap, BTreeSet};
use std::mem::size_of;

use crate::check::Checked;
use crate::interp::ModuleUnit;
use wizexec::interp::Panic;
use wizexec::runtime::ScriptedNetwork;
use wizexec::runtime::files::{FsRequest, HostPath, Metadata};
use wizexec::runtime::host::{HostOp, Identity, ProcRequest, SpawnSpec};
use wizexec::runtime::network::{ScriptedClient, ScriptedName, ScriptedServer};
use wizexec::runtime::{
    EffectEvent, HostOccurrence, HostRequest, Recording, RuntimeDriver, SimulationDriver,
};
use wizir::language::std_modules;

use super::{
    CaseFacts, CaseReport, FileChange, MatrixLimit, MatrixOptions, MatrixReport, MatrixUsage,
    PublicationAssessment, SimulationWorld,
};

macro_rules! plain {
    ($($ty:ty),* $(,)?) => { $(impl Payload for $ty {
        fn extra(&self, _: &mut Weight) -> Result<(), AggregateReason> { Ok(()) }
    })* };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AggregateReason {
    CaseLimit,
    OrdinarySteps,
    CleanupSteps,
    ReportBytes,
    ReportAllocation,
    /// A case left a file whose bytes are not UTF-8.
    BinaryFile,
}

impl AggregateReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::CaseLimit => "matrix-aggregate-case-limit",
            Self::OrdinarySteps => "matrix-aggregate-ordinary-limit",
            Self::CleanupSteps => "matrix-aggregate-cleanup-limit",
            Self::ReportBytes => "matrix-aggregate-report-bytes",
            Self::ReportAllocation => "matrix-aggregate-report-allocation",
            Self::BinaryFile => "matrix-binary-file",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AggregatePhase {
    Baseline,
    Case,
    Replay,
    ReportAdmission,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregateUsage {
    pub ordinary_steps: u64,
    pub cleanup_steps: u64,
    pub admitted_cases: u64,
    pub completed_cases: u64,
    pub report_bytes: usize,
    pub peak_report_bytes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregateRefusal {
    pub reason: AggregateReason,
    pub phase: AggregatePhase,
    pub test: usize,
    pub seed: u64,
    pub target_index: Option<u64>,
    pub occurrence: Option<u64>,
    pub options: MatrixOptions,
    pub usage: AggregateUsage,
    pub known_targets: Option<usize>,
    pub completed_pairs: usize,
    pub pending_tests: usize,
    pub cleanup_incomplete: bool,
}

impl AggregateRefusal {
    /// The path of the unit the refused test is declared in.
    pub fn test_source<'units>(
        &self,
        checked: &Checked,
        units: &'units [ModuleUnit<'_>],
    ) -> &'units str {
        let module = checked.world().tests[self.test].module.0 as usize - std_modules();
        &units[module].path
    }
}

pub(in crate::vm) struct Ledger {
    pub options: MatrixOptions,
    pub usage: AggregateUsage,
    pub cleanup_incomplete: bool,
    pub interrupted_bytes: usize,
}

impl Ledger {
    pub(in crate::vm) fn new(options: MatrixOptions) -> Result<Self, String> {
        Ok(Self {
            options: options.validate()?,
            usage: AggregateUsage::default(),
            cleanup_incomplete: false,
            interrupted_bytes: 0,
        })
    }

    pub(in crate::vm) fn admit(&mut self, bytes: usize) -> Result<(), AggregateReason> {
        let total = self
            .usage
            .report_bytes
            .checked_add(bytes)
            .ok_or(AggregateReason::ReportBytes)?;
        if total > self.options.max_report_bytes {
            return Err(AggregateReason::ReportBytes);
        }
        self.usage.report_bytes = total;
        self.usage.peak_report_bytes = self.usage.peak_report_bytes.max(total);
        Ok(())
    }

    pub(super) fn release(&mut self, bytes: usize) {
        self.usage.report_bytes = self
            .usage
            .report_bytes
            .checked_sub(bytes)
            .expect("owned matrix payload");
    }

    pub(in crate::vm) fn truncate(&mut self, bytes: usize) {
        assert!(
            bytes <= self.usage.report_bytes,
            "a truncation within the admitted report"
        );
        self.usage.report_bytes = bytes;
    }

    pub(super) fn case(&mut self) -> Result<(), AggregateReason> {
        if self.usage.admitted_cases == self.options.max_fault_cases {
            return Err(AggregateReason::CaseLimit);
        }
        self.usage.admitted_cases = self
            .usage
            .admitted_cases
            .checked_add(1)
            .ok_or(AggregateReason::CaseLimit)?;
        Ok(())
    }

    pub(super) fn allowances(&self) -> (u64, u64) {
        (
            self.options.aggregate_steps_per_phase - self.usage.ordinary_steps,
            self.options.aggregate_steps_per_phase - self.usage.cleanup_steps,
        )
    }

    pub(super) fn steps(&mut self, usage: &MatrixUsage) {
        self.usage.ordinary_steps = self
            .usage
            .ordinary_steps
            .checked_add(usage.ordinary_steps)
            .expect("bounded aggregate work");
        self.usage.cleanup_steps = self
            .usage
            .cleanup_steps
            .checked_add(usage.cleanup_steps)
            .expect("bounded aggregate cleanup");
        assert!(
            self.usage.ordinary_steps <= self.options.aggregate_steps_per_phase,
            "ordinary steps within the aggregate quota"
        );
        assert!(
            self.usage.cleanup_steps <= self.options.aggregate_steps_per_phase,
            "cleanup steps within the aggregate quota"
        );
    }
}

#[derive(Default)]
pub(super) struct Weight(usize);

impl Weight {
    fn add(&mut self, bytes: usize) -> Result<(), AggregateReason> {
        self.0 = self
            .0
            .checked_add(bytes)
            .ok_or(AggregateReason::ReportBytes)?;
        Ok(())
    }
    fn elements<T>(&mut self, len: usize) -> Result<(), AggregateReason> {
        self.add(
            len.checked_mul(size_of::<T>())
                .ok_or(AggregateReason::ReportBytes)?,
        )
    }
}

pub(super) trait Payload {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason>;
}

impl Payload for String {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        weight.add(self.len())
    }
}

impl Payload for wizexec::runtime::files::HostPath {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        weight.add(self.as_bytes().len())
    }
}

impl<T: Payload> Payload for Option<T> {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        if let Some(value) = self {
            value.extra(weight)?;
        }
        Ok(())
    }
}

impl<T: Payload> Payload for Vec<T> {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        weight.elements::<T>(self.len())?;
        for item in self {
            item.extra(weight)?;
        }
        Ok(())
    }
}

impl<K: Payload, V: Payload> Payload for BTreeMap<K, V> {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        weight.elements::<(K, V)>(self.len())?;
        for (key, value) in self {
            key.extra(weight)?;
            value.extra(weight)?;
        }
        Ok(())
    }
}

impl<T: Payload> Payload for BTreeSet<T> {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        weight.elements::<T>(self.len())?;
        for item in self {
            item.extra(weight)?;
        }
        Ok(())
    }
}

impl<T: Payload> Payload for Box<T> {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        weight.add(size_of::<T>())?;
        (**self).extra(weight)
    }
}

impl Payload for HostRequest {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        match self {
            Self::Stdout { text } | Self::Stderr { text } => text.extra(weight),
            Self::ReadLine | Self::StdoutFlush | Self::ReadStdin { .. } => Ok(()),
            Self::StdoutBytes { bytes } => weight.add(bytes.len()),
            Self::ReadText { path } | Self::ReadBytes { path } | Self::ListDirectory { path } => {
                path.extra(weight)
            }
            Self::WriteBytes { path, bytes } => {
                path.extra(weight)?;
                bytes.extra(weight)
            }
            Self::WriteText { path, text } => {
                path.extra(weight)?;
                text.extra(weight)
            }
            Self::Fs(request) => request.extra(weight),
            Self::Native { call, digest } => {
                call.extra(weight)?;
                digest.extra(weight)
            }
            Self::Op(op) => op.extra(weight),
            Self::Process(request) => request.extra(weight),
        }
    }
}

impl Payload for wizexec::runtime::host::HostOp {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        match self {
            Self::Write { bytes, .. } | Self::Send { bytes, .. } => bytes.extra(weight),
            Self::Connect { host, .. } | Self::Listen { host, .. } => host.extra(weight),
            Self::Sleep { .. }
            | Self::Read { .. }
            | Self::Wait { .. }
            | Self::Accept { .. }
            | Self::Recv { .. } => Ok(()),
        }
    }
}

impl Payload for wizexec::runtime::host::ProcRequest {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        match self {
            Self::Spawn(spec) => {
                spec.exe.extra(weight)?;
                spec.argv.extra(weight)?;
                spec.cwd.extra(weight)?;
                weight.elements::<(String, String)>(spec.env.len())?;
                for (name, value) in &spec.env {
                    name.extra(weight)?;
                    value.extra(weight)?;
                }
                Ok(())
            }
            Self::Liveness { id } | Self::Terminate { id } => id.token.extra(weight),
            Self::Close { .. } | Self::Identity { .. } => Ok(()),
        }
    }
}

impl Payload for ScriptedNetwork {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        weight.elements::<ScriptedName>(self.names.len())?;
        for entry in &self.names {
            entry.name.extra(weight)?;
            weight.elements::<Vec<String>>(entry.answers.len())?;
            for answer in &entry.answers {
                answer.extra(weight)?;
            }
        }
        weight.elements::<ScriptedServer>(self.servers.len())?;
        for server in &self.servers {
            server.address.extra(weight)?;
            server.response.extra(weight)?;
        }
        weight.elements::<ScriptedClient>(self.clients.len())?;
        for client in &self.clients {
            client.request.extra(weight)?;
        }
        Ok(())
    }
}

impl Payload for wizexec::runtime::ScriptedProcess {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.exe.extra(weight)?;
        self.stdout.extra(weight)?;
        self.stderr.extra(weight)
    }
}

impl Payload for FsRequest {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        match self {
            Self::OpenDir { path, bounds, .. } => {
                path.extra(weight)?;
                bounds.extra(weight)
            }
            Self::ReadFile { path, .. }
            | Self::ListDir { path, .. }
            | Self::Open { path, .. }
            | Self::CreatePrivate { path, .. }
            | Self::Stat { path, .. }
            | Self::Mkdir { path, .. }
            | Self::Remove { path, .. } => path.extra(weight),
            Self::WriteFile { path, bytes, .. } | Self::Replace { path, bytes, .. } => {
                path.extra(weight)?;
                bytes.extra(weight)
            }
            Self::Write { bytes, .. } => bytes.extra(weight),
            Self::Rename { from, to, .. } => {
                from.extra(weight)?;
                to.extra(weight)
            }
            Self::Read { .. }
            | Self::Sync { .. }
            | Self::FileStat { .. }
            | Self::Lock { .. }
            | Self::Close { .. } => Ok(()),
        }
    }
}

impl Payload for HostOccurrence {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.operation.extra(weight)?;
        self.request.extra(weight)?;
        self.error.extra(weight)
    }
}

impl Payload for EffectEvent {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        weight.add(self.operation.as_str().len())
    }
}

impl Payload for SimulationWorld {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.files.extra(weight)?;
        self.directories.extra(weight)?;
        self.links.extra(weight)?;
        self.read_only.extra(weight)?;
        self.roots.extra(weight)?;
        self.stdin.extra(weight)?;
        self.env.extra(weight)?;
        self.args.extra(weight)?;
        self.signals.extra(weight)?;
        self.processes.extra(weight)?;
        self.network.extra(weight)
    }
}

impl Payload for MatrixLimit {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.unfinished_bodies.extra(weight)
    }
}

impl Payload for Panic {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        let mut pending = Vec::new();
        reserve(&mut pending, 1)?;
        pending.push(self);
        while let Some(failure) = pending.pop() {
            failure.message.extra(weight)?;
            weight.elements::<wizexec::interp::StackEntry>(failure.stack.len())?;
            for entry in &failure.stack {
                weight.add(entry.name.len())?;
            }
            if let wizexec::execution::FailureCause::ResourceLimit(limit) = &failure.cause {
                limit.callee.name.extra(weight)?;
            }
            weight.elements::<Self>(failure.suppressed.len())?;
            reserve(&mut pending, failure.suppressed.len())?;
            pending.extend(&failure.suppressed);
        }
        Ok(())
    }
}

impl Payload for wizvm::coverage::SourceIdentity {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.name.extra(weight)?;
        self.path.extra(weight)?;
        self.source.extra(weight)
    }
}

impl Payload for wizvm::coverage::SemanticObservation {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.phase.extra(weight)?;
        self.outcome.extra(weight)
    }
}

impl Payload for wizvm::coverage::SemanticSite {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.kind.extra(weight)?;
        self.bindings.extra(weight)
    }
}

impl Payload for wizvm::coverage::FailureSummary {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.kind.extra(weight)
    }
}

impl Payload for wizvm::coverage::CleanupObservation {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.failed.extra(weight)
    }
}

impl Payload for wizexec::runtime::StdinLine {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.0.extra(weight)
    }
}

impl Payload for wizvm::coverage::HostResult {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        match self {
            Self::Unit => Ok(()),
            Self::Text { value } => value.extra(weight),
            Self::Bytes { value } => value.extra(weight),
            Self::Line { value } => value.extra(weight),
            Self::Directory { entries } => entries.extra(weight),
            Self::Error {
                category, message, ..
            } => {
                category.extra(weight)?;
                message.extra(weight)
            }
        }
    }
}

impl Payload for wizvm::coverage::HostObservation {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.request.extra(weight)?;
        self.result.extra(weight)
    }
}

impl Payload for wizvm::coverage::Report {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.sources.extra(weight)?;
        self.sites.extra(weight)?;
        self.failures.extra(weight)?;
        self.observations.extra(weight)?;
        self.host_outcomes.extra(weight)?;
        self.cleanups.extra(weight)?;
        self.failure_kinds.extra(weight)?;
        self.origin_errors.extra(weight)?;
        self.unfinished_bodies.extra(weight)
    }
}

impl Payload for FileChange {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.path.extra(weight)?;
        self.before.extra(weight)?;
        self.after.extra(weight)
    }
}

impl Payload for CaseFacts {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.failure.extra(weight)?;
        self.stdout.extra(weight)?;
        self.stderr.extra(weight)?;
        self.host_occurrences.extra(weight)?;
        self.files.extra(weight)?;
        self.fault_files.extra(weight)?;
        self.stdin.extra(weight)?;
        self.fault_stdin.extra(weight)?;
        self.post_fault_file_changes.extra(weight)?;
        self.decisions.extra(weight)?;
        self.effects.extra(weight)?;
        self.requested_exits.extra(weight)?;
        self.refusal.extra(weight)?;
        self.coverage.extra(weight)
    }
}

impl Payload for PublicationAssessment {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.violations.extra(weight)
    }
}

impl Payload for CaseReport {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.target.extra(weight)?;
        self.facts.extra(weight)?;
        self.replay.extra(weight)?;
        self.replay_divergence.extra(weight)?;
        self.publication_assessment.extra(weight)?;
        self.incomplete_reasons.extra(weight)
    }
}

impl Payload for MatrixReport {
    fn extra(&self, weight: &mut Weight) -> Result<(), AggregateReason> {
        self.world.extra(weight)?;
        self.baseline.extra(weight)?;
        self.cases.extra(weight)
    }
}

plain!(
    u8,
    u32,
    usize,
    wizvm::coverage::InstructionSite,
    (i64, wizexec::runtime::host::HostSignal)
);

pub(in crate::vm) fn reserve<T>(
    values: &mut Vec<T>,
    additional: usize,
) -> Result<(), AggregateReason> {
    values
        .try_reserve_exact(additional)
        .map_err(|_| AggregateReason::ReportAllocation)
}

pub(super) fn fs_request(request: &FsRequest) -> Result<FsRequest, AggregateReason> {
    Ok(match request {
        FsRequest::OpenDir {
            parent,
            path,
            bounds,
        } => {
            let mut copied = Vec::new();
            reserve(&mut copied, bounds.len())?;
            for bound in bounds {
                copied.push(text(bound)?);
            }
            FsRequest::OpenDir {
                parent: *parent,
                path: host_path(path)?,
                bounds: copied,
            }
        }
        FsRequest::ReadFile { dir, path } => FsRequest::ReadFile {
            dir: *dir,
            path: host_path(path)?,
        },
        FsRequest::WriteFile {
            dir,
            path,
            bytes: data,
        } => FsRequest::WriteFile {
            dir: *dir,
            path: host_path(path)?,
            bytes: bytes(data)?,
        },
        FsRequest::ListDir { dir, path } => FsRequest::ListDir {
            dir: *dir,
            path: host_path(path)?,
        },
        FsRequest::Open { dir, path, mode } => FsRequest::Open {
            dir: *dir,
            path: host_path(path)?,
            mode: *mode,
        },
        FsRequest::CreatePrivate { dir, path } => FsRequest::CreatePrivate {
            dir: *dir,
            path: host_path(path)?,
        },
        FsRequest::Write { file, bytes: data } => FsRequest::Write {
            file: *file,
            bytes: bytes(data)?,
        },
        FsRequest::Stat { dir, path, follow } => FsRequest::Stat {
            dir: *dir,
            path: host_path(path)?,
            follow: *follow,
        },
        FsRequest::Mkdir { dir, path, all } => FsRequest::Mkdir {
            dir: *dir,
            path: host_path(path)?,
            all: *all,
        },
        FsRequest::Remove { dir, path, what } => FsRequest::Remove {
            dir: *dir,
            path: host_path(path)?,
            what: *what,
        },
        FsRequest::Replace {
            dir,
            path,
            bytes: data,
            expected,
        } => FsRequest::Replace {
            dir: *dir,
            path: host_path(path)?,
            bytes: bytes(data)?,
            expected: match expected {
                Some(found) => Some(Metadata {
                    identity: text(&found.identity)?,
                    ..found.clone()
                }),
                None => None,
            },
        },
        FsRequest::Rename { dir, from, to } => FsRequest::Rename {
            dir: *dir,
            from: host_path(from)?,
            to: host_path(to)?,
        },
        FsRequest::Read { .. }
        | FsRequest::Sync { .. }
        | FsRequest::FileStat { .. }
        | FsRequest::Lock { .. }
        | FsRequest::Close { .. } => request.clone(),
    })
}

fn host_path(path: &HostPath) -> Result<HostPath, AggregateReason> {
    bytes(path.as_bytes()).map(HostPath::from)
}

fn texts(values: &[String]) -> Result<Vec<String>, AggregateReason> {
    let mut copied = Vec::new();
    reserve(&mut copied, values.len())?;
    for value in values {
        copied.push(text(value)?);
    }
    Ok(copied)
}

pub(super) fn host_op(op: &HostOp) -> Result<HostOp, AggregateReason> {
    Ok(match op {
        HostOp::Write { pipe, bytes: data } => HostOp::Write {
            pipe: *pipe,
            bytes: bytes(data)?,
        },
        HostOp::Send {
            socket,
            bytes: data,
        } => HostOp::Send {
            socket: *socket,
            bytes: bytes(data)?,
        },
        HostOp::Connect { host, port } => HostOp::Connect {
            host: text(host)?,
            port: *port,
        },
        HostOp::Listen { host, port } => HostOp::Listen {
            host: text(host)?,
            port: *port,
        },
        HostOp::Sleep { .. }
        | HostOp::Read { .. }
        | HostOp::Wait { .. }
        | HostOp::Accept { .. }
        | HostOp::Recv { .. } => op.clone(),
    })
}

pub(super) fn network(source: &ScriptedNetwork) -> Result<ScriptedNetwork, AggregateReason> {
    let mut copy = ScriptedNetwork::default();
    reserve(&mut copy.names, source.names.len())?;
    for entry in &source.names {
        let mut answers = Vec::new();
        reserve(&mut answers, entry.answers.len())?;
        for answer in &entry.answers {
            answers.push(texts(answer)?);
        }
        copy.names.push(ScriptedName {
            name: text(&entry.name)?,
            answers,
            delay_ms: entry.delay_ms,
        });
    }
    reserve(&mut copy.servers, source.servers.len())?;
    for server in &source.servers {
        copy.servers.push(ScriptedServer {
            address: text(&server.address)?,
            response: texts(&server.response)?,
            port: server.port,
            refuse: server.refuse,
            delay_ms: server.delay_ms,
        });
    }
    reserve(&mut copy.clients, source.clients.len())?;
    for client in &source.clients {
        copy.clients.push(ScriptedClient {
            request: texts(&client.request)?,
            port: client.port,
            delay_ms: client.delay_ms,
        });
    }
    Ok(copy)
}

pub(super) fn proc_request(request: &ProcRequest) -> Result<ProcRequest, AggregateReason> {
    Ok(match request {
        ProcRequest::Spawn(spec) => {
            let mut env = Vec::new();
            reserve(&mut env, spec.env.len())?;
            for (name, value) in &spec.env {
                env.push((text(name)?, text(value)?));
            }
            ProcRequest::Spawn(SpawnSpec {
                exe: text(&spec.exe)?,
                argv: texts(&spec.argv)?,
                cwd: text(&spec.cwd)?,
                env,
                ..spec.clone()
            })
        }
        ProcRequest::Liveness { id } => ProcRequest::Liveness {
            id: Identity {
                token: text(&id.token)?,
                ..id.clone()
            },
        },
        ProcRequest::Terminate { id } => ProcRequest::Terminate {
            id: Identity {
                token: text(&id.token)?,
                ..id.clone()
            },
        },
        ProcRequest::Close { .. } | ProcRequest::Identity { .. } => request.clone(),
    })
}

pub(super) fn bytes(value: &[u8]) -> Result<Vec<u8>, AggregateReason> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(value.len())
        .map_err(|_| AggregateReason::ReportAllocation)?;
    copy.extend_from_slice(value);
    Ok(copy)
}

pub(super) fn file_texts(
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<String, String>, AggregateReason> {
    files
        .iter()
        .map(|(path, value)| Ok((text(path)?, file_text(value)?)))
        .collect()
}

pub(super) fn file_text(value: &[u8]) -> Result<String, AggregateReason> {
    text(std::str::from_utf8(value).map_err(|_| AggregateReason::BinaryFile)?)
}

pub(in crate::vm) fn text(value: &str) -> Result<String, AggregateReason> {
    let mut copy = String::new();
    copy.try_reserve_exact(value.len())
        .map_err(|_| AggregateReason::ReportAllocation)?;
    copy.push_str(value);
    Ok(copy)
}

pub(super) fn strings_extra(values: &[String]) -> Result<usize, AggregateReason> {
    let mut weight = Weight::default();
    weight.elements::<String>(values.len())?;
    for value in values {
        value.extra(&mut weight)?;
    }
    Ok(weight.0)
}

pub(super) fn recording_extra(facts: &CaseFacts) -> Result<usize, AggregateReason> {
    let mut weight = Weight(size_of::<Recording>());
    facts.decisions.extra(&mut weight)?;
    facts.effects.extra(&mut weight)?;
    Ok(weight.0)
}

pub(super) fn execution_extra(
    failure: Option<&Panic>,
    refusal: Option<&MatrixLimit>,
    coverage: &wizvm::coverage::Report,
    driver: &SimulationDriver,
) -> Result<usize, AggregateReason> {
    let mut weight = Weight::default();
    if let Some(failure) = failure {
        failure.extra(&mut weight)?;
    }
    if let Some(refusal) = refusal {
        refusal.extra(&mut weight)?;
    }
    coverage.extra(&mut weight)?;
    weight.add(driver.stdout.len())?;
    driver.stderr.extra(&mut weight)?;
    weight.elements::<HostOccurrence>(driver.host_occurrences().len())?;
    for occurrence in driver.host_occurrences() {
        occurrence.extra(&mut weight)?;
    }
    driver.files.extra(&mut weight)?;
    if let Some(files) = driver.fault_files() {
        files.extra(&mut weight)?;
    }
    weight.add(driver.stdin.len())?;
    if let Some(stdin) = driver.fault_stdin() {
        weight.add(stdin.len())?;
    }
    weight.elements::<usize>(driver.decisions().len())?;
    weight.elements::<EffectEvent>(driver.effect_trace().len())?;
    for event in driver.effect_trace() {
        event.extra(&mut weight)?;
    }
    weight.elements::<u8>(driver.requested_exits().len())?;
    if let Some(before) = driver.fault_files() {
        for path in changed_paths(before, &driver.files) {
            weight.add(size_of::<FileChange>())?;
            path.extra(&mut weight)?;
            if let Some(value) = before.get(path) {
                value.extra(&mut weight)?;
            }
            if let Some(value) = driver.files.get(path) {
                value.extra(&mut weight)?;
            }
        }
    }
    Ok(weight.0)
}

pub(super) fn changed_paths<'before, V: PartialEq>(
    before: &'before BTreeMap<String, V>,
    after: &'before BTreeMap<String, V>,
) -> impl Iterator<Item = &'before String> {
    let mut old = before.keys().peekable();
    let mut new = after.keys().peekable();
    std::iter::from_fn(move || {
        loop {
            let path = match (old.peek(), new.peek()) {
                (Some(left), Some(right)) => match left.cmp(right) {
                    std::cmp::Ordering::Less => old.next(),
                    std::cmp::Ordering::Greater => new.next(),
                    std::cmp::Ordering::Equal => {
                        new.next();
                        old.next()
                    }
                },
                (Some(_), None) => old.next(),
                (None, Some(_)) => new.next(),
                (None, None) => return None,
            }?;
            if before.get(path) != after.get(path) {
                return Some(path);
            }
        }
    })
}

pub(super) fn extra<T: Payload>(value: &T) -> Result<usize, AggregateReason> {
    let mut weight = Weight::default();
    value.extra(&mut weight)?;
    Ok(weight.0)
}

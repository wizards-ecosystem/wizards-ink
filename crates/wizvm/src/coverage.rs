use wizexec::execution::FailureSite;
use wizir::span::Span;

use wizir::code::{
    Body, BodyId, FailureDeclaration, FailureProbePhase, FailureSiteKind, Op, Program,
};

/// Where in a failure site's life a probe is consulted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Phase {
    Attempt,
    Signal,
    Boundary,
    CleanupFailed,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Attempt => "attempt",
            Self::Signal => "signal",
            Self::Boundary => "boundary",
            Self::CleanupFailed => "cleanupFailed",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Outcome {
    Clear,
    Failed,
    Deferred,
    Aborted,
    Queued,
}

impl Outcome {
    fn name(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Failed => "failed",
            Self::Deferred => "deferred",
            Self::Aborted => "aborted",
            Self::Queued => "queued",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Default, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Counts {
    pub executions: u64,
    pub taken: u64,
    pub not_taken: u64,
}

impl Counts {
    fn add(&mut self, other: &Self) {
        self.executions = self.executions.saturating_add(other.executions);
        self.taken = self.taken.saturating_add(other.taken);
        self.not_taken = self.not_taken.saturating_add(other.not_taken);
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct InstructionSite {
    pub program: u32,
    pub body: u32,
    pub pc: u32,
    pub module: u32,
    #[cfg_attr(feature = "serde", serde(with = "wizexec::span::SpanFields"))]
    pub span: Span,
    pub branch: bool,
    pub counts: Counts,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SourceIdentity {
    pub module: u32,
    pub name: String,
    pub path: String,
    pub source: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct CodeAnchor {
    pub body: u32,
    pub pc: Option<u32>,
}

#[derive(Clone, PartialEq, Eq, Default, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct SemanticCounts {
    pub attempts: u64,
    pub signals: u64,
    pub consultations: u64,
    pub clear_attempts: u64,
    pub failed_attempts: u64,
    pub clear_boundaries: u64,
    pub failed_boundaries: u64,
}

impl SemanticCounts {
    pub fn failed(&self) -> bool {
        self.failed_attempts > 0 || self.failed_boundaries > 0 || self.signals > 0
    }

    fn add(&mut self, other: &Self) {
        self.attempts = self.attempts.saturating_add(other.attempts);
        self.signals = self.signals.saturating_add(other.signals);
        self.consultations = self.consultations.saturating_add(other.consultations);
        self.clear_attempts = self.clear_attempts.saturating_add(other.clear_attempts);
        self.failed_attempts = self.failed_attempts.saturating_add(other.failed_attempts);
        self.clear_boundaries = self.clear_boundaries.saturating_add(other.clear_boundaries);
        self.failed_boundaries = self
            .failed_boundaries
            .saturating_add(other.failed_boundaries);
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct SemanticSite {
    pub program: u32,
    pub body: u32,
    pub site: u32,
    pub kind: String,
    pub module: Option<u32>,
    #[cfg_attr(feature = "serde", serde(serialize_with = "wizexec::span::optional"))]
    pub span: Option<Span>,
    pub bindings: Vec<Option<u32>>,
    pub counts: SemanticCounts,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct SemanticObservation {
    pub sequence: u64,
    pub anchor: CodeAnchor,
    pub site: u32,
    pub phase: String,
    pub outcome: String,
    pub failure_kind: Option<&'static str>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct FailureSummary {
    pub kind: String,
    pub declared: usize,
    pub consulted: usize,
    pub failed: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum CleanupMode {
    Normal,
    Unwind,
    Delivery,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct CleanupObservation {
    pub id: u64,
    pub anchor: CodeAnchor,
    pub mode: CleanupMode,
    pub close_body: u32,
    pub entered: bool,
    pub completed: bool,
    pub failed: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(
    feature = "serde",
    serde(
        tag = "kind",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum HostResult {
    Unit,
    Text {
        value: String,
    },
    Bytes {
        value: Vec<u8>,
    },
    Line {
        value: Option<wizexec::runtime::StdinLine>,
    },
    Directory {
        entries: Vec<String>,
    },
    Error {
        category: String,
        message: String,
        raw_os_error: Option<i32>,
    },
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct HostObservation {
    pub anchor: CodeAnchor,
    pub request: wizexec::runtime::HostRequest,
    pub result: HostResult,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Report {
    pub program: u32,
    pub sources: Vec<SourceIdentity>,
    pub sites: Vec<InstructionSite>,
    pub executed_instructions: usize,
    pub total_instructions: usize,
    pub exercised_branch_outcomes: usize,
    pub total_branch_outcomes: usize,
    pub failures: Vec<SemanticSite>,
    pub observations: Vec<SemanticObservation>,
    pub host_outcomes: Vec<HostObservation>,
    pub cleanups: Vec<CleanupObservation>,
    pub failure_kinds: Vec<FailureSummary>,
    pub cleanup_complete: bool,
    pub origin_errors: Vec<String>,
    pub unfinished_bodies: Vec<u32>,
}

/// Failure sites no run failed: `lines` holds `(index into Report::sources, one-based line)`, `elsewhere` the sites with no user source.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct UnexercisedSites {
    pub lines: std::collections::BTreeSet<(usize, usize)>,
    pub elsewhere: usize,
}

impl Report {
    /// The report of a program no run has entered: every site unexercised.
    pub fn empty(program: &Program) -> Self {
        Collector::new(program).report(program)
    }

    pub fn unexercised_sites(&self, kind: &str) -> UnexercisedSites {
        let mut unexercised = UnexercisedSites::default();
        for site in self
            .failures
            .iter()
            .filter(|site| site.kind == kind && !site.counts.failed())
        {
            let located = site.module.zip(site.span).and_then(|(module, span)| {
                let index = self
                    .sources
                    .iter()
                    .position(|source| source.module == module && source.name != "<prelude>")?;
                let text = &self.sources[index].source;
                let head = text.get(..span.start as usize).unwrap_or(text);
                let line_ends = head.matches('\n').count() + head.matches('\r').count()
                    - head.matches("\r\n").count();
                Some((index, line_ends + 1))
            });
            match located {
                Some(line) => {
                    unexercised.lines.insert(line);
                }
                None => unexercised.elsewhere += 1,
            }
        }
        unexercised
    }

    pub fn merge(&mut self, other: Self) {
        for (site, other) in self.sites.iter_mut().zip(other.sites) {
            site.counts.add(&other.counts);
        }
        for (site, other) in self.failures.iter_mut().zip(other.failures) {
            site.counts.add(&other.counts);
        }
        let offset = self.observations.len() as u64;
        self.observations
            .extend(other.observations.into_iter().map(|mut observation| {
                observation.sequence += offset;
                observation
            }));
        self.host_outcomes.extend(other.host_outcomes);
        self.cleanup_complete &= other.cleanup_complete;
        self.origin_errors.extend(other.origin_errors);
        self.unfinished_bodies.extend(other.unfinished_bodies);
        let offset = self.cleanups.len() as u64;
        self.cleanups
            .extend(other.cleanups.into_iter().map(|mut cleanup| {
                cleanup.id += offset;
                cleanup
            }));
        self.failure_kinds = summaries(&self.failures.iter().collect::<Vec<_>>());
        self.executed_instructions = executed_instructions(&self.sites);
        self.exercised_branch_outcomes = exercised_branch_outcomes(&self.sites);
    }
}

pub(super) struct Collector {
    counts: Vec<Vec<Counts>>,
    failures: Vec<Vec<SemanticSite>>,
    site_kinds: Vec<Vec<FailureSiteKind>>,
    bindings: Vec<(
        Vec<wizir::code::FailureProbe>,
        Vec<Vec<wizir::code::FailureProbe>>,
    )>,
    observations: Vec<SemanticObservation>,
    cleanups: Vec<CleanupObservation>,
    host_outcomes: Vec<HostObservation>,
    origin_errors: Vec<String>,
}

impl Collector {
    pub(super) fn new(program: &Program) -> Self {
        Self {
            failures: program
                .bodies()
                .iter()
                .enumerate()
                .map(|(body_index, body)| failure_sites(body_index as u32, body))
                .collect(),
            site_kinds: program
                .bodies()
                .iter()
                .map(|body| declared_sites(body).iter().map(|site| site.kind).collect())
                .collect(),
            bindings: program
                .bodies()
                .iter()
                .map(|body| {
                    let metadata = body
                        .failure_metadata
                        .as_ref()
                        .expect("coverage metadata admitted");
                    (metadata.entry_probes.clone(), metadata.instructions.clone())
                })
                .collect(),
            observations: Vec::new(),
            cleanups: Vec::new(),
            host_outcomes: Vec::new(),
            origin_errors: Vec::new(),
            counts: program
                .bodies()
                .iter()
                .map(|body| vec![Counts::default(); body.code.len()])
                .collect(),
        }
    }

    pub(super) fn instruction(&mut self, body: BodyId, pc: usize) {
        let counts = &mut self.counts[body.0 as usize][pc];
        counts.executions = counts.executions.saturating_add(1);
    }

    pub(super) fn branch(&mut self, body: BodyId, pc: usize, taken: bool) {
        let counts = &mut self.counts[body.0 as usize][pc];
        if taken {
            counts.taken = counts.taken.saturating_add(1);
        } else {
            counts.not_taken = counts.not_taken.saturating_add(1);
        }
        let probes = self.bindings[body.0 as usize].1[pc].clone();
        for probe in probes {
            if let FailureProbePhase::OutcomeBranch { failure_when_taken } = probe.phase {
                let category = self.site_kinds[body.0 as usize][probe.site.0 as usize];
                self.observe(
                    CodeAnchor {
                        body: body.0,
                        pc: Some(pc as u32),
                    },
                    category,
                    Phase::Attempt,
                    if taken == failure_when_taken {
                        Outcome::Failed
                    } else {
                        Outcome::Clear
                    },
                );
            }
        }
    }

    pub(super) fn observe(
        &mut self,
        anchor: CodeAnchor,
        category: FailureSiteKind,
        phase: Phase,
        outcome: Outcome,
    ) {
        self.observe_details(anchor, category, phase, outcome, None);
    }

    pub(super) fn observe_panic(
        &mut self,
        anchor: CodeAnchor,
        phase: Phase,
        cause: Option<&wizexec::execution::FailureCause>,
    ) {
        let outcome = match cause {
            None => Outcome::Clear,
            Some(
                wizexec::execution::FailureCause::Panic
                | wizexec::execution::FailureCause::Deadlock,
            ) => Outcome::Failed,
            Some(_) => Outcome::Aborted,
        };
        self.observe_details(
            anchor,
            FailureSiteKind::Panic,
            phase,
            outcome,
            cause.map(wizexec::execution::FailureCause::kind),
        );
    }

    pub(super) fn host(&mut self, observation: HostObservation) {
        self.observe(
            observation.anchor,
            FailureSiteKind::HostError,
            Phase::Boundary,
            if matches!(observation.result, HostResult::Error { .. }) {
                Outcome::Failed
            } else {
                Outcome::Clear
            },
        );
        self.host_outcomes.push(observation);
    }

    pub(super) fn cleanup_queued(
        &mut self,
        anchor: CodeAnchor,
        mode: CleanupMode,
        close_body: BodyId,
    ) -> u64 {
        let id = self.cleanups.len() as u64;
        let (entry, instructions) = &self.bindings[anchor.body as usize];
        let probes = anchor
            .pc
            .map_or(entry.as_slice(), |pc| instructions[pc as usize].as_slice());
        if !probes.iter().any(|probe| {
            self.site_kinds[anchor.body as usize][probe.site.0 as usize] == FailureSiteKind::Cleanup
        }) {
            self.origin_errors.push(format!(
                "cleanup origin is absent for body {} pc {:?}",
                anchor.body, anchor.pc
            ));
        }
        self.observe(
            anchor,
            FailureSiteKind::Cleanup,
            Phase::Boundary,
            Outcome::Queued,
        );
        self.cleanups.push(CleanupObservation {
            id,
            anchor,
            mode,
            close_body: close_body.0,
            entered: false,
            completed: false,
            failed: None,
        });
        id
    }

    pub(super) fn cleanup_entered(&mut self, id: u64) {
        self.cleanups[id as usize].entered = true;
    }

    pub(super) fn cleanup_completed(&mut self, id: u64) {
        self.cleanups[id as usize].completed = true;
    }

    pub(super) fn cleanup_failed(&mut self, id: u64, message: String) {
        let cleanup = &mut self.cleanups[id as usize];
        if cleanup.failed.is_some() {
            return;
        }
        cleanup.failed = Some(message);
        let anchor = cleanup.anchor;
        self.observe(
            anchor,
            FailureSiteKind::Cleanup,
            Phase::CleanupFailed,
            Outcome::Failed,
        );
    }

    pub(super) fn report(self, program: &Program) -> Report {
        let mut sites = Vec::new();
        for (body_index, (body, counts)) in program.bodies().iter().zip(self.counts).enumerate() {
            for (pc, counts) in counts.into_iter().enumerate() {
                sites.push(InstructionSite {
                    program: 0,
                    body: body_index as u32,
                    pc: pc as u32,
                    module: body.module.0,
                    span: body.spans[pc],
                    branch: matches!(
                        body.code[pc],
                        Op::JumpIfFalse(..) | Op::JumpIfTrue(..) | Op::JumpIfIntGe(..)
                    ),
                    counts,
                });
            }
        }
        Report {
            program: 0,
            sources: program
                .world
                .modules
                .iter()
                .enumerate()
                .skip(wizir::language::std_modules())
                .zip(program.locations.parts())
                .map(|((index, name), (path, source))| SourceIdentity {
                    module: index as u32,
                    name: name.clone(),
                    path: path.to_string(),
                    source: source.to_string(),
                })
                .collect(),
            executed_instructions: executed_instructions(&sites),
            total_instructions: sites.len(),
            exercised_branch_outcomes: exercised_branch_outcomes(&sites),
            total_branch_outcomes: sites.iter().filter(|site| site.branch).count() * 2,
            sites,
            unfinished_bodies: Vec::new(),
            cleanup_complete: self
                .cleanups
                .iter()
                .all(|cleanup| cleanup.entered && (cleanup.completed || cleanup.failed.is_some())),
            origin_errors: self.origin_errors,
            failure_kinds: summaries(&self.failures.iter().flatten().collect::<Vec<_>>()),
            failures: self.failures.into_iter().flatten().collect(),
            observations: self.observations,
            host_outcomes: self.host_outcomes,
            cleanups: self.cleanups,
        }
    }

    fn observe_details(
        &mut self,
        anchor: CodeAnchor,
        category: FailureSiteKind,
        phase: Phase,
        outcome: Outcome,
        failure_kind: Option<&'static str>,
    ) {
        let (entry, instructions) = &self.bindings[anchor.body as usize];
        let probes = anchor
            .pc
            .map_or(entry.as_slice(), |pc| instructions[pc as usize].as_slice());
        for probe in probes {
            let site = &mut self.failures[anchor.body as usize][probe.site.0 as usize];
            if site.kind != kind(category) {
                continue;
            }
            let consulted = match phase {
                Phase::Attempt => matches!(probe.phase, FailureProbePhase::OutcomeBranch { .. }),
                Phase::Signal => probe.phase == FailureProbePhase::Signal,
                Phase::Boundary => probe.phase == FailureProbePhase::Boundary,
                Phase::CleanupFailed => true,
            };
            if !consulted {
                continue;
            }
            match phase {
                Phase::Attempt => {
                    site.counts.attempts = site.counts.attempts.saturating_add(1);
                }
                Phase::Signal => {
                    site.counts.signals = site.counts.signals.saturating_add(1);
                }
                Phase::Boundary => {
                    site.counts.consultations = site.counts.consultations.saturating_add(1);
                }
                Phase::CleanupFailed => {}
            }
            match (phase, outcome) {
                (Phase::Attempt, Outcome::Failed) => {
                    site.counts.failed_attempts = site.counts.failed_attempts.saturating_add(1);
                }
                (Phase::Attempt, Outcome::Clear) => {
                    site.counts.clear_attempts = site.counts.clear_attempts.saturating_add(1);
                }
                (Phase::Boundary | Phase::CleanupFailed, Outcome::Failed) => {
                    site.counts.failed_boundaries = site.counts.failed_boundaries.saturating_add(1);
                }
                (Phase::Boundary, Outcome::Clear) => {
                    site.counts.clear_boundaries = site.counts.clear_boundaries.saturating_add(1);
                }
                _ => {}
            }
            self.observations.push(SemanticObservation {
                sequence: self.observations.len() as u64,
                anchor,
                site: site.site,
                phase: phase.name().to_string(),
                outcome: outcome.name().to_string(),
                failure_kind,
            });
        }
    }
}

pub(super) struct Driver<'inner> {
    inner: &'inner mut dyn wizexec::runtime::RuntimeDriver,
    pub(super) anchor: Option<CodeAnchor>,
    pub(super) outcomes: Vec<HostObservation>,
}

impl<'inner> Driver<'inner> {
    pub(super) fn new(inner: &'inner mut dyn wizexec::runtime::RuntimeDriver) -> Self {
        Self {
            inner,
            anchor: None,
            outcomes: Vec::new(),
        }
    }

    fn observed<T>(
        &mut self,
        request: impl FnOnce() -> wizexec::runtime::HostRequest,
        result: &std::io::Result<T>,
        success: impl FnOnce(&T) -> HostResult,
    ) {
        if let Some(anchor) = self.anchor {
            let result = match result {
                Ok(value) => success(value),
                Err(error) => HostResult::Error {
                    category: format!("{:?}", error.kind()),
                    message: error.to_string(),
                    raw_os_error: error.raw_os_error(),
                },
            };
            self.outcomes.push(HostObservation {
                anchor,
                request: request(),
                result,
            });
        }
    }
}

impl wizexec::runtime::RuntimeDriver for Driver<'_> {
    fn observing(&self) -> bool {
        self.inner.observing()
    }
    fn observe(&mut self, event: wizexec::runtime::observations::Observation) {
        self.inner.observe(event);
    }
    fn observation_site(&mut self, site: Option<wizexec::runtime::observations::SourceSite>) {
        self.inner.observation_site(site);
    }
    fn observation_task(&mut self, task: Option<wizexec::runtime::observations::Task>) {
        self.inner.observation_task(task);
    }
    fn begin_execution(
        &mut self,
        profile: wizexec::execution::ExecutionProfile,
    ) -> Result<(), wizexec::execution::ConfigurationError> {
        self.inner.begin_execution(profile)
    }
    fn stdout(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let result = self.inner.stdout(bytes);
        self.observed(
            || wizexec::runtime::stdout_request(bytes),
            &result,
            |()| HostResult::Unit,
        );
        result
    }
    fn flush(&mut self) -> std::io::Result<()> {
        let result = self.inner.flush();
        self.observed(
            || wizexec::runtime::HostRequest::StdoutFlush,
            &result,
            |()| HostResult::Unit,
        );
        result
    }
    fn read_bytes(&mut self, count: usize, until: Option<u8>) -> std::io::Result<Option<Vec<u8>>> {
        let result = self.inner.read_bytes(count, until);
        self.observed(
            || wizexec::runtime::HostRequest::ReadStdin {
                count: count as u64,
                until,
            },
            &result,
            |value| HostResult::Bytes {
                value: value.clone().unwrap_or_default(),
            },
        );
        result
    }
    fn stderr(&mut self, text: &str) -> std::io::Result<()> {
        let result = self.inner.stderr(text);
        self.observed(
            || wizexec::runtime::HostRequest::Stderr {
                text: text.to_string(),
            },
            &result,
            |()| HostResult::Unit,
        );
        result
    }
    fn read_line(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        let result = self.inner.read_line();
        self.observed(
            || wizexec::runtime::HostRequest::ReadLine,
            &result,
            |value| HostResult::Line {
                value: value.clone().map(wizexec::runtime::StdinLine),
            },
        );
        result
    }
    fn is_terminal(&mut self, stream: wizexec::runtime::host::Stream) -> bool {
        self.inner.is_terminal(stream)
    }
    fn args(&mut self) -> &[String] {
        self.inner.args()
    }
    fn executable(&mut self) -> Option<String> {
        self.inner.executable()
    }
    fn env_names(&mut self, allowed: &dyn Fn(&str) -> bool) -> Vec<String> {
        self.inner.env_names(allowed)
    }
    fn fs(
        &mut self,
        request: wizexec::runtime::files::FsRequest,
    ) -> wizexec::runtime::files::FsOutcome {
        self.inner.fs(request)
    }
    fn revoked(&mut self, revoker: i64) {
        self.inner.revoked(revoker);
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
        class: wizir::foreign::evidence::EvidenceClass,
        digest: &dyn Fn() -> String,
    ) -> std::io::Result<wizexec::runtime::NativeAnswer> {
        self.inner.native(call, class, digest)
    }
    fn release_directory(&mut self, handle: u64) {
        self.inner.release_directory(handle);
    }
    fn capability(&mut self, event: wizexec::authority::audit::CapabilityEvent) {
        self.inner.capability(event);
    }
    fn through(&mut self, capability: &'static str) {
        self.inner.through(capability);
    }
    fn env_var(&mut self, name: &str) -> Option<String> {
        self.inner.env_var(name)
    }
    fn fs_read_text(
        &mut self,
        path: &wizexec::runtime::files::HostPath,
    ) -> std::io::Result<String> {
        let result = self.inner.fs_read_text(path);
        self.observed(
            || wizexec::runtime::HostRequest::ReadText {
                path: path.to_string_lossy(),
            },
            &result,
            |value| HostResult::Text {
                value: value.clone(),
            },
        );
        result
    }
    fn fs_write_text(
        &mut self,
        path: &wizexec::runtime::files::HostPath,
        text: &str,
    ) -> std::io::Result<()> {
        let result = self.inner.fs_write_text(path, text);
        self.observed(
            || wizexec::runtime::HostRequest::WriteText {
                path: path.to_string_lossy(),
                text: text.to_string(),
            },
            &result,
            |()| HostResult::Unit,
        );
        result
    }
    fn fs_read_bytes(
        &mut self,
        path: &wizexec::runtime::files::HostPath,
    ) -> std::io::Result<Vec<u8>> {
        let result = self.inner.fs_read_bytes(path);
        self.observed(
            || wizexec::runtime::HostRequest::ReadBytes {
                path: path.to_string_lossy(),
            },
            &result,
            |value| HostResult::Bytes {
                value: value.clone(),
            },
        );
        result
    }
    fn fs_write_bytes(
        &mut self,
        path: &wizexec::runtime::files::HostPath,
        bytes: &[u8],
    ) -> std::io::Result<()> {
        let result = self.inner.fs_write_bytes(path, bytes);
        self.observed(
            || wizexec::runtime::HostRequest::WriteBytes {
                path: path.to_string_lossy(),
                bytes: bytes.to_vec(),
            },
            &result,
            |()| HostResult::Unit,
        );
        result
    }
    fn fs_exists(&mut self, path: &wizexec::runtime::files::HostPath) -> bool {
        self.inner.fs_exists(path)
    }
    fn fs_list_dir(
        &mut self,
        path: &wizexec::runtime::files::HostPath,
    ) -> std::io::Result<Vec<String>> {
        let result = self.inner.fs_list_dir(path);
        self.observed(
            || wizexec::runtime::HostRequest::ListDirectory {
                path: path.to_string_lossy(),
            },
            &result,
            |entries| HostResult::Directory {
                entries: entries.clone(),
            },
        );
        result
    }
    fn now_ms(&mut self) -> i64 {
        self.inner.now_ms()
    }
    fn monotonic_ms(&mut self) -> i64 {
        self.inner.monotonic_ms()
    }
    fn signal(&mut self) -> Option<wizexec::runtime::host::HostSignal> {
        self.inner.signal()
    }
    fn submit(&mut self, op: wizexec::runtime::host::HostOp) -> wizexec::runtime::host::OpId {
        self.inner.submit(op)
    }
    fn complete(&mut self, block: bool) -> Vec<wizexec::runtime::host::Completion> {
        self.inner.complete(block)
    }
    fn abandon(&mut self, op: wizexec::runtime::host::OpId) {
        self.inner.abandon(op);
    }
    fn can_complete(&self) -> bool {
        self.inner.can_complete()
    }
    fn restore_stdin(&mut self, runs: &[(u64, usize)], bytes: Vec<u8>) {
        self.inner.restore_stdin(runs, bytes);
    }
    fn process(
        &mut self,
        request: wizexec::runtime::host::ProcRequest,
    ) -> wizexec::runtime::host::ProcOutcome {
        self.inner.process(request)
    }
    fn network(&mut self, request: wizexec::runtime::NetRequest) -> wizexec::runtime::NetOutcome {
        self.inner.network(request)
    }
    fn entropy(&mut self) -> u64 {
        self.inner.entropy()
    }
    fn secret_bytes(&mut self, count: usize) -> std::io::Result<Vec<u8>> {
        self.inner.secret_bytes(count)
    }
    fn request_exit(&mut self, code: u8) {
        self.inner.request_exit(code);
    }
    fn choose_task(&mut self, runnable: &[usize], event: u64) -> usize {
        self.inner.choose_task(runnable, event)
    }
    fn choose_queued_task(
        &mut self,
        runnable: &std::collections::VecDeque<usize>,
        event: u64,
    ) -> usize {
        self.inner.choose_queued_task(runnable, event)
    }
    fn effect_trace(&self) -> &[wizexec::runtime::EffectEvent] {
        self.inner.effect_trace()
    }
    fn requested_exits(&self) -> &[u8] {
        self.inner.requested_exits()
    }
    fn finish(&mut self) -> std::io::Result<()> {
        self.inner.finish()
    }
}

fn kind(value: FailureSiteKind) -> &'static str {
    match value {
        FailureSiteKind::TryPropagation => "tryPropagation",
        FailureSiteKind::Panic => "panic",
        FailureSiteKind::Assertion => "assertion",
        FailureSiteKind::HostError => "hostError",
        FailureSiteKind::Cleanup => "cleanup",
        FailureSiteKind::Cancellation => "cancellation",
        FailureSiteKind::ResourceLimit => "resourceLimit",
        FailureSiteKind::ChildTaskFailure => "childTaskFailure",
    }
}

fn executed_instructions(sites: &[InstructionSite]) -> usize {
    sites
        .iter()
        .filter(|site| site.counts.executions > 0)
        .count()
}

fn exercised_branch_outcomes(sites: &[InstructionSite]) -> usize {
    sites
        .iter()
        .filter(|site| site.branch)
        .map(|site| usize::from(site.counts.taken > 0) + usize::from(site.counts.not_taken > 0))
        .sum()
}

fn summaries(sites: &[&SemanticSite]) -> Vec<FailureSummary> {
    [
        "tryPropagation",
        "panic",
        "assertion",
        "hostError",
        "cleanup",
        "cancellation",
        "resourceLimit",
        "childTaskFailure",
    ]
    .into_iter()
    .map(|category| {
        let selected: Vec<_> = sites.iter().filter(|site| site.kind == category).collect();
        FailureSummary {
            kind: category.to_string(),
            declared: selected.len(),
            consulted: selected
                .iter()
                .filter(|site| {
                    site.counts.attempts > 0
                        || site.counts.consultations > 0
                        || site.counts.signals > 0
                })
                .count(),
            failed: selected.iter().filter(|site| site.counts.failed()).count(),
        }
    })
    .collect()
}

fn failure_sites(body_index: u32, body: &Body) -> Vec<SemanticSite> {
    let metadata = body
        .failure_metadata
        .as_ref()
        .expect("coverage metadata admitted");
    metadata
        .sites
        .iter()
        .enumerate()
        .map(|(id, site)| {
            let (module, span) = match site.origin {
                FailureSite::Source { module, span } => (Some(module.0), Some(span)),
                FailureSite::HostEntry => (None, None),
            };
            let mut bindings = Vec::new();
            if metadata
                .entry_probes
                .iter()
                .any(|probe| probe.site.0 as usize == id)
            {
                bindings.push(None);
            }
            bindings.extend(
                metadata
                    .instructions
                    .iter()
                    .enumerate()
                    .filter_map(|(pc, probes)| {
                        probes
                            .iter()
                            .any(|probe| probe.site.0 as usize == id)
                            .then_some(Some(pc as u32))
                    }),
            );
            SemanticSite {
                program: 0,
                body: body_index,
                site: id as u32,
                kind: kind(site.kind).to_string(),
                module,
                span,
                bindings,
                counts: SemanticCounts::default(),
            }
        })
        .collect()
}

fn declared_sites(body: &Body) -> &[FailureDeclaration] {
    body.failure_metadata
        .as_ref()
        .map_or(&[], |metadata| metadata.sites.as_slice())
}

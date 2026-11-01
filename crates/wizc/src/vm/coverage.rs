use crate::interp::ModuleUnit;
use crate::span::Span;

use super::code::{
    Body, BodyId, FailureOrigin, FailureProbePhase, FailureSite, FailureSiteKind, Op, Program,
};

#[derive(Clone, PartialEq, Eq, Default, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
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

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstructionSite {
    pub program: u32,
    pub body: u32,
    pub pc: u32,
    pub module: u32,
    pub span: Span,
    pub branch: bool,
    pub counts: Counts,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct SourceIdentity {
    pub module: u32,
    pub name: String,
    pub path: String,
    pub source: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
pub struct CodeAnchor {
    pub body: u32,
    pub pc: Option<u32>,
}

#[derive(Clone, PartialEq, Eq, Default, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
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

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticSite {
    pub program: u32,
    pub body: u32,
    pub site: u32,
    pub kind: String,
    pub module: Option<u32>,
    pub span: Option<Span>,
    pub bindings: Vec<Option<u32>>,
    pub counts: SemanticCounts,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticObservation {
    pub sequence: u64,
    pub anchor: CodeAnchor,
    pub site: u32,
    pub phase: String,
    pub outcome: String,
    pub failure_kind: Option<&'static str>,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct FailureSummary {
    pub kind: String,
    pub declared: usize,
    pub consulted: usize,
    pub failed: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CleanupMode {
    Normal,
    Unwind,
    Delivery,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupObservation {
    pub id: u64,
    pub anchor: CodeAnchor,
    pub mode: CleanupMode,
    pub close_body: u32,
    pub entered: bool,
    pub completed: bool,
    pub failed: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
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
        value: Option<String>,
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

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct HostObservation {
    pub anchor: CodeAnchor,
    pub request: crate::runtime::HostRequest,
    pub result: HostResult,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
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

impl Report {
    pub(super) fn merge(&mut self, other: Self) {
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
    bindings: Vec<(
        Vec<super::code::FailureProbe>,
        Vec<Vec<super::code::FailureProbe>>,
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
                let category = match self.failures[body.0 as usize][probe.site.0 as usize]
                    .kind
                    .as_str()
                {
                    "tryPropagation" => FailureSiteKind::TryPropagation,
                    "assertion" => FailureSiteKind::Assertion,
                    _ => unreachable!("verified outcome probe"),
                };
                self.observe(
                    CodeAnchor {
                        body: body.0,
                        pc: Some(pc as u32),
                    },
                    category,
                    "attempt",
                    if taken == failure_when_taken {
                        "failed"
                    } else {
                        "clear"
                    },
                );
            }
        }
    }

    pub(crate) fn observe(
        &mut self,
        anchor: CodeAnchor,
        category: FailureSiteKind,
        phase: &str,
        outcome: &str,
    ) {
        self.observe_details(anchor, category, phase, outcome, None);
    }

    pub(super) fn observe_panic(
        &mut self,
        anchor: CodeAnchor,
        phase: &str,
        cause: Option<&crate::execution::FailureCause>,
    ) {
        let outcome = match cause {
            None => "clear",
            Some(
                crate::execution::FailureCause::Panic | crate::execution::FailureCause::Deadlock,
            ) => "failed",
            Some(_) => "aborted",
        };
        self.observe_details(
            anchor,
            FailureSiteKind::Panic,
            phase,
            outcome,
            cause.map(crate::execution::FailureCause::kind),
        );
    }

    pub(super) fn host(&mut self, observation: HostObservation) {
        self.observe(
            observation.anchor,
            FailureSiteKind::HostError,
            "boundary",
            if matches!(observation.result, HostResult::Error { .. }) {
                "failed"
            } else {
                "clear"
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
            self.failures[anchor.body as usize][probe.site.0 as usize].kind == "cleanup"
        }) {
            self.origin_errors.push(format!(
                "cleanup origin is absent for body {} pc {:?}",
                anchor.body, anchor.pc
            ));
        }
        self.observe(anchor, FailureSiteKind::Cleanup, "boundary", "queued");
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
        self.observe(anchor, FailureSiteKind::Cleanup, "cleanupFailed", "failed");
    }

    pub(super) fn report(mut self, program: &Program, units: &[ModuleUnit<'_>]) -> Report {
        let homes = homes(program);
        self.fold_copies(&homes);
        let mut sites = Vec::new();
        for (body_index, (body, counts)) in program.bodies().iter().zip(self.counts).enumerate() {
            if homes[body_index].is_some() {
                continue;
            }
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
            sources: units
                .iter()
                .enumerate()
                .map(|(index, unit)| SourceIdentity {
                    module: (index + crate::check::world::STD_MODULES) as u32,
                    name: unit.name.clone(),
                    path: unit.path.clone(),
                    source: unit.source.to_string(),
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
        phase: &str,
        outcome: &str,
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
            if phase == "signal" && probe.phase != FailureProbePhase::Signal {
                continue;
            }
            if phase == "boundary" && probe.phase != FailureProbePhase::Boundary {
                continue;
            }
            if phase == "attempt" && !matches!(probe.phase, FailureProbePhase::OutcomeBranch { .. })
            {
                continue;
            }
            match phase {
                "attempt" => {
                    site.counts.attempts = site.counts.attempts.saturating_add(1);
                }
                "signal" => {
                    site.counts.signals = site.counts.signals.saturating_add(1);
                }
                "boundary" => {
                    site.counts.consultations = site.counts.consultations.saturating_add(1);
                }
                _ => {}
            }
            match (phase, outcome) {
                ("attempt", "failed") => {
                    site.counts.failed_attempts = site.counts.failed_attempts.saturating_add(1);
                }
                ("attempt", "clear") => {
                    site.counts.clear_attempts = site.counts.clear_attempts.saturating_add(1);
                }
                ("boundary" | "cleanupFailed", "failed") => {
                    site.counts.failed_boundaries = site.counts.failed_boundaries.saturating_add(1);
                }
                ("boundary", "clear") => {
                    site.counts.clear_boundaries = site.counts.clear_boundaries.saturating_add(1);
                }
                _ => {}
            }
            self.observations.push(SemanticObservation {
                sequence: self.observations.len() as u64,
                anchor,
                site: site.site,
                phase: phase.to_string(),
                outcome: outcome.to_string(),
                failure_kind,
            });
        }
    }

    /// Credits a Copy body's runs to its general body and undeclares the Copy body's sites.
    fn fold_copies(&mut self, homes: &[Option<Home>]) {
        for (copy, home) in homes.iter().enumerate() {
            let Some(home) = home else {
                continue;
            };
            for (pc, counts) in std::mem::take(&mut self.counts[copy])
                .into_iter()
                .enumerate()
            {
                if let Some(target) = home.pcs[pc] {
                    self.counts[home.body as usize][target as usize].add(&counts);
                }
            }
            for (id, site) in std::mem::take(&mut self.failures[copy])
                .into_iter()
                .enumerate()
            {
                if let Some(target) = home.sites[id] {
                    self.failures[home.body as usize][target as usize]
                        .counts
                        .add(&site.counts);
                }
            }
        }
        let anchor = |anchor: &mut CodeAnchor| {
            if let Some(home) = &homes[anchor.body as usize] {
                anchor.body = home.body;
                anchor.pc = anchor.pc.and_then(|pc| home.pcs[pc as usize]);
            }
        };
        let origin_errors = &mut self.origin_errors;
        self.observations.retain_mut(|observation| {
            if let Some(home) = &homes[observation.anchor.body as usize] {
                let Some(site) = home.sites[observation.site as usize] else {
                    origin_errors.push(format!(
                        "failure origin is absent for body {} site {}",
                        observation.anchor.body, observation.site
                    ));
                    return false;
                };
                observation.site = site;
            }
            anchor(&mut observation.anchor);
            true
        });
        for (sequence, observation) in self.observations.iter_mut().enumerate() {
            observation.sequence = sequence as u64;
        }
        for cleanup in &mut self.cleanups {
            anchor(&mut cleanup.anchor);
        }
        for outcome in &mut self.host_outcomes {
            anchor(&mut outcome.anchor);
        }
    }
}

/// Where a Copy body's instructions and failure sites stand in its general body.
struct Home {
    body: u32,
    pcs: Vec<Option<u32>>,
    sites: Vec<Option<u32>>,
}

pub(super) struct Driver<'inner> {
    inner: &'inner mut dyn crate::runtime::RuntimeDriver,
    pub(super) anchor: Option<CodeAnchor>,
    pub(super) outcomes: Vec<HostObservation>,
}

impl<'inner> Driver<'inner> {
    pub(super) fn new(inner: &'inner mut dyn crate::runtime::RuntimeDriver) -> Self {
        Self {
            inner,
            anchor: None,
            outcomes: Vec::new(),
        }
    }

    fn observed<T>(
        &mut self,
        request: impl FnOnce() -> crate::runtime::HostRequest,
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

impl crate::runtime::RuntimeDriver for Driver<'_> {
    fn observing(&self) -> bool {
        self.inner.observing()
    }
    fn observe(&mut self, event: crate::runtime::observations::Observation) {
        self.inner.observe(event);
    }
    fn observation_site(&mut self, site: Option<crate::runtime::observations::SourceSite>) {
        self.inner.observation_site(site);
    }
    fn observation_task(&mut self, task: Option<crate::runtime::observations::Task>) {
        self.inner.observation_task(task);
    }
    fn begin_execution(
        &mut self,
        profile: crate::execution::ExecutionProfile,
    ) -> Result<(), crate::execution::ConfigurationError> {
        self.inner.begin_execution(profile)
    }
    fn stdout(&mut self, text: &str) -> std::io::Result<()> {
        let result = self.inner.stdout(text);
        self.observed(
            || crate::runtime::HostRequest::Stdout {
                text: text.to_string(),
            },
            &result,
            |()| HostResult::Unit,
        );
        result
    }
    fn stderr(&mut self, text: &str) -> std::io::Result<()> {
        let result = self.inner.stderr(text);
        self.observed(
            || crate::runtime::HostRequest::Stderr {
                text: text.to_string(),
            },
            &result,
            |()| HostResult::Unit,
        );
        result
    }
    fn read_line(&mut self) -> std::io::Result<Option<String>> {
        let result = self.inner.read_line();
        self.observed(
            || crate::runtime::HostRequest::ReadLine,
            &result,
            |value| HostResult::Line {
                value: value.clone(),
            },
        );
        result
    }
    fn args(&mut self) -> &[String] {
        self.inner.args()
    }
    fn env_var(&mut self, name: &str) -> Option<String> {
        self.inner.env_var(name)
    }
    fn fs_read_text(&mut self, path: &str) -> std::io::Result<String> {
        let result = self.inner.fs_read_text(path);
        self.observed(
            || crate::runtime::HostRequest::ReadText {
                path: path.to_string(),
            },
            &result,
            |value| HostResult::Text {
                value: value.clone(),
            },
        );
        result
    }
    fn fs_write_text(&mut self, path: &str, text: &str) -> std::io::Result<()> {
        let result = self.inner.fs_write_text(path, text);
        self.observed(
            || crate::runtime::HostRequest::WriteText {
                path: path.to_string(),
                text: text.to_string(),
            },
            &result,
            |()| HostResult::Unit,
        );
        result
    }
    fn fs_read_bytes(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
        let result = self.inner.fs_read_bytes(path);
        self.observed(
            || crate::runtime::HostRequest::ReadBytes {
                path: path.to_string(),
            },
            &result,
            |value| HostResult::Bytes {
                value: value.clone(),
            },
        );
        result
    }
    fn fs_write_bytes(&mut self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
        let result = self.inner.fs_write_bytes(path, bytes);
        self.observed(
            || crate::runtime::HostRequest::WriteBytes {
                path: path.to_string(),
                bytes: bytes.to_vec(),
            },
            &result,
            |()| HostResult::Unit,
        );
        result
    }
    fn fs_exists(&mut self, path: &str) -> bool {
        self.inner.fs_exists(path)
    }
    fn fs_list_dir(&mut self, path: &str) -> std::io::Result<Vec<String>> {
        let result = self.inner.fs_list_dir(path);
        self.observed(
            || crate::runtime::HostRequest::ListDirectory {
                path: path.to_string(),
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
    fn sleep_ms(&mut self, ms: u64) {
        self.inner.sleep_ms(ms);
    }
    fn entropy(&mut self) -> u64 {
        self.inner.entropy()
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
    fn effect_trace(&self) -> &[crate::runtime::EffectEvent] {
        self.inner.effect_trace()
    }
    fn requested_exits(&self) -> &[u8] {
        self.inner.requested_exits()
    }
    fn finish(&mut self) {
        self.inner.finish();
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
                FailureOrigin::Source { module, span } => (Some(module.0), Some(span)),
                FailureOrigin::HostEntry => (None, None),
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

/// A Copy instruction or site pairs with the general one of the same span and kind, in order.
fn homes(program: &Program) -> Vec<Option<Home>> {
    let mut homes: Vec<Option<Home>> = program.bodies().iter().map(|_| None).collect();
    for (copy, general) in &program.copy_of {
        let (from, to) = (program.body(*copy), program.body(*general));
        let key = |body: &Body, pc: usize| (body.spans[pc], std::mem::discriminant(&body.code[pc]));
        let mut targets = std::collections::HashMap::<_, std::collections::VecDeque<u32>>::new();
        for pc in 0..to.code.len() {
            targets.entry(key(to, pc)).or_default().push_back(pc as u32);
        }
        let pcs = (0..from.code.len())
            .map(|pc| {
                targets
                    .get_mut(&key(from, pc))
                    .and_then(std::collections::VecDeque::pop_front)
            })
            .collect();
        let sites = |body: &Body| {
            body.failure_metadata
                .as_ref()
                .map_or(&[][..], |metadata| metadata.sites.as_slice())
                .to_vec()
        };
        homes[copy.0 as usize] = Some(Home {
            body: general.0,
            pcs,
            sites: pair_sites(&sites(from), &sites(to)),
        });
    }
    homes
}

/// A Copy site takes the first unclaimed general site of its kind and origin, else shares the first.
fn pair_sites(from: &[FailureSite], to: &[FailureSite]) -> Vec<Option<u32>> {
    let mut claimed = vec![false; to.len()];
    from.iter()
        .map(|site| {
            let target = (0..to.len())
                .find(|target| !claimed[*target] && to[*target] == *site)
                .or_else(|| to.iter().position(|candidate| candidate == site))?;
            claimed[target] = true;
            Some(target as u32)
        })
        .collect()
}

#[cfg(test)]
mod tests;

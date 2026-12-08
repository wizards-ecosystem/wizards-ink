pub(super) mod bounds;

pub use bounds::{AggregatePhase, AggregateReason, AggregateRefusal, AggregateUsage};

use crate::authority::CheckedLaunch;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::authority::{Allowance, Launch};
use crate::execution::ExecutionProfile;
use crate::runtime::{Recording, SimulationDriver};

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixOptions {
    pub steps_per_phase: u64,
    pub max_fault_cases: u64,
    pub aggregate_steps_per_phase: u64,
    pub max_report_bytes: usize,
}

impl MatrixOptions {
    pub const DEFAULT_STEPS_PER_PHASE: u64 = 1_000_000;
    pub const MAX_SUPPORTED_STEPS: u64 = 100_000_000;
    pub const DEFAULT_MAX_FAULT_CASES: u64 = 256;
    pub const MAX_SUPPORTED_FAULT_CASES: u64 = 4_096;
    pub const DEFAULT_AGGREGATE_STEPS: u64 = 64_000_000;
    pub const MAX_SUPPORTED_AGGREGATE_STEPS: u64 = 1_000_000_000;
    pub const DEFAULT_REPORT_BYTES: usize = 67_108_864;
    pub const MAX_SUPPORTED_REPORT_BYTES: usize = 268_435_456;

    pub fn validate(self) -> Result<Self, String> {
        if self.steps_per_phase == 0 || self.steps_per_phase > Self::MAX_SUPPORTED_STEPS {
            return Err(format!(
                "matrix per-phase step quota must be between 1 and {}",
                Self::MAX_SUPPORTED_STEPS
            ));
        }
        if self.max_fault_cases > Self::MAX_SUPPORTED_FAULT_CASES {
            return Err(format!(
                "matrix case quota must be at most {}",
                Self::MAX_SUPPORTED_FAULT_CASES
            ));
        }
        if self.aggregate_steps_per_phase == 0
            || self.aggregate_steps_per_phase > Self::MAX_SUPPORTED_AGGREGATE_STEPS
        {
            return Err(format!(
                "matrix aggregate per-phase step quota must be between 1 and {}",
                Self::MAX_SUPPORTED_AGGREGATE_STEPS
            ));
        }
        if self.max_report_bytes == 0 || self.max_report_bytes > Self::MAX_SUPPORTED_REPORT_BYTES {
            return Err(format!(
                "matrix retained report byte quota must be between 1 and {}",
                Self::MAX_SUPPORTED_REPORT_BYTES
            ));
        }
        Ok(self)
    }
}

impl Default for MatrixOptions {
    fn default() -> Self {
        Self {
            steps_per_phase: Self::DEFAULT_STEPS_PER_PHASE,
            max_fault_cases: Self::DEFAULT_MAX_FAULT_CASES,
            aggregate_steps_per_phase: Self::DEFAULT_AGGREGATE_STEPS,
            max_report_bytes: Self::DEFAULT_REPORT_BYTES,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Default, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SimulationWorld {
    #[serde(deserialize_with = "unique_text_map")]
    pub files: BTreeMap<String, String>,
    #[serde(deserialize_with = "unique_directories")]
    pub directories: BTreeSet<String>,
    #[serde(deserialize_with = "unique_text_map")]
    pub links: BTreeMap<String, String>,
    #[serde(deserialize_with = "unique_directories")]
    pub roots: BTreeSet<String>,
    pub stdin: Vec<String>,
    #[serde(deserialize_with = "unique_text_map")]
    pub env: BTreeMap<String, String>,
    pub args: Vec<String>,
    pub processes: Vec<crate::runtime::ScriptedProcess>,
    pub network: crate::runtime::ScriptedNetwork,
    pub now_ms: i64,
    /// Signals the host sends, each when virtual time reaches its first field.
    pub signals: Vec<(i64, crate::runtime::host::HostSignal)>,
}

impl SimulationWorld {
    pub fn from_json(text: &str) -> Result<Self, String> {
        let world: Self = serde_json::from_str(text).map_err(|error| error.to_string())?;
        world.validate()
    }

    pub fn validate(self) -> Result<Self, String> {
        self.validate_owned().map_err(WorldError::message)
    }

    pub(super) fn validate_borrowed(&self) -> Result<(), String> {
        self.validate_entries().map_err(WorldError::message)
    }

    pub fn driver(&self, seed: u64, profile: ExecutionProfile) -> SimulationDriver {
        let mut driver = SimulationDriver::with_profile(seed, profile);
        self.populate(&mut driver);
        driver
    }

    pub fn replay(&self, recording: Recording) -> SimulationDriver {
        let mut driver = SimulationDriver::replay(recording);
        self.populate(&mut driver);
        driver
    }

    fn validate_owned(self) -> Result<Self, WorldError> {
        self.validate_entries()?;
        let mut files = BTreeMap::new();
        for (path, contents) in self.files {
            files.insert(normalized_path(path)?, contents);
        }
        let mut directories = BTreeSet::new();
        for path in self.directories {
            directories.insert(normalized_path(path)?);
        }
        let mut links = BTreeMap::new();
        for (path, target) in self.links {
            links.insert(normalized_path(path)?, target);
        }
        let mut roots = BTreeSet::new();
        for path in self.roots {
            roots.insert(normalized_path(path)?);
        }
        Ok(Self {
            files,
            directories,
            links,
            roots,
            ..self
        })
    }

    #[expect(clippy::too_many_lines, reason = "one check per world field")]
    fn validate_entries(&self) -> Result<(), WorldError> {
        for path in self.files.keys() {
            let normalized = PathView::checked(path)?;
            if normalized.bytes().eq(b"/".iter().copied()) {
                return Err(WorldError::Invalid(
                    "simulated root `/` is a directory".to_string(),
                ));
            }
            if self
                .files
                .range::<str, _>((
                    std::ops::Bound::Unbounded,
                    std::ops::Bound::Excluded(path.as_str()),
                ))
                .any(|(previous, _)| normalized.equals(PathView::new(previous)))
            {
                return Err(WorldError::Invalid(format!(
                    "duplicate simulated file path `{}`",
                    normalized.display()?
                )));
            }
        }
        for path in &self.directories {
            let normalized = PathView::checked(path)?;
            if self
                .directories
                .range::<str, _>((
                    std::ops::Bound::Unbounded,
                    std::ops::Bound::Excluded(path.as_str()),
                ))
                .any(|previous| normalized.equals(PathView::new(previous)))
            {
                return Err(WorldError::Invalid(format!(
                    "duplicate simulated directory path `{}`",
                    normalized.display()?
                )));
            }
        }
        let mut invalid_file: Option<(PathView<'_>, bool)> = None;
        for file in self.files.keys() {
            let file = PathView::new(file);
            let directory = self
                .directories
                .iter()
                .any(|path| file.equals(PathView::new(path)));
            let contains_path = self
                .files
                .keys()
                .chain(self.directories.iter())
                .any(|path| PathView::new(path).child_of(file));
            if (directory || contains_path)
                && invalid_file
                    .is_none_or(|(previous, _)| file.bytes().cmp(previous.bytes()).is_lt())
            {
                invalid_file = Some((file, directory));
            }
        }
        if let Some((file, is_directory)) = invalid_file {
            let file = file.display()?;
            return Err(WorldError::Invalid(if is_directory {
                format!("simulated path `{file}` is both a file and a directory")
            } else {
                format!("simulated file `{file}` contains another path")
            }));
        }
        for (link, target) in &self.links {
            let normalized = PathView::checked(link)?;
            if target.is_empty() || target.contains('\0') {
                return Err(WorldError::Invalid(format!(
                    "simulated link `{}` needs a nonempty target without NUL",
                    normalized.display()?
                )));
            }
            let taken = self
                .files
                .keys()
                .chain(self.directories.iter())
                .any(|path| normalized.equals(PathView::new(path)));
            if taken {
                return Err(WorldError::Invalid(format!(
                    "simulated link `{}` is also a file or directory",
                    normalized.display()?
                )));
            }
        }
        for root in &self.roots {
            let normalized = PathView::checked(root)?;
            let directory = normalized.bytes().eq(b"/".iter().copied())
                || self
                    .directories
                    .iter()
                    .any(|path| normalized.equals(PathView::new(path)))
                || self
                    .files
                    .keys()
                    .chain(self.directories.iter())
                    .any(|path| PathView::new(path).child_of(normalized));
            if !directory {
                return Err(WorldError::Invalid(format!(
                    "simulated root `{}` is not a directory of the world",
                    normalized.display()?
                )));
            }
        }
        for process in &self.processes {
            process.validate().map_err(WorldError::Invalid)?;
        }
        self.network.validate().map_err(WorldError::Invalid)?;
        if self
            .env
            .iter()
            .any(|(key, value)| key.is_empty() || key.contains(['=', '\0']) || value.contains('\0'))
            || self.args.iter().any(|arg| arg.contains('\0'))
        {
            return Err(WorldError::Invalid(
                "simulated arguments or environment contain an invalid entry".to_string(),
            ));
        }
        Ok(())
    }

    fn populate(&self, driver: &mut SimulationDriver) {
        let rooted = |path: &String| SimulationDriver::rooted(path);
        driver.files = self
            .files
            .iter()
            .map(|(path, text)| (rooted(path), text.as_bytes().to_vec()))
            .collect();
        driver.directories = self.directories.iter().map(rooted).collect();
        driver.links = self
            .links
            .iter()
            .map(|(path, target)| (rooted(path), target.clone()))
            .collect();
        driver.roots = self.roots.iter().map(rooted).collect();
        driver.stdin = self
            .stdin
            .iter()
            .flat_map(|line| {
                let ended = line.ends_with('\n');
                line.bytes().chain((!ended).then_some(b'\n'))
            })
            .collect();
        driver.env.clone_from(&self.env);
        driver.args.clone_from(&self.args);
        driver.scripts.clone_from(&self.processes);
        driver.network.clone_from(&self.network);
        driver.now_ms = self.now_ms;
        driver.signals.clone_from(&self.signals);
    }
}

#[derive(Debug)]
enum WorldError {
    Invalid(String),
    Allocation,
}

impl WorldError {
    fn message(self) -> String {
        match self {
            Self::Invalid(message) => message,
            Self::Allocation => AggregateReason::ReportAllocation.code().to_string(),
        }
    }
}

#[derive(Clone, Copy)]
struct PathView<'text> {
    text: &'text str,
    length: usize,
}

impl<'text> PathView<'text> {
    fn new(text: &'text str) -> Self {
        let length = text.trim_end_matches(['/', '\\']).len().max(1);
        Self { text, length }
    }

    fn checked(text: &'text str) -> Result<Self, WorldError> {
        if text.is_empty() || text.contains('\0') {
            return Err(WorldError::Invalid(
                "simulated paths must be nonempty and contain no NUL".to_string(),
            ));
        }
        if text
            .split(['/', '\\'])
            .any(|segment| matches!(segment, "." | ".."))
            || text
                .as_bytes()
                .windows(2)
                .any(|pair| pair.iter().all(|byte| matches!(byte, b'/' | b'\\')))
        {
            let path = Self {
                text,
                length: text.len(),
            }
            .display()?;
            return Err(WorldError::Invalid(format!(
                "simulated path `{path}` is not canonical"
            )));
        }
        Ok(Self::new(text))
    }

    fn bytes(self) -> impl Iterator<Item = u8> + 'text {
        let relative = !self.text.starts_with(['/', '\\']);
        relative
            .then_some(b'/')
            .into_iter()
            .chain(
                self.text.as_bytes()[..self.length]
                    .iter()
                    .map(|byte| if *byte == b'\\' { b'/' } else { *byte }),
            )
    }

    fn equals(self, other: Self) -> bool {
        self.bytes().eq(other.bytes())
    }

    fn child_of(self, parent: Self) -> bool {
        let mut path = self.bytes();
        for byte in parent.bytes() {
            if path.next() != Some(byte) {
                return false;
            }
        }
        path.next() == Some(b'/')
    }

    fn display(self) -> Result<String, WorldError> {
        bounds::text(&self.text[..self.length])
            .map(normalize_separators)
            .map_err(|_| WorldError::Allocation)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixUsage {
    pub ordinary_steps: u64,
    pub cleanup_steps: u64,
    pub maximum_total_steps: u64,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixLimit {
    pub code: &'static str,
    pub limit: u64,
    pub cleanup_incomplete: bool,
    pub unfinished_bodies: Vec<u32>,
}

pub(super) struct Control {
    remaining: u64,
    cleanup_remaining: u64,
    limit: u64,
    ordinary_limit: u64,
    cleanup_limit: u64,
    aggregate_limit: Option<u64>,
    refusal: Option<MatrixLimit>,
}

impl Control {
    pub(super) fn new(options: MatrixOptions) -> Result<Self, String> {
        let options = options.validate()?;
        Ok(Self {
            remaining: options.steps_per_phase,
            cleanup_remaining: options.steps_per_phase,
            limit: options.steps_per_phase,
            ordinary_limit: options.steps_per_phase,
            cleanup_limit: options.steps_per_phase,
            aggregate_limit: None,
            refusal: None,
        })
    }

    pub(super) fn aggregate(
        options: MatrixOptions,
        ordinary: u64,
        cleanup: u64,
    ) -> Result<Self, String> {
        let mut control = Self::new(options)?;
        control.ordinary_limit = options.steps_per_phase.min(ordinary);
        control.cleanup_limit = options.steps_per_phase.min(cleanup);
        control.remaining = control.ordinary_limit;
        control.cleanup_remaining = control.cleanup_limit;
        control.aggregate_limit = Some(options.aggregate_steps_per_phase);
        Ok(control)
    }

    pub(super) fn spend(&mut self) -> bool {
        let ordinary = self.refusal.is_none() && self.remaining > 0;
        if ordinary {
            self.remaining -= 1;
        }
        ordinary
    }

    /// A step past the ordinary allowance runs only while cleanup shields it.
    pub(super) fn admit_beyond(&mut self, shielded: bool) -> bool {
        let aggregate = self
            .aggregate_limit
            .filter(|_| self.ordinary_limit < self.limit);
        let refusal = self.refusal.get_or_insert(MatrixLimit {
            code: if aggregate.is_some() {
                "matrix-aggregate-ordinary-limit"
            } else {
                "matrix-execution-limit"
            },
            limit: aggregate.unwrap_or(self.limit),
            cleanup_incomplete: false,
            unfinished_bodies: Vec::new(),
        });
        if shielded && self.cleanup_remaining > 0 {
            self.cleanup_remaining -= 1;
            true
        } else {
            refusal.cleanup_incomplete |= shielded;
            if shielded && self.cleanup_limit < self.limit {
                refusal.code = "matrix-aggregate-cleanup-limit";
                refusal.limit = self.aggregate_limit.expect("aggregate cleanup allowance");
            }
            false
        }
    }

    pub(super) fn usage(&self) -> MatrixUsage {
        MatrixUsage {
            ordinary_steps: self.ordinary_limit - self.remaining,
            cleanup_steps: self.cleanup_limit - self.cleanup_remaining,
            maximum_total_steps: self.limit.checked_mul(2).expect("validated matrix quota"),
        }
    }

    pub(super) fn unfinished(&mut self, bodies: Vec<u32>) {
        if let Some(refusal) = &mut self.refusal {
            refusal.unfinished_bodies = bodies;
        }
    }

    pub(super) fn refusal(&self) -> Option<&MatrixLimit> {
        self.refusal.as_ref()
    }
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicationAssessment {
    pub assessed: bool,
    pub violations: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaseFacts {
    #[serde(serialize_with = "serialize_failure")]
    pub failure: Option<crate::interp::Panic>,
    pub stdout: String,
    pub stderr: String,
    pub host_occurrences: Vec<crate::runtime::HostOccurrence>,
    pub files: BTreeMap<String, String>,
    pub fault_files: Option<BTreeMap<String, String>>,
    /// The input left unread, and what was left when the fault fired, as text.
    pub stdin: String,
    pub now_ms: i64,
    pub fault_stdin: Option<String>,
    pub fault_now_ms: Option<i64>,
    pub post_fault_file_changes: Vec<FileChange>,
    pub decisions: Vec<usize>,
    pub effects: Vec<crate::runtime::EffectEvent>,
    pub requested_exits: Vec<u8>,
    pub applied_faults: usize,
    pub quota: MatrixUsage,
    pub refusal: Option<MatrixLimit>,
    pub coverage: super::coverage::Report,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaseReport {
    pub target: Option<crate::runtime::HostOccurrence>,
    pub facts: CaseFacts,
    pub replay: CaseFacts,
    pub replay_divergence: Option<String>,
    pub publication_assessment: PublicationAssessment,
    pub execution_replay_complete: bool,
    /// The injected failure left the test passing with the baseline's output and exits.
    pub uncovered: bool,
    pub complete: bool,
    pub incomplete_reasons: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixReport {
    pub seed: u64,
    pub max_call_depth: u32,
    pub options: MatrixOptions,
    pub world: SimulationWorld,
    pub baseline: CaseReport,
    pub cases: Vec<CaseReport>,
    pub execution_replay_complete: bool,
    pub complete: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct MatrixRequest<'world> {
    pub test: usize,
    pub seed: u64,
    pub profile: ExecutionProfile,
    pub world: &'world SimulationWorld,
    pub options: MatrixOptions,
    pub allowance: &'world Allowance,
    pub assess_publication: Option<fn(&CaseFacts) -> Vec<String>>,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixOutcome {
    pub report: Option<MatrixReport>,
    pub interrupted: Option<CaseFacts>,
    pub refusal: Option<AggregateRefusal>,
    pub usage: AggregateUsage,
}

struct Stop {
    interrupted: Option<CaseFacts>,
    target: Option<(u64, u64)>,
    reason: AggregateReason,
    phase: AggregatePhase,
    known_targets: Option<usize>,
}

impl Stop {
    fn before_targets(
        interrupted: Option<CaseFacts>,
        reason: AggregateReason,
        phase: AggregatePhase,
    ) -> Self {
        Self {
            interrupted,
            target: None,
            reason,
            phase,
            known_targets: None,
        }
    }
}

struct VmRun {
    failure: Option<crate::interp::Panic>,
    quota: MatrixUsage,
    refusal: Result<Option<(MatrixLimit, usize)>, AggregateReason>,
    coverage: super::coverage::Report,
}

struct CaseParts {
    replay_divergence: Option<String>,
    publication_assessment: PublicationAssessment,
    execution_replay_complete: bool,
    incomplete_reasons: Vec<String>,
    target: Option<crate::runtime::HostOccurrence>,
}

enum CaseOutcome {
    Complete(Box<CaseReport>),
    Stopped {
        facts: Option<Box<CaseFacts>>,
        bytes: usize,
        reason: AggregateReason,
        phase: AggregatePhase,
    },
}

impl CaseOutcome {
    fn stopped(
        facts: Option<CaseFacts>,
        bytes: usize,
        reason: AggregateReason,
        phase: AggregatePhase,
    ) -> Self {
        Self::Stopped {
            facts: facts.map(Box::new),
            bytes,
            reason,
            phase,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct MatrixProgram<'run> {
    pub(super) program: &'run super::code::Program,
    pub(super) checked: &'run crate::check::Checked,
    pub(super) units: &'run [crate::interp::ModuleUnit<'run>],
}

pub fn run(
    program: &super::code::Program,
    checked: &crate::check::Checked,
    units: &[crate::interp::ModuleUnit<'_>],
    request: MatrixRequest<'_>,
) -> Result<MatrixOutcome, String> {
    let mut ledger = bounds::Ledger::new(request.options)?;
    let subject = MatrixProgram {
        program,
        checked,
        units,
    };
    run_with_ledger(subject, request, &mut ledger, None)
}

pub(super) fn run_with_ledger(
    subject: MatrixProgram<'_>,
    request: MatrixRequest<'_>,
    ledger: &mut bounds::Ledger,
    test_name: Option<&str>,
) -> Result<MatrixOutcome, String> {
    crate::interp::validate_execution(subject.checked, subject.units)
        .map_err(|error| error.to_string())?;
    if request.test >= subject.checked.world.tests.len()
        || request.test >= subject.program.tests.len()
    {
        return Err("matrix test index is outside the compiled program".to_string());
    }
    let options = request.options.validate()?;
    ledger.cleanup_incomplete = false;
    ledger.interrupted_bytes = 0;
    let start = ledger.usage.report_bytes;
    if let Err(reason) = admit_world(request.world, test_name, ledger) {
        let stop = Stop::before_targets(None, reason, AggregatePhase::ReportAdmission);
        return Ok(stopped(None, ledger, request, stop));
    }
    let copied = copy_world(request.world).map_err(|_| WorldError::Allocation);
    let world = match copied.and_then(SimulationWorld::validate_owned) {
        Ok(world) => world,
        Err(WorldError::Invalid(message)) => return Err(message),
        Err(WorldError::Allocation) => {
            ledger.truncate(start);
            let stop = Stop::before_targets(
                None,
                AggregateReason::ReportAllocation,
                AggregatePhase::ReportAdmission,
            );
            return Ok(stopped(None, ledger, request, stop));
        }
    };
    let original_world_bytes =
        bounds::extra(request.world).map_err(|reason| reason.code().to_string())?;
    let world_bytes = bounds::extra(&world).map_err(|reason| reason.code().to_string())?;
    if world_bytes < original_world_bytes {
        ledger.release(original_world_bytes - world_bytes);
    }
    let request = MatrixRequest { options, ..request };
    let baseline = match run_case(
        subject,
        MatrixRequest {
            world: &world,
            ..request
        },
        None,
        ledger,
    )? {
        CaseOutcome::Complete(baseline) => *baseline,
        CaseOutcome::Stopped {
            facts,
            bytes,
            reason,
            phase,
        } => {
            retain_interrupted(ledger, start, bytes);
            let stop = Stop::before_targets(facts.map(|facts| *facts), reason, phase);
            return Ok(stopped(None, ledger, request, stop));
        }
    };
    let mut report = MatrixReport {
        seed: request.seed,
        max_call_depth: request.profile.max_call_depth(),
        options,
        world,
        baseline,
        cases: Vec::new(),
        execution_replay_complete: false,
        complete: false,
    };
    if report.baseline.execution_replay_complete
        && report.baseline.facts.failure.is_none()
        && let Some(stop) = run_fault_cases(subject, request, &mut report, ledger)?
    {
        return Ok(stopped(Some(report), ledger, request, stop));
    }
    report.execution_replay_complete = report.baseline.execution_replay_complete
        && report.baseline.facts.failure.is_none()
        && report.cases.len() == report.baseline.facts.host_occurrences.len()
        && report
            .cases
            .iter()
            .all(|case| case.execution_replay_complete);
    report.complete = report.baseline.complete && report.cases.iter().all(|case| case.complete);
    Ok(MatrixOutcome {
        report: Some(report),
        interrupted: None,
        refusal: None,
        usage: ledger.usage,
    })
}

fn replay_divergence<'driver>(
    driver: Option<&'driver str>,
    facts: &CaseFacts,
    replay: &CaseFacts,
) -> Option<&'driver str> {
    driver.or_else(|| (facts != replay).then_some("matrix facts differ on independent replay"))
}

fn execution_replay_complete(
    target: Option<&crate::runtime::HostOccurrence>,
    facts: &CaseFacts,
    replay: &CaseFacts,
    diverged: bool,
) -> bool {
    facts.coverage.cleanup_complete
        && replay.coverage.cleanup_complete
        && facts.coverage.origin_errors.is_empty()
        && replay.coverage.origin_errors.is_empty()
        && facts.refusal.is_none()
        && replay.refusal.is_none()
        && applied_fault_matches(target, facts)
        && applied_fault_matches(target, replay)
        && !diverged
}

fn uncovered(baseline: &CaseFacts, case: &CaseReport) -> bool {
    case.target.is_some()
        && case.execution_replay_complete
        && case.facts.failure.is_none()
        && case.facts.stdout == baseline.stdout
        && case.facts.stderr == baseline.stderr
        && case.facts.requested_exits == baseline.requested_exits
}

fn recording(
    facts: &CaseFacts,
    seed: u64,
    profile: ExecutionProfile,
) -> Result<Recording, AggregateReason> {
    let mut decisions = Vec::new();
    bounds::reserve(&mut decisions, facts.decisions.len())?;
    decisions.extend_from_slice(&facts.decisions);
    let mut effects = Vec::new();
    bounds::reserve(&mut effects, facts.effects.len())?;
    for event in &facts.effects {
        effects.push(crate::runtime::EffectEvent {
            index: event.index,
            operation: bounds::text(event.operation.as_str())?.into(),
        });
    }
    Ok(Recording::from_matrix_parts(
        seed, profile, decisions, effects,
    ))
}

fn normalized_path(path: String) -> Result<String, WorldError> {
    let length = PathView::checked(&path)?.length;
    let mut path = normalize_separators(path);
    path.truncate(length);
    Ok(path)
}

fn normalize_separators(path: String) -> String {
    let mut bytes = path.into_bytes();
    for byte in &mut bytes {
        if *byte == b'\\' {
            *byte = b'/';
        }
    }
    String::from_utf8(bytes).expect("UTF-8 after an ASCII replacement")
}

fn stopped(
    report: Option<MatrixReport>,
    ledger: &bounds::Ledger,
    request: MatrixRequest<'_>,
    stop: Stop,
) -> MatrixOutcome {
    let Stop {
        interrupted,
        target,
        reason,
        phase,
        known_targets,
    } = stop;
    let cleanup_incomplete = ledger.cleanup_incomplete;
    let refusal = AggregateRefusal {
        reason,
        phase,
        test: request.test,
        seed: request.seed,
        target_index: target.map(|target| target.0),
        occurrence: target.map(|target| target.1),
        options: request.options,
        usage: ledger.usage,
        known_targets,
        completed_pairs: report.as_ref().map_or(0, |report| report.cases.len()),
        pending_tests: 0,
        cleanup_incomplete,
    };
    MatrixOutcome {
        report,
        interrupted,
        refusal: Some(refusal),
        usage: ledger.usage,
    }
}

fn admit_world(
    world: &SimulationWorld,
    test_name: Option<&str>,
    ledger: &mut bounds::Ledger,
) -> Result<(), AggregateReason> {
    let extra = bounds::extra(world)?;
    let outer = test_name
        .map_or(Some(0), |name| {
            (std::mem::size_of::<super::TestMatrix>() - std::mem::size_of::<MatrixReport>())
                .checked_add(name.len())
        })
        .ok_or(AggregateReason::ReportBytes)?;
    let bytes = std::mem::size_of::<MatrixReport>()
        .checked_add(extra)
        .and_then(|bytes| bytes.checked_add(outer))
        .ok_or(AggregateReason::ReportBytes)?;
    ledger.admit(bytes)
}

fn copy_world(world: &SimulationWorld) -> Result<SimulationWorld, AggregateReason> {
    let mut copy = SimulationWorld::default();
    for (path, contents) in &world.files {
        copy.files
            .insert(bounds::text(path)?, bounds::text(contents)?);
    }
    for path in &world.directories {
        copy.directories.insert(bounds::text(path)?);
    }
    for (path, target) in &world.links {
        copy.links
            .insert(bounds::text(path)?, bounds::text(target)?);
    }
    for path in &world.roots {
        copy.roots.insert(bounds::text(path)?);
    }
    bounds::reserve(&mut copy.stdin, world.stdin.len())?;
    for line in &world.stdin {
        copy.stdin.push(bounds::text(line)?);
    }
    for (key, value) in &world.env {
        copy.env.insert(bounds::text(key)?, bounds::text(value)?);
    }
    bounds::reserve(&mut copy.args, world.args.len())?;
    for argument in &world.args {
        copy.args.push(bounds::text(argument)?);
    }
    bounds::reserve(&mut copy.processes, world.processes.len())?;
    for process in &world.processes {
        let chunks = |source: &[String]| -> Result<Vec<String>, AggregateReason> {
            let mut copied = Vec::new();
            bounds::reserve(&mut copied, source.len())?;
            for chunk in source {
                copied.push(bounds::text(chunk)?);
            }
            Ok(copied)
        };
        copy.processes.push(crate::runtime::ScriptedProcess {
            exe: bounds::text(&process.exe)?,
            stdout: chunks(&process.stdout)?,
            stderr: chunks(&process.stderr)?,
            ..process.clone()
        });
    }
    bounds::reserve(&mut copy.signals, world.signals.len())?;
    copy.signals.extend_from_slice(&world.signals);
    copy.network = bounds::network(&world.network)?;
    copy.now_ms = world.now_ms;
    Ok(copy)
}

fn run_case(
    subject: MatrixProgram<'_>,
    request: MatrixRequest<'_>,
    target: Option<&crate::runtime::HostOccurrence>,
    ledger: &mut bounds::Ledger,
) -> Result<CaseOutcome, String> {
    let phase = if target.is_some() {
        AggregatePhase::Case
    } else {
        AggregatePhase::Baseline
    };
    let mut driver = request.world.driver(request.seed, request.profile);
    inject(&mut driver, target)?;
    let (facts, facts_bytes) = match execute(subject, request, &mut driver, ledger)? {
        Ok(facts) => facts,
        Err(reason) => {
            return Ok(CaseOutcome::stopped(
                None,
                0,
                reason,
                AggregatePhase::ReportAdmission,
            ));
        }
    };
    if let Some(reason) = aggregate_stop(&facts) {
        return Ok(CaseOutcome::stopped(
            Some(facts),
            facts_bytes,
            reason,
            phase,
        ));
    }
    let (recording, recording_bytes) = match admit_recording(&facts, request, ledger) {
        Ok(admitted) => admitted,
        Err(reason) => {
            return Ok(CaseOutcome::stopped(
                Some(facts),
                facts_bytes,
                reason,
                AggregatePhase::Replay,
            ));
        }
    };
    let mut replay_driver = request.world.replay(recording);
    ledger.release(recording_bytes);
    inject(&mut replay_driver, target)?;
    let (replay, replay_bytes) = match execute(subject, request, &mut replay_driver, ledger)? {
        Ok(facts) => facts,
        Err(reason) => {
            return Ok(CaseOutcome::stopped(
                Some(facts),
                facts_bytes,
                reason,
                AggregatePhase::ReportAdmission,
            ));
        }
    };
    if let Some(reason) = aggregate_stop(&replay) {
        return Ok(CaseOutcome::stopped(
            Some(replay),
            replay_bytes,
            reason,
            AggregatePhase::Replay,
        ));
    }
    let divergence = replay_divergence(replay_driver.divergence(), &facts, &replay);
    let parts = match case_parts(request, target, &facts, &replay, divergence, ledger) {
        Ok(parts) => parts,
        Err(reason) => {
            return Ok(CaseOutcome::stopped(
                Some(replay),
                replay_bytes,
                reason,
                AggregatePhase::ReportAdmission,
            ));
        }
    };
    Ok(CaseOutcome::Complete(Box::new(CaseReport {
        complete: parts.incomplete_reasons.is_empty(),
        incomplete_reasons: parts.incomplete_reasons,
        target: parts.target,
        facts,
        replay,
        replay_divergence: parts.replay_divergence,
        publication_assessment: parts.publication_assessment,
        execution_replay_complete: parts.execution_replay_complete,
        uncovered: false,
    })))
}

fn retain_interrupted(ledger: &mut bounds::Ledger, start: usize, bytes: usize) {
    ledger.truncate(start);
    ledger
        .admit(bytes)
        .expect("partial facts fit their previously admitted owner");
    ledger.interrupted_bytes = bytes;
}

fn run_fault_cases(
    subject: MatrixProgram<'_>,
    request: MatrixRequest<'_>,
    report: &mut MatrixReport,
    ledger: &mut bounds::Ledger,
) -> Result<Option<Stop>, String> {
    let known_targets = report
        .baseline
        .execution_replay_complete
        .then_some(report.baseline.facts.host_occurrences.len());
    for index in 0..report.baseline.facts.host_occurrences.len() {
        let target = &report.baseline.facts.host_occurrences[index];
        let target_identity = Some((target.index, target.occurrence));
        let start = ledger.usage.report_bytes;
        let previous_cases = ledger.usage.admitted_cases;
        let admitted = ledger
            .case()
            .and_then(|()| ledger.admit(std::mem::size_of::<CaseReport>()))
            .and_then(|()| bounds::reserve(&mut report.cases, 1));
        if let Err(reason) = admitted {
            ledger.truncate(start);
            ledger.usage.admitted_cases = previous_cases;
            return Ok(Some(Stop {
                interrupted: None,
                target: target_identity,
                reason,
                phase: AggregatePhase::Case,
                known_targets,
            }));
        }
        let case_request = MatrixRequest {
            world: &report.world,
            ..request
        };
        match run_case(subject, case_request, Some(target), ledger)? {
            CaseOutcome::Complete(mut case) => {
                ledger.usage.completed_cases = ledger
                    .usage
                    .completed_cases
                    .checked_add(1)
                    .expect("bounded completed pairs");
                case.uncovered = uncovered(&report.baseline.facts, &case);
                report.cases.push(*case);
            }
            CaseOutcome::Stopped {
                facts,
                bytes,
                reason,
                phase,
            } => {
                retain_interrupted(ledger, start, bytes);
                return Ok(Some(Stop {
                    interrupted: facts.map(|facts| *facts),
                    target: target_identity,
                    reason,
                    phase,
                    known_targets,
                }));
            }
        }
    }
    Ok(None)
}

fn applied_fault_matches(
    target: Option<&crate::runtime::HostOccurrence>,
    facts: &CaseFacts,
) -> bool {
    facts.applied_faults == usize::from(target.is_some())
        && target.is_none_or(|target| {
            facts.host_occurrences.iter().any(|actual| {
                actual.injected
                    && actual.index == target.index
                    && actual.operation == target.operation
                    && actual.request == target.request
                    && actual.occurrence == target.occurrence
            })
        })
}

fn inject(
    driver: &mut SimulationDriver,
    target: Option<&crate::runtime::HostOccurrence>,
) -> Result<(), String> {
    if let Some(target) = target {
        driver.script_fault(crate::runtime::ScriptedFault::for_occurrence(target)?);
    }
    Ok(())
}

fn execute(
    subject: MatrixProgram<'_>,
    request: MatrixRequest<'_>,
    driver: &mut SimulationDriver,
    ledger: &mut bounds::Ledger,
) -> Result<Result<(CaseFacts, usize), AggregateReason>, String> {
    use crate::runtime::RuntimeDriver;
    let run = run_in_vm(subject, request, driver, ledger)?;
    driver.finish().map_err(|error| error.to_string())?;
    ledger.cleanup_incomplete = !run.coverage.cleanup_complete;
    Ok(collect_facts(run, driver, ledger))
}

fn aggregate_stop(facts: &CaseFacts) -> Option<AggregateReason> {
    match facts.refusal.as_ref()?.code {
        "matrix-aggregate-ordinary-limit" => Some(AggregateReason::OrdinarySteps),
        "matrix-aggregate-cleanup-limit" => Some(AggregateReason::CleanupSteps),
        _ => None,
    }
}

fn admit_recording(
    facts: &CaseFacts,
    request: MatrixRequest<'_>,
    ledger: &mut bounds::Ledger,
) -> Result<(Recording, usize), AggregateReason> {
    let bytes = bounds::recording_extra(facts)?;
    ledger.admit(bytes)?;
    Ok((recording(facts, request.seed, request.profile)?, bytes))
}

fn case_parts(
    request: MatrixRequest<'_>,
    target: Option<&crate::runtime::HostOccurrence>,
    facts: &CaseFacts,
    replay: &CaseFacts,
    divergence: Option<&str>,
    ledger: &mut bounds::Ledger,
) -> Result<CaseParts, AggregateReason> {
    if let Some(target) = target {
        ledger.admit(bounds::extra(target)?)?;
    }
    if let Some(divergence) = divergence {
        ledger.admit(divergence.len())?;
    }
    let replay_divergence = divergence.map(bounds::text).transpose()?;
    let execution_replay_complete =
        execution_replay_complete(target, facts, replay, replay_divergence.is_some());
    let violations = if execution_replay_complete {
        request
            .assess_publication
            .map_or_else(Vec::new, |assess| assess(facts))
    } else {
        Vec::new()
    };
    ledger.admit(bounds::strings_extra(&violations)?)?;
    let publication_assessment = PublicationAssessment {
        assessed: execution_replay_complete && request.assess_publication.is_some(),
        violations,
    };
    let reasons = case_reasons(
        target,
        facts,
        replay,
        replay_divergence.is_some(),
        !publication_assessment.violations.is_empty(),
    );
    let incomplete_reasons = admit_incomplete_reasons(&reasons, facts, replay, ledger)?;
    Ok(CaseParts {
        replay_divergence,
        publication_assessment,
        execution_replay_complete,
        incomplete_reasons,
        target: target.map(copy_target).transpose()?,
    })
}

fn run_in_vm(
    subject: MatrixProgram<'_>,
    request: MatrixRequest<'_>,
    driver: &mut SimulationDriver,
    ledger: &mut bounds::Ledger,
) -> Result<VmRun, String> {
    let (ordinary, cleanup) = ledger.allowances();
    let mut vm =
        super::Vm::new_with_profile(subject.program, subject.checked, driver, request.profile)
            .map_err(|error| error.to_string())?;
    vm.enable_coverage()?;
    vm.bound_matrix_aggregate(request.options, ordinary, cleanup)?;
    let launch = Launch::for_test(
        subject.checked,
        subject.units,
        request.test,
        request.allowance,
    );
    let failure = vm
        .call_test_launched(request.test, &launch)
        .err()
        .map(|failure| *failure);
    let quota = vm.matrix_usage().expect("matrix quota");
    ledger.steps(&quota);
    let refusal = vm
        .matrix_refusal()
        .map(|refusal| admit_refusal(refusal, ledger))
        .transpose();
    let coverage = vm
        .take_coverage(subject.checked, subject.units)
        .map_err(|error| error.to_string())?
        .expect("enabled coverage");
    Ok(VmRun {
        failure,
        quota,
        refusal,
        coverage,
    })
}

fn collect_facts(
    run: VmRun,
    driver: &mut SimulationDriver,
    ledger: &mut bounds::Ledger,
) -> Result<(CaseFacts, usize), AggregateReason> {
    let VmRun {
        failure,
        quota,
        refusal,
        coverage,
    } = run;
    let (refusal, admitted_refusal) =
        refusal?.map_or((None, 0), |(refusal, admitted)| (Some(refusal), admitted));
    let bytes = bounds::execution_extra(failure.as_ref(), refusal.as_ref(), &coverage, driver)?;
    let owner_bytes = std::mem::size_of::<CaseFacts>()
        .checked_add(bytes)
        .ok_or(AggregateReason::ReportBytes)?;
    ledger.admit(
        bytes
            .checked_sub(admitted_refusal)
            .expect("admitted refusal inventory"),
    )?;
    let post_fault_file_changes = post_fault_changes(driver)?;
    let stdin: Vec<u8> = driver.stdin.drain(..).collect();
    let stdin = String::from_utf8_lossy(&stdin).into_owned();
    let applied_faults = driver.applied_faults();
    let record = driver.take_matrix_record();
    let files = bounds::file_texts(&std::mem::take(&mut driver.files))?;
    let fault_files = record
        .fault_files
        .as_ref()
        .map(bounds::file_texts)
        .transpose()?;
    Ok((
        CaseFacts {
            failure,
            stdout: String::from_utf8_lossy(&std::mem::take(&mut driver.stdout)).into_owned(),
            stderr: std::mem::take(&mut driver.stderr),
            host_occurrences: record.host_occurrences,
            files,
            fault_files,
            stdin,
            now_ms: driver.now_ms,
            fault_stdin: record
                .fault_stdin
                .map(|stdin| String::from_utf8_lossy(&stdin).into_owned()),
            fault_now_ms: record.fault_now_ms,
            post_fault_file_changes,
            decisions: record.decisions,
            effects: record.effects,
            requested_exits: record.requested_exits,
            applied_faults,
            quota,
            refusal,
            coverage,
        },
        owner_bytes,
    ))
}

fn case_reasons(
    target: Option<&crate::runtime::HostOccurrence>,
    facts: &CaseFacts,
    replay: &CaseFacts,
    diverged: bool,
    violated: bool,
) -> [Option<&'static str>; 6] {
    [
        (target.is_none() && facts.failure.is_some()).then_some("baseline-guest-failure"),
        (facts.refusal.is_some() || replay.refusal.is_some()).then_some("matrix-execution-limit"),
        (!facts.coverage.cleanup_complete || !replay.coverage.cleanup_complete)
            .then_some("cleanup-incomplete"),
        (!applied_fault_matches(target, facts) || !applied_fault_matches(target, replay))
            .then_some("fault-not-applied-at-target"),
        diverged.then_some("replay-divergence"),
        violated.then_some("publication-contract-violation"),
    ]
}

fn admit_incomplete_reasons(
    reasons: &[Option<&'static str>],
    facts: &CaseFacts,
    replay: &CaseFacts,
    ledger: &mut bounds::Ledger,
) -> Result<Vec<String>, AggregateReason> {
    let reason_values = || {
        reasons
            .iter()
            .flatten()
            .copied()
            .chain(facts.coverage.origin_errors.iter().map(String::as_str))
            .chain(replay.coverage.origin_errors.iter().map(String::as_str))
    };
    let reason_count = reason_values().count();
    let mut reason_bytes = reason_count.checked_mul(std::mem::size_of::<String>());
    for value in reason_values() {
        reason_bytes = reason_bytes.and_then(|bytes| bytes.checked_add(value.len()));
    }
    ledger.admit(reason_bytes.ok_or(AggregateReason::ReportBytes)?)?;
    let mut incomplete_reasons = Vec::new();
    bounds::reserve(&mut incomplete_reasons, reason_count)?;
    for value in reason_values() {
        incomplete_reasons.push(bounds::text(value)?);
    }
    Ok(incomplete_reasons)
}

fn copy_target(
    target: &crate::runtime::HostOccurrence,
) -> Result<crate::runtime::HostOccurrence, AggregateReason> {
    use crate::runtime::HostRequest;
    let request = match &target.request {
        HostRequest::Stdout { text } => HostRequest::Stdout {
            text: bounds::text(text)?,
        },
        HostRequest::Stderr { text } => HostRequest::Stderr {
            text: bounds::text(text)?,
        },
        HostRequest::ReadLine => HostRequest::ReadLine,
        HostRequest::StdoutBytes { bytes } => HostRequest::StdoutBytes {
            bytes: bounds::bytes(bytes)?,
        },
        HostRequest::StdoutFlush => HostRequest::StdoutFlush,
        HostRequest::ReadStdin { count } => HostRequest::ReadStdin { count: *count },
        HostRequest::ReadText { path } => HostRequest::ReadText {
            path: bounds::text(path)?,
        },
        HostRequest::WriteText { path, text } => HostRequest::WriteText {
            path: bounds::text(path)?,
            text: bounds::text(text)?,
        },
        HostRequest::ReadBytes { path } => HostRequest::ReadBytes {
            path: bounds::text(path)?,
        },
        HostRequest::WriteBytes { path, bytes } => HostRequest::WriteBytes {
            path: bounds::text(path)?,
            bytes: bounds::bytes(bytes)?,
        },
        HostRequest::ListDirectory { path } => HostRequest::ListDirectory {
            path: bounds::text(path)?,
        },
        HostRequest::Fs(request) => HostRequest::Fs(bounds::fs_request(request)?),
        HostRequest::Native { call, digest } => HostRequest::Native {
            call: bounds::text(call)?,
            digest: bounds::text(digest)?,
        },
        HostRequest::Op(op) => HostRequest::Op(bounds::host_op(op)?),
        HostRequest::Process(request) => HostRequest::Process(bounds::proc_request(request)?),
    };
    Ok(crate::runtime::HostOccurrence {
        index: target.index,
        operation: bounds::text(&target.operation)?,
        request,
        occurrence: target.occurrence,
        injected: target.injected,
        error: target.error.as_deref().map(bounds::text).transpose()?,
    })
}

fn admit_refusal(
    refusal: &MatrixLimit,
    ledger: &mut bounds::Ledger,
) -> Result<(MatrixLimit, usize), AggregateReason> {
    let admitted = refusal
        .unfinished_bodies
        .len()
        .checked_mul(std::mem::size_of::<u32>())
        .ok_or(AggregateReason::ReportBytes)?;
    ledger.admit(admitted)?;
    let mut unfinished_bodies = Vec::new();
    bounds::reserve(&mut unfinished_bodies, refusal.unfinished_bodies.len())?;
    unfinished_bodies.extend_from_slice(&refusal.unfinished_bodies);
    let copy = MatrixLimit {
        code: refusal.code,
        limit: refusal.limit,
        cleanup_incomplete: refusal.cleanup_incomplete,
        unfinished_bodies,
    };
    Ok((copy, admitted))
}

fn post_fault_changes(driver: &SimulationDriver) -> Result<Vec<FileChange>, AggregateReason> {
    let mut changes = Vec::new();
    let Some(before) = driver.fault_files() else {
        return Ok(changes);
    };
    bounds::reserve(
        &mut changes,
        bounds::changed_paths(before, &driver.files).count(),
    )?;
    for path in bounds::changed_paths(before, &driver.files) {
        changes.push(FileChange {
            path: bounds::text(path)?,
            before: before
                .get(path)
                .map(|value| bounds::file_text(value))
                .transpose()?,
            after: driver
                .files
                .get(path)
                .map(|value| bounds::file_text(value))
                .transpose()?,
        });
    }
    Ok(changes)
}

fn unique_text_map<'de, D>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct TextMap;
    impl<'de> serde::de::Visitor<'de> for TextMap {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map with unique text keys")
        }

        fn visit_map<A>(self, mut entries: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            let mut map = BTreeMap::new();
            while let Some((key, value)) = entries.next_entry::<String, String>()? {
                if map.insert(key.clone(), value).is_some() {
                    return Err(serde::de::Error::custom(format!(
                        "duplicate simulated key `{key}`"
                    )));
                }
            }
            Ok(map)
        }
    }
    deserializer.deserialize_map(TextMap)
}

fn unique_directories<'de, D>(deserializer: D) -> Result<BTreeSet<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;

    let entries = Vec::<String>::deserialize(deserializer)?;
    let mut directories = BTreeSet::new();
    for path in entries {
        if !directories.insert(path.clone()) {
            return Err(serde::de::Error::custom(format!(
                "duplicate simulated directory `{path}`"
            )));
        }
    }
    Ok(directories)
}

#[expect(
    clippy::ref_option,
    reason = "serialize_with hands the field over by reference"
)]
fn serialize_failure<S>(
    failure: &Option<crate::interp::Panic>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    use serde::Serialize;

    failure
        .as_ref()
        .map(crate::interp::Panic::to_json)
        .serialize(serializer)
}

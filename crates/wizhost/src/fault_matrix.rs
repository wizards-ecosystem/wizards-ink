mod bounds;
mod runs;

pub use bounds::{AggregatePhase, AggregateReason, AggregateRefusal, AggregateUsage};
pub use runs::{ObservedTestOutcome, TestMatrix, run_tests_observed};

use std::collections::BTreeMap;

use wizexec::authority::{Allowance, Launch};
use wizexec::execution::ExecutionProfile;
use wizexec::runtime::{Recording, SimulationDriver};
use wizvm::matrix::{MatrixLimit, MatrixOptions, MatrixUsage};

pub use wizexec::runtime::{SimulationWorld, WorldError};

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
    pub failure: Option<wizexec::interp::Panic>,
    pub stdout: String,
    pub stderr: String,
    pub host_occurrences: Vec<wizexec::runtime::HostOccurrence>,
    pub files: BTreeMap<String, String>,
    pub fault_files: Option<BTreeMap<String, String>>,
    /// The input left unread, and what was left when the fault fired, as text.
    pub stdin: String,
    pub now_ms: i64,
    pub fault_stdin: Option<String>,
    pub fault_now_ms: Option<i64>,
    pub post_fault_file_changes: Vec<FileChange>,
    pub decisions: Vec<usize>,
    pub effects: Vec<wizexec::runtime::EffectEvent>,
    pub requested_exits: Vec<u8>,
    pub applied_faults: usize,
    pub quota: MatrixUsage,
    pub refusal: Option<MatrixLimit>,
    pub coverage: wizvm::coverage::Report,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaseReport {
    pub target: Option<wizexec::runtime::HostOccurrence>,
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
    pub max_memory: u64,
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
    failure: Option<wizexec::interp::Panic>,
    quota: MatrixUsage,
    refusal: Result<Option<(MatrixLimit, usize)>, AggregateReason>,
    coverage: wizvm::coverage::Report,
}

struct CaseParts {
    replay_divergence: Option<String>,
    publication_assessment: PublicationAssessment,
    execution_replay_complete: bool,
    incomplete_reasons: Vec<String>,
    target: Option<wizexec::runtime::HostOccurrence>,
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

pub fn run(
    program: &wizir::code::Program,
    request: MatrixRequest<'_>,
) -> Result<MatrixOutcome, String> {
    let mut ledger = bounds::Ledger::new(request.options)?;
    run_with_ledger(program, request, &mut ledger, None)
}

fn run_with_ledger(
    subject: &wizir::code::Program,
    request: MatrixRequest<'_>,
    ledger: &mut bounds::Ledger,
    test_name: Option<&str>,
) -> Result<MatrixOutcome, String> {
    if request.test >= subject.tests.len() {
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
        max_memory: request.profile.max_memory(),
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
    target: Option<&wizexec::runtime::HostOccurrence>,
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
        effects.push(wizexec::runtime::EffectEvent {
            index: event.index,
            operation: bounds::text(event.operation.as_str())?.into(),
        });
    }
    Ok(Recording::from_matrix_parts(
        seed, profile, decisions, effects,
    ))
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
            (std::mem::size_of::<TestMatrix>() - std::mem::size_of::<MatrixReport>())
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
    for path in &world.read_only {
        copy.read_only.insert(bounds::text(path)?);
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
        copy.processes.push(wizexec::runtime::ScriptedProcess {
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
    subject: &wizir::code::Program,
    request: MatrixRequest<'_>,
    target: Option<&wizexec::runtime::HostOccurrence>,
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
    subject: &wizir::code::Program,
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
    target: Option<&wizexec::runtime::HostOccurrence>,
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
    target: Option<&wizexec::runtime::HostOccurrence>,
) -> Result<(), String> {
    if let Some(target) = target {
        driver.script_fault(wizexec::runtime::ScriptedFault::for_occurrence(target)?);
    }
    Ok(())
}

fn execute(
    subject: &wizir::code::Program,
    request: MatrixRequest<'_>,
    driver: &mut SimulationDriver,
    ledger: &mut bounds::Ledger,
) -> Result<Result<(CaseFacts, usize), AggregateReason>, String> {
    use wizexec::runtime::RuntimeDriver;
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
    target: Option<&wizexec::runtime::HostOccurrence>,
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
    subject: &wizir::code::Program,
    request: MatrixRequest<'_>,
    driver: &mut SimulationDriver,
    ledger: &mut bounds::Ledger,
) -> Result<VmRun, String> {
    let (ordinary, cleanup) = ledger.allowances();
    let mut vm =
        wizvm::Vm::start(subject, driver, request.profile).map_err(|error| error.to_string())?;
    vm.enable_coverage()?;
    vm.bound_matrix_aggregate(request.options, ordinary, cleanup)?;
    let launch = Launch::derive_test(subject, request.test, request.allowance);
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
    let coverage = vm.take_coverage().expect("enabled coverage");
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
    target: Option<&wizexec::runtime::HostOccurrence>,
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
    target: &wizexec::runtime::HostOccurrence,
) -> Result<wizexec::runtime::HostOccurrence, AggregateReason> {
    use wizexec::runtime::HostRequest;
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
        HostRequest::ReadStdin { count, until } => HostRequest::ReadStdin {
            count: *count,
            until: *until,
        },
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
    Ok(wizexec::runtime::HostOccurrence {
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

#[expect(
    clippy::ref_option,
    reason = "serialize_with hands the field over by reference"
)]
fn serialize_failure<S>(
    failure: &Option<wizexec::interp::Panic>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    use serde::Serialize;

    failure
        .as_ref()
        .map(wizexec::interp::Panic::to_json)
        .serialize(serializer)
}

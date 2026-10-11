use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::execution::ExecutionProfile;
use crate::runtime::{Recording, SimulationDriver};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixOptions {
    pub steps_per_phase: u64,
}

impl MatrixOptions {
    pub const DEFAULT_STEPS_PER_PHASE: u64 = 1_000_000;
    pub const MAX_SUPPORTED_STEPS: u64 = 100_000_000;

    pub fn validate(self) -> Result<Self, String> {
        if self.steps_per_phase == 0 || self.steps_per_phase > Self::MAX_SUPPORTED_STEPS {
            return Err(format!(
                "matrix per-phase step quota must be between 1 and {}",
                Self::MAX_SUPPORTED_STEPS
            ));
        }
        Ok(self)
    }
}

impl Default for MatrixOptions {
    fn default() -> Self {
        Self {
            steps_per_phase: Self::DEFAULT_STEPS_PER_PHASE,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SimulationWorld {
    #[serde(deserialize_with = "unique_text_map")]
    pub files: BTreeMap<String, String>,
    #[serde(deserialize_with = "unique_directories")]
    pub directories: BTreeSet<String>,
    pub stdin: Vec<String>,
    #[serde(deserialize_with = "unique_text_map")]
    pub env: BTreeMap<String, String>,
    pub args: Vec<String>,
    pub now_ms: i64,
}

fn unique_text_map<'de, D>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct TextMap;
    impl<'de> serde::de::Visitor<'de> for TextMap {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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

impl SimulationWorld {
    pub fn from_json(text: &str) -> Result<Self, String> {
        let world: Self = serde_json::from_str(text).map_err(|error| error.to_string())?;
        world.validate()
    }

    pub fn validate(self) -> Result<Self, String> {
        let mut files = BTreeMap::new();
        for (path, contents) in self.files {
            let path = normalized_path(&path)?;
            if path == "/" {
                return Err("simulated root `/` is a directory".to_string());
            }
            if files.insert(path.clone(), contents).is_some() {
                return Err(format!("duplicate simulated file path `{path}`"));
            }
        }
        let mut directories = BTreeSet::new();
        for path in self.directories {
            let path = normalized_path(&path)?;
            if !directories.insert(path.clone()) {
                return Err(format!("duplicate simulated directory path `{path}`"));
            }
        }
        for file in files.keys() {
            if directories.contains(file) {
                return Err(format!(
                    "simulated path `{file}` is both a file and a directory"
                ));
            }
            for path in files.keys().chain(directories.iter()) {
                if path
                    .strip_prefix(file)
                    .is_some_and(|rest| rest.starts_with('/'))
                {
                    return Err(format!("simulated file `{file}` contains another path"));
                }
            }
        }
        if self
            .env
            .iter()
            .any(|(key, value)| key.is_empty() || key.contains(['=', '\0']) || value.contains('\0'))
            || self.args.iter().any(|arg| arg.contains('\0'))
        {
            return Err("simulated arguments or environment contain an invalid entry".to_string());
        }
        Ok(Self {
            files,
            directories,
            ..self
        })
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

    fn populate(&self, driver: &mut SimulationDriver) {
        driver.files.clone_from(&self.files);
        driver.directories.clone_from(&self.directories);
        driver.stdin = self.stdin.clone().into();
        driver.env.clone_from(&self.env);
        driver.args.clone_from(&self.args);
        driver.now_ms = self.now_ms;
    }
}

fn normalized_path(path: &str) -> Result<String, String> {
    if path.is_empty() || path.contains('\0') {
        return Err("simulated paths must be nonempty and contain no NUL".to_string());
    }
    let path = path.replace('\\', "/");
    if path.split('/').any(|segment| matches!(segment, "." | "..")) || path.contains("//") {
        return Err(format!("simulated path `{path}` is not canonical"));
    }
    let trimmed = path.trim_end_matches('/');
    Ok(if trimmed.is_empty() { "/" } else { trimmed }.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixUsage {
    pub ordinary_steps: u64,
    pub cleanup_steps: u64,
    pub maximum_total_steps: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixLimit {
    pub code: &'static str,
    pub limit: u64,
    pub cleanup_incomplete: bool,
    pub unfinished_bodies: Vec<u32>,
}

pub(crate) struct Control {
    remaining: u64,
    cleanup_remaining: u64,
    limit: u64,
    refusal: Option<MatrixLimit>,
}

impl Control {
    pub(crate) fn new(options: MatrixOptions) -> Result<Self, String> {
        let options = options.validate()?;
        Ok(Self {
            remaining: options.steps_per_phase,
            cleanup_remaining: options.steps_per_phase,
            limit: options.steps_per_phase,
            refusal: None,
        })
    }

    pub(crate) fn admit(&mut self, shielded: bool) -> bool {
        if self.refusal.is_none() && self.remaining > 0 {
            self.remaining -= 1;
            return true;
        }
        let refusal = self.refusal.get_or_insert(MatrixLimit {
            code: "matrix-execution-limit",
            limit: self.limit,
            cleanup_incomplete: false,
            unfinished_bodies: Vec::new(),
        });
        if shielded && self.cleanup_remaining > 0 {
            self.cleanup_remaining -= 1;
            true
        } else {
            refusal.cleanup_incomplete |= shielded;
            false
        }
    }

    pub(crate) fn usage(&self) -> MatrixUsage {
        MatrixUsage {
            ordinary_steps: self.limit - self.remaining,
            cleanup_steps: self.limit - self.cleanup_remaining,
            maximum_total_steps: self.limit.checked_mul(2).expect("validated matrix quota"),
        }
    }

    pub(crate) fn unfinished(&mut self, bodies: Vec<u32>) {
        if let Some(refusal) = &mut self.refusal {
            refusal.unfinished_bodies = bodies;
        }
    }

    pub(crate) fn refusal(&self) -> Option<&MatrixLimit> {
        self.refusal.as_ref()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicationAssessment {
    pub assessed: bool,
    pub violations: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaseFacts {
    #[serde(serialize_with = "serialize_failure")]
    pub failure: Option<crate::interp::Panic>,
    pub stdout: String,
    pub stderr: String,
    pub host_occurrences: Vec<crate::runtime::HostOccurrence>,
    pub files: BTreeMap<String, String>,
    pub fault_files: Option<BTreeMap<String, String>>,
    pub stdin: Vec<String>,
    pub now_ms: i64,
    pub fault_stdin: Option<Vec<String>>,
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

fn serialize_failure<S>(
    failure: &Option<crate::interp::Panic>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    failure
        .as_ref()
        .map(crate::interp::Panic::to_json)
        .serialize(serializer)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaseReport {
    pub target: Option<crate::runtime::HostOccurrence>,
    pub facts: CaseFacts,
    pub replay: CaseFacts,
    pub replay_divergence: Option<String>,
    pub publication_assessment: PublicationAssessment,
    pub execution_replay_complete: bool,
    pub complete: bool,
    pub incomplete_reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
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

#[derive(Clone, Copy)]
pub struct MatrixRequest<'a> {
    pub test: usize,
    pub seed: u64,
    pub profile: ExecutionProfile,
    pub world: &'a SimulationWorld,
    pub options: MatrixOptions,
    pub assess_publication: Option<fn(&CaseFacts) -> Vec<String>>,
}

pub fn run(
    program: &super::code::Program,
    checked: &crate::check::Checked,
    units: &[crate::interp::ModuleUnit<'_>],
    request: MatrixRequest<'_>,
) -> Result<MatrixReport, String> {
    crate::interp::validate_execution(checked, units).map_err(|error| error.to_string())?;
    if request.test >= checked.world.tests.len() || request.test >= program.tests.len() {
        return Err("matrix test index is outside the compiled program".to_string());
    }
    let options = request.options.validate()?;
    let world = request.world.clone().validate()?;
    let request = MatrixRequest {
        options,
        world: &world,
        ..request
    };
    let baseline = run_case(program, checked, units, request, None)?;
    let mut cases = Vec::new();
    if baseline.execution_replay_complete && baseline.facts.failure.is_none() {
        for target in &baseline.facts.host_occurrences {
            cases.push(run_case(
                program,
                checked,
                units,
                request,
                Some(target.clone()),
            )?);
        }
    }
    let execution_replay_complete = baseline.execution_replay_complete
        && baseline.facts.failure.is_none()
        && cases.len() == baseline.facts.host_occurrences.len()
        && cases.iter().all(|case| case.execution_replay_complete);
    let complete = baseline.complete && cases.iter().all(|case| case.complete);
    Ok(MatrixReport {
        complete,
        seed: request.seed,
        max_call_depth: request.profile.max_call_depth(),
        options,
        world,
        baseline,
        cases,
        execution_replay_complete,
    })
}

fn run_case(
    program: &super::code::Program,
    checked: &crate::check::Checked,
    units: &[crate::interp::ModuleUnit<'_>],
    request: MatrixRequest<'_>,
    target: Option<crate::runtime::HostOccurrence>,
) -> Result<CaseReport, String> {
    let mut driver = request.world.driver(request.seed, request.profile);
    inject(&mut driver, target.as_ref())?;
    let facts = execute(
        program,
        checked,
        units,
        request.test,
        &mut driver,
        request.profile,
        request.options,
    )?;
    let recording = driver.recording();
    let mut replay_driver = request.world.replay(recording.clone());
    inject(&mut replay_driver, target.as_ref())?;
    let replay = execute(
        program,
        checked,
        units,
        request.test,
        &mut replay_driver,
        request.profile,
        request.options,
    )?;
    let replay_divergence = replay_driver.divergence().map(str::to_string).or_else(|| {
        (recording != replay_driver.recording() || facts != replay)
            .then(|| "matrix facts differ on independent replay".to_string())
    });
    let publication_assessment = PublicationAssessment {
        assessed: request.assess_publication.is_some(),
        violations: request
            .assess_publication
            .map_or_else(Vec::new, |assess| assess(&facts)),
    };
    let execution_replay_complete = facts.coverage.cleanup_complete
        && replay.coverage.cleanup_complete
        && facts.coverage.origin_errors.is_empty()
        && replay.coverage.origin_errors.is_empty()
        && facts.refusal.is_none()
        && replay.refusal.is_none()
        && applied_fault_matches(target.as_ref(), &facts)
        && applied_fault_matches(target.as_ref(), &replay)
        && replay_divergence.is_none();
    let mut incomplete_reasons = Vec::new();
    if target.is_none() && facts.failure.is_some() {
        incomplete_reasons.push("baseline-guest-failure".to_string());
    }
    if facts.refusal.is_some() || replay.refusal.is_some() {
        incomplete_reasons.push("matrix-execution-limit".to_string());
    }
    if !facts.coverage.cleanup_complete || !replay.coverage.cleanup_complete {
        incomplete_reasons.push("cleanup-incomplete".to_string());
    }
    incomplete_reasons.extend(
        facts
            .coverage
            .origin_errors
            .iter()
            .chain(&replay.coverage.origin_errors)
            .cloned(),
    );
    if !applied_fault_matches(target.as_ref(), &facts)
        || !applied_fault_matches(target.as_ref(), &replay)
    {
        incomplete_reasons.push("fault-not-applied-at-target".to_string());
    }
    if replay_divergence.is_some() {
        incomplete_reasons.push("replay-divergence".to_string());
    }
    if !publication_assessment.violations.is_empty() {
        incomplete_reasons.push("publication-contract-violation".to_string());
    }
    let complete = incomplete_reasons.is_empty();
    Ok(CaseReport {
        complete,
        incomplete_reasons,
        target,
        facts,
        replay,
        replay_divergence,
        publication_assessment,
        execution_replay_complete,
    })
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
        driver.script_fault(crate::runtime::ScriptedFault::at_host_occurrence(
            target,
            std::io::ErrorKind::PermissionDenied,
            "deterministic single host fault",
        )?);
    }
    Ok(())
}

fn execute(
    program: &super::code::Program,
    checked: &crate::check::Checked,
    units: &[crate::interp::ModuleUnit<'_>],
    test: usize,
    driver: &mut SimulationDriver,
    profile: ExecutionProfile,
    options: MatrixOptions,
) -> Result<CaseFacts, String> {
    use crate::runtime::RuntimeDriver;
    let (failure, quota, refusal, coverage) = {
        let mut vm = super::Vm::new_with_profile(program, checked, driver, profile)
            .map_err(|error| error.to_string())?;
        vm.enable_coverage()?;
        vm.bound_matrix(options)?;
        let failure = vm.call_test(test).err().map(|failure| *failure);
        (
            failure,
            vm.matrix_usage().expect("matrix quota"),
            vm.matrix_refusal().cloned(),
            vm.take_coverage(units)
                .map_err(|error| error.to_string())?
                .expect("enabled coverage"),
        )
    };
    driver.finish();
    let post_fault_file_changes = driver.fault_files().map_or_else(Vec::new, |before| {
        let paths: BTreeSet<_> = before.keys().chain(driver.files.keys()).collect();
        paths
            .into_iter()
            .filter_map(|path| {
                let old = before.get(path);
                let new = driver.files.get(path);
                (old != new).then(|| FileChange {
                    path: path.clone(),
                    before: old.cloned(),
                    after: new.cloned(),
                })
            })
            .collect()
    });
    Ok(CaseFacts {
        failure,
        stdout: driver.stdout.clone(),
        stderr: driver.stderr.clone(),
        host_occurrences: driver.host_occurrences().to_vec(),
        files: driver.files.clone(),
        fault_files: driver.fault_files().cloned(),
        stdin: driver.stdin.iter().cloned().collect(),
        now_ms: driver.now_ms,
        fault_stdin: driver.fault_stdin().map(<[String]>::to_vec),
        fault_now_ms: driver.fault_now_ms(),
        post_fault_file_changes,
        decisions: driver.decisions().to_vec(),
        effects: driver.effect_trace().to_vec(),
        requested_exits: driver.requested_exits().to_vec(),
        applied_faults: driver.applied_faults(),
        quota,
        refusal,
        coverage,
    })
}

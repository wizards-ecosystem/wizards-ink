use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{self, Write};

use crate::execution::{ConfigurationError, ExecutionProfile};

pub mod observations;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct EffectEvent {
    pub index: u64,
    pub operation: EffectOperation,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct EffectOperation(Cow<'static, str>);

impl EffectOperation {
    pub fn as_str(&self) -> &str {
        self.0.as_ref()
    }
}

impl std::fmt::Display for EffectOperation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl From<String> for EffectOperation {
    fn from(value: String) -> Self {
        Self(Cow::Owned(value))
    }
}

impl From<&'static str> for EffectOperation {
    fn from(value: &'static str) -> Self {
        Self(Cow::Borrowed(value))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recording {
    pub seed: u64,
    pub decisions: Vec<usize>,
    pub effects: Vec<EffectEvent>,
    profile: ExecutionProfile,
}

impl Recording {
    pub fn profile(&self) -> ExecutionProfile {
        self.profile
    }

    pub(crate) fn matrix_parts(
        seed: u64,
        profile: ExecutionProfile,
        decisions: Vec<usize>,
        effects: Vec<EffectEvent>,
    ) -> Self {
        Self {
            seed,
            profile,
            decisions,
            effects,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostOccurrence {
    pub index: u64,
    pub operation: String,
    pub request: HostRequest,
    pub occurrence: u64,
    pub injected: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HostRequest {
    Stdout { text: String },
    Stderr { text: String },
    ReadLine,
    ReadText { path: String },
    WriteText { path: String, text: String },
    ReadBytes { path: String },
    WriteBytes { path: String, bytes: Vec<u8> },
    ListDirectory { path: String },
}

impl HostRequest {
    fn operation(&self) -> String {
        match self {
            Self::Stdout { text } => format!("stdout:{text:?}"),
            Self::Stderr { text } => format!("stderr:{text:?}"),
            Self::ReadLine => "stdin.read_line".to_string(),
            Self::ReadText { path } => format!("fs.read:{path:?}"),
            Self::WriteText { path, text } => format!("fs.write:{path:?}:{text:?}"),
            Self::ReadBytes { path } => format!("fs.read_bytes:{path:?}"),
            Self::WriteBytes { path, bytes } => {
                format!("fs.write_bytes:{path:?}:{}", hex(bytes))
            }
            Self::ListDirectory { path } => format!("fs.list_dir:{path:?}"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScriptedFault {
    pub operation: String,
    pub occurrence: u64,
    pub kind: io::ErrorKind,
    pub message: String,
    fired: bool,
    exact: Option<(u64, HostRequest)>,
}

impl ScriptedFault {
    pub fn new(
        operation: impl Into<String>,
        occurrence: u64,
        kind: io::ErrorKind,
        message: impl Into<String>,
    ) -> Self {
        assert!(occurrence > 0, "a fault occurrence is one-based");
        Self {
            operation: operation.into(),
            occurrence,
            kind,
            message: message.into(),
            fired: false,
            exact: None,
        }
    }

    pub fn at_host_occurrence(
        target: &HostOccurrence,
        kind: io::ErrorKind,
        message: impl Into<String>,
    ) -> Result<Self, String> {
        if target.occurrence == 0 || target.operation != target.request.operation() {
            return Err("exact fault target does not match its typed host occurrence".to_string());
        }
        Ok(Self {
            exact: Some((target.index, target.request.clone())),
            ..Self::new(&target.operation, target.occurrence, kind, message)
        })
    }
}

#[derive(Clone, Debug)]
pub enum ScheduleStrategy {
    Fifo,
    Seeded,
    Replay(Vec<usize>),
}

pub trait RuntimeDriver {
    /// Whether `observe` collects, so the runtime records what only an observer reads.
    fn observing(&self) -> bool {
        false
    }
    fn observe(&mut self, _event: observations::Observation) {}
    fn observation_site(&mut self, _site: Option<observations::SourceSite>) {}
    fn observation_task(&mut self, _task: Option<observations::Task>) {}

    fn begin_execution(&mut self, _profile: ExecutionProfile) -> Result<(), ConfigurationError> {
        Ok(())
    }

    fn stdout(&mut self, text: &str) -> io::Result<()>;
    fn stderr(&mut self, text: &str) -> io::Result<()>;
    fn read_line(&mut self) -> io::Result<Option<String>>;
    fn args(&mut self) -> &[String];
    fn env_var(&mut self, name: &str) -> Option<String>;
    fn fs_read_text(&mut self, path: &str) -> io::Result<String>;
    fn fs_write_text(&mut self, path: &str, text: &str) -> io::Result<()>;
    fn fs_read_bytes(&mut self, path: &str) -> io::Result<Vec<u8>>;
    fn fs_write_bytes(&mut self, path: &str, bytes: &[u8]) -> io::Result<()>;
    fn fs_exists(&mut self, path: &str) -> bool;
    fn fs_list_dir(&mut self, path: &str) -> io::Result<Vec<String>>;
    fn now_ms(&mut self) -> i64;
    fn sleep_ms(&mut self, ms: u64);
    fn entropy(&mut self) -> u64;
    fn request_exit(&mut self, code: u8);
    fn choose_task(&mut self, runnable: &[usize], event: u64) -> usize;
    fn choose_queued_task(&mut self, runnable: &VecDeque<usize>, event: u64) -> usize {
        match runnable.as_slices() {
            (front, []) => self.choose_task(front, event),
            _ => {
                let runnable: Vec<_> = runnable.iter().copied().collect();
                self.choose_task(&runnable, event)
            }
        }
    }
    fn effect_trace(&self) -> &[EffectEvent];
    fn requested_exits(&self) -> &[u8];
    fn finish(&mut self) {}
}

pub struct ProductionDriver<'a> {
    args: Vec<String>,
    stdout: &'a mut dyn Write,
    stderr: &'a mut dyn Write,
    rng: u64,
    trace: Vec<EffectEvent>,
    exits: Vec<u8>,
}

impl<'a> ProductionDriver<'a> {
    pub fn new(
        args: Vec<String>,
        seed: u64,
        stdout: &'a mut dyn Write,
        stderr: &'a mut dyn Write,
    ) -> Self {
        Self {
            args,
            stdout,
            stderr,
            rng: seed,
            trace: Vec::new(),
            exits: Vec::new(),
        }
    }

    fn event(&mut self, operation: impl Into<EffectOperation>) {
        self.trace.push(EffectEvent {
            index: self.trace.len() as u64,
            operation: operation.into(),
        });
    }

    fn draw(&mut self) -> u64 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

impl RuntimeDriver for ProductionDriver<'_> {
    fn stdout(&mut self, text: &str) -> io::Result<()> {
        let result = self.stdout.write_all(text.as_bytes());
        self.event(format!("stdout:{text:?}=>{}", io_result(&result)));
        result
    }

    fn stderr(&mut self, text: &str) -> io::Result<()> {
        let result = self.stderr.write_all(text.as_bytes());
        self.event(format!("stderr:{text:?}=>{}", io_result(&result)));
        result
    }

    fn read_line(&mut self) -> io::Result<Option<String>> {
        let mut line = String::new();
        let result = std::io::stdin()
            .read_line(&mut line)
            .map(|read| match read {
                0 => None,
                _ => Some(trim_line_end(line)),
            });
        self.event(format!("stdin.read_line=>{}", io_result(&result)));
        result
    }

    fn args(&mut self) -> &[String] {
        self.event(format!("env.args=>{:?}", self.args));
        &self.args
    }

    fn env_var(&mut self, name: &str) -> Option<String> {
        let value = std::env::var(name).ok();
        self.event(format!("env:{name:?}=>{value:?}"));
        value
    }

    fn fs_read_text(&mut self, path: &str) -> io::Result<String> {
        let result = std::fs::read_to_string(path);
        self.event(format!("fs.read:{path:?}=>{}", io_result(&result)));
        result
    }

    fn fs_write_text(&mut self, path: &str, text: &str) -> io::Result<()> {
        let result = std::fs::write(path, text);
        self.event(format!(
            "fs.write:{path:?}:{text:?}=>{}",
            io_result(&result)
        ));
        result
    }

    fn fs_read_bytes(&mut self, path: &str) -> io::Result<Vec<u8>> {
        let result = std::fs::read(path);
        self.event(format!("fs.read_bytes:{path:?}=>{}", bytes_result(&result)));
        result
    }

    fn fs_write_bytes(&mut self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let result = std::fs::write(path, bytes);
        self.event(format!(
            "fs.write_bytes:{path:?}:{}=>{}",
            hex(bytes),
            io_result(&result)
        ));
        result
    }

    fn fs_exists(&mut self, path: &str) -> bool {
        let exists = std::path::Path::new(path).exists();
        self.event(format!("fs.exists:{path:?}=>{exists}"));
        exists
    }

    fn fs_list_dir(&mut self, path: &str) -> io::Result<Vec<String>> {
        let result = (|| {
            let mut names = Vec::new();
            for entry in std::fs::read_dir(path)? {
                names.push(directory_entry_name(entry?.file_name())?);
            }
            names.sort();
            Ok(names)
        })();
        self.event(format!("fs.list_dir:{path:?}=>{}", io_result(&result)));
        result
    }

    fn now_ms(&mut self) -> i64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as i64)
            .unwrap_or(0);
        self.event(format!("time.now_ms=>{now}"));
        now
    }

    fn sleep_ms(&mut self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        self.event(format!("time.sleep_ms:{ms}=>Ok"));
    }

    fn entropy(&mut self) -> u64 {
        let value = self.draw();
        self.event(format!("random.draw=>{value}"));
        value
    }

    fn request_exit(&mut self, code: u8) {
        self.exits.push(code);
        self.event(format!("proc.exit:{code}=>Ok"));
    }

    fn choose_task(&mut self, runnable: &[usize], _event: u64) -> usize {
        let _ = runnable;
        self.event("schedule");
        0
    }

    fn choose_queued_task(&mut self, runnable: &VecDeque<usize>, _event: u64) -> usize {
        let _ = runnable;
        self.event("schedule");
        0
    }

    fn effect_trace(&self) -> &[EffectEvent] {
        &self.trace
    }

    fn requested_exits(&self) -> &[u8] {
        &self.exits
    }
}

pub struct SimulationDriver {
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub files: BTreeMap<String, Vec<u8>>,
    pub directories: BTreeSet<String>,
    pub stdin: VecDeque<String>,
    pub stdout: String,
    pub stderr: String,
    pub now_ms: i64,
    pub strategy: ScheduleStrategy,
    seed: u64,
    profile: ExecutionProfile,
    admission_refused: bool,
    entropy_rng: u64,
    schedule_rng: u64,
    trace: Vec<EffectEvent>,
    exits: Vec<u8>,
    decisions: Vec<usize>,
    replay_at: usize,
    expected_effects: Option<Vec<EffectEvent>>,
    divergence: Option<String>,
    faults: Vec<ScriptedFault>,
    fault_counts: BTreeMap<String, u64>,
    host_occurrences: Vec<HostOccurrence>,
    host_counts: BTreeMap<String, u64>,
    fault_files: Option<BTreeMap<String, Vec<u8>>>,
    fault_stdin: Option<Vec<String>>,
    fault_now_ms: Option<i64>,
    task_priorities: BTreeMap<usize, u64>,
    pct_changes: BTreeSet<u64>,
    last_task: Option<usize>,
    lowest_priority: u64,
}

pub(crate) struct MatrixRecord {
    pub host_occurrences: Vec<HostOccurrence>,
    pub fault_files: Option<BTreeMap<String, Vec<u8>>>,
    pub fault_stdin: Option<Vec<String>>,
    pub fault_now_ms: Option<i64>,
    pub decisions: Vec<usize>,
    pub effects: Vec<EffectEvent>,
    pub requested_exits: Vec<u8>,
}

impl SimulationDriver {
    pub fn new(seed: u64) -> Self {
        Self::with_profile(seed, ExecutionProfile::default())
    }

    pub fn with_profile(seed: u64, profile: ExecutionProfile) -> Self {
        Self {
            args: Vec::new(),
            env: BTreeMap::new(),
            files: BTreeMap::new(),
            directories: BTreeSet::new(),
            stdin: VecDeque::new(),
            stdout: String::new(),
            stderr: String::new(),
            now_ms: 0,
            strategy: ScheduleStrategy::Seeded,
            seed,
            profile,
            admission_refused: false,
            entropy_rng: seed ^ 0xA076_1D64_78BD_642F,
            schedule_rng: seed ^ 0xE703_7ED1_A0B4_28DB,
            trace: Vec::new(),
            exits: Vec::new(),
            decisions: Vec::new(),
            replay_at: 0,
            expected_effects: None,
            divergence: None,
            faults: Vec::new(),
            fault_counts: BTreeMap::new(),
            host_occurrences: Vec::new(),
            host_counts: BTreeMap::new(),
            fault_files: None,
            fault_stdin: None,
            fault_now_ms: None,
            task_priorities: BTreeMap::new(),
            pct_changes: BTreeSet::new(),
            last_task: None,
            lowest_priority: u64::MAX,
        }
    }

    pub fn replay(recording: Recording) -> Self {
        let mut driver = Self::with_profile(recording.seed, recording.profile);
        driver.strategy = ScheduleStrategy::Replay(recording.decisions);
        driver.expected_effects = Some(recording.effects);
        driver
    }

    pub(crate) fn take_matrix_record(&mut self) -> MatrixRecord {
        MatrixRecord {
            host_occurrences: std::mem::take(&mut self.host_occurrences),
            fault_files: self.fault_files.take(),
            fault_stdin: self.fault_stdin.take(),
            fault_now_ms: self.fault_now_ms.take(),
            decisions: std::mem::take(&mut self.decisions),
            effects: std::mem::take(&mut self.trace),
            requested_exits: std::mem::take(&mut self.exits),
        }
    }

    pub fn recording(&self) -> Recording {
        Recording {
            seed: self.seed,
            decisions: self.decisions.clone(),
            effects: self.trace.clone(),
            profile: self.profile,
        }
    }

    pub fn profile(&self) -> ExecutionProfile {
        self.profile
    }

    pub fn script_fault(&mut self, fault: ScriptedFault) {
        self.faults.push(fault);
    }

    pub fn host_occurrences(&self) -> &[HostOccurrence] {
        &self.host_occurrences
    }

    pub fn fault_files(&self) -> Option<&BTreeMap<String, Vec<u8>>> {
        self.fault_files.as_ref()
    }

    pub fn fault_stdin(&self) -> Option<&[String]> {
        self.fault_stdin.as_deref()
    }

    pub fn fault_now_ms(&self) -> Option<i64> {
        self.fault_now_ms
    }

    pub fn applied_faults(&self) -> usize {
        self.faults.iter().filter(|fault| fault.fired).count()
    }

    fn host_result<T>(&mut self, result: &io::Result<T>) {
        if let Some(occurrence) = self.host_occurrences.last_mut() {
            occurrence.error = result
                .as_ref()
                .err()
                .map(|error| format!("{:?}", error.kind()));
        }
    }

    pub fn decisions(&self) -> &[usize] {
        &self.decisions
    }

    pub fn divergence(&self) -> Option<&str> {
        self.divergence.as_deref()
    }

    fn event(&mut self, operation: impl Into<EffectOperation>) {
        let event = EffectEvent {
            index: self.trace.len() as u64,
            operation: operation.into(),
        };
        if let Some(expected) = &self.expected_effects {
            match expected.get(event.index as usize) {
                Some(wanted) if wanted == &event => {}
                Some(wanted) => {
                    self.divergence.get_or_insert_with(|| {
                        format!(
                            "effect replay diverged at event {}: expected {:?}, got {:?}",
                            event.index, wanted.operation, event.operation
                        )
                    });
                }
                None => {
                    self.divergence.get_or_insert_with(|| {
                        format!(
                            "effect replay ended before event {} ({:?})",
                            event.index, event.operation
                        )
                    });
                }
            }
        }
        self.trace.push(event);
    }

    fn record_choice(&mut self, task: usize) {
        self.replay_at += 1;
        self.last_task = Some(task);
        self.decisions.push(task);
        self.event("schedule");
    }

    fn draw_entropy(&mut self) -> u64 {
        Self::draw(&mut self.entropy_rng)
    }

    fn draw_schedule(&mut self) -> u64 {
        Self::draw(&mut self.schedule_rng)
    }

    fn draw(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn fault(&mut self, operation: &str, request: HostRequest) -> Option<io::Error> {
        let count = self.host_counts.entry(operation.to_string()).or_default();
        *count += 1;
        self.host_occurrences.push(HostOccurrence {
            index: self.host_occurrences.len() as u64,
            operation: operation.to_string(),
            request,
            occurrence: *count,
            injected: false,
            error: None,
        });
        let matching: Vec<usize> = self
            .faults
            .iter()
            .enumerate()
            .filter(|(_, fault)| {
                !fault.fired
                    && match &fault.exact {
                        Some((index, request)) => {
                            let actual = self.host_occurrences.last().expect("a host occurrence");
                            actual.index == *index
                                && actual.request == *request
                                && actual.operation == fault.operation
                                && actual.occurrence == fault.occurrence
                        }
                        None => {
                            operation == fault.operation
                                || operation
                                    .strip_prefix(&fault.operation)
                                    .is_some_and(|rest| rest.starts_with(':'))
                        }
                    }
            })
            .map(|(index, _)| index)
            .collect();
        if matching.is_empty() {
            return None;
        }
        let keys: BTreeSet<String> = matching
            .iter()
            .filter(|index| self.faults[**index].exact.is_none())
            .map(|index| self.faults[*index].operation.clone())
            .collect();
        for key in keys {
            let count = self.fault_counts.entry(key).or_default();
            *count += 1;
        }
        for index in matching {
            if self.faults[index].exact.is_some()
                || self.fault_counts[&self.faults[index].operation] == self.faults[index].occurrence
            {
                self.faults[index].fired = true;
                self.fault_files = Some(self.files.clone());
                self.fault_stdin = Some(self.stdin.iter().cloned().collect());
                self.fault_now_ms = Some(self.now_ms);
                self.host_occurrences
                    .last_mut()
                    .expect("a host occurrence")
                    .injected = true;
                return Some(io::Error::new(
                    self.faults[index].kind,
                    self.faults[index].message.clone(),
                ));
            }
        }
        None
    }

    fn is_directory(&self, path: &str) -> bool {
        path == "/"
            || self.directories.contains(path)
            || self
                .files
                .keys()
                .chain(self.directories.iter())
                .any(|entry| {
                    entry
                        .strip_prefix(path)
                        .is_some_and(|rest| rest.starts_with('/'))
                })
    }

    fn file_ancestor(&self, path: &str) -> bool {
        let mut parent = path;
        while let Some((prefix, _)) = parent.rsplit_once('/') {
            if self.files.contains_key(prefix) {
                return true;
            }
            parent = prefix;
        }
        false
    }

    fn read_file(&mut self, request: &str, host: HostRequest, path: String) -> io::Result<Vec<u8>> {
        match self.fault(request, host) {
            Some(error) => Err(error),
            None if self.is_directory(&path) => {
                Err(io::Error::new(io::ErrorKind::IsADirectory, path))
            }
            None if self.file_ancestor(&path) => {
                Err(io::Error::new(io::ErrorKind::NotADirectory, path))
            }
            None => self
                .files
                .get(&path)
                .cloned()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path)),
        }
    }

    fn write_file(
        &mut self,
        request: &str,
        host: HostRequest,
        path: String,
        bytes: &[u8],
    ) -> io::Result<()> {
        match self.fault(request, host) {
            Some(error) => Err(error),
            None if self.is_directory(&path) => {
                Err(io::Error::new(io::ErrorKind::IsADirectory, path))
            }
            None if self.file_ancestor(&path) => {
                Err(io::Error::new(io::ErrorKind::NotADirectory, path))
            }
            None if path
                .rsplit_once('/')
                .is_some_and(|(parent, _)| !parent.is_empty() && !self.is_directory(parent)) =>
            {
                Err(io::Error::new(io::ErrorKind::NotFound, path))
            }
            None => {
                self.files.insert(path, bytes.to_vec());
                Ok(())
            }
        }
    }

    fn path(path: &str) -> String {
        let normalized = path.replace('\\', "/");
        let trimmed = normalized.trim_end_matches('/');
        if trimmed.is_empty() {
            "/".to_string()
        } else {
            trimmed.to_string()
        }
    }
}

impl RuntimeDriver for SimulationDriver {
    fn begin_execution(&mut self, profile: ExecutionProfile) -> Result<(), ConfigurationError> {
        self.admission_refused = self.profile != profile;
        if self.profile == profile {
            return Ok(());
        }
        let configured = self.profile.max_call_depth();
        let requested = profile.max_call_depth();
        if self.expected_effects.is_some() || matches!(self.strategy, ScheduleStrategy::Replay(_)) {
            Err(ConfigurationError::ReplayCallDepth {
                recorded: configured,
                requested,
            })
        } else {
            Err(ConfigurationError::DriverCallDepth {
                configured,
                requested,
            })
        }
    }

    fn stdout(&mut self, text: &str) -> io::Result<()> {
        let host = HostRequest::Stdout {
            text: text.to_string(),
        };
        let request = host.operation();
        let result = match self.fault(&request, host) {
            Some(error) => Err(error),
            None => {
                self.stdout.push_str(text);
                Ok(())
            }
        };
        self.host_result(&result);
        self.event(format!("{request}=>{}", io_result(&result)));
        result
    }

    fn stderr(&mut self, text: &str) -> io::Result<()> {
        let host = HostRequest::Stderr {
            text: text.to_string(),
        };
        let request = host.operation();
        let result = match self.fault(&request, host) {
            Some(error) => Err(error),
            None => {
                self.stderr.push_str(text);
                Ok(())
            }
        };
        self.host_result(&result);
        self.event(format!("{request}=>{}", io_result(&result)));
        result
    }

    fn read_line(&mut self) -> io::Result<Option<String>> {
        let host = HostRequest::ReadLine;
        let request = host.operation();
        let result = match self.fault(&request, host) {
            Some(error) => Err(error),
            None => Ok(self.stdin.pop_front().map(trim_line_end)),
        };
        self.host_result(&result);
        self.event(format!("stdin.read_line=>{}", io_result(&result)));
        result
    }

    fn args(&mut self) -> &[String] {
        self.event(format!("env.args=>{:?}", self.args));
        &self.args
    }

    fn env_var(&mut self, name: &str) -> Option<String> {
        let value = self.env.get(name).cloned();
        self.event(format!("env:{name:?}=>{value:?}"));
        value
    }

    fn fs_read_text(&mut self, path: &str) -> io::Result<String> {
        let path = Self::path(path);
        let host = HostRequest::ReadText { path: path.clone() };
        let request = host.operation();
        let result = self.read_file(&request, host, path).and_then(|bytes| {
            String::from_utf8(bytes).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "stream did not contain valid UTF-8",
                )
            })
        });
        self.host_result(&result);
        self.event(format!("{request}=>{}", io_result(&result)));
        result
    }

    fn fs_write_text(&mut self, path: &str, text: &str) -> io::Result<()> {
        let path = Self::path(path);
        let host = HostRequest::WriteText {
            path: path.clone(),
            text: text.to_string(),
        };
        let request = host.operation();
        let result = self.write_file(&request, host, path, text.as_bytes());
        self.host_result(&result);
        self.event(format!("{request}=>{}", io_result(&result)));
        result
    }

    fn fs_read_bytes(&mut self, path: &str) -> io::Result<Vec<u8>> {
        let path = Self::path(path);
        let host = HostRequest::ReadBytes { path: path.clone() };
        let request = host.operation();
        let result = self.read_file(&request, host, path);
        self.host_result(&result);
        self.event(format!("{request}=>{}", bytes_result(&result)));
        result
    }

    fn fs_write_bytes(&mut self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let path = Self::path(path);
        let host = HostRequest::WriteBytes {
            path: path.clone(),
            bytes: bytes.to_vec(),
        };
        let request = host.operation();
        let result = self.write_file(&request, host, path, bytes);
        self.host_result(&result);
        self.event(format!("{request}=>{}", io_result(&result)));
        result
    }

    fn fs_exists(&mut self, path: &str) -> bool {
        let path = Self::path(path);
        let exists = self.files.contains_key(&path) || self.is_directory(&path);
        self.event(format!("fs.exists:{path:?}=>{exists}"));
        exists
    }

    fn fs_list_dir(&mut self, path: &str) -> io::Result<Vec<String>> {
        let path = Self::path(path);
        let host = HostRequest::ListDirectory { path: path.clone() };
        let request = host.operation();
        let result = match self.fault(&request, host) {
            Some(error) => Err(error),
            None => (|| {
                if self.files.contains_key(&path) || self.file_ancestor(&path) {
                    return Err(io::Error::new(io::ErrorKind::NotADirectory, path.clone()));
                }
                if !self.is_directory(&path) {
                    return Err(io::Error::new(io::ErrorKind::NotFound, path.clone()));
                }
                let prefix = if path == "/" {
                    "/".to_string()
                } else {
                    format!("{path}/")
                };
                let mut names = BTreeSet::new();
                for candidate in self.files.keys().chain(self.directories.iter()) {
                    if let Some(rest) = candidate.strip_prefix(&prefix)
                        && let Some(name) = rest.split('/').next()
                        && !name.is_empty()
                    {
                        names.insert(name.to_string());
                    }
                }
                Ok(names.into_iter().collect())
            })(),
        };
        self.host_result(&result);
        self.event(format!("{request}=>{}", io_result(&result)));
        result
    }

    fn now_ms(&mut self) -> i64 {
        let now = self.now_ms;
        self.event(format!("time.now_ms=>{now}"));
        now
    }

    fn sleep_ms(&mut self, ms: u64) {
        self.now_ms = self.now_ms.saturating_add(ms as i64);
        self.event(format!("time.sleep_ms:{ms}=>Ok"));
    }

    fn entropy(&mut self) -> u64 {
        let value = self.draw_entropy();
        self.event(format!("random.draw=>{value}"));
        value
    }

    fn request_exit(&mut self, code: u8) {
        self.exits.push(code);
        self.event(format!("proc.exit:{code}=>Ok"));
    }

    fn choose_task(&mut self, runnable: &[usize], event: u64) -> usize {
        let index = match &self.strategy {
            ScheduleStrategy::Fifo => 0,
            ScheduleStrategy::Seeded => {
                if self.pct_changes.is_empty() {
                    for _ in 0..2 {
                        let point = 1 + self.draw_schedule() % 10_000;
                        self.pct_changes.insert(point);
                    }
                }
                for task in runnable {
                    if !self.task_priorities.contains_key(task) {
                        let priority = self.draw_schedule();
                        self.lowest_priority = self.lowest_priority.min(priority);
                        self.task_priorities.insert(*task, priority);
                    }
                }
                if self.pct_changes.contains(&event)
                    && let Some(task) = self.last_task
                {
                    self.lowest_priority = self.lowest_priority.saturating_sub(1);
                    self.task_priorities.insert(task, self.lowest_priority);
                }
                runnable
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, task)| (self.task_priorities[task], std::cmp::Reverse(**task)))
                    .map(|(index, _)| index)
                    .unwrap_or(0)
            }
            ScheduleStrategy::Replay(expected) => {
                let Some(&task) = expected.get(self.replay_at) else {
                    self.divergence
                        .get_or_insert_with(|| format!("replay ended at decision {event}"));
                    self.replay_at += 1;
                    self.decisions.push(runnable[0]);
                    self.event("schedule");
                    return 0;
                };
                match runnable.iter().position(|candidate| *candidate == task) {
                    Some(index) => index,
                    None => {
                        self.divergence.get_or_insert_with(|| {
                            format!(
                                "replay diverged at decision {event}: task {task} is not runnable"
                            )
                        });
                        0
                    }
                }
            }
        };
        self.record_choice(runnable[index]);
        index
    }

    fn choose_queued_task(&mut self, runnable: &VecDeque<usize>, event: u64) -> usize {
        if matches!(self.strategy, ScheduleStrategy::Fifo) {
            self.record_choice(runnable[0]);
            return 0;
        }
        match runnable.as_slices() {
            (front, []) => self.choose_task(front, event),
            _ => {
                let runnable: Vec<_> = runnable.iter().copied().collect();
                self.choose_task(&runnable, event)
            }
        }
    }

    fn effect_trace(&self) -> &[EffectEvent] {
        &self.trace
    }

    fn requested_exits(&self) -> &[u8] {
        &self.exits
    }

    fn finish(&mut self) {
        if self.admission_refused {
            return;
        }
        if self.divergence.is_some() {
            return;
        }
        if let Some(expected) = &self.expected_effects
            && self.trace.len() < expected.len()
        {
            self.divergence = Some(format!(
                "effect replay ended at event {}; {} recorded event(s) remain",
                self.trace.len(),
                expected.len() - self.trace.len()
            ));
            return;
        }
        if let ScheduleStrategy::Replay(expected) = &self.strategy
            && self.replay_at < expected.len()
        {
            self.divergence = Some(format!(
                "schedule replay ended at decision {}; {} recorded decision(s) remain",
                self.replay_at,
                expected.len() - self.replay_at
            ));
        }
    }
}

fn directory_entry_name(name: std::ffi::OsString) -> io::Result<String> {
    name.into_string().map_err(|name| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("directory entry name is not valid Unicode: {name:?}"),
        )
    })
}

/// Bytes in a trace or request, as `Bytes` shows them.
fn hex(bytes: &[u8]) -> String {
    crate::interp::value::WzBytes::new(bytes.to_vec()).to_string()
}

fn bytes_result(result: &io::Result<Vec<u8>>) -> String {
    match result {
        Ok(bytes) => format!("Ok({})", hex(bytes)),
        Err(error) => format!("Err({:?}, {:?})", error.kind(), error.to_string()),
    }
}

fn io_result<T: std::fmt::Debug>(result: &io::Result<T>) -> String {
    match result {
        Ok(value) => format!("Ok({value:?})"),
        Err(error) => format!("Err({:?}, {:?})", error.kind(), error.to_string()),
    }
}

fn trim_line_end(mut line: String) -> String {
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full queue of at least `len` tasks whose ring buffer wraps, so it is
    /// not one contiguous slice.
    fn wrapped_queue(len: usize) -> VecDeque<usize> {
        let mut queue = VecDeque::with_capacity(len);
        queue.extend(0..queue.capacity());
        queue.rotate_left(queue.len() / 2);
        assert!(!queue.as_slices().1.is_empty());
        queue
    }

    #[test]
    fn fifo_scheduling_cost_is_independent_of_the_queue_length() {
        let decide = |queue: &VecDeque<usize>| {
            let mut driver = SimulationDriver::new(7);
            driver.strategy = ScheduleStrategy::Fifo;
            // No cost meter reaches the driver; copying the long queue per decision takes seconds.
            let started = std::time::Instant::now();
            for event in 0..2_000 {
                assert_eq!(driver.choose_queued_task(queue, event), 0);
            }
            let elapsed = started.elapsed();
            assert_eq!(driver.decisions(), vec![queue[0]; 2_000]);
            assert_eq!(driver.effect_trace().len(), 2_000);
            elapsed
        };
        let short = decide(&wrapped_queue(16));
        let long = decide(&wrapped_queue(1_000_000));
        assert!(
            long <= short * 4 + std::time::Duration::from_millis(100),
            "a FIFO decision over 1,000,000 queued tasks took {long:?} for 2,000 decisions, \
             over 16 took {short:?}"
        );
    }

    #[test]
    fn a_queued_choice_equals_the_choice_over_the_same_tasks() {
        for strategy in [ScheduleStrategy::Fifo, ScheduleStrategy::Seeded] {
            for seed in [1, 2, 3, 99] {
                let queue = wrapped_queue(40);
                let tasks: Vec<_> = queue.iter().copied().collect();
                let mut queued = SimulationDriver::new(seed);
                let mut listed = SimulationDriver::new(seed);
                queued.strategy = strategy.clone();
                listed.strategy = strategy.clone();
                for event in 0..200 {
                    assert_eq!(
                        queued.choose_queued_task(&queue, event),
                        listed.choose_task(&tasks, event)
                    );
                }
                assert_eq!(queued.decisions(), listed.decisions());
                assert_eq!(queued.effect_trace(), listed.effect_trace());
            }
        }
    }

    // Not every Unix lets a name be arbitrary bytes: Apple's filesystems reject
    // anything that is not valid UTF-8, so the entry this needs cannot be created
    // there and the case it covers cannot arise.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn production_directory_listing_rejects_a_non_unicode_name() {
        use std::os::unix::ffi::OsStringExt;

        let root = std::env::temp_dir().join(format!(
            "wizzy-invalid-directory-entry-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&root).expect("temporary directory");
        let invalid = std::ffi::OsString::from_vec(vec![b'n', b'a', b'm', b'e', 0xff]);
        std::fs::write(root.join(invalid), []).expect("non-Unicode directory entry");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 0, &mut stdout, &mut stderr);
        let error = driver
            .fs_list_dir(root.to_str().expect("Unicode temporary path"))
            .expect_err("the guest cannot represent the entry name");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(
            driver.effect_trace()[0]
                .operation
                .as_str()
                .contains("InvalidData")
        );
        drop(driver);

        std::fs::remove_dir_all(root).expect("remove temporary directory");
    }

    #[cfg(windows)]
    #[test]
    fn a_non_unicode_windows_directory_name_is_rejected() {
        use std::os::windows::ffi::OsStringExt;

        let name = std::ffi::OsString::from_wide(&[0xd800]);
        let error = directory_entry_name(name).expect_err("an unpaired surrogate is not Unicode");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn simulated_directories_are_immediate_and_sorted() {
        let mut driver = SimulationDriver::new(1);
        driver
            .directories
            .extend(["/work".to_string(), "/work/nested".to_string()]);
        driver.files.extend([
            ("/work/zeta".to_string(), Vec::new()),
            ("/work/alpha".to_string(), Vec::new()),
            ("/work/nested/hidden".to_string(), Vec::new()),
        ]);
        assert_eq!(
            driver.fs_list_dir("\\work\\").expect("directory"),
            ["alpha", "nested", "zeta"]
        );
    }

    #[test]
    fn production_writes_do_not_create_missing_parent_directories() {
        let root = std::env::temp_dir().join(format!("wizzy-parent-{}", std::process::id()));
        let missing = root.join("missing").join("child");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 1, &mut stdout, &mut stderr);
        let result = driver.fs_write_text(missing.to_str().unwrap(), "bad");
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(!root.exists());
    }

    #[test]
    fn a_scripted_fault_fires_once_at_its_exact_occurrence() {
        let mut driver = SimulationDriver::new(1);
        driver.script_fault(ScriptedFault::new(
            "fs.write",
            2,
            io::ErrorKind::PermissionDenied,
            "disk is read-only",
        ));
        driver.fs_write_text("/first", "one").expect("first write");
        let error = driver
            .fs_write_text("/second", "two")
            .expect_err("scripted failure");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(!driver.files.contains_key("/second"));
        driver
            .fs_write_text("/second", "three")
            .expect("the one-shot fault retired");
        assert_eq!(driver.files["/second"], b"three");
    }

    #[test]
    fn replay_checks_effect_results_and_finishes_the_whole_recording() {
        let mut recorded = SimulationDriver::new(42);
        recorded.args = vec!["app".to_string()];
        recorded.env.insert("MODE".to_string(), "test".to_string());
        recorded
            .files
            .insert("/input".to_string(), b"hello".to_vec());
        let _ = recorded.args();
        let _ = recorded.env_var("MODE");
        let _ = recorded.fs_read_text("/input");
        let _ = recorded.entropy();
        let _ = recorded.choose_task(&[2, 7], 0);
        recorded.finish();
        let recording = recorded.recording();

        let mut replay = SimulationDriver::replay(recording.clone());
        replay.args = vec!["app".to_string()];
        replay.env.insert("MODE".to_string(), "test".to_string());
        replay.files.insert("/input".to_string(), b"hello".to_vec());
        let _ = replay.args();
        let _ = replay.env_var("MODE");
        let _ = replay.fs_read_text("/input");
        let _ = replay.entropy();
        let _ = replay.choose_task(&[2, 7], 0);
        replay.finish();
        assert_eq!(replay.divergence(), None);

        let mut changed = SimulationDriver::replay(recording);
        changed.args = vec!["app".to_string()];
        changed
            .env
            .insert("MODE".to_string(), "changed".to_string());
        changed
            .files
            .insert("/input".to_string(), b"hello".to_vec());
        let _ = changed.args();
        let _ = changed.env_var("MODE");
        assert!(
            changed
                .divergence()
                .is_some_and(|message| message.contains("event 1"))
        );
    }

    #[test]
    fn default_simulation_profile_preserves_seeded_events_and_recording_identity() {
        let mut default = SimulationDriver::new(42);
        let mut explicit = SimulationDriver::with_profile(42, ExecutionProfile::default());
        assert_eq!(default.profile().max_call_depth(), 65_536);
        assert_eq!(default.recording().profile(), ExecutionProfile::default());
        assert_eq!(default.entropy(), explicit.entropy());
        assert_eq!(
            default.choose_task(&[2, 7], 0),
            explicit.choose_task(&[2, 7], 0)
        );
        assert_eq!(default.recording(), explicit.recording());
    }

    #[test]
    fn an_observed_recording_cannot_be_restamped_by_execution_admission() {
        let profile = crate::execution::ExecutionOptions { max_call_depth: 2 }
            .validate()
            .unwrap();
        let changed = crate::execution::ExecutionOptions { max_call_depth: 1 }
            .validate()
            .unwrap();
        let mut recorded = SimulationDriver::with_profile(7, profile);
        recorded.stdout("before").unwrap();
        let before = recorded.recording();
        assert_eq!(before.profile(), profile);
        assert_eq!(
            recorded.begin_execution(changed),
            Err(ConfigurationError::DriverCallDepth {
                configured: 2,
                requested: 1,
            })
        );
        assert_eq!(recorded.recording(), before);
        assert_eq!(recorded.stdout, "before");

        let mut replay = SimulationDriver::replay(before.clone());
        assert_eq!(replay.profile(), profile);
        assert_eq!(
            replay.begin_execution(changed),
            Err(ConfigurationError::ReplayCallDepth {
                recorded: 2,
                requested: 1,
            })
        );
        replay.finish();
        assert!(replay.effect_trace().is_empty());
        assert!(replay.decisions().is_empty());
        assert!(replay.stdout.is_empty());
        assert_eq!(replay.divergence(), None);
        assert_eq!(replay.recording().profile(), profile);

        replay.begin_execution(profile).unwrap();
        replay.stdout("before").unwrap();
        replay.finish();
        assert_eq!(replay.divergence(), None);
        assert_eq!(replay.recording(), before);
    }

    #[test]
    fn an_admitted_replay_still_requires_every_recorded_event() {
        let profile = crate::execution::ExecutionOptions { max_call_depth: 1 }
            .validate()
            .unwrap();
        let mut recorded = SimulationDriver::with_profile(9, profile);
        recorded.stdout("one").unwrap();
        recorded.stdout("two").unwrap();
        let mut replay = SimulationDriver::replay(recorded.recording());
        assert!(replay.begin_execution(ExecutionProfile::default()).is_err());
        replay.finish();
        assert_eq!(replay.divergence(), None);
        replay.begin_execution(profile).unwrap();
        replay.stdout("one").unwrap();
        replay.finish();
        assert!(
            replay
                .divergence()
                .is_some_and(|message| message.contains("event 1"))
        );
    }

    #[test]
    fn scheduling_never_changes_the_guest_entropy_stream() {
        let mut quiet = SimulationDriver::new(99);
        let mut scheduled = SimulationDriver::new(99);
        for event in 0..20 {
            let _ = scheduled.choose_task(&[1, 2, 3], event);
        }
        assert_eq!(quiet.entropy(), scheduled.entropy());
        assert_eq!(quiet.entropy(), scheduled.entropy());
    }

    #[test]
    fn ending_before_the_recording_reports_the_first_missing_event() {
        let mut recorded = SimulationDriver::new(7);
        let _ = recorded.env_var("ONE");
        let _ = recorded.env_var("TWO");
        let mut replay = SimulationDriver::replay(recorded.recording());
        let _ = replay.env_var("ONE");
        replay.finish();
        assert!(
            replay
                .divergence()
                .is_some_and(|message| message.contains("event 1"))
        );
    }
}

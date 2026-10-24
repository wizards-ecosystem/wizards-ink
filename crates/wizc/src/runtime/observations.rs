use std::collections::VecDeque;
use std::io::{self, Write};
use std::time::Instant;

use serde::Serialize;

use super::{EffectEvent, RuntimeDriver};
use crate::execution::{ConfigurationError, ExecutionProfile};
use crate::interp::ModuleUnit;
use crate::span::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Task {
    pub slot: u32,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SourceSite {
    pub module: u32,
    pub span: Span,
    pub body: Option<u32>,
    pub pc: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Observation {
    pub task: Option<Task>,
    pub site: Option<SourceSite>,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Wait {
    Join { task: Task },
    Scope { id: u64 },
    ScopeFailure { id: u64 },
    ChannelSend { id: u64 },
    ChannelReceive { id: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Checkpoint {
    Clear,
    Deferred,
    Delivered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HostOperation {
    Stdout,
    Stderr,
    ReadLine,
    Args,
    EnvVar,
    ReadText,
    WriteText,
    ReadBytes,
    WriteBytes,
    Exists,
    ListDirectory,
    Now,
    Sleep,
    Entropy,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HostOutcome {
    Returned,
    IoError,
    Panic,
}

/// How a value crossed to another task ([ADR-0132]). A move leaves the sender
/// nothing that shares its storage; a copy leaves the receiver sharing it with
/// the sender until either writes, when copy-on-write separates them; only a
/// shared-state constructor promotes, and none has shipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Crossing {
    Move,
    Copy,
    Promote,
}

/// Where a value crossed: a committed channel send, a spawned task's capture,
/// or a task's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CrossingSite {
    Send,
    Spawn,
    Result,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NativeTransition {
    Yielded,
    Fallback,
    GuardFailed,
    Returned,
    Trapped,
    ResourceLimit,
    Spawn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Kind {
    QuantumYield,
    Queued,
    QueueAbandoned,
    Resumed,
    Parked {
        wait: Wait,
        instance: u64,
    },
    Woken {
        wait: Wait,
        instance: u64,
    },
    WaitAbandoned {
        wait: Wait,
        instance: u64,
    },
    Retired,
    Crossed {
        site: CrossingSite,
        mode: Crossing,
    },
    /// Shared storage was copied into `elements` of its own, by a write or by
    /// converting a shared native container on a read. `native` separations
    /// ran inside a native chunk and carry its transition's site.
    CopyOnWrite {
        elements: u64,
        native: bool,
    },
    CancellationCheckpoint {
        outcome: Checkpoint,
    },
    ScopeFailureCheckpoint {
        outcome: Checkpoint,
    },
    Native {
        transition: NativeTransition,
    },
    HostBegin {
        operation: HostOperation,
    },
    HostEnd {
        operation: HostOperation,
        outcome: HostOutcome,
    },
    Refused {
        reason: Refusal,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Backend {
    Vm,
    Native,
    TreeWalk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Timing {
    Logical,
    Monotonic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub source_bytes: usize,
    pub sources: usize,
    pub events: usize,
    pub tasks: usize,
    pub aggregates: usize,
    pub output_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            source_bytes: 1_048_576,
            sources: 1_024,
            events: 65_536,
            tasks: 1_024,
            aggregates: 4_096,
            output_bytes: 16_777_216,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    SourceCapacity,
    EventCapacity,
    TaskCapacity,
    AggregateCapacity,
    Allocation,
    IdentityExhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestOutcome {
    pub code: u8,
    pub failure_kind: Option<&'static str>,
    pub entry_error: bool,
    pub configuration_refused: bool,
}

#[derive(Debug, Serialize)]
pub struct Source {
    pub module: u32,
    pub name: String,
    pub path: String,
    pub source: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AbsentSource {
    HostEntry,
    RuntimeTransition,
    MetadataRefused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Interval {
    pub steps: u64,
    pub nanoseconds: Option<u64>,
    pub origin: Option<SourceSite>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub sequence: u64,
    pub elapsed_nanoseconds: Option<u64>,
    pub observation: Observation,
    pub absent_source: Option<AbsentSource>,
    pub interval: Option<Interval>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Aggregate {
    pub task: Option<Task>,
    pub site: Option<SourceSite>,
    pub kind: Category,
    pub count: u64,
    pub intervals: u64,
    pub steps: u64,
    pub nanoseconds: Option<u64>,
    pub max_nanoseconds: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Category {
    QuantumYield,
    Queued,
    QueueAbandoned,
    Resumed,
    Retired,
    Crossed {
        site: CrossingSite,
        mode: Crossing,
    },
    CopyOnWrite {
        native: bool,
    },
    Parked {
        cause: WaitCause,
    },
    Woken {
        cause: WaitCause,
    },
    WaitAbandoned {
        cause: WaitCause,
    },
    CancellationCheckpoint {
        outcome: Checkpoint,
    },
    ScopeFailureCheckpoint {
        outcome: Checkpoint,
    },
    Native {
        transition: NativeTransition,
    },
    HostBegin {
        operation: HostOperation,
    },
    HostEnd {
        operation: HostOperation,
        outcome: HostOutcome,
    },
    Refused {
        reason: Refusal,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WaitCause {
    Join,
    Scope,
    ScopeFailure,
    ChannelSend,
    ChannelReceive,
}

impl Wait {
    fn cause(self) -> WaitCause {
        match self {
            Self::Join { .. } => WaitCause::Join,
            Self::Scope { .. } => WaitCause::Scope,
            Self::ScopeFailure { .. } => WaitCause::ScopeFailure,
            Self::ChannelSend { .. } => WaitCause::ChannelSend,
            Self::ChannelReceive { .. } => WaitCause::ChannelReceive,
        }
    }
}

impl Kind {
    fn category(self) -> Category {
        match self {
            Self::QuantumYield => Category::QuantumYield,
            Self::Queued => Category::Queued,
            Self::QueueAbandoned => Category::QueueAbandoned,
            Self::Resumed => Category::Resumed,
            Self::Retired => Category::Retired,
            Self::Crossed { site, mode } => Category::Crossed { site, mode },
            Self::CopyOnWrite { native, .. } => Category::CopyOnWrite { native },
            Self::Parked { wait, .. } => Category::Parked {
                cause: wait.cause(),
            },
            Self::Woken { wait, .. } => Category::Woken {
                cause: wait.cause(),
            },
            Self::WaitAbandoned { wait, .. } => Category::WaitAbandoned {
                cause: wait.cause(),
            },
            Self::CancellationCheckpoint { outcome } => {
                Category::CancellationCheckpoint { outcome }
            }
            Self::ScopeFailureCheckpoint { outcome } => {
                Category::ScopeFailureCheckpoint { outcome }
            }
            Self::Native { transition } => Category::Native { transition },
            Self::HostBegin { operation } => Category::HostBegin { operation },
            Self::HostEnd { operation, outcome } => Category::HostEnd { operation, outcome },
            Self::Refused { reason } => Category::Refused { reason },
        }
    }
}

#[derive(Clone, Copy)]
struct Stamp {
    sequence: u64,
    nanos: Option<u64>,
    site: Option<SourceSite>,
}

struct TaskState {
    task: Task,
    queued: Option<Stamp>,
    parked: Option<(Wait, u64, Stamp)>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Collector {
    schema_version: u32,
    pub backend: Backend,
    pub timing: Timing,
    pub seed: u64,
    max_call_depth: u32,
    pub limits: Limits,
    pub sources: Vec<Source>,
    pub events: Vec<Event>,
    pub aggregates: Vec<Aggregate>,
    pub refusal: Option<Refusal>,
    pub observed: u64,
    pub omitted: u64,
    pub guest: Option<GuestOutcome>,
    pub open_intervals: usize,
    supported: &'static [&'static str],
    unsupported: &'static [&'static str],
    #[serde(skip)]
    started: Instant,
    #[serde(skip)]
    tasks: Vec<TaskState>,
    #[serde(skip)]
    open_hosts: usize,
}

fn copy_text(text: &str) -> Result<String, ()> {
    let mut result = String::new();
    result.try_reserve_exact(text.len()).map_err(|_| ())?;
    result.push_str(text);
    Ok(result)
}

fn reserve_one<T>(items: &mut Vec<T>, limit: usize) -> Result<(), Refusal> {
    if items.len() < items.capacity() {
        return Ok(());
    }
    let capacity = items.capacity().saturating_mul(2).max(8).min(limit);
    items
        .try_reserve_exact(capacity.saturating_sub(items.len()))
        .map_err(|_| Refusal::Allocation)
}

impl Collector {
    pub fn new(
        units: &[ModuleUnit<'_>],
        backend: Backend,
        seed: u64,
        profile: ExecutionProfile,
        timing: Timing,
        limits: Limits,
    ) -> Self {
        let mut result = Self {
            schema_version: 2,
            backend,
            timing,
            seed,
            max_call_depth: profile.max_call_depth(),
            limits,
            sources: Vec::new(),
            events: Vec::new(),
            aggregates: Vec::new(),
            refusal: None,
            observed: 0,
            omitted: 0,
            guest: None,
            open_intervals: 0,
            supported: if backend == Backend::TreeWalk {
                &["hostCallbacks"]
            } else {
                &[
                    "hostCallbacks",
                    "quantumScheduling",
                    "parking",
                    "readyQueue",
                    "cancellation",
                    "crossings",
                    "copyOnWrite",
                    "nativeContinuations",
                ]
            },
            unsupported: if backend == Backend::TreeWalk {
                &[
                    "quantumScheduling",
                    "parking",
                    "readyQueue",
                    "cancellation",
                    "crossings",
                    "copyOnWrite",
                    "nativeContinuations",
                    "foreignCalls",
                    "componentCalls",
                ]
            } else {
                &["foreignCalls", "componentCalls"]
            },
            started: Instant::now(),
            tasks: Vec::new(),
            open_hosts: 0,
        };
        let bytes = units.iter().try_fold(0usize, |sum, u| {
            sum.checked_add(u.name.len())?
                .checked_add(u.path.len())?
                .checked_add(u.source.len())
        });
        if units.len() > limits.sources || bytes.is_none_or(|n| n > limits.source_bytes) {
            result.refusal = Some(Refusal::SourceCapacity);
            return result;
        }
        if result.sources.try_reserve_exact(units.len()).is_err() {
            result.refusal = Some(Refusal::Allocation);
            return result;
        }
        for (module, unit) in units.iter().enumerate() {
            let copied = (|| {
                Ok::<_, ()>(Source {
                    module: u32::try_from(
                        module
                            .checked_add(crate::check::world::STD_MODULES)
                            .ok_or(())?,
                    )
                    .map_err(|_| ())?,
                    name: copy_text(&unit.name)?,
                    path: copy_text(&unit.path)?,
                    source: copy_text(unit.source)?,
                })
            })();
            match copied {
                Ok(source) => result.sources.push(source),
                Err(()) => {
                    result.refusal = Some(Refusal::Allocation);
                    break;
                }
            }
        }
        result
    }

    fn stamp(&self) -> Stamp {
        Stamp {
            sequence: self.observed,
            nanos: (self.timing == Timing::Monotonic)
                .then(|| self.started.elapsed().as_nanos().min(u64::MAX as u128) as u64),
            site: None,
        }
    }

    fn refuse(&mut self, reason: Refusal) {
        self.refusal.get_or_insert(reason);
    }

    pub fn observe(&mut self, observation: Observation) {
        let stamp = self.stamp();
        self.observed = self.observed.saturating_add(1);
        if let Kind::Refused { reason } = observation.kind {
            self.refuse(reason);
        }
        if self.refusal.is_some() {
            self.omitted = self.omitted.saturating_add(1);
            return;
        }
        if self.events.len() == self.limits.events {
            self.refuse(Refusal::EventCapacity);
        } else if reserve_one(&mut self.events, self.limits.events).is_err() {
            self.refuse(Refusal::Allocation);
        }
        if self.refusal.is_some() {
            self.omitted = self.omitted.saturating_add(1);
            return;
        }
        let state = if let Some(task) = observation.task {
            match self.tasks.iter().position(|state| state.task == task) {
                Some(index) => Some(index),
                None if self.tasks.len() == self.limits.tasks => {
                    self.refuse(Refusal::TaskCapacity);
                    None
                }
                None => {
                    if reserve_one(&mut self.tasks, self.limits.tasks).is_err() {
                        self.refuse(Refusal::Allocation);
                        None
                    } else {
                        self.tasks.push(TaskState {
                            task,
                            queued: None,
                            parked: None,
                        });
                        Some(self.tasks.len() - 1)
                    }
                }
            }
        } else {
            None
        };
        if self.refusal.is_some() {
            self.omitted = self.omitted.saturating_add(1);
            return;
        }
        let category = observation.kind.category();
        let row = match self.aggregates.iter().position(|row| {
            row.task == observation.task && row.site == observation.site && row.kind == category
        }) {
            Some(index) => index,
            None => {
                if self.aggregates.len() == self.limits.aggregates {
                    self.refuse(Refusal::AggregateCapacity);
                    self.omitted = self.omitted.saturating_add(1);
                    return;
                }
                if reserve_one(&mut self.aggregates, self.limits.aggregates).is_err() {
                    self.refuse(Refusal::Allocation);
                    self.omitted = self.omitted.saturating_add(1);
                    return;
                }
                self.aggregates.push(Aggregate {
                    task: observation.task,
                    site: observation.site,
                    kind: category,
                    count: 0,
                    intervals: 0,
                    steps: 0,
                    nanoseconds: (self.timing == Timing::Monotonic).then_some(0),
                    max_nanoseconds: (self.timing == Timing::Monotonic).then_some(0),
                });
                self.aggregates.len() - 1
            }
        };
        let mut interval = None;
        if let Some(index) = state {
            let state = &mut self.tasks[index];
            let stamp = Stamp {
                site: observation.site,
                ..stamp
            };
            let origin = match observation.kind {
                Kind::Queued => {
                    state.queued = Some(stamp);
                    None
                }
                Kind::Resumed | Kind::QueueAbandoned => state.queued.take(),
                Kind::Parked { wait, instance } => {
                    state.parked = Some((wait, instance, stamp));
                    None
                }
                Kind::Woken { wait, instance } | Kind::WaitAbandoned { wait, instance } => {
                    if state.parked.is_some_and(|(old, old_instance, _)| {
                        old == wait && old_instance == instance
                    }) {
                        state.parked.take().map(|(_, _, stamp)| stamp)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            interval = origin.map(|origin| Interval {
                steps: stamp.sequence.saturating_sub(origin.sequence),
                nanoseconds: stamp
                    .nanos
                    .zip(origin.nanos)
                    .map(|(end, start)| end.saturating_sub(start)),
                origin: origin.site,
            });
            if observation.kind == Kind::Retired {
                self.tasks.swap_remove(index);
            }
        }
        let absent_source = self.absent_source(observation.site, category);
        let event = Event {
            sequence: stamp.sequence,
            elapsed_nanoseconds: stamp.nanos,
            observation,
            absent_source,
            interval,
        };
        self.events.push(event);
        match observation.kind {
            Kind::HostBegin { .. } => self.open_hosts = self.open_hosts.saturating_add(1),
            Kind::HostEnd { .. } => self.open_hosts = self.open_hosts.saturating_sub(1),
            _ => {}
        }
        {
            let row = &mut self.aggregates[row];
            row.count = row.count.saturating_add(1);
            if let Some(interval) = interval {
                row.intervals = row.intervals.saturating_add(1);
                row.steps = row.steps.saturating_add(interval.steps);
                row.nanoseconds = row
                    .nanoseconds
                    .zip(interval.nanoseconds)
                    .map(|(a, b)| a.saturating_add(b));
                row.max_nanoseconds = row
                    .max_nanoseconds
                    .zip(interval.nanoseconds)
                    .map(|(a, b)| a.max(b));
            }
        }
    }

    fn absent_source(&self, site: Option<SourceSite>, category: Category) -> Option<AbsentSource> {
        match site {
            Some(site)
                if self
                    .sources
                    .iter()
                    .all(|source| source.module != site.module) =>
            {
                Some(AbsentSource::MetadataRefused)
            }
            Some(_) => None,
            None if matches!(
                category,
                Category::HostBegin { .. } | Category::HostEnd { .. }
            ) =>
            {
                Some(AbsentSource::HostEntry)
            }
            None => Some(AbsentSource::RuntimeTransition),
        }
    }

    pub fn complete(&self) -> bool {
        self.refusal.is_none()
    }

    pub fn finish(&mut self, outcome: &crate::interp::RunOutcome) {
        self.guest = Some(GuestOutcome {
            code: outcome.code,
            failure_kind: outcome
                .failure_detail
                .as_ref()
                .map(|panic| panic.cause.kind()),
            entry_error: outcome.entry_error.is_some(),
            configuration_refused: outcome.configuration_error.is_some(),
        });
        self.open_intervals = self.open_hosts
            + self
                .tasks
                .iter()
                .map(|state| {
                    usize::from(state.queued.is_some()) + usize::from(state.parked.is_some())
                })
                .sum::<usize>();
    }

    pub fn json(&self) -> io::Result<Vec<u8>> {
        let mut output = BoundedOutput::new(self.limits.output_bytes);
        serde_json::to_writer_pretty(&mut output, self).map_err(io::Error::other)?;
        Ok(output.bytes)
    }

    pub fn summary(&self) -> io::Result<Vec<u8>> {
        let mut out = BoundedOutput::new(self.limits.output_bytes);
        writeln!(
            out,
            "Runtime observations: {:?}; {:?}; {}",
            self.backend,
            self.timing,
            if self.complete() {
                "complete collection"
            } else {
                "incomplete collection"
            }
        )?;
        writeln!(
            out,
            "Retained {} / observed {}; omitted {}; refusal {:?}",
            self.events.len(),
            self.observed,
            self.omitted,
            self.refusal
        )?;
        writeln!(
            out,
            "Guest outcome {:?}; open intervals {}",
            self.guest, self.open_intervals
        )?;
        write!(out, "Unsupported:")?;
        for category in self.unsupported {
            write!(out, " {category}")?;
        }
        writeln!(out)?;
        writeln!(
            out,
            "Logical steps are event order, not elapsed time. Host intervals do not imply guest parking."
        )?;
        for row in &self.aggregates {
            let source = row.site.and_then(|site| {
                self.sources
                    .iter()
                    .find(|source| source.module == site.module)
                    .map(|source| (source, site))
            });
            match source {
                Some((source, site)) => write!(
                    out,
                    "{}:{}",
                    source.path,
                    source
                        .source
                        .as_bytes()
                        .iter()
                        .take(site.span.start as usize)
                        .filter(|byte| **byte == b'\n')
                        .count()
                        + 1
                )?,
                None => out.write_all(match self.absent_source(row.site, row.kind) {
                    Some(AbsentSource::HostEntry) => b"<host entry>",
                    Some(AbsentSource::RuntimeTransition) => b"<runtime transition>",
                    Some(AbsentSource::MetadataRefused) | None => b"<source metadata refused>",
                })?,
            }
            writeln!(
                out,
                " task {:?} {:?}: count {}, intervals {}, order steps {}, elapsed ns {:?}, max ns {:?}",
                row.task,
                row.kind,
                row.count,
                row.intervals,
                row.steps,
                row.nanoseconds,
                row.max_nanoseconds
            )?;
        }
        Ok(out.bytes)
    }
}

struct BoundedOutput {
    bytes: Vec<u8>,
    limit: usize,
}

impl BoundedOutput {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
        }
    }
}

impl Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let admitted = self
            .bytes
            .len()
            .checked_add(bytes.len())
            .is_some_and(|n| n <= self.limit);
        if !admitted {
            return Err(io::Error::other("observation output capacity exceeded"));
        }
        let needed = self.bytes.len() + bytes.len();
        if needed > self.bytes.capacity() {
            let capacity = self
                .bytes
                .capacity()
                .saturating_mul(2)
                .max(needed)
                .min(self.limit);
            self.bytes
                .try_reserve_exact(capacity - self.bytes.len())
                .map_err(|_| io::Error::other("observation output allocation refused"))?;
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct ObservedDriver<'a> {
    inner: &'a mut dyn RuntimeDriver,
    pub collector: Collector,
    site: Option<SourceSite>,
    task: Option<Task>,
}

impl<'a> ObservedDriver<'a> {
    pub fn new(inner: &'a mut dyn RuntimeDriver, collector: Collector) -> Self {
        Self {
            inner,
            collector,
            site: None,
            task: None,
        }
    }
}

struct HostInterval<'a> {
    collector: &'a mut Collector,
    observation: Observation,
    start: Stamp,
    finished: bool,
}

impl<'a> HostInterval<'a> {
    fn new(
        collector: &'a mut Collector,
        site: Option<SourceSite>,
        task: Option<Task>,
        operation: HostOperation,
    ) -> Self {
        let observation = Observation {
            task,
            site,
            kind: Kind::HostBegin { operation },
        };
        let start = collector.stamp();
        collector.observe(observation);
        Self {
            collector,
            observation,
            start,
            finished: false,
        }
    }

    fn finish(mut self, outcome: HostOutcome) {
        self.end(outcome);
        self.finished = true;
    }

    fn end(&mut self, outcome: HostOutcome) {
        let Kind::HostBegin { operation } = self.observation.kind else {
            unreachable!()
        };
        self.collector.observe(Observation {
            kind: Kind::HostEnd { operation, outcome },
            ..self.observation
        });
        if let Some(event) = self.collector.events.last_mut()
            && event.sequence == self.collector.observed.saturating_sub(1)
            && event.observation
                == (Observation {
                    kind: Kind::HostEnd { operation, outcome },
                    ..self.observation
                })
        {
            let interval = Interval {
                steps: event.sequence.saturating_sub(self.start.sequence),
                nanoseconds: event
                    .elapsed_nanoseconds
                    .zip(self.start.nanos)
                    .map(|(end, start)| end.saturating_sub(start)),
                origin: self.observation.site,
            };
            event.interval = Some(interval);
            if let Some(row) = self.collector.aggregates.iter_mut().find(|row| {
                row.task == event.observation.task
                    && row.site == event.observation.site
                    && row.kind == event.observation.kind.category()
            }) {
                row.intervals = row.intervals.saturating_add(1);
                row.steps = row.steps.saturating_add(interval.steps);
                row.nanoseconds = row
                    .nanoseconds
                    .zip(interval.nanoseconds)
                    .map(|(a, b)| a.saturating_add(b));
                row.max_nanoseconds = row
                    .max_nanoseconds
                    .zip(interval.nanoseconds)
                    .map(|(a, b)| a.max(b));
            }
        }
    }
}

impl Drop for HostInterval<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.end(HostOutcome::Panic);
        }
    }
}

macro_rules! host {
    ($self:ident, $operation:ident, $call:expr, $outcome:expr) => {{
        let interval = HostInterval::new(
            &mut $self.collector,
            $self.site,
            $self.task,
            HostOperation::$operation,
        );
        let result = $call;
        interval.finish($outcome(&result));
        result
    }};
}

impl RuntimeDriver for ObservedDriver<'_> {
    fn observing(&self) -> bool {
        true
    }
    fn observe(&mut self, event: Observation) {
        self.collector.observe(event);
    }
    fn observation_site(&mut self, site: Option<SourceSite>) {
        self.site = site;
    }
    fn observation_task(&mut self, task: Option<Task>) {
        self.task = task;
    }
    fn begin_execution(&mut self, profile: ExecutionProfile) -> Result<(), ConfigurationError> {
        self.inner.begin_execution(profile)
    }
    fn stdout(&mut self, text: &str) -> io::Result<()> {
        host!(self, Stdout, self.inner.stdout(text), io_outcome)
    }
    fn stderr(&mut self, text: &str) -> io::Result<()> {
        host!(self, Stderr, self.inner.stderr(text), io_outcome)
    }
    fn read_line(&mut self) -> io::Result<Option<String>> {
        host!(self, ReadLine, self.inner.read_line(), io_outcome)
    }
    fn args(&mut self) -> &[String] {
        let interval = HostInterval::new(
            &mut self.collector,
            self.site,
            self.task,
            HostOperation::Args,
        );
        let result = self.inner.args();
        interval.finish(HostOutcome::Returned);
        result
    }
    fn env_var(&mut self, name: &str) -> Option<String> {
        host!(self, EnvVar, self.inner.env_var(name), |_| {
            HostOutcome::Returned
        })
    }
    fn fs_read_text(&mut self, path: &str) -> io::Result<String> {
        host!(self, ReadText, self.inner.fs_read_text(path), io_outcome)
    }
    fn fs_write_text(&mut self, path: &str, text: &str) -> io::Result<()> {
        host!(
            self,
            WriteText,
            self.inner.fs_write_text(path, text),
            io_outcome
        )
    }
    fn fs_read_bytes(&mut self, path: &str) -> io::Result<Vec<u8>> {
        host!(self, ReadBytes, self.inner.fs_read_bytes(path), io_outcome)
    }
    fn fs_write_bytes(&mut self, path: &str, bytes: &[u8]) -> io::Result<()> {
        host!(
            self,
            WriteBytes,
            self.inner.fs_write_bytes(path, bytes),
            io_outcome
        )
    }
    fn fs_exists(&mut self, path: &str) -> bool {
        host!(self, Exists, self.inner.fs_exists(path), |_| {
            HostOutcome::Returned
        })
    }
    fn fs_list_dir(&mut self, path: &str) -> io::Result<Vec<String>> {
        host!(
            self,
            ListDirectory,
            self.inner.fs_list_dir(path),
            io_outcome
        )
    }
    fn now_ms(&mut self) -> i64 {
        host!(self, Now, self.inner.now_ms(), |_| HostOutcome::Returned)
    }
    fn sleep_ms(&mut self, ms: u64) {
        host!(self, Sleep, self.inner.sleep_ms(ms), |_| {
            HostOutcome::Returned
        })
    }
    fn entropy(&mut self) -> u64 {
        host!(self, Entropy, self.inner.entropy(), |_| {
            HostOutcome::Returned
        })
    }
    fn request_exit(&mut self, code: u8) {
        host!(self, Exit, self.inner.request_exit(code), |_| {
            HostOutcome::Returned
        })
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
    fn finish(&mut self) {
        self.site = None;
        self.task = None;
        self.inner.finish();
    }
}

fn io_outcome<T>(result: &io::Result<T>) -> HostOutcome {
    if result.is_ok() {
        HostOutcome::Returned
    } else {
        HostOutcome::IoError
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collector(limits: Limits) -> Collector {
        Collector::new(
            &[],
            Backend::Vm,
            47,
            ExecutionProfile::default(),
            Timing::Logical,
            limits,
        )
    }

    fn event(task: Task, kind: Kind) -> Observation {
        Observation {
            task: Some(task),
            site: None,
            kind,
        }
    }

    #[test]
    fn stale_same_target_wakes_and_reused_slots_cannot_close_a_later_wait() {
        let mut c = collector(Limits::default());
        let task = Task {
            slot: 7,
            generation: 1,
        };
        let wait = Wait::ChannelReceive { id: 3 };
        c.observe(event(task, Kind::Parked { wait, instance: 1 }));
        c.observe(event(task, Kind::WaitAbandoned { wait, instance: 1 }));
        assert!(c.events.last().unwrap().interval.is_some());
        c.observe(event(task, Kind::Parked { wait, instance: 2 }));
        c.observe(event(task, Kind::Woken { wait, instance: 1 }));
        assert!(c.events.last().unwrap().interval.is_none());
        c.observe(event(
            Task {
                generation: 2,
                ..task
            },
            Kind::Woken { wait, instance: 2 },
        ));
        assert!(c.events.last().unwrap().interval.is_none());
        c.observe(event(task, Kind::Woken { wait, instance: 2 }));
        assert_eq!(c.events.last().unwrap().interval.unwrap().steps, 3);
        c.observe(event(task, Kind::Woken { wait, instance: 2 }));
        assert!(c.events.last().unwrap().interval.is_none());
        let row = c
            .aggregates
            .iter()
            .find(|row| {
                row.task == Some(task)
                    && row.kind
                        == Category::Parked {
                            cause: WaitCause::ChannelReceive,
                        }
            })
            .unwrap();
        assert_eq!(row.count, 2);
    }

    #[test]
    fn queue_withdrawal_and_retirement_do_not_leave_pairable_intervals() {
        let mut c = collector(Limits::default());
        let task = Task {
            slot: 2,
            generation: 4,
        };
        for kind in [
            Kind::Queued,
            Kind::QueueAbandoned,
            Kind::Resumed,
            Kind::Queued,
            Kind::Retired,
            Kind::Resumed,
        ] {
            c.observe(event(task, kind));
        }
        assert!(c.events[1].interval.is_some());
        assert!(c.events[2].interval.is_none());
        assert!(c.events[5].interval.is_none());
    }

    #[test]
    fn every_capacity_refusal_keeps_trace_and_profile_counts_consistent() {
        for (limits, reason) in [
            (
                Limits {
                    events: 1,
                    ..Limits::default()
                },
                Refusal::EventCapacity,
            ),
            (
                Limits {
                    tasks: 1,
                    ..Limits::default()
                },
                Refusal::TaskCapacity,
            ),
            (
                Limits {
                    aggregates: 1,
                    ..Limits::default()
                },
                Refusal::AggregateCapacity,
            ),
        ] {
            let mut c = collector(limits);
            c.observe(event(
                Task {
                    slot: 1,
                    generation: 1,
                },
                Kind::Queued,
            ));
            c.observe(event(
                Task {
                    slot: 2,
                    generation: 1,
                },
                Kind::Resumed,
            ));
            c.observe(event(
                Task {
                    slot: 1,
                    generation: 1,
                },
                Kind::Retired,
            ));
            assert_eq!(c.refusal, Some(reason));
            assert_eq!(c.observed, 3);
            assert_eq!(c.omitted, 2);
            assert_eq!(c.events.len(), 1);
            assert_eq!(c.aggregates.iter().map(|row| row.count).sum::<u64>(), 1);
            assert!(c.events.capacity() <= limits.events);
            assert!(c.tasks.capacity() <= limits.tasks);
            assert!(c.aggregates.capacity() <= limits.aggregates);
        }
        let mut c = collector(Limits::default());
        c.observe(Observation {
            task: None,
            site: None,
            kind: Kind::Refused {
                reason: Refusal::IdentityExhausted,
            },
        });
        assert_eq!(c.refusal, Some(Refusal::IdentityExhausted));
        assert_eq!(c.omitted, 1);
    }

    #[test]
    fn trace_and_profile_name_the_same_reason_for_an_absent_source() {
        let mut c = collector(Limits::default());
        let task = Task {
            slot: 1,
            generation: 0,
        };
        c.observe(event(
            task,
            Kind::HostBegin {
                operation: HostOperation::Stdout,
            },
        ));
        c.observe(event(task, Kind::Retired));
        c.observe(Observation {
            task: Some(task),
            site: Some(SourceSite {
                module: 99,
                span: Span::new(0, 1),
                body: None,
                pc: None,
            }),
            kind: Kind::Queued,
        });
        let reasons: Vec<_> = c.events.iter().map(|event| event.absent_source).collect();
        assert_eq!(
            reasons,
            [
                Some(AbsentSource::HostEntry),
                Some(AbsentSource::RuntimeTransition),
                Some(AbsentSource::MetadataRefused),
            ]
        );
        let summary = String::from_utf8(c.summary().unwrap()).unwrap();
        for location in [
            "\n<host entry> task",
            "\n<runtime transition> task",
            "\n<source metadata refused> task",
        ] {
            assert!(summary.contains(location), "{summary}");
        }
        assert!(!summary.contains("<source unavailable>"));
    }

    #[test]
    fn report_output_capacity_is_fallible_and_never_exceeds_its_budget() {
        let mut output = BoundedOutput::new(3);
        output.write_all(b"abc").unwrap();
        assert!(output.write_all(b"d").is_err());
        assert_eq!(output.bytes, b"abc");
        assert!(output.bytes.capacity() <= 3);
        let c = collector(Limits {
            output_bytes: 1,
            ..Limits::default()
        });
        assert!(c.json().is_err());
        assert!(c.summary().is_err());
    }
}

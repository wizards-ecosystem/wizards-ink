use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Write};
use std::time::Instant;

use crate::execution::{ConfigurationError, ExecutionProfile};
use crate::interp::LoadedModule;
use wizir::foreign::evidence::EvidenceClass;
use wizir::span::Span;

use super::{EffectEvent, NativeAnswer, RuntimeDriver};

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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Task {
    pub slot: u32,
    pub generation: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SourceSite {
    pub module: u32,
    #[cfg_attr(feature = "serde", serde(with = "crate::span::SpanFields"))]
    pub span: Span,
    pub body: Option<u32>,
    pub pc: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Observation {
    pub task: Option<Task>,
    pub site: Option<SourceSite>,
    pub kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "camelCase"))]
pub enum Wait {
    Join { task: Task },
    Scope { id: u64 },
    ScopeFailure { id: u64 },
    ChannelSend { id: u64 },
    ChannelReceive { id: u64 },
    Host { op: u64 },
}

impl Wait {
    fn cause(self) -> WaitCause {
        match self {
            Self::Join { .. } => WaitCause::Join,
            Self::Scope { .. } => WaitCause::Scope,
            Self::ScopeFailure { .. } => WaitCause::ScopeFailure,
            Self::ChannelSend { .. } => WaitCause::ChannelSend,
            Self::ChannelReceive { .. } => WaitCause::ChannelReceive,
            Self::Host { .. } => WaitCause::Host,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Checkpoint {
    Clear,
    Deferred,
    Delivered,
}

/// What a supervised body's fault came to: its body entered again, or the fault handed back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Supervision {
    Restarted,
    Returned,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum HostOperation {
    Stdout,
    Flush,
    Stderr,
    ReadLine,
    ReadStdin,
    Args,
    EnvVar,
    ReadText,
    WriteText,
    ReadBytes,
    WriteBytes,
    Exists,
    ListDirectory,
    Now,
    Monotonic,
    Sleep,
    Entropy,
    SecretBytes,
    Exit,
    Native,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum HostOutcome {
    Returned,
    IoError,
    Panic,
}

/// How a value crossed to another task ([ADR-0132]); no shipped constructor promotes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Crossing {
    Move,
    Copy,
    Promote,
}

/// Where a value crossed: a committed channel send, a spawned task's capture or a task's result.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum CrossingSite {
    Send,
    Spawn,
    Result,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Boundary {
    /// A foreign call entering a Wizzy callable without a scheduler turn.
    Dirty,
    /// A call into a Wasm component or one of its resources.
    Component,
    /// A call into a native library, which holds the dirty entries of its callbacks.
    Native,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum ForeignOutcome {
    Returned,
    Panic,
    ResourceLimit,
    Trap,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "camelCase"))]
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
    /// The observed task cancelled `target` through its handle.
    Cancelled {
        target: Task,
    },
    Crossed {
        site: CrossingSite,
        mode: Crossing,
    },
    /// Shared storage copied by a write.
    CopyOnWrite {
        elements: u64,
    },
    CancellationCheckpoint {
        outcome: Checkpoint,
    },
    ScopeFailureCheckpoint {
        outcome: Checkpoint,
    },
    Supervised {
        outcome: Supervision,
        incarnation: u32,
        restarts: u32,
    },
    HostBegin {
        operation: HostOperation,
    },
    HostEnd {
        operation: HostOperation,
        outcome: HostOutcome,
    },
    ForeignBegin {
        boundary: Boundary,
    },
    ForeignEnd {
        boundary: Boundary,
        outcome: ForeignOutcome,
    },
    Refused {
        reason: Refusal,
    },
}

impl Kind {
    fn category(self) -> Result<Category, Refusal> {
        Ok(match self {
            Self::QuantumYield => Category::QuantumYield,
            Self::Queued => Category::Queued,
            Self::QueueAbandoned => Category::QueueAbandoned,
            Self::Resumed => Category::Resumed,
            Self::Retired => Category::Retired,
            Self::Cancelled { .. } => Category::Cancelled,
            Self::Crossed { site, mode } => Category::Crossed { site, mode },
            Self::CopyOnWrite { .. } => Category::CopyOnWrite,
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
            Self::Supervised { outcome, .. } => Category::Supervised { outcome },
            Self::HostBegin { operation } => Category::HostBegin { operation },
            Self::HostEnd { operation, outcome } => Category::HostEnd { operation, outcome },
            Self::ForeignBegin { boundary } => Category::ForeignBegin { boundary },
            Self::ForeignEnd { boundary, outcome } => Category::ForeignEnd { boundary, outcome },
            Self::Refused { reason } => return Err(reason),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Backend {
    Vm,
    TreeWalk,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Timing {
    Logical,
    Monotonic,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Refusal {
    SourceCapacity,
    EventCapacity,
    TaskCapacity,
    AggregateCapacity,
    Allocation,
    IdentityExhausted,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct GuestOutcome {
    pub code: u8,
    pub failure_kind: Option<&'static str>,
    pub entry_error: bool,
    pub configuration_refused: bool,
}

#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Source {
    pub module: u32,
    pub name: String,
    pub path: String,
    pub source: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum AbsentSource {
    HostEntry,
    RuntimeTransition,
    MetadataRefused,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Interval {
    pub steps: u64,
    pub nanoseconds: Option<u64>,
    pub origin: Option<SourceSite>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Event {
    pub sequence: u64,
    pub elapsed_nanoseconds: Option<u64>,
    pub observation: Observation,
    pub absent_source: Option<AbsentSource>,
    pub interval: Option<Interval>,
}

#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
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

impl Aggregate {
    fn covers(&self, observation: Observation, category: Category) -> bool {
        self.task == observation.task && self.site == observation.site && self.kind == category
    }

    fn add_interval(&mut self, interval: Interval) {
        self.intervals = self.intervals.saturating_add(1);
        self.steps = self.steps.saturating_add(interval.steps);
        self.nanoseconds = self
            .nanoseconds
            .zip(interval.nanoseconds)
            .map(|(total, elapsed)| total.saturating_add(elapsed));
        self.max_nanoseconds = self
            .max_nanoseconds
            .zip(interval.nanoseconds)
            .map(|(longest, elapsed)| longest.max(elapsed));
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "camelCase"))]
pub enum Category {
    QuantumYield,
    Queued,
    QueueAbandoned,
    Resumed,
    Retired,
    Cancelled,
    Crossed {
        site: CrossingSite,
        mode: Crossing,
    },
    CopyOnWrite,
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
    Supervised {
        outcome: Supervision,
    },
    HostBegin {
        operation: HostOperation,
    },
    HostEnd {
        operation: HostOperation,
        outcome: HostOutcome,
    },
    ForeignBegin {
        boundary: Boundary,
    },
    ForeignEnd {
        boundary: Boundary,
        outcome: ForeignOutcome,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum WaitCause {
    Join,
    Scope,
    ScopeFailure,
    ChannelSend,
    ChannelReceive,
    Host,
}

#[derive(Clone, Copy, Debug)]
struct Stamp {
    sequence: u64,
    nanoseconds: Option<u64>,
    site: Option<SourceSite>,
}

impl Stamp {
    fn interval_since(self, origin: Self) -> Interval {
        Interval {
            steps: self.sequence.saturating_sub(origin.sequence),
            nanoseconds: self
                .nanoseconds
                .zip(origin.nanoseconds)
                .map(|(end, start)| end.saturating_sub(start)),
            origin: origin.site,
        }
    }
}

#[derive(Debug)]
struct TaskState {
    task: Task,
    queued: Option<Stamp>,
    parked: Option<ParkedWait>,
}

#[derive(Debug)]
struct ParkedWait {
    wait: Wait,
    instance: u64,
    since: Stamp,
}

#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Collector {
    #[cfg(feature = "serde")]
    schema_version: u32,
    pub backend: Backend,
    pub timing: Timing,
    pub seed: u64,
    #[cfg(feature = "serde")]
    max_call_depth: u32,
    #[cfg(feature = "serde")]
    max_memory: u64,
    pub limits: Limits,
    pub sources: Vec<Source>,
    pub events: Vec<Event>,
    pub aggregates: Vec<Aggregate>,
    pub refusal: Option<Refusal>,
    pub observed: u64,
    pub omitted: u64,
    pub guest: Option<GuestOutcome>,
    pub open_intervals: usize,
    #[cfg(feature = "serde")]
    supported: &'static [&'static str],
    unsupported: &'static [&'static str],
    #[cfg_attr(feature = "serde", serde(skip))]
    started: Instant,
    #[cfg_attr(feature = "serde", serde(skip))]
    tasks: Vec<TaskState>,
    #[cfg_attr(feature = "serde", serde(skip))]
    open_hosts: usize,
    #[cfg_attr(feature = "serde", serde(skip))]
    secret_draws: bool,
}

impl Collector {
    pub fn new(
        units: &[impl LoadedModule],
        backend: Backend,
        seed: u64,
        #[cfg_attr(
            not(feature = "serde"),
            expect(
                unused_variables,
                reason = "only the report a serde build writes records it"
            )
        )]
        profile: ExecutionProfile,
        timing: Timing,
        limits: Limits,
    ) -> Self {
        let mut collector = Self {
            #[cfg(feature = "serde")]
            schema_version: 3,
            backend,
            timing,
            seed,
            #[cfg(feature = "serde")]
            max_call_depth: profile.max_call_depth(),
            #[cfg(feature = "serde")]
            max_memory: profile.max_memory(),
            limits,
            sources: Vec::new(),
            events: Vec::new(),
            aggregates: Vec::new(),
            refusal: None,
            observed: 0,
            omitted: 0,
            guest: None,
            open_intervals: 0,
            #[cfg(feature = "serde")]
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
                    "foreignCalls",
                    "componentCalls",
                ]
            } else {
                &["foreignCalls", "componentCalls"]
            },
            started: Instant::now(),
            tasks: Vec::new(),
            open_hosts: 0,
            secret_draws: false,
        };
        let bytes = units.iter().try_fold(0usize, |sum, unit| {
            sum.checked_add(unit.name().len())?
                .checked_add(unit.path().len())?
                .checked_add(unit.source().len())
        });
        if units.len() > limits.sources || bytes.is_none_or(|total| total > limits.source_bytes) {
            collector.refusal = Some(Refusal::SourceCapacity);
            return collector;
        }
        collector.refusal = collector.copy_sources(units).err();
        collector
    }

    pub fn observe(&mut self, observation: Observation) {
        let stamp = self.stamp();
        self.observed = self.observed.saturating_add(1);
        let Some((category, state, row)) = self.admit(observation) else {
            self.omitted = self.omitted.saturating_add(1);
            return;
        };
        let interval = state.and_then(|index| {
            let stamp = Stamp {
                site: observation.site,
                ..stamp
            };
            self.advance_task(index, observation.kind, stamp)
        });
        let absent_source = self.absent_source(observation.site, category);
        self.events.push(Event {
            sequence: stamp.sequence,
            elapsed_nanoseconds: stamp.nanoseconds,
            observation,
            absent_source,
            interval,
        });
        match observation.kind {
            Kind::HostBegin { .. } => self.open_hosts = self.open_hosts.saturating_add(1),
            Kind::HostEnd { .. } => self.open_hosts = self.open_hosts.saturating_sub(1),
            _ => {}
        }
        let row = &mut self.aggregates[row];
        row.count = row.count.saturating_add(1);
        if let Some(interval) = interval {
            row.add_interval(interval);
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

    /// Whether the run drew secret bytes, so its reports must be published for their owner only.
    pub fn drew_secrets(&self) -> bool {
        self.secret_draws
    }

    #[cfg(feature = "serde")]
    pub fn json(&self) -> io::Result<Vec<u8>> {
        let mut output = BoundedOutput::new(self.limits.output_bytes);
        serde_json::to_writer_pretty(&mut output, self).map_err(io::Error::from)?;
        Ok(output.bytes)
    }

    pub fn summary(&self) -> io::Result<Vec<u8>> {
        let mut output = BoundedOutput::new(self.limits.output_bytes);
        writeln!(
            output,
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
            output,
            "Retained {} / observed {}; omitted {}; refusal {:?}",
            self.events.len(),
            self.observed,
            self.omitted,
            self.refusal
        )?;
        writeln!(
            output,
            "Guest outcome {:?}; open intervals {}",
            self.guest, self.open_intervals
        )?;
        write!(output, "Unsupported:")?;
        for category in self.unsupported {
            write!(output, " {category}")?;
        }
        writeln!(output)?;
        writeln!(
            output,
            "Logical steps are event order, not elapsed time. Host intervals do not imply guest parking."
        )?;
        for row in &self.aggregates {
            self.write_aggregate(&mut output, row)?;
        }
        Ok(output.bytes)
    }

    fn copy_sources(&mut self, units: &[impl LoadedModule]) -> Result<(), Refusal> {
        self.sources
            .try_reserve_exact(units.len())
            .map_err(|_| Refusal::Allocation)?;
        for (index, unit) in units.iter().enumerate() {
            let module = index
                .checked_add(wizir::language::std_modules())
                .and_then(|module| u32::try_from(module).ok())
                .ok_or(Refusal::Allocation)?;
            self.sources.push(Source {
                module,
                name: copy_text(unit.name())?,
                path: copy_text(unit.path())?,
                source: copy_text(unit.source())?,
            });
        }
        Ok(())
    }

    fn stamp(&self) -> Stamp {
        Stamp {
            sequence: self.observed,
            nanoseconds: (self.timing == Timing::Monotonic)
                .then(|| self.started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64),
            site: None,
        }
    }

    fn admit(&mut self, observation: Observation) -> Option<(Category, Option<usize>, usize)> {
        let category = observation
            .kind
            .category()
            .inspect_err(|reason| self.refuse(*reason))
            .ok()?;
        if self.refusal.is_some() {
            return None;
        }
        let (state, row) = self
            .reserve_rows(observation, category)
            .inspect_err(|reason| self.refuse(*reason))
            .ok()?;
        Some((category, state, row))
    }

    fn advance_task(&mut self, index: usize, kind: Kind, stamp: Stamp) -> Option<Interval> {
        let state = &mut self.tasks[index];
        let origin = match kind {
            Kind::Queued => {
                state.queued = Some(stamp);
                None
            }
            Kind::Resumed | Kind::QueueAbandoned => state.queued.take(),
            Kind::Parked { wait, instance } => {
                state.parked = Some(ParkedWait {
                    wait,
                    instance,
                    since: stamp,
                });
                None
            }
            Kind::Woken { wait, instance } | Kind::WaitAbandoned { wait, instance } => state
                .parked
                .take_if(|parked| parked.wait == wait && parked.instance == instance)
                .map(|parked| parked.since),
            _ => None,
        };
        if kind == Kind::Retired {
            self.tasks.swap_remove(index);
        }
        origin.map(|origin| stamp.interval_since(origin))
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

    fn write_aggregate(&self, output: &mut BoundedOutput, row: &Aggregate) -> io::Result<()> {
        let source = row.site.and_then(|site| {
            self.sources
                .iter()
                .find(|source| source.module == site.module)
                .map(|source| (source, site))
        });
        match source {
            Some((source, site)) => write!(
                output,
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
            None => output.write_all(match self.absent_source(row.site, row.kind) {
                Some(AbsentSource::HostEntry) => b"<host entry>",
                Some(AbsentSource::RuntimeTransition) => b"<runtime transition>",
                Some(AbsentSource::MetadataRefused) | None => b"<source metadata refused>",
            })?,
        }
        writeln!(
            output,
            " task {:?} {:?}: count {}, intervals {}, order steps {}, elapsed ns {:?}, max ns {:?}",
            row.task,
            row.kind,
            row.count,
            row.intervals,
            row.steps,
            row.nanoseconds,
            row.max_nanoseconds
        )
    }

    fn refuse(&mut self, reason: Refusal) {
        self.refusal.get_or_insert(reason);
    }

    fn reserve_rows(
        &mut self,
        observation: Observation,
        category: Category,
    ) -> Result<(Option<usize>, usize), Refusal> {
        if self.events.len() == self.limits.events {
            return Err(Refusal::EventCapacity);
        }
        reserve_one(&mut self.events, self.limits.events)?;
        let state = observation
            .task
            .map(|task| self.task_state(task))
            .transpose()?;
        let row = self.aggregate_row(observation, category)?;
        Ok((state, row))
    }

    fn task_state(&mut self, task: Task) -> Result<usize, Refusal> {
        if let Some(index) = self.tasks.iter().position(|state| state.task == task) {
            return Ok(index);
        }
        if self.tasks.len() == self.limits.tasks {
            return Err(Refusal::TaskCapacity);
        }
        reserve_one(&mut self.tasks, self.limits.tasks)?;
        self.tasks.push(TaskState {
            task,
            queued: None,
            parked: None,
        });
        Ok(self.tasks.len() - 1)
    }

    fn aggregate_row(
        &mut self,
        observation: Observation,
        category: Category,
    ) -> Result<usize, Refusal> {
        if let Some(index) = self
            .aggregates
            .iter()
            .position(|row| row.covers(observation, category))
        {
            return Ok(index);
        }
        if self.aggregates.len() == self.limits.aggregates {
            return Err(Refusal::AggregateCapacity);
        }
        reserve_one(&mut self.aggregates, self.limits.aggregates)?;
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
        Ok(self.aggregates.len() - 1)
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
            .is_some_and(|total| total <= self.limit);
        if !admitted {
            return Err(crate::io::raised(
                io::ErrorKind::Other,
                "observation output capacity exceeded",
            ));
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
                .map_err(|_| {
                    crate::io::raised(
                        io::ErrorKind::OutOfMemory,
                        "observation output allocation refused",
                    )
                })?;
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct ObservedDriver<'inner> {
    inner: &'inner mut dyn RuntimeDriver,
    pub collector: Collector,
    site: Option<SourceSite>,
    task: Option<Task>,
}

impl<'inner> ObservedDriver<'inner> {
    pub fn new(inner: &'inner mut dyn RuntimeDriver, collector: Collector) -> Self {
        Self {
            inner,
            collector,
            site: None,
            task: None,
        }
    }
}

impl fmt::Debug for ObservedDriver<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ObservedDriver")
            .finish_non_exhaustive()
    }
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
    fn stdout(&mut self, bytes: &[u8]) -> io::Result<()> {
        host!(self, Stdout, self.inner.stdout(bytes), io_outcome)
    }
    fn flush(&mut self) -> io::Result<()> {
        host!(self, Flush, self.inner.flush(), io_outcome)
    }
    fn read_bytes(&mut self, count: usize, until: Option<u8>) -> io::Result<Option<Vec<u8>>> {
        host!(
            self,
            ReadStdin,
            self.inner.read_bytes(count, until),
            io_outcome
        )
    }
    fn stderr(&mut self, text: &str) -> io::Result<()> {
        host!(self, Stderr, self.inner.stderr(text), io_outcome)
    }
    fn read_line(&mut self) -> io::Result<Option<Vec<u8>>> {
        host!(self, ReadLine, self.inner.read_line(), io_outcome)
    }
    fn is_terminal(&mut self, stream: crate::runtime::host::Stream) -> bool {
        self.inner.is_terminal(stream)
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
    fn executable(&mut self) -> Option<String> {
        self.inner.executable()
    }
    fn env_names(&mut self, allowed: &dyn Fn(&str) -> bool) -> Vec<String> {
        self.inner.env_names(allowed)
    }
    fn fs(
        &mut self,
        request: crate::runtime::files::FsRequest,
    ) -> crate::runtime::files::FsOutcome {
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
        class: EvidenceClass,
        digest: &dyn Fn() -> String,
    ) -> io::Result<NativeAnswer> {
        host!(
            self,
            Native,
            self.inner.native(call, class, digest),
            io_outcome
        )
    }
    fn release_directory(&mut self, handle: u64) {
        self.inner.release_directory(handle);
    }
    fn capability(&mut self, event: crate::authority::audit::CapabilityEvent) {
        self.inner.capability(event);
    }
    fn through(&mut self, capability: &'static str) {
        self.inner.through(capability);
    }
    fn env_var(&mut self, name: &str) -> Option<String> {
        host!(self, EnvVar, self.inner.env_var(name), |_| {
            HostOutcome::Returned
        })
    }
    fn fs_read_text(&mut self, path: &crate::runtime::files::HostPath) -> io::Result<String> {
        host!(self, ReadText, self.inner.fs_read_text(path), io_outcome)
    }
    fn fs_write_text(
        &mut self,
        path: &crate::runtime::files::HostPath,
        text: &str,
    ) -> io::Result<()> {
        host!(
            self,
            WriteText,
            self.inner.fs_write_text(path, text),
            io_outcome
        )
    }
    fn fs_read_bytes(&mut self, path: &crate::runtime::files::HostPath) -> io::Result<Vec<u8>> {
        host!(self, ReadBytes, self.inner.fs_read_bytes(path), io_outcome)
    }
    fn fs_write_bytes(
        &mut self,
        path: &crate::runtime::files::HostPath,
        bytes: &[u8],
    ) -> io::Result<()> {
        host!(
            self,
            WriteBytes,
            self.inner.fs_write_bytes(path, bytes),
            io_outcome
        )
    }
    fn fs_exists(&mut self, path: &crate::runtime::files::HostPath) -> bool {
        host!(self, Exists, self.inner.fs_exists(path), |_| {
            HostOutcome::Returned
        })
    }
    fn fs_list_dir(&mut self, path: &crate::runtime::files::HostPath) -> io::Result<Vec<String>> {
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
    fn monotonic_ms(&mut self) -> i64 {
        host!(self, Monotonic, self.inner.monotonic_ms(), |_| {
            HostOutcome::Returned
        })
    }
    fn signal(&mut self) -> Option<super::host::HostSignal> {
        self.inner.signal()
    }
    fn submit(&mut self, op: crate::runtime::host::HostOp) -> crate::runtime::host::OpId {
        if let crate::runtime::host::HostOp::Stdin { line, .. } = &op {
            let operation = if *line {
                HostOperation::ReadLine
            } else {
                HostOperation::ReadStdin
            };
            let interval = HostInterval::new(&mut self.collector, self.site, self.task, operation);
            let id = self.inner.submit(op);
            interval.finish(HostOutcome::Returned);
            return id;
        }
        if matches!(op, crate::runtime::host::HostOp::Sleep { .. }) {
            return host!(self, Sleep, self.inner.submit(op), |_| {
                HostOutcome::Returned
            });
        }
        self.inner.submit(op)
    }
    fn complete(&mut self, block: bool) -> Vec<crate::runtime::host::Completion> {
        self.inner.complete(block)
    }
    fn abandon(&mut self, op: crate::runtime::host::OpId) {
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
        request: crate::runtime::host::ProcRequest,
    ) -> crate::runtime::host::ProcOutcome {
        self.inner.process(request)
    }
    fn network(&mut self, request: crate::runtime::NetRequest) -> crate::runtime::NetOutcome {
        self.inner.network(request)
    }
    fn entropy(&mut self) -> u64 {
        host!(self, Entropy, self.inner.entropy(), |_| {
            HostOutcome::Returned
        })
    }
    fn secret_bytes(&mut self, count: usize) -> io::Result<Vec<u8>> {
        host!(
            self,
            SecretBytes,
            self.inner.secret_bytes(count),
            io_outcome
        )
    }
    fn request_exit(&mut self, code: u8) {
        host!(self, Exit, self.inner.request_exit(code), |&()| {
            HostOutcome::Returned
        });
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

struct HostInterval<'collector> {
    collector: &'collector mut Collector,
    task: Option<Task>,
    site: Option<SourceSite>,
    operation: HostOperation,
    start: Stamp,
    finished: bool,
}

impl<'collector> HostInterval<'collector> {
    fn new(
        collector: &'collector mut Collector,
        site: Option<SourceSite>,
        task: Option<Task>,
        operation: HostOperation,
    ) -> Self {
        collector.secret_draws |= operation == HostOperation::SecretBytes;
        let start = Stamp {
            site,
            ..collector.stamp()
        };
        collector.observe(Observation {
            task,
            site,
            kind: Kind::HostBegin { operation },
        });
        Self {
            collector,
            task,
            site,
            operation,
            start,
            finished: false,
        }
    }

    fn finish(mut self, outcome: HostOutcome) {
        self.end(outcome);
        self.finished = true;
    }

    fn end(&mut self, outcome: HostOutcome) {
        let ended = Observation {
            task: self.task,
            site: self.site,
            kind: Kind::HostEnd {
                operation: self.operation,
                outcome,
            },
        };
        self.collector.observe(ended);
        if let Some(event) = self.collector.events.last_mut()
            && event.sequence == self.collector.observed.saturating_sub(1)
            && event.observation == ended
        {
            let end = Stamp {
                sequence: event.sequence,
                nanoseconds: event.elapsed_nanoseconds,
                site: None,
            };
            let interval = end.interval_since(self.start);
            event.interval = Some(interval);
            let category = Category::HostEnd {
                operation: self.operation,
                outcome,
            };
            if let Some(row) = self
                .collector
                .aggregates
                .iter_mut()
                .find(|row| row.covers(ended, category))
            {
                row.add_interval(interval);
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

fn copy_text(text: &str) -> Result<String, Refusal> {
    let mut copied = String::new();
    copied
        .try_reserve_exact(text.len())
        .map_err(|_| Refusal::Allocation)?;
    copied.push_str(text);
    Ok(copied)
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

fn io_outcome<T>(result: &io::Result<T>) -> HostOutcome {
    if result.is_ok() {
        HostOutcome::Returned
    } else {
        HostOutcome::IoError
    }
}

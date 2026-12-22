use super::abi::{SiteId, Status, TrapKind, UNWINDING};
use super::alloc::Refused;
use crate::execution::{ComponentFault, FaultKind, MemoryLimit, ResourceLimit, TaskKey};
use crate::interp::StackEntry;
use wizir::ids::ModuleId;
use wizir::span::Span;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostOrigin {
    pub message: String,
    pub module: ModuleId,
    pub span: Span,
    pub stack: Vec<StackEntry>,
    pub location: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    Interrupted,
    Deadlock,
    Termination(u8),
    Flush,
    Entry(String),
    Panic(String),
    ComponentTrap(Box<ComponentFault>),
    ResourceLimit(Box<ResourceLimit>),
    Trap(TrapKind),
    Depth {
        limit: u32,
        attempted: u32,
        task: TaskKey,
    },
    FrameMemory(Box<MemoryLimit>),
    Memory(Refused),
    /// A close found no room on the stack and runs once the stack has unwound.
    Postponed,
}

impl Cause {
    pub(super) fn fault_kind(&self) -> Option<FaultKind> {
        match self {
            Self::Panic(_) | Self::Trap(_) => Some(FaultKind::Panic),
            Self::Depth { .. }
            | Self::FrameMemory(_)
            | Self::Memory(Refused::Limit(_))
            | Self::ResourceLimit(_) => Some(FaultKind::ResourceLimit),
            Self::ComponentTrap(_) => Some(FaultKind::ComponentTrap),
            Self::Interrupted
            | Self::Deadlock
            | Self::Termination(_)
            | Self::Flush
            | Self::Entry(_)
            | Self::Postponed
            | Self::Memory(Refused::Exhausted) => None,
        }
    }

    fn storage_bytes(&self) -> usize {
        match self {
            Self::Panic(message) | Self::Entry(message) => message.capacity(),
            Self::ResourceLimit(limit) => size_of::<ResourceLimit>() + limit.callee.name.capacity(),
            Self::ComponentTrap(fault) => size_of::<ComponentFault>() + fault.storage_bytes(),
            Self::FrameMemory(_) | Self::Memory(Refused::Limit(_)) => size_of::<MemoryLimit>(),
            Self::Interrupted
            | Self::Deadlock
            | Self::Termination(_)
            | Self::Flush
            | Self::Trap(_)
            | Self::Depth { .. }
            | Self::Postponed
            | Self::Memory(Refused::Exhausted) => 0,
        }
    }

    pub(super) fn is_resource_limit(&self) -> bool {
        self.fault_kind() == Some(FaultKind::ResourceLimit)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub cause: Cause,
    pub trace: Vec<SiteId>,
    pub suppressed: Vec<Self>,
    pub origin: Option<Box<HostOrigin>>,
    pub supervisors: Box<[SiteId]>,
    parents: Box<[(usize, SiteId)]>,
}

impl Failure {
    pub(super) fn storage_bytes(&self) -> usize {
        let mut bytes = 0;
        let mut pending = vec![self];
        while let Some(failure) = pending.pop() {
            bytes += failure.cause.storage_bytes()
                + failure.trace.capacity() * size_of::<SiteId>()
                + failure.suppressed.capacity() * size_of::<Self>()
                + size_of_val(&*failure.parents)
                + size_of_val(&*failure.supervisors);
            if let Some(origin) = &failure.origin {
                bytes += size_of::<HostOrigin>()
                    + origin.message.capacity()
                    + origin.stack.capacity() * size_of::<StackEntry>()
                    + origin.location.as_ref().map_or(0, String::capacity);
            }
            pending.extend(&failure.suppressed);
        }
        bytes
    }

    pub fn source_site(&self) -> Option<SiteId> {
        let at_entry = matches!(self.cause, Cause::Depth { .. } | Cause::FrameMemory(_));
        self.trace.get(usize::from(at_entry)).copied()
    }

    pub fn exit_code(&self) -> u8 {
        let Cause::Termination(code) = &self.cause else {
            return 1;
        };
        if *code != 0 {
            return *code;
        }
        let mut pending: Vec<_> = self.suppressed.iter().collect();
        while let Some(failure) = pending.pop() {
            if !matches!(failure.cause, Cause::Termination(_) | Cause::Interrupted) {
                return 1;
            }
            pending.extend(&failure.suppressed);
        }
        0
    }

    pub(super) fn new(cause: Cause) -> Self {
        Self {
            cause,
            trace: Vec::new(),
            suppressed: Vec::new(),
            origin: None,
            supervisors: Box::default(),
            parents: Box::default(),
        }
    }

    pub(super) fn suppress(&mut self, mut failure: Self) {
        if failure.contains_deadlock() && self.contains_deadlock() {
            if matches!(failure.cause, Cause::Deadlock) {
                self.suppressed.append(&mut failure.suppressed);
                return;
            }
            let mut pending = vec![&mut failure.suppressed];
            while let Some(children) = pending.pop() {
                if let Some(index) = children
                    .iter()
                    .position(|child| matches!(child.cause, Cause::Deadlock))
                {
                    let duplicate = children.remove(index);
                    children.splice(index..index, duplicate.suppressed);
                    break;
                }
                pending.extend(children.iter_mut().map(|child| &mut child.suppressed));
            }
        }
        self.suppressed.push(failure);
    }

    fn pass(&mut self, site: SiteId) {
        if self.supervisors.is_empty() && self.parents.is_empty() {
            self.trace.push(site);
        }
    }

    fn contains_deadlock(&self) -> bool {
        if self.suppressed.is_empty() {
            return matches!(self.cause, Cause::Deadlock);
        }
        let mut pending = vec![self];
        while let Some(next) = pending.pop() {
            if matches!(next.cause, Cause::Deadlock) {
                return true;
            }
            pending.extend(&next.suppressed);
        }
        false
    }

    pub(super) fn inherit<'stack>(&mut self, ancestors: impl Iterator<Item = &'stack [SiteId]>) {
        if !self.supervisors.is_empty() || !self.parents.is_empty() {
            return;
        }
        let mut parents: Vec<(usize, SiteId)> = Vec::new();
        for frames in ancestors {
            let (&site, callers) = frames.split_first().expect("a child has an origin");
            if self.trace.is_empty() {
                self.trace.push(site);
            }
            let index = self.trace.len() - 1;
            if parents.last().is_some_and(|p| p.0 == index) {
                parents.pop();
            }
            parents.push((index, site));
            self.trace.extend_from_slice(callers);
        }
        self.parents = parents.into_boxed_slice();
    }

    pub fn frame(&self, index: usize) -> SiteId {
        self.parents
            .binary_search_by_key(&index, |p| p.0)
            .map_or(self.trace[index], |i| self.parents[i].1)
    }
}

/// How many failures a task unwinds and how many closes it is inside. A scope records it when it opens.
pub(super) type CleanupDepth = (usize, u32);

/// A failure on its way out, how many closes contain the frame it has reached, and where it is there.
#[derive(Debug)]
struct Raised {
    failure: Failure,
    closes: u32,
    site: SiteId,
}

#[derive(Default, Debug)]
pub(super) struct Unwind {
    raised: Vec<Raised>,
    closes: u32,
}

impl Unwind {
    pub(super) fn shielded(&self) -> bool {
        self.depth() != CleanupDepth::default()
    }

    pub(super) fn depth(&self) -> CleanupDepth {
        (self.raised.len(), self.closes)
    }

    /// Whether a failure raised after a scope opened at `depth` has left every close begun since.
    pub(super) fn left(&self, depth: CleanupDepth) -> bool {
        self.raised
            .get(depth.0)
            .is_some_and(|raised| raised.closes == depth.1)
    }

    /// The site a close runs at when an unwinding frame runs it.
    pub(super) fn enter_close(&mut self) -> Option<SiteId> {
        self.closes += 1;
        self.raised
            .last()
            .filter(|raised| raised.closes + 1 == self.closes && raised.site != SiteId::CALLER)
            .map(|raised| raised.site)
    }

    pub(super) fn leave_close(&mut self, status: Status) {
        self.closes -= 1;
        if status == UNWINDING {
            let raised = self
                .raised
                .last_mut()
                .expect("a failed close has a failure");
            raised.closes = self.closes;
            raised.site = SiteId::CALLER;
        }
    }

    fn push(&mut self, failure: Failure, site: SiteId) {
        self.raised.push(Raised {
            failure,
            closes: self.closes,
            site,
        });
    }

    fn pop(&mut self) -> Option<Failure> {
        self.raised.pop().map(|raised| raised.failure)
    }

    pub(super) fn raise(&mut self, cause: Cause, site: Option<SiteId>) -> Status {
        let mut failure = Failure::new(cause);
        let at = site.unwrap_or(SiteId::CALLER);
        if let Some(site) = site.filter(|&id| id != SiteId::CALLER) {
            failure.trace.push(site);
        }
        self.push(failure, at);
        UNWINDING
    }

    pub(super) fn deliver(&mut self, failure: Failure) -> Status {
        self.push(failure, SiteId::CALLER);
        UNWINDING
    }

    pub(super) fn permanent(&self) -> Option<Failure> {
        let top = &self.raised.last()?.failure;
        if !matches!(top.cause, Cause::Panic(_) | Cause::Trap(_)) {
            return None;
        }
        let mut failure = top.clone();
        failure.trace.truncate(1);
        failure.supervisors = Box::default();
        failure.parents = Box::default();
        Some(failure)
    }

    pub(super) fn replay(&mut self, failure: &Failure) {
        self.push(failure.clone(), SiteId::CALLER);
    }

    pub(super) fn trace(&mut self, site: SiteId) {
        if site == SiteId::CALLER {
            return;
        }
        let raised = self.raised.last_mut().expect("a failure is unwinding");
        raised.site = site;
        let error = &mut raised.failure;
        error.pass(site);
        // Its scope swallows a cancellation and stores what cleanup suppressed on it, which left the same frames.
        if matches!(error.cause, Cause::Interrupted) {
            for secondary in &mut error.suppressed {
                secondary.pass(site);
            }
        }
    }

    pub(super) fn take(&mut self) -> Failure {
        self.pop().expect("a failed callback")
    }

    pub(super) fn suppress(&mut self) {
        let secondary = self.pop().expect("a failed cleanup");
        self.attach(secondary);
    }

    /// The failure that postponed a close is already reported, so its nest does not report it again.
    pub(super) fn suppress_resumed(&mut self) {
        let secondary = self.pop().expect("a failed close");
        if matches!(secondary.cause, Cause::Postponed) {
            for failure in secondary.suppressed {
                self.attach(failure);
            }
        } else {
            self.attach(secondary);
        }
    }

    fn attach(&mut self, mut secondary: Failure) {
        let primary = &mut self.raised.last_mut().expect("a primary failure").failure;
        if matches!(primary.cause, Cause::Interrupted)
            && let Some(&site) = primary.trace.last()
        {
            secondary.pass(site);
        }
        primary.suppress(secondary);
    }

    pub(super) fn finish(mut self, status: Status) -> Result<(), Failure> {
        assert_eq!(self.raised.len(), usize::from(status == UNWINDING));
        if let Some(failure) = self.pop() {
            Err(failure)
        } else {
            assert_eq!(status, super::abi::RETURNED);
            Ok(())
        }
    }
}

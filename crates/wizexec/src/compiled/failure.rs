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

#[derive(Default, Debug)]
pub(super) struct Unwind(Vec<Failure>);

impl Unwind {
    pub(super) fn active(&self) -> bool {
        !self.0.is_empty()
    }

    pub(super) fn raise(&mut self, cause: Cause, site: Option<SiteId>) -> Status {
        let mut failure = Failure::new(cause);
        if let Some(site) = site.filter(|&id| id != SiteId::CALLER) {
            failure.trace.push(site);
        }
        self.0.push(failure);
        UNWINDING
    }

    pub(super) fn deliver(&mut self, failure: Failure) -> Status {
        self.0.push(failure);
        UNWINDING
    }

    pub(super) fn permanent(&self) -> Option<Failure> {
        let top = self.0.last()?;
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
        self.0.push(failure.clone());
    }

    pub(super) fn trace(&mut self, site: SiteId) {
        if site == SiteId::CALLER {
            return;
        }
        let error = self.0.last_mut().expect("a failure is unwinding");
        if !error.supervisors.is_empty() || !error.parents.is_empty() {
            return;
        }
        error.trace.push(site);
    }

    pub(super) fn take(&mut self) -> Failure {
        self.0.pop().expect("a failed callback")
    }

    pub(super) fn suppress(&mut self) {
        let secondary = self.0.pop().expect("a failed cleanup");
        self.0
            .last_mut()
            .expect("a primary failure")
            .suppress(secondary);
    }

    /// The failure that postponed a close is already reported, so its nest does not report it again.
    pub(super) fn suppress_resumed(&mut self) {
        let secondary = self.0.pop().expect("a failed close");
        let primary = self.0.last_mut().expect("a primary failure");
        if matches!(secondary.cause, Cause::Postponed) {
            for failure in secondary.suppressed {
                primary.suppress(failure);
            }
        } else {
            primary.suppress(secondary);
        }
    }

    pub(super) fn finish(mut self, status: Status) -> Result<(), Failure> {
        assert_eq!(self.0.len(), usize::from(status == UNWINDING));
        if let Some(failure) = self.0.pop() {
            Err(failure)
        } else {
            assert_eq!(status, super::abi::RETURNED);
            Ok(())
        }
    }
}

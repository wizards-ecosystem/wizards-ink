//! Execution profiles and abnormal outcomes shared by the execution backends.

mod depth;
mod memory;

pub(crate) use memory::BlockOwner;
pub use memory::{GuestMemory, MemoryCharge, MemoryLimit};

pub use depth::{CallDepth, CallOwnership, CallPermit, DepthRefusal};
pub use wizir::code::FailureSite;

use std::fmt;

use wizir::ids::ModuleId;
use wizir::span::Span;

/// Reductions per scheduler turn, counted at call entries and back-edges: code between is finite.
pub const FUEL: u32 = 4000;

pub const INVALID_CONTROL_FLOW: &str = "invalid WIR control flow";
pub const INVALID_PANIC_MESSAGE: &str = "invalid WIR value: expected String";
pub const INVALID_ITERATOR: &str = "invalid WIR iterator position";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ExecutionOptions {
    pub max_call_depth: u32,
    pub max_memory: u64,
}

impl ExecutionOptions {
    pub const DEFAULT_MAX_MEMORY: u64 = 2 << 30;
    pub const MAX_SUPPORTED_MEMORY: u64 = Self::DEFAULT_MAX_MEMORY;
    pub const DEFAULT_MAX_CALL_DEPTH: u32 = 65_536;
    pub const MAX_SUPPORTED_CALL_DEPTH: u32 = 65_536;

    pub fn validate(self) -> Result<ExecutionProfile, ConfigurationError> {
        if self.max_call_depth > Self::MAX_SUPPORTED_CALL_DEPTH {
            return Err(ConfigurationError::UnsupportedCallDepth {
                requested: self.max_call_depth,
                supported: Self::MAX_SUPPORTED_CALL_DEPTH,
            });
        }
        if self.max_memory > Self::MAX_SUPPORTED_MEMORY {
            return Err(ConfigurationError::UnsupportedMemory {
                requested: self.max_memory,
                supported: Self::MAX_SUPPORTED_MEMORY,
            });
        }
        Ok(ExecutionProfile {
            max_call_depth: self.max_call_depth,
            max_memory: self.max_memory,
        })
    }
}

impl Default for ExecutionOptions {
    fn default() -> Self {
        Self {
            max_call_depth: Self::DEFAULT_MAX_CALL_DEPTH,
            max_memory: Self::DEFAULT_MAX_MEMORY,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ExecutionProfile {
    max_call_depth: u32,
    max_memory: u64,
}

impl ExecutionProfile {
    pub const fn max_call_depth(self) -> u32 {
        self.max_call_depth
    }

    pub const fn max_memory(self) -> u64 {
        self.max_memory
    }
}

impl Default for ExecutionProfile {
    fn default() -> Self {
        Self {
            max_call_depth: ExecutionOptions::DEFAULT_MAX_CALL_DEPTH,
            max_memory: ExecutionOptions::DEFAULT_MAX_MEMORY,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ConfigurationError {
    UnsupportedCallDepth { requested: u32, supported: u32 },
    UnsupportedMemory { requested: u64, supported: u64 },
    ReplayCallDepth { recorded: u32, requested: u32 },
    ReplayMemory { recorded: u64, requested: u64 },
    DriverCallDepth { configured: u32, requested: u32 },
    DriverMemory { configured: u64, requested: u64 },
}

impl fmt::Display for ConfigurationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedCallDepth {
                requested,
                supported,
            } => write!(
                formatter,
                "unsupported max-call-depth {requested}: supported range is 0 through {supported}"
            ),
            Self::ReplayCallDepth {
                recorded,
                requested,
            } => write!(
                formatter,
                "replay max-call-depth differs: recorded {recorded}, requested {requested}"
            ),
            Self::UnsupportedMemory {
                requested,
                supported,
            } => write!(
                formatter,
                "unsupported max-memory {requested}: supported range is 0 through {supported}"
            ),
            Self::ReplayMemory {
                recorded,
                requested,
            } => write!(
                formatter,
                "replay max-memory differs: recorded {recorded}, requested {requested}"
            ),
            Self::DriverCallDepth {
                configured,
                requested,
            } => write!(
                formatter,
                "driver max-call-depth differs: configured {configured}, requested {requested}"
            ),
            Self::DriverMemory {
                configured,
                requested,
            } => write!(
                formatter,
                "driver max-memory differs: configured {configured}, requested {requested}"
            ),
        }
    }
}

impl std::error::Error for ConfigurationError {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TaskKey {
    pub slot: u32,
    pub generation: u64,
}

impl TaskKey {
    pub const ROOT: Self = Self {
        slot: 0,
        generation: 0,
    };

    pub const fn slot(self) -> u32 {
        self.slot
    }

    pub const fn generation(self) -> u64 {
        self.generation
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CallableIdentity {
    pub module: ModuleId,
    pub span: Span,
    pub name: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ResourceLimit {
    pub budget: Budget,
    pub limit: u64,
    pub attempted: u64,
    pub task: TaskKey,
    pub site: FailureSite,
    pub callee: CallableIdentity,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Budget {
    CallDepth,
    Memory,
    ComponentFuel,
}

impl Budget {
    pub const fn name(self) -> &'static str {
        match self {
            Self::CallDepth => "guest-call-depth",
            Self::Memory => "guest-memory",
            Self::ComponentFuel => "component-fuel",
        }
    }
}

impl fmt::Display for ResourceLimit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "resource limit reached: {} (limit {}, attempted {})",
            self.budget.name(),
            self.limit,
            self.attempted
        )
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ComponentFault {
    pub component: String,
    pub instance: u64,
    pub code: String,
    pub message: String,
}

impl ComponentFault {
    pub(crate) fn storage_bytes(&self) -> usize {
        self.component.capacity() + self.code.capacity() + self.message.capacity()
    }
}

impl fmt::Display for ComponentFault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "component trap: {} (instance {}) trapped with {}: {}",
            self.component, self.instance, self.code, self.message
        )
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FailureCause {
    Panic,
    /// The panic every task being blocked raises ([R-DEADLOCK]).
    Deadlock,
    Cancellation,
    Termination(u8),
    ResourceLimit(ResourceLimit),
    ComponentTrap(ComponentFault),
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FaultKind {
    Panic,
    ResourceLimit,
    ComponentTrap,
}

impl FailureCause {
    pub(crate) fn fault_kind(&self) -> Option<FaultKind> {
        match self {
            Self::Panic => Some(FaultKind::Panic),
            Self::ResourceLimit(_) => Some(FaultKind::ResourceLimit),
            Self::ComponentTrap(_) => Some(FaultKind::ComponentTrap),
            Self::Cancellation | Self::Termination(_) | Self::Deadlock => None,
        }
    }

    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Panic | Self::Deadlock => "panic",
            Self::Cancellation => "cancellation",
            Self::Termination(_) => "termination",
            Self::ResourceLimit(_) => "resource-limit",
            Self::ComponentTrap(_) => "component-trap",
        }
    }

    pub const fn termination(&self) -> Option<u8> {
        match self {
            Self::Termination(code) => Some(*code),
            _ => None,
        }
    }

    pub const fn is_cancellation(&self) -> bool {
        matches!(self, Self::Cancellation)
    }

    pub const fn is_deadlock(&self) -> bool {
        matches!(self, Self::Deadlock)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallAdmission {
    Guest,
    Cleanup,
    Synthetic,
}

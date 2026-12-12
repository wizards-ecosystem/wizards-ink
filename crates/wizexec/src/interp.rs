pub mod builtins;
mod failure;
pub mod heap;
mod key;
pub mod report;
pub mod value;

use std::fmt;

use wizir::ids::{ConstId, ModuleId, Site};
use wizir::span::Span;

use crate::execution::{ConfigurationError, FailureCause, ResourceLimit};

/// A module as a run reports it: its name, the path it was read from, and its text.
pub trait LoadedModule {
    fn name(&self) -> &str;
    fn path(&self) -> &str;
    fn source(&self) -> &str;
}

/// What the tree-walker says when it meets something only the VM implements.
pub const VM_ONLY: &str = "structured concurrency needs the bytecode VM";
pub const COMPONENT_VM_ONLY: &str = "a component runs only on the bytecode VM";
pub const NATIVE_VM_ONLY: &str = "a native binding runs only on the bytecode VM";
pub const DOMAIN_VM_ONLY: &str = "a graph domain's slots are reached only on the bytecode VM";

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ExecutionError {
    Configuration(ConfigurationError),
    NotAssembled,
    UnitCount {
        expected: usize,
        found: usize,
    },
    UnitMismatch {
        index: usize,
        expected: String,
    },
    InvalidEntry,
    PreludeEntry,
    SyntaxErrors {
        module: String,
    },
    CheckingErrors,
    ProgramMismatch,
    /// The compiled program did not pass through its image, which is a compiler defect.
    Image(String),
    InvalidBytecode {
        body: Option<u32>,
        pc: Option<u32>,
        invariant: &'static str,
    },
}

impl From<wizir::verify::InvalidBytecode> for ExecutionError {
    fn from(error: wizir::verify::InvalidBytecode) -> Self {
        Self::InvalidBytecode {
            body: error.body,
            pc: error.pc,
            invariant: error.invariant,
        }
    }
}

impl From<ConfigurationError> for ExecutionError {
    fn from(error: ConfigurationError) -> Self {
        Self::Configuration(error)
    }
}

impl fmt::Display for ExecutionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(error) => write!(formatter, "{error}"),
            Self::NotAssembled => formatter.write_str(
                "the checked program is not bound to loaded modules; assemble it with `project::check_modules`",
            ),
            Self::UnitCount { expected, found } => write!(
                formatter,
                "the checker saw {expected} modules but execution received {found}"
            ),
            Self::UnitMismatch { index, expected } => write!(
                formatter,
                "execution module {index} is not the checked `{expected}` module"
            ),
            Self::InvalidEntry => formatter.write_str("the checked entry module is invalid"),
            Self::PreludeEntry => formatter.write_str("the prelude cannot be an entry module"),
            Self::SyntaxErrors { module } => {
                write!(formatter, "`{module}` has syntax errors and cannot execute")
            }
            Self::CheckingErrors => {
                formatter.write_str("a program with checking errors cannot execute")
            }
            Self::ProgramMismatch => {
                formatter.write_str("the bytecode program belongs to a different check")
            }
            Self::Image(reason) => write!(formatter, "the compiled program has no image: {reason}"),
            Self::InvalidBytecode { body, pc, invariant } => fmt::Display::fmt(
                &wizir::verify::InvalidBytecode {
                    body: *body,
                    pc: *pc,
                    invariant,
                },
                formatter,
            ),
        }
    }
}

impl std::error::Error for ExecutionError {}

#[derive(Debug)]
pub struct ConstantCache(Vec<Option<Result<value::Value, Box<Panic>>>>);

impl ConstantCache {
    pub fn new(count: usize) -> Self {
        Self(vec![None; count])
    }

    pub fn load(&self, id: ConstId) -> Option<Result<value::Value, Box<Panic>>> {
        self.0[id.0 as usize].clone()
    }

    pub fn remember_value(&mut self, id: ConstId, value: value::Value) {
        self.0[id.0 as usize] = Some(Ok(value));
    }

    pub fn remember_panic(&mut self, id: ConstId, panic: &Panic) {
        let slot = &mut self.0[id.0 as usize];
        if panic.cause == FailureCause::Panic && slot.is_none() {
            let mut failure = panic.clone();
            failure.stack.clear();
            *slot = Some(Err(Box::new(failure)));
        }
    }
}

#[derive(Clone, Debug)]
pub struct Panic {
    pub message: String,
    pub cause: FailureCause,
    pub module: ModuleId,
    pub span: Span,
    pub stack: Vec<StackEntry>,
    pub suppressed: Vec<Self>,
    pub unwind_module: ModuleId,
    pub unwind_span: Span,
    /// The node the tree-walker's current frame fails at; the bytecode machine plans by instruction instead.
    pub unwind_site: Option<Site>,
}

impl Panic {
    /// Reconciles the initiating task's final unwind with the first process exit request.
    pub fn complete_termination(&mut self, mut failure: Self) {
        debug_assert!(self.cause.termination().is_some());
        if self.same_termination(&failure) {
            *self = failure;
            return;
        }
        if let Some(request) = self.take_termination(&mut failure.suppressed) {
            *self = request;
        }
        if failure.cause.is_cancellation() {
            for cleanup in failure.suppressed {
                self.suppress(cleanup);
            }
        } else {
            self.suppress(failure);
        }
    }

    fn same_termination(&self, other: &Self) -> bool {
        (self.cause.termination(), self.module, self.span)
            == (other.cause.termination(), other.module, other.span)
    }

    fn take_termination(&self, causes: &mut Vec<Self>) -> Option<Self> {
        for index in 0..causes.len() {
            if self.same_termination(&causes[index]) {
                return Some(causes.remove(index));
            }
            if let Some(request) = self.take_termination(&mut causes[index].suppressed) {
                return Some(request);
            }
        }
        None
    }

    /// Adds a cleanup failure, keeping one deadlock in the chain.
    pub fn suppress(&mut self, mut failure: Self) {
        if self.carries_deadlock() {
            failure.drop_nested_deadlock();
            if failure.cause.is_deadlock() {
                self.suppressed.append(&mut failure.suppressed);
                return;
            }
        }
        self.suppressed.push(failure);
    }

    fn carries_deadlock(&self) -> bool {
        self.cause.is_deadlock() || self.suppressed.iter().any(Self::carries_deadlock)
    }

    fn drop_nested_deadlock(&mut self) {
        for mut cause in std::mem::take(&mut self.suppressed) {
            cause.drop_nested_deadlock();
            if cause.cause.is_deadlock() {
                self.suppressed.append(&mut cause.suppressed);
            } else {
                self.suppressed.push(cause);
            }
        }
    }

    pub fn new(
        message: String,
        cause: FailureCause,
        module: ModuleId,
        span: Span,
        stack: Vec<StackEntry>,
    ) -> Self {
        Self {
            message,
            cause,
            module,
            span,
            stack,
            suppressed: Vec::new(),
            unwind_module: module,
            unwind_span: span,
            unwind_site: None,
        }
    }

    pub fn resource_limit(
        limit: ResourceLimit,
        module: ModuleId,
        span: Span,
        stack: Vec<StackEntry>,
    ) -> Self {
        Self::new(
            limit.to_string(),
            FailureCause::ResourceLimit(limit),
            module,
            span,
            stack,
        )
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StackEntry {
    pub name: std::sync::Arc<str>,
    pub module: ModuleId,
    pub span: Span,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunOutcome {
    pub code: u8,
    /// A recoverable error returned by the entry point, rendered for its host.
    pub entry_error: Option<String>,
    pub failure: Option<String>,
    pub failure_detail: Option<Panic>,
    pub configuration_error: Option<ConfigurationError>,
}

impl RunOutcome {
    pub fn configuration_refusal(error: ConfigurationError) -> Self {
        let failure = format!("error: {error}");
        Self {
            configuration_error: Some(error),
            ..Self::failed(failure)
        }
    }

    /// A failure of one line, ended as every rendered failure is.
    pub fn failed(mut line: String) -> Self {
        line.push('\n');
        Self {
            failure: Some(line),
            ..Self::exited(1)
        }
    }

    pub fn exited(code: u8) -> Self {
        Self {
            code,
            entry_error: None,
            failure: None,
            failure_detail: None,
            configuration_error: None,
        }
    }
}

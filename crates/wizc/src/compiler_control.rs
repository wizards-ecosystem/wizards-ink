//! One operation's declared compiler limits and transient control outcome.

pub(super) mod allocation;
mod answer;
pub(super) mod budget;
pub(super) mod diagnostics;
pub(super) mod materialize;
mod operation;

pub use crate::db::operation::Request as CompilerRequest;
pub use answer::CompilerAnswer;
pub(super) use answer::{prepare as prepare_answer_json, prepare_text as prepare_answer_text};
pub use operation::CancellationHandle;
pub(super) use operation::CompilerControl;

use std::fmt;

pub const ACCOUNTING_VERSION: u32 = 1;
pub(super) const LOGICAL_NODE_BYTES: u64 = 64;
pub(super) const LOGICAL_SLOT_BYTES: u64 = 8;
const REQUEST_STOP: &str = "compiler operation exceeded its declared resource limits";

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CompilerLimits {
    pub source_bytes: u64,
    pub operation_source_bytes: u64,
    pub modules: u64,
    pub import_edges: u64,
    pub program_targets: u64,
    pub work: u64,
    pub storage: u64,
    pub diagnostics: u64,
    pub answer_bytes: u64,
}

impl CompilerLimits {
    pub const V1: Self = Self {
        source_bytes: 128 * 1_048_576,
        operation_source_bytes: 256 * 1_048_576,
        modules: 4_096,
        import_edges: 65_536,
        program_targets: 128,
        work: 4_294_967_296,
        storage: 32 * 1_073_741_824,
        diagnostics: 1_024,
        answer_bytes: 16 * 1_048_576,
    };

    pub fn validate(self) -> Result<CompilerProfile, CompilerError> {
        for field in LimitField::ALL {
            let requested = self.get(field);
            let supported_max = Self::V1.get(field);
            if requested > supported_max {
                return Err(CompilerError::UnsupportedLimits {
                    field,
                    requested,
                    supported_max,
                });
            }
        }
        Ok(CompilerProfile { limits: self })
    }

    fn get(self, field: LimitField) -> u64 {
        match field {
            LimitField::SourceBytes => self.source_bytes,
            LimitField::OperationSourceBytes => self.operation_source_bytes,
            LimitField::Modules => self.modules,
            LimitField::ImportEdges => self.import_edges,
            LimitField::ProgramTargets => self.program_targets,
            LimitField::Work => self.work,
            LimitField::Storage => self.storage,
            LimitField::Diagnostics => self.diagnostics,
            LimitField::AnswerBytes => self.answer_bytes,
        }
    }
}

impl Default for CompilerLimits {
    fn default() -> Self {
        Self::V1
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct CompilerProfile {
    limits: CompilerLimits,
}

impl CompilerProfile {
    pub(super) const INTERNAL_UNBOUNDED: Self = Self {
        limits: CompilerLimits {
            source_bytes: u64::MAX,
            operation_source_bytes: u64::MAX,
            modules: u64::MAX,
            import_edges: u64::MAX,
            program_targets: u64::MAX,
            work: u64::MAX,
            storage: u64::MAX,
            diagnostics: u64::MAX,
            answer_bytes: u64::MAX,
        },
    };

    pub const fn limits(self) -> CompilerLimits {
        self.limits
    }

    pub const fn accounting_version(self) -> u32 {
        ACCOUNTING_VERSION
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum LimitKind {
    Program,
    Answer,
    Request,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LimitField {
    SourceBytes,
    OperationSourceBytes,
    Modules,
    ImportEdges,
    ProgramTargets,
    Work,
    Storage,
    Diagnostics,
    AnswerBytes,
}

impl LimitField {
    const ALL: [Self; 9] = [
        Self::SourceBytes,
        Self::OperationSourceBytes,
        Self::Modules,
        Self::ImportEdges,
        Self::ProgramTargets,
        Self::Work,
        Self::Storage,
        Self::Diagnostics,
        Self::AnswerBytes,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::SourceBytes => "source_bytes",
            Self::OperationSourceBytes => "operation_source_bytes",
            Self::Modules => "modules",
            Self::ImportEdges => "import_edges",
            Self::ProgramTargets => "program_targets",
            Self::Work => "work",
            Self::Storage => "storage",
            Self::Diagnostics => "diagnostics",
            Self::AnswerBytes => "answer_bytes",
        }
    }

    pub const fn kind(self) -> LimitKind {
        match self {
            Self::SourceBytes | Self::Modules | Self::ImportEdges => LimitKind::Program,
            Self::Diagnostics | Self::AnswerBytes => LimitKind::Answer,
            Self::OperationSourceBytes | Self::ProgramTargets | Self::Work | Self::Storage => {
                LimitKind::Request
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum CompilerError {
    Load(crate::project::LoadError),
    BudgetExceeded {
        accounting_version: u32,
        limits: CompilerLimits,
        field: LimitField,
    },
    MeterOverflow {
        accounting_version: u32,
        limits: CompilerLimits,
    },
    Cancelled,
    AllocationFailed,
    Invalidated,
    UnsupportedLimits {
        field: LimitField,
        requested: u64,
        supported_max: u64,
    },
}

impl CompilerError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Load(error) => error.code,
            Self::BudgetExceeded { field, .. } => match field.kind() {
                LimitKind::Program => "compiler-program-limit",
                LimitKind::Answer => "compiler-answer-limit",
                LimitKind::Request => "compiler-budget-exceeded",
            },
            Self::MeterOverflow { .. } => "compiler-budget-exceeded",
            Self::Cancelled => "compiler-cancelled",
            Self::AllocationFailed => "compiler-allocation-failed",
            Self::Invalidated => "compiler-invalidated",
            Self::UnsupportedLimits { .. } => "compiler-unsupported-limits",
        }
    }
}

#[cfg(test)]
impl CompilerError {
    /// For exact-bill tests, where which limit runs out first is not the point.
    pub(crate) fn is_limit_stop_under(&self, expected: CompilerLimits) -> bool {
        matches!(self, Self::BudgetExceeded { limits, .. } if *limits == expected)
    }
}

impl From<crate::project::LoadError> for CompilerError {
    fn from(error: crate::project::LoadError) -> Self {
        Self::Load(error)
    }
}

impl fmt::Display for CompilerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Load(error) => error.fmt(formatter),
            Self::BudgetExceeded { limits, field, .. } => {
                let (name, value) = (field.name(), limits.get(*field));
                match field.kind() {
                    LimitKind::Program => write!(
                        formatter,
                        "the program exceeds the declared `{name}` limit of {value}: change the program"
                    ),
                    LimitKind::Answer => write!(
                        formatter,
                        "the answer exceeds the declared `{name}` limit of {value}: ask for less or declare a higher limit"
                    ),
                    LimitKind::Request => {
                        write!(formatter, "{REQUEST_STOP}: the `{name}` limit is {value}")
                    }
                }
            }
            Self::MeterOverflow { .. } => {
                write!(formatter, "{REQUEST_STOP}: a compiler count overflowed")
            }
            Self::Cancelled => formatter.write_str("compiler operation cancelled"),
            Self::AllocationFailed => formatter.write_str("compiler allocation failed"),
            Self::Invalidated => formatter.write_str("compiler operation invalidated"),
            Self::UnsupportedLimits {
                field,
                requested,
                supported_max,
            } => write!(
                formatter,
                "unsupported compiler limit {} {requested}: supported range is 0 through {supported_max}",
                field.name()
            ),
        }
    }
}

impl std::error::Error for CompilerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Load(error) => Some(error),
            _ => None,
        }
    }
}

impl serde::Serialize for CompilerError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;

        let fields = match self {
            Self::Load(_) => 3,
            Self::BudgetExceeded { .. } | Self::MeterOverflow { .. } => 4,
            Self::UnsupportedLimits { .. } => 5,
            Self::Cancelled | Self::AllocationFailed | Self::Invalidated => 2,
        };
        let mut value = serializer.serialize_struct("CompilerError", fields)?;
        value.serialize_field("code", self.code())?;
        value.serialize_field("message", &format_args!("{self}"))?;
        match self {
            Self::Load(error) => value.serialize_field("path", &error.path)?,
            Self::BudgetExceeded {
                accounting_version,
                limits,
                ..
            }
            | Self::MeterOverflow {
                accounting_version,
                limits,
            } => {
                value.serialize_field("accounting_version", accounting_version)?;
                value.serialize_field("limits", limits)?;
            }
            Self::UnsupportedLimits {
                field,
                requested,
                supported_max,
            } => {
                value.serialize_field("field", field.name())?;
                value.serialize_field("requested", requested)?;
                value.serialize_field("supported_max", supported_max)?;
            }
            Self::Cancelled | Self::AllocationFailed | Self::Invalidated => {}
        }
        value.end()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[doc(hidden)]
pub struct CompilerUsage {
    pub operation_source_bytes: u64,
    pub modules: u64,
    pub import_edges: u64,
    pub program_targets: u64,
    pub work: u64,
    pub storage: u64,
    pub diagnostics: u64,
    pub answer_bytes: u64,
}

impl CompilerUsage {
    #[inline]
    pub(super) fn checked_add(self, other: Self) -> Option<Self> {
        Some(Self {
            operation_source_bytes: self
                .operation_source_bytes
                .checked_add(other.operation_source_bytes)?,
            modules: self.modules.checked_add(other.modules)?,
            import_edges: self.import_edges.checked_add(other.import_edges)?,
            program_targets: self.program_targets.checked_add(other.program_targets)?,
            work: self.work.checked_add(other.work)?,
            storage: self.storage.checked_add(other.storage)?,
            diagnostics: self.diagnostics.checked_add(other.diagnostics)?,
            answer_bytes: self.answer_bytes.checked_add(other.answer_bytes)?,
        })
    }

    pub(super) fn checked_sub(self, other: Self) -> Option<Self> {
        Some(Self {
            operation_source_bytes: self
                .operation_source_bytes
                .checked_sub(other.operation_source_bytes)?,
            modules: self.modules.checked_sub(other.modules)?,
            import_edges: self.import_edges.checked_sub(other.import_edges)?,
            program_targets: self.program_targets.checked_sub(other.program_targets)?,
            work: self.work.checked_sub(other.work)?,
            storage: self.storage.checked_sub(other.storage)?,
            diagnostics: self.diagnostics.checked_sub(other.diagnostics)?,
            answer_bytes: self.answer_bytes.checked_sub(other.answer_bytes)?,
        })
    }

    fn fits(self, limits: CompilerLimits) -> bool {
        self.operation_source_bytes <= limits.operation_source_bytes
            && self.modules <= limits.modules
            && self.import_edges <= limits.import_edges
            && self.program_targets <= limits.program_targets
            && self.work <= limits.work
            && self.storage <= limits.storage
            && self.diagnostics <= limits.diagnostics
            && self.answer_bytes <= limits.answer_bytes
    }

    fn get(self, field: LimitField) -> u64 {
        match field {
            LimitField::SourceBytes => 0,
            LimitField::OperationSourceBytes => self.operation_source_bytes,
            LimitField::Modules => self.modules,
            LimitField::ImportEdges => self.import_edges,
            LimitField::ProgramTargets => self.program_targets,
            LimitField::Work => self.work,
            LimitField::Storage => self.storage,
            LimitField::Diagnostics => self.diagnostics,
            LimitField::AnswerBytes => self.answer_bytes,
        }
    }

    /// The limit `other` takes this usage past; of several passed at once, a verdict names itself first.
    fn refused_by(self, other: Self, limits: CompilerLimits) -> LimitField {
        LimitField::ALL
            .into_iter()
            .filter(|&field| {
                self.get(field)
                    .checked_add(other.get(field))
                    .is_none_or(|total| total > limits.get(field))
            })
            .min_by_key(|field| field.kind())
            .expect("a refused charge passes a limit")
    }
}

pub(super) fn canonical_sort_work(items: u64, key_bytes: u64) -> Option<u64> {
    if items < 2 {
        return Some(0);
    }
    let rounds = u64::from(u64::BITS - (items - 1).leading_zeros());
    items.checked_add(key_bytes)?.checked_mul(2 * rounds)
}

pub(super) fn logical_capacity_growth(current: u64, required: u64) -> Option<u64> {
    if required <= current {
        return Some(current);
    }
    let grown = if current == 0 {
        4
    } else {
        current.checked_mul(2)?
    };
    Some(grown.max(required))
}

pub(super) fn publish_default<T>(
    work: impl FnOnce(&CompilerRequest) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    publish_under(CompilerProfile::default(), work)
}

pub(super) fn publish_under<T>(
    profile: CompilerProfile,
    work: impl FnOnce(&CompilerRequest) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    let request = CompilerRequest::new(profile);
    let value = work(&request)?;
    request.try_publish()?;
    Ok(value)
}

#[cfg(test)]
mod tests;

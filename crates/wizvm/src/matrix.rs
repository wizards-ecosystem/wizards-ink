//! The fault matrix's control inside one VM run: the step allowances of each phase and the limit a run reached.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct MatrixOptions {
    pub steps_per_phase: u64,
    pub max_fault_cases: u64,
    pub aggregate_steps_per_phase: u64,
    pub max_report_bytes: usize,
}

impl MatrixOptions {
    pub const DEFAULT_STEPS_PER_PHASE: u64 = 1_000_000;
    pub const MAX_SUPPORTED_STEPS: u64 = 100_000_000;
    pub const DEFAULT_MAX_FAULT_CASES: u64 = 256;
    pub const MAX_SUPPORTED_FAULT_CASES: u64 = 4_096;
    pub const DEFAULT_AGGREGATE_STEPS: u64 = 64_000_000;
    pub const MAX_SUPPORTED_AGGREGATE_STEPS: u64 = 1_000_000_000;
    pub const DEFAULT_REPORT_BYTES: usize = 67_108_864;
    pub const MAX_SUPPORTED_REPORT_BYTES: usize = 268_435_456;

    pub fn validate(self) -> Result<Self, String> {
        if self.steps_per_phase == 0 || self.steps_per_phase > Self::MAX_SUPPORTED_STEPS {
            return Err(format!(
                "matrix per-phase step quota must be between 1 and {}",
                Self::MAX_SUPPORTED_STEPS
            ));
        }
        if self.max_fault_cases > Self::MAX_SUPPORTED_FAULT_CASES {
            return Err(format!(
                "matrix case quota must be at most {}",
                Self::MAX_SUPPORTED_FAULT_CASES
            ));
        }
        if self.aggregate_steps_per_phase == 0
            || self.aggregate_steps_per_phase > Self::MAX_SUPPORTED_AGGREGATE_STEPS
        {
            return Err(format!(
                "matrix aggregate per-phase step quota must be between 1 and {}",
                Self::MAX_SUPPORTED_AGGREGATE_STEPS
            ));
        }
        if self.max_report_bytes == 0 || self.max_report_bytes > Self::MAX_SUPPORTED_REPORT_BYTES {
            return Err(format!(
                "matrix retained report byte quota must be between 1 and {}",
                Self::MAX_SUPPORTED_REPORT_BYTES
            ));
        }
        Ok(self)
    }
}

impl Default for MatrixOptions {
    fn default() -> Self {
        Self {
            steps_per_phase: Self::DEFAULT_STEPS_PER_PHASE,
            max_fault_cases: Self::DEFAULT_MAX_FAULT_CASES,
            aggregate_steps_per_phase: Self::DEFAULT_AGGREGATE_STEPS,
            max_report_bytes: Self::DEFAULT_REPORT_BYTES,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct MatrixUsage {
    pub ordinary_steps: u64,
    pub cleanup_steps: u64,
    pub maximum_total_steps: u64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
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
    ordinary_limit: u64,
    cleanup_limit: u64,
    aggregate_limit: Option<u64>,
    refusal: Option<MatrixLimit>,
}

impl Control {
    pub(crate) fn new(options: MatrixOptions) -> Result<Self, String> {
        let options = options.validate()?;
        Ok(Self {
            remaining: options.steps_per_phase,
            cleanup_remaining: options.steps_per_phase,
            limit: options.steps_per_phase,
            ordinary_limit: options.steps_per_phase,
            cleanup_limit: options.steps_per_phase,
            aggregate_limit: None,
            refusal: None,
        })
    }

    pub(crate) fn aggregate(
        options: MatrixOptions,
        ordinary: u64,
        cleanup: u64,
    ) -> Result<Self, String> {
        let mut control = Self::new(options)?;
        control.ordinary_limit = options.steps_per_phase.min(ordinary);
        control.cleanup_limit = options.steps_per_phase.min(cleanup);
        control.remaining = control.ordinary_limit;
        control.cleanup_remaining = control.cleanup_limit;
        control.aggregate_limit = Some(options.aggregate_steps_per_phase);
        Ok(control)
    }

    pub(crate) fn spend(&mut self) -> bool {
        let ordinary = self.refusal.is_none() && self.remaining > 0;
        if ordinary {
            self.remaining -= 1;
        }
        ordinary
    }

    /// A step past the ordinary allowance runs only while cleanup shields it.
    pub(crate) fn admit_beyond(&mut self, shielded: bool) -> bool {
        let aggregate = self
            .aggregate_limit
            .filter(|_| self.ordinary_limit < self.limit);
        let refusal = self.refusal.get_or_insert(MatrixLimit {
            code: if aggregate.is_some() {
                "matrix-aggregate-ordinary-limit"
            } else {
                "matrix-execution-limit"
            },
            limit: aggregate.unwrap_or(self.limit),
            cleanup_incomplete: false,
            unfinished_bodies: Vec::new(),
        });
        if shielded && self.cleanup_remaining > 0 {
            self.cleanup_remaining -= 1;
            true
        } else {
            refusal.cleanup_incomplete |= shielded;
            if shielded && self.cleanup_limit < self.limit {
                refusal.code = "matrix-aggregate-cleanup-limit";
                refusal.limit = self.aggregate_limit.expect("aggregate cleanup allowance");
            }
            false
        }
    }

    pub(crate) fn usage(&self) -> MatrixUsage {
        MatrixUsage {
            ordinary_steps: self.ordinary_limit - self.remaining,
            cleanup_steps: self.cleanup_limit - self.cleanup_remaining,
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

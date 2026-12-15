use crate::interp::value::{Capture, ClosureValue, Heap, Value as GuestValue};
use wizir::code::{BodyId, Reg, ScalarType};
use wizir::ids::ClosureId;
use wizir::ids::ModuleId;

use super::NativeValue;

#[derive(Clone, Debug)]
pub struct ScalarClosurePlan {
    pub body: BodyId,
    pub module: ModuleId,
    pub site: ClosureId,
    pub instance: u32,
    pub captures: Vec<ScalarCapture>,
    pub result_scalar: Option<ScalarType>,
}

#[derive(Clone, Copy, Debug)]
pub struct ScalarCapture {
    pub reg: Reg,
    pub moved: bool,
}

/// A closure of scalar captures in the VM's own closure node, which native code spawns from.
#[derive(Clone, Debug)]
pub struct NativeScalarClosure {
    closure: Heap<ClosureValue>,
}

impl NativeScalarClosure {
    pub(super) fn new(plan: &ScalarClosurePlan, captures: &[NativeValue]) -> Self {
        let closure = Heap::new(ClosureValue {
            module: plan.module,
            site: plan.site,
            instance: plan.instance,
            captures: captures
                .iter()
                .copied()
                .map(|value| Capture::Snapshot(NativeValue::into_guest(value)))
                .collect(),
        });
        Self { closure }
    }

    pub(super) fn into_value(self) -> GuestValue {
        GuestValue::Closure(self.closure)
    }
}

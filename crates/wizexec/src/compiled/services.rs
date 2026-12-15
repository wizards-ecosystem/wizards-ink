use crate::authority::Launch;
use crate::execution::FailureCause;
use crate::interp::builtins::{CapabilityState, Host};
use crate::interp::value::Value;
use crate::interp::{Panic, report};
use crate::runtime::RuntimeDriver;
use wizir::ids::ModuleId;
use wizir::run_world::RunWorld;
use wizir::span::Span;

#[derive(Default)]
pub(super) struct Services<'data> {
    pub(super) foreign: Option<super::foreign::Session<'data>>,
    pub(super) callbacks: super::callbacks::Registry,
    world: RunWorld,
    pub(super) caps: CapabilityState,
    pub(super) root: Option<Value>,
}

impl Services<'_> {
    pub(super) fn new(launch: &Launch) -> Self {
        Self {
            root: Some(report::root_value(launch)),
            ..Self::default()
        }
    }

    pub(super) fn bind<'turn>(
        &'turn mut self,
        driver: &'turn mut dyn RuntimeDriver,
    ) -> impl Host + 'turn {
        Active {
            driver,
            services: self,
        }
    }
}

struct Active<'turn, 'data> {
    driver: &'turn mut dyn RuntimeDriver,
    services: &'turn mut Services<'data>,
}

impl Host for Active<'_, '_> {
    fn world(&self) -> &RunWorld {
        &self.services.world
    }
    fn driver(&mut self) -> &mut dyn RuntimeDriver {
        self.driver
    }
    fn capability_state(&mut self) -> &mut CapabilityState {
        &mut self.services.caps
    }
    fn root(&self) -> Option<Value> {
        None
    }
    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        Box::new(Panic::new(
            self.services.caps.redact(message),
            FailureCause::Panic,
            module,
            span,
            Vec::new(),
        ))
    }
}

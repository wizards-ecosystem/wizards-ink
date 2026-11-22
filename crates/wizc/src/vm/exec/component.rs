use std::sync::Arc;

use wasmtime::component::Val;

use crate::authority::Enforcer;
use crate::authority::audit::{CapabilityEvent, EventKind};
use crate::check::world::Builtin;
use crate::execution::{Budget, CallableIdentity, FailureCause, FailureSite, ResourceLimit};
use crate::foreign::component::link::{Driven, GUEST_FUEL};
use crate::foreign::component::resources::Resources;
use crate::foreign::component::values::{Crossing, Enums, lift, lower};
use crate::foreign::component::world::{Refusal, Slot};
use crate::foreign::component::{Failure, Live, instantiate};
use crate::foreign::declaration::{Declaration, Wit};
use crate::foreign::sources::Sources;
use crate::interp::Panic;
use crate::interp::builtins::{BuiltinFailure, BuiltinSuccess, Outcome};
use crate::interp::value::Value;
use crate::runtime::RuntimeDriver as _;
use crate::runtime::observations::{Boundary, ForeignOutcome, Kind};

use super::binding::operand;
use super::{Site, Vm};

type Raised<T> = Result<T, Box<Panic>>;

impl Vm<'_> {
    /// Where the artifacts of the program's components are read from and the digest each must have.
    pub fn set_components(&mut self, sources: Sources) {
        self.components.set_sources(sources);
    }

    pub(super) fn component(&mut self, kind: Builtin, args: &[Value], site: Site) -> Outcome {
        match self.component_operation(kind, args, site) {
            Ok(value) => Ok(BuiltinSuccess {
                value,
                writeback: None,
                owned: Vec::new(),
            }),
            Err(panic) => Err(BuiltinFailure {
                panic,
                owned: Vec::new(),
            }),
        }
    }

    fn component_operation(&mut self, kind: Builtin, args: &[Value], site: Site) -> Raised<Value> {
        let fields = match args {
            [Value::Tuple(fields)] => fields.to_vec(),
            [single] => vec![single.clone()],
            _ => {
                return Err(self.component_contract(
                    site,
                    "a component primitive takes its operands as one value",
                ));
            }
        };
        let declaration = self.component_declaration(site, &fields)?;
        match kind {
            Builtin::ComponentInstantiate => {
                self.component_instantiate(&declaration, &fields, site)
            }
            Builtin::ComponentCall => self.component_call(&declaration, &fields, site),
            Builtin::ComponentClose => self.component_close(&declaration, &fields, site),
            _ => unreachable!("only the component primitives come here"),
        }
    }

    fn component_declaration(&self, site: Site, fields: &[Value]) -> Raised<Arc<Declaration>> {
        let item = operand(fields, 0).and_then(|item| u32::try_from(item).ok());
        item.and_then(|item| {
            self.program
                .components
                .iter()
                .find(|candidate| candidate.module == site.module && candidate.item == item)
        })
        .map(|candidate| Arc::clone(&candidate.declaration))
        .ok_or_else(|| {
            self.component_contract(site, "this is not the call of a component declaration")
        })
    }

    fn component_instantiate(
        &mut self,
        declaration: &Arc<Declaration>,
        fields: &[Value],
        site: Site,
    ) -> Raised<Value> {
        let imports: Vec<Value> = fields[1..]
            .iter()
            .filter_map(|holder| match holder {
                Value::Struct { fields, .. } => fields.first().cloned(),
                _ => None,
            })
            .filter(|import| matches!(import, Value::Fn(_) | Value::Closure(_)))
            .collect();
        if imports.len() != declaration.imports.len() || fields.len() != imports.len() + 1 {
            return Err(self.component_contract(
                site,
                "an import is satisfied by a Wizzy function or closure, one for each declared import",
            ));
        }
        let package = crate::package::owner_of(self.program.world.module(site.module));
        let prepared = self
            .components
            .prepare(package, declaration)
            .map_err(|failure| self.component_failure(failure, declaration, site))?;
        let engine = self
            .components
            .engine()
            .expect("preparing made the engine")
            .clone();
        let id = self.components.fresh_id();
        let enums = self.component_enums();
        let interrupted = self.component_interrupt();
        self.observe_foreign(Kind::ForeignBegin {
            boundary: Boundary::Component,
        });
        let driven = {
            let mut serve = |index: usize, params: Vec<Val>| {
                self.serve_import(declaration, &imports, id, enums, index, &params, site)
            };
            instantiate(&engine, &prepared, &mut serve, &interrupted)
        };
        self.observe_foreign(Kind::ForeignEnd {
            boundary: Boundary::Component,
            outcome: driven_outcome(&driven),
        });
        match driven {
            Driven::Done(mut live) => {
                self.audit_component(
                    declaration,
                    "instantiate",
                    EventKind::Exercised,
                    Enforcer::ComponentIsolation,
                );
                live.imports = imports;
                self.components.put(id, live);
                Ok(Value::Int(id as i64))
            }
            other => Err(self.component_ended(other, declaration, id, site)),
        }
    }

    fn component_call(
        &mut self,
        declaration: &Arc<Declaration>,
        fields: &[Value],
        site: Site,
    ) -> Raised<Value> {
        let member = operand(fields, 1);
        let method = operand(fields, 2);
        let target = operand(fields, 3).and_then(|target| u64::try_from(target).ok());
        let (Some(member), Some(method), Some(target)) = (member, method, target) else {
            return Err(self.component_contract(site, "a call names its member and its target"));
        };
        let (member, method) = (member as usize, method as usize);
        let (slot, function, instance) = if method == 0 {
            let at = declaration
                .functions
                .iter()
                .position(|f| f.member == member);
            (
                at.map(Slot::Function),
                at.map(|at| &declaration.functions[at]),
                Some(target),
            )
        } else {
            let at = declaration
                .resources
                .iter()
                .position(|r| r.member == member);
            (
                at.map(|at| Slot::Method(at, method - 1)),
                at.and_then(|at| declaration.resources[at].methods.get(method - 1)),
                self.components.resources.owner(target),
            )
        };
        let (Some(slot), Some(function), Some(instance)) = (slot, function, instance) else {
            return Err(self
                .component_contract(site, "the call's target is closed or its instance is gone"));
        };
        let mut values = Vec::new();
        if method != 0 {
            values.push(Value::Int(target as i64));
        }
        values.extend(fields[4..].iter().cloned());
        if values.len() != function.params.len() {
            return Err(self.component_contract(site, "a call passes the declared parameters"));
        }
        let enums = self.component_enums();
        let params = {
            let mut cx = Crossing {
                enums,
                instance,
                resources: &mut self.components.resources,
            };
            function
                .params
                .iter()
                .zip(&values)
                .map(|(wit, value)| lower(&mut cx, wit, value))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|message| self.component_contract(site, &message))?
        };
        let mut live = self.component_live(declaration, instance, site)?;
        let imports = live.imports.clone();
        let interrupted = self.component_interrupt();
        self.observe_foreign(Kind::ForeignBegin {
            boundary: Boundary::Component,
        });
        let driven = {
            let mut serve = |index: usize, params: Vec<Val>| {
                self.serve_import(declaration, &imports, instance, enums, index, &params, site)
            };
            live.invoke(slot, params, &mut serve, &interrupted)
        };
        self.observe_foreign(Kind::ForeignEnd {
            boundary: Boundary::Component,
            outcome: driven_outcome(&driven),
        });
        let Driven::Done(results) = driven else {
            return Err(self.component_ended(driven, declaration, instance, site));
        };
        self.components.put(instance, live);
        self.audit_component(
            declaration,
            &function.name,
            EventKind::Exercised,
            Enforcer::ComponentIsolation,
        );
        let mut cx = Crossing {
            enums,
            instance,
            resources: &mut self.components.resources,
        };
        match (&function.result, results.first()) {
            (Wit::Unit, _) => Ok(Value::unit()),
            (wit, Some(val)) => {
                lift(&mut cx, wit, val).map_err(|message| self.component_contract(site, &message))
            }
            (_, None) => Err(self.component_contract(site, "the export returned nothing")),
        }
    }

    fn component_close(
        &mut self,
        declaration: &Arc<Declaration>,
        fields: &[Value],
        site: Site,
    ) -> Raised<Value> {
        let kind = operand(fields, 1);
        let target = operand(fields, 2).and_then(|target| u64::try_from(target).ok());
        let (Some(kind), Some(target)) = (kind, target) else {
            return Err(self.component_contract(site, "a close names what it closes"));
        };
        if kind == 0 {
            self.components.forget(target);
            return Ok(Value::unit());
        }
        let Some(instance) = self.components.resources.owner(target) else {
            return Ok(Value::unit());
        };
        let resource = self
            .components
            .resources
            .take(target, instance)
            .map_err(|message| self.component_contract(site, &message))?;
        let mut live = self.component_live(declaration, instance, site)?;
        let imports = live.imports.clone();
        let enums = self.component_enums();
        let interrupted = self.component_interrupt();
        self.observe_foreign(Kind::ForeignBegin {
            boundary: Boundary::Component,
        });
        let driven = {
            let mut serve = |index: usize, params: Vec<Val>| {
                self.serve_import(declaration, &imports, instance, enums, index, &params, site)
            };
            live.release(resource, &mut serve, &interrupted)
        };
        self.observe_foreign(Kind::ForeignEnd {
            boundary: Boundary::Component,
            outcome: driven_outcome(&driven),
        });
        match driven {
            Driven::Done(()) => {
                self.components.put(instance, live);
                Ok(Value::unit())
            }
            other => Err(self.component_ended(other, declaration, instance, site)),
        }
    }

    fn component_live(
        &mut self,
        declaration: &Declaration,
        instance: u64,
        site: Site,
    ) -> Raised<Live> {
        self.components.take(instance).ok_or_else(|| {
            self.component_contract(
                site,
                &format!(
                    "instance {instance} of `{}` is closed, or is already running a call",
                    declaration.name
                ),
            )
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the import server is one closure over these"
    )]
    fn serve_import(
        &mut self,
        declaration: &Declaration,
        imports: &[Value],
        instance: u64,
        enums: Enums,
        index: usize,
        params: &[Val],
        site: Site,
    ) -> Raised<Vec<Val>> {
        let import = &declaration.imports[index];
        let mut none = Resources::default();
        let mut cx = Crossing {
            enums,
            instance,
            resources: &mut none,
        };
        let name = &import.name;
        let args = import
            .params
            .iter()
            .zip(params)
            .map(|(wit, val)| lift(&mut cx, wit, val))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|message| {
                self.component_contract(site, &format!("import `{name}`: {message}"))
            })?;
        let value = self.enter_dirty(imports[index].clone(), args)?;
        if self.task(self.current).cancelling && !self.cancellation_held() {
            return Err(self.cancellation(site));
        }
        if import.result == Wit::Unit {
            return Ok(Vec::new());
        }
        lower(&mut cx, &import.result, &value)
            .map(|val| vec![val])
            .map_err(|message| {
                self.component_contract(site, &format!("import `{name}`: {message}"))
            })
    }

    /// What ends a running guest call from outside: a pending host signal, on a driver that takes them; never under simulation, so a seeded run replays.
    fn component_interrupt(&self) -> impl Fn() -> bool + use<> {
        let watched = self.driver.takes_host_signals();
        move || watched && crate::runtime::host::signals::pending()
    }

    fn component_enums(&self) -> Enums {
        Enums {
            option: self.program.world.option,
            result: self.program.world.result,
        }
    }

    /// A call that did not return a value ends its instance: the store is dropped and its resources are closed (FD-12).
    fn component_ended<R>(
        &mut self,
        driven: Driven<R>,
        declaration: &Declaration,
        instance: u64,
        site: Site,
    ) -> Box<Panic> {
        self.components.forget(instance);
        match driven {
            Driven::Done(_) => unreachable!("only an ended call comes here"),
            Driven::Exhausted => {
                self.audit_component(
                    declaration,
                    "trap",
                    EventKind::Denied,
                    Enforcer::ComponentIsolation,
                );
                let cause = ResourceLimit {
                    budget: Budget::ComponentFuel,
                    limit: GUEST_FUEL,
                    attempted: GUEST_FUEL + 1,
                    task: self.current_key(),
                    site: FailureSite::Source {
                        module: site.module,
                        span: site.span,
                    },
                    callee: CallableIdentity {
                        module: site.module,
                        span: site.span,
                        name: declaration.name.clone(),
                    },
                };
                let mut panic = self.raise_boxed(site.module, site.span, cause.to_string());
                panic.cause = FailureCause::ResourceLimit(cause);
                panic
            }
            Driven::Interrupted => {
                self.take_signal();
                self.cancellation(site)
            }
            Driven::Trapped { code, message } => self.component_failure(
                Failure::trap(declaration, instance, code, message),
                declaration,
                site,
            ),
            Driven::Raised(carrier) => {
                self.component_failure(Failure::Raised(carrier), declaration, site)
            }
        }
    }

    /// The component boundary held (or refused) an operation: an event for an auditor.
    fn audit_component(
        &mut self,
        declaration: &Declaration,
        operation: &str,
        kind: EventKind,
        enforcer: Enforcer,
    ) {
        self.driver.capability(CapabilityEvent {
            kind,
            effect: "component".to_string(),
            capability: "Component",
            from: None,
            target: Some(declaration.name.clone()),
            operation: format!("{}.{operation}", declaration.name),
            enforcer,
            boundary: Some(crate::authority::audit::Boundary::Component),
        });
    }

    fn component_failure(
        &mut self,
        failure: Failure,
        declaration: &Declaration,
        site: Site,
    ) -> Box<Panic> {
        let denied = match &failure {
            Failure::Refused(refusal @ Refusal::Unsupported(..)) => {
                Some((refusal.code(), Enforcer::Unsupported))
            }
            Failure::Refused(refusal) => Some((refusal.code(), Enforcer::ComponentIsolation)),
            Failure::Artifact { code, .. } => Some((*code, Enforcer::ComponentIsolation)),
            Failure::Trap(_) => Some(("trap", Enforcer::ComponentIsolation)),
            Failure::Contract(_) | Failure::Raised(_) => None,
        };
        if let Some((operation, enforcer)) = denied {
            self.audit_component(declaration, operation, EventKind::Denied, enforcer);
        }
        match failure {
            Failure::Refused(refusal) => self.raise_boxed(
                site.module,
                site.span,
                format!(
                    "error[{}]: {}",
                    refusal.code(),
                    refusal.message(declaration)
                ),
            ),
            Failure::Artifact { code, message } => {
                self.raise_boxed(site.module, site.span, format!("error[{code}]: {message}"))
            }
            Failure::Contract(message) => self.component_contract(site, &message),
            Failure::Trap(fault) => {
                let mut panic = self.raise_boxed(site.module, site.span, fault.to_string());
                panic.cause = FailureCause::ComponentTrap(fault);
                panic
            }
            Failure::Raised(mut carrier) => {
                carrier.unwind_module = site.module;
                carrier.unwind_span = site.span;
                carrier
            }
        }
    }

    fn component_contract(&self, site: Site, message: &str) -> Box<Panic> {
        self.raise_boxed(
            site.module,
            site.span,
            format!("component contract violated: {message}"),
        )
    }
}

fn driven_outcome<R>(driven: &Driven<R>) -> ForeignOutcome {
    match driven {
        Driven::Done(_) => ForeignOutcome::Returned,
        Driven::Trapped { .. } => ForeignOutcome::Trap,
        Driven::Raised(carrier) => match carrier.cause {
            FailureCause::ResourceLimit(_) => ForeignOutcome::ResourceLimit,
            _ => ForeignOutcome::Panic,
        },
        Driven::Exhausted => ForeignOutcome::ResourceLimit,
        Driven::Interrupted => ForeignOutcome::Panic,
    }
}

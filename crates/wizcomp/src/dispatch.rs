//! Shared component dispatch for calls from verified WIR-M.

use std::rc::Rc;
use std::sync::Arc;

use wizexec::authority::Enforcer;
use wizexec::authority::audit::{CapabilityEvent, EventKind};
use wizexec::execution::{
    Budget, CallableIdentity, FailureCause, FailureSite, ResourceLimit, TaskKey,
};
use wizexec::interp::Panic;
use wizexec::interp::builtins::{BuiltinFailure, BuiltinSuccess, Outcome, OwnedValue};
use wizexec::interp::value::Value;
use wizexec::runtime::RuntimeDriver;
use wizexec::runtime::observations::{Boundary, ForeignOutcome, Kind};
use wizir::builtin::Builtin;
use wizir::code::ComponentSite;
use wizir::foreign::declaration::{Declaration, Wit};
use wizir::ids::ModuleId;
use wizir::prelude::{OPTION, RESULT};
use wizir::span::Span;

use crate::link::{Driven, GUEST_FUEL};
use crate::resources::Resources;
use crate::values::{Crossing, Enums, argument, lift, lower};
use crate::world::{Refusal, Slot};
use crate::{Components, Failure, Live, Val, instantiate};

type Raised<T> = Result<T, Box<Panic>>;

/// The generated wrapper's instruction that crosses the component boundary.
#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub module: ModuleId,
    pub span: Span,
}

/// The execution engine's side of a component boundary, on the current task.
pub trait Host {
    fn declarations(&self) -> &[ComponentSite];
    fn module_name(&self, module: ModuleId) -> &str;
    /// The launch's component instances, resources and locked artifacts.
    fn components(&mut self) -> &mut Components;
    /// The current driver for capability auditing and host signal policy.
    fn driver(&mut self) -> &mut dyn RuntimeDriver;
    /// Reports entry or exit at the component boundary in the engine's trace.
    fn observe_foreign(&mut self, kind: Kind, site: Site);
    /// Runs an import to completion within a dirty call on the current task.
    fn invoke_import(&mut self, callable: Value, args: Vec<Value>) -> Result<Value, Box<Panic>>;
    /// Identifies the task for resource-limit failures.
    fn task_key(&self) -> TaskKey;
    /// Reports pending task cancellation after the dirty import leaves, respecting a close's shield.
    fn cancellation_after_import(&self, site: Site) -> Option<Box<Panic>>;
    /// Returns the interrupted call's cancellation carrier, leaving signal delivery to the engine.
    fn interrupt(&mut self, site: Site) -> Box<Panic>;
    /// Builds the engine's usual redacted panic, with the current call stack.
    fn raise(&self, site: Site, message: String) -> Box<Panic>;
}

/// Runs one of the generated component primitives with the same boundary on either engine.
pub fn dispatch(host: &mut impl Host, kind: Builtin, args: &[Value], site: Site) -> Outcome {
    let mut dispatch = Dispatch {
        host,
        transferred: false,
    };
    match dispatch.component_operation(kind, args, site) {
        Ok(value) => Ok(BuiltinSuccess {
            value,
            writeback: None,
            owned: Vec::new(),
        }),
        Err(panic) => Err(BuiltinFailure {
            panic,
            owned: match args {
                [value] if kind == Builtin::ComponentCall && !dispatch.transferred => {
                    vec![OwnedValue {
                        param: 0,
                        value: value.clone(),
                    }]
                }
                _ => Vec::new(),
            },
        }),
    }
}

struct Dispatch<'host> {
    host: &'host mut dyn Host,
    transferred: bool,
}

impl Dispatch<'_> {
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
            self.host
                .declarations()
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
        let imports: Rc<[Value]> = fields[1..]
            .iter()
            .filter_map(|holder| match holder {
                Value::Struct(fields) => fields.first().cloned(),
                _ => None,
            })
            .filter(|import| {
                matches!(
                    import,
                    Value::Fn(_) | Value::Closure(_) | Value::Callback(_)
                )
            })
            .collect();
        if imports.len() != declaration.imports.len() || fields.len() != imports.len() + 1 {
            return Err(self.component_contract(
                site,
                "an import is satisfied by a Wizzy function or closure, one for each declared import",
            ));
        }
        let package = wizir::run_world::owner_of(self.host.module_name(site.module)).to_owned();
        let prepared = self
            .host
            .components()
            .prepare(&package, declaration)
            .map_err(|failure| self.component_failure(failure, declaration, site))?;
        let engine = self
            .host
            .components()
            .engine()
            .expect("preparing made the engine")
            .clone();
        let id = self.host.components().fresh_id();
        let enums = Self::component_enums();
        let interrupted = self.component_interrupt();
        self.host.observe_foreign(
            Kind::ForeignBegin {
                boundary: Boundary::Component,
            },
            site,
        );
        let driven = {
            let mut serve = |index: usize, params: Vec<Val>| {
                self.serve_import(declaration, &imports, id, enums, index, &params, site)
            };
            instantiate(
                &engine,
                &prepared,
                Rc::clone(&imports),
                &mut serve,
                &interrupted,
            )
        };
        self.host.observe_foreign(
            Kind::ForeignEnd {
                boundary: Boundary::Component,
                outcome: driven_outcome(&driven),
            },
            site,
        );
        match driven {
            Driven::Done(live) => {
                self.audit_component(
                    declaration,
                    "instantiate",
                    EventKind::Exercised,
                    Enforcer::ComponentIsolation,
                );
                self.host.components().put(id, live);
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
                self.host.components().resources.owner(target),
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
        let enums = Self::component_enums();
        let mut transfers = std::collections::BTreeSet::new();
        let params = {
            let mut cx = Crossing {
                enums,
                instance,
                resources: &mut self.host.components().resources,
            };
            function
                .params
                .iter()
                .zip(&values)
                .map(|(wit, value)| argument(&mut cx, wit, value, &mut transfers))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|message| self.component_contract(site, &message))?
        };
        let mut live = self.component_live(declaration, instance, site)?;
        for handle in transfers {
            self.host.components().resources.disown(handle);
        }
        self.transferred = true;
        let imports = Rc::clone(&live.imports);
        let interrupted = self.component_interrupt();
        self.host.observe_foreign(
            Kind::ForeignBegin {
                boundary: Boundary::Component,
            },
            site,
        );
        let driven = {
            let mut serve = |index: usize, params: Vec<Val>| {
                self.serve_import(declaration, &imports, instance, enums, index, &params, site)
            };
            live.invoke(slot, params, &mut serve, &interrupted)
        };
        self.host.observe_foreign(
            Kind::ForeignEnd {
                boundary: Boundary::Component,
                outcome: driven_outcome(&driven),
            },
            site,
        );
        let Driven::Done(results) = driven else {
            return Err(self.component_ended(driven, declaration, instance, site));
        };
        self.host.components().put(instance, live);
        self.audit_component(
            declaration,
            &function.name,
            EventKind::Exercised,
            Enforcer::ComponentIsolation,
        );
        let mut cx = Crossing {
            enums,
            instance,
            resources: &mut self.host.components().resources,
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
            self.host.components().forget(target);
            return Ok(Value::unit());
        }
        let Some(instance) = self.host.components().resources.owner(target) else {
            return Ok(Value::unit());
        };
        let resource = self
            .host
            .components()
            .resources
            .lend(target, instance)
            .map_err(|message| self.component_contract(site, &message))?;
        let mut live = self.component_live(declaration, instance, site)?;
        self.host.components().resources.disown(target);
        let imports = Rc::clone(&live.imports);
        let enums = Self::component_enums();
        let interrupted = self.component_interrupt();
        self.host.observe_foreign(
            Kind::ForeignBegin {
                boundary: Boundary::Component,
            },
            site,
        );
        let driven = {
            let mut serve = |index: usize, params: Vec<Val>| {
                self.serve_import(declaration, &imports, instance, enums, index, &params, site)
            };
            live.release(resource, &mut serve, &interrupted)
        };
        self.host.observe_foreign(
            Kind::ForeignEnd {
                boundary: Boundary::Component,
                outcome: driven_outcome(&driven),
            },
            site,
        );
        match driven {
            Driven::Done(()) => {
                self.host.components().put(instance, live);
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
        self.host.components().take(instance).ok_or_else(|| {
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
        let value = self.host.invoke_import(imports[index].clone(), args)?;
        if let Some(failure) = self.host.cancellation_after_import(site) {
            return Err(failure);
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
    fn component_interrupt(&mut self) -> impl Fn() -> bool + use<> {
        let watched = self.host.driver().takes_host_signals();
        move || watched && wizexec::runtime::host::signals::pending()
    }

    fn component_enums() -> Enums {
        Enums {
            option: OPTION,
            result: RESULT,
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
        self.host.components().forget(instance);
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
                    task: self.host.task_key(),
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
                let mut panic = self.host.raise(site, cause.to_string());
                panic.cause = FailureCause::ResourceLimit(cause);
                panic
            }
            Driven::Interrupted => self.host.interrupt(site),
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
        self.host.driver().capability(CapabilityEvent {
            kind,
            effect: "component".to_string(),
            capability: "Component",
            from: None,
            target: Some(declaration.name.clone()),
            operation: format!("{}.{operation}", declaration.name),
            enforcer,
            boundary: Some(wizexec::authority::audit::Boundary::Component),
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
            Failure::Refused(refusal) => self.host.raise(
                site,
                format!(
                    "error[{}]: {}",
                    refusal.code(),
                    refusal.message(declaration)
                ),
            ),
            Failure::Artifact { code, message } => {
                self.host.raise(site, format!("error[{code}]: {message}"))
            }
            Failure::Contract(message) => self.component_contract(site, &message),
            Failure::Trap(fault) => {
                let mut panic = self.host.raise(site, fault.to_string());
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
        self.host
            .raise(site, format!("component contract violated: {message}"))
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

fn operand(fields: &[Value], at: usize) -> Option<i64> {
    match fields.get(at) {
        Some(Value::Int(number)) => Some(*number),
        _ => None,
    }
}

use std::collections::BTreeMap;
use std::sync::Arc;

use wizc::ast;
use wizc::project::ModuleData;
use wizcomp::link::{Driven, GUEST_FUEL};
use wizcomp::world::Slot;
use wizcomp::{Components, Failure, instantiate};
use wizcore::foreign::{Action, ComponentCall, ComponentError};
use wizcore::value::Value;
use wizexec::authority::Launch;
use wizexec::execution::ComponentFault;
use wizir::foreign::declaration::Declaration;
use wizir::language::std_modules;
use wizir::run_world::owner_of;

use super::values::Types;

pub(super) struct Instances {
    declarations: BTreeMap<(u32, u32), (String, Arc<Declaration>)>,
    components: Components,
}

impl Instances {
    pub(super) fn new(modules: &[ModuleData], launch: &Launch) -> Self {
        let mut declarations = BTreeMap::new();
        for (module_id, module) in modules.iter().enumerate() {
            let ast = module.ast();
            for (item_id, item) in ast.items.iter().enumerate() {
                let ast::Item::Foreign(definition) = item else {
                    continue;
                };
                if let Some(declaration) = wizc::foreign::declaration::read(definition, ast) {
                    declarations.insert(
                        ((module_id + std_modules()) as u32, item_id as u32),
                        (owner_of(&module.name).to_owned(), Arc::new(declaration)),
                    );
                }
            }
        }
        let mut components = Components::default();
        if let Some(sources) = launch.components() {
            components.set_sources(sources.clone());
        }
        Self {
            declarations,
            components,
        }
    }

    pub(super) fn run(&mut self, request: ComponentCall<'_>) -> Result<Value, ComponentError> {
        let Some((package, declaration)) = self.declarations.get(&(request.module, request.item))
        else {
            return Err(ComponentError::Invalid(
                "a component call has no declaration",
            ));
        };
        match request.action {
            Action::Instantiate => {
                let prepared = self
                    .components
                    .prepare(package, declaration)
                    .map_err(|failure| component_failure(failure, declaration))?;
                let engine = self
                    .components
                    .engine()
                    .ok_or(ComponentError::Invalid(
                        "preparing made no component engine",
                    ))?
                    .clone();
                let instance = self.components.fresh_id();
                let mut serve = |_: usize, _: Vec<wizcomp::Val>| {
                    unreachable!("a Core component has no callable imports")
                };
                match instantiate(&engine, &prepared, &mut serve, &|| false) {
                    Driven::Done(live) => {
                        self.components.put(instance, live);
                        Ok(Value::Int(instance as i64))
                    }
                    other => Err(Self::ended(other, declaration, instance)),
                }
            }
            Action::Call {
                instance,
                member,
                arguments,
            } => {
                let Some((index, function)) = declaration
                    .functions
                    .iter()
                    .enumerate()
                    .find(|(_, function)| function.member == member)
                else {
                    return Err(ComponentError::Invalid("a component call has no member"));
                };
                if function.params.len() != arguments.len() {
                    return Err(ComponentError::Panic(
                        "component contract violated: a call passes the declared parameters"
                            .to_owned(),
                    ));
                }
                let types = Types {
                    option: request.option,
                    result: request.result,
                };
                let parameters = function
                    .params
                    .iter()
                    .zip(arguments)
                    .map(|(ty, value)| types.lower(ty, value))
                    .collect::<Result<Vec<_>, _>>()?;
                let mut live = self.components.take(instance).ok_or_else(|| {
                    ComponentError::Panic(format!(
                        "component contract violated: instance {instance} of `{}` is closed, or is already running a call",
                        declaration.name
                    ))
                })?;
                let mut serve = |_: usize, _: Vec<wizcomp::Val>| {
                    unreachable!("a Core component has no callable imports")
                };
                match live.invoke(Slot::Function(index), parameters, &mut serve, &|| false) {
                    Driven::Done(results) => {
                        self.components.put(instance, live);
                        types.lift(&function.result, results.into_iter().next())
                    }
                    other => {
                        self.components.forget(instance);
                        Err(Self::ended(other, declaration, instance))
                    }
                }
            }
            Action::Close { instance } => {
                self.components.forget(instance);
                Ok(Value::unit())
            }
        }
    }

    fn ended<T>(driven: Driven<T>, declaration: &Declaration, instance: u64) -> ComponentError {
        match driven {
            Driven::Done(_) => ComponentError::Invalid("a finished component was ended"),
            Driven::Trapped { code, message } => ComponentError::Trap(
                ComponentFault {
                    component: declaration.name.clone(),
                    instance,
                    code,
                    message,
                }
                .to_string(),
            ),
            Driven::Exhausted => ComponentError::Fuel(GUEST_FUEL),
            Driven::Raised(_) => ComponentError::Invalid("a component raised without imports"),
            Driven::Interrupted => ComponentError::Invalid("a simulated component was interrupted"),
        }
    }
}

fn component_failure(failure: Failure, declaration: &Declaration) -> ComponentError {
    match failure {
        Failure::Refused(refusal) => ComponentError::Panic(format!(
            "error[{}]: {}",
            refusal.code(),
            refusal.message(declaration)
        )),
        Failure::Artifact { code, message } => {
            ComponentError::Panic(format!("error[{code}]: {message}"))
        }
        Failure::Contract(message) => {
            ComponentError::Panic(format!("component contract violated: {message}"))
        }
        Failure::Trap(fault) => ComponentError::Trap(fault.to_string()),
        Failure::Raised(_) => ComponentError::Invalid("a component raised without imports"),
    }
}

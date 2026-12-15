use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use wizc::ast;
use wizc::project::ModuleData;
use wizcomp::link::{Driven, GUEST_FUEL, Serve};
use wizcomp::world::Slot;
use wizcomp::{Components, Failure, Live, Val, instantiate};
use wizcore::foreign::{Action, ComponentCall, ComponentError, Target};
use wizcore::value::Value;
use wizexec::authority::Launch;
use wizexec::execution::ComponentFault;
use wizir::foreign::declaration::{Declaration, Function, Wit};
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
                match instantiate(&engine, &prepared, &mut no_import, &|| false) {
                    Driven::Done(live) => {
                        self.components.put(instance, live);
                        Ok(Value::Int(instance as i64))
                    }
                    other => Err(Self::ended(other, declaration, instance)),
                }
            }
            Action::Call {
                target,
                member,
                arguments,
            } => {
                let export = Export::resolve(declaration, &self.components, target, member)?;
                let types = Types {
                    option: request.option,
                    result: request.result,
                };
                let mut transfers = BTreeSet::new();
                let params = export
                    .arguments(types, arguments, &self.components, &mut transfers)
                    .map_err(|error| match error {
                        ComponentError::Panic(message) => ComponentError::Rejected(message),
                        other => other,
                    })?;
                let results = Self::drive(
                    &mut self.components,
                    declaration,
                    export.instance,
                    transfers,
                    |live, serve| live.invoke(export.slot, params, serve, &|| false),
                )?;
                match (&export.function.result, results.into_iter().next()) {
                    (Wit::Own(_), Some(Val::Resource(resource))) => {
                        let id = self.components.resources.insert(export.instance, resource);
                        Ok(Value::Int(id as i64))
                    }
                    (ty, result) => types.lift(ty, result),
                }
            }
            Action::Close(instance) => {
                self.components.forget(instance);
                Ok(Value::unit())
            }
            Action::Release(handle) => {
                let Some(instance) = self.components.resources.owner(handle) else {
                    return Ok(Value::unit());
                };
                let resource = self
                    .components
                    .resources
                    .lend(handle, instance)
                    .map_err(|_| ComponentError::Invalid("an owned resource must be live"))?;
                Self::drive(
                    &mut self.components,
                    declaration,
                    instance,
                    [handle],
                    |live, serve| live.release(resource, serve, &|| false),
                )?;
                Ok(Value::unit())
            }
        }
    }

    fn drive<T>(
        components: &mut Components,
        declaration: &Declaration,
        instance: u64,
        transfers: impl IntoIterator<Item = u64>,
        run: impl FnOnce(&mut Live, &mut Serve<'_>) -> Driven<T>,
    ) -> Result<T, ComponentError> {
        let mut live = components.take(instance).ok_or_else(|| {
            ComponentError::Rejected(format!(
                "component contract violated: instance {instance} of `{}` is closed, or is already running a call",
                declaration.name
            ))
        })?;
        for handle in transfers {
            components.resources.disown(handle);
        }
        match run(&mut live, &mut no_import) {
            Driven::Done(value) => {
                components.put(instance, live);
                Ok(value)
            }
            other => {
                components.forget(instance);
                Err(Self::ended(other, declaration, instance))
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

fn no_import(_: usize, _: Vec<Val>) -> Result<Vec<Val>, Box<wizexec::interp::Panic>> {
    unreachable!("a Core component has no callable imports")
}

struct Export<'declaration> {
    instance: u64,
    slot: Slot,
    function: &'declaration Function,
    receiver: Option<Value>,
}

impl<'declaration> Export<'declaration> {
    fn resolve(
        declaration: &'declaration Declaration,
        components: &Components,
        target: Target,
        member: usize,
    ) -> Result<Self, ComponentError> {
        match target {
            Target::Instance(instance) => {
                let (index, function) = declaration
                    .functions
                    .iter()
                    .enumerate()
                    .find(|(_, function)| function.member == member)
                    .ok_or(ComponentError::Invalid("a component call has no member"))?;
                Ok(Self {
                    instance,
                    slot: Slot::Function(index),
                    function,
                    receiver: None,
                })
            }
            Target::Method { handle, index } => {
                let (at, resource) = declaration
                    .resources
                    .iter()
                    .enumerate()
                    .find(|(_, resource)| resource.member == member)
                    .ok_or(ComponentError::Invalid(
                        "a component method has no resource",
                    ))?;
                let function = resource
                    .methods
                    .get(index)
                    .ok_or(ComponentError::Invalid("a resource has no such method"))?;
                let instance = components.resources.owner(handle).ok_or_else(|| {
                    ComponentError::Rejected("component contract violated: the call's target is closed or its instance is gone".to_owned())
                })?;
                Ok(Self {
                    instance,
                    slot: Slot::Method(at, index),
                    function,
                    receiver: Some(Value::Int(handle as i64)),
                })
            }
        }
    }

    fn arguments(
        &self,
        types: Types,
        arguments: &[Value],
        components: &Components,
        transfers: &mut BTreeSet<u64>,
    ) -> Result<Vec<Val>, ComponentError> {
        if self.function.params.len() != arguments.len() + usize::from(self.receiver.is_some()) {
            return Err(ComponentError::Panic(
                "component contract violated: a call passes the declared parameters".to_owned(),
            ));
        }
        self.function
            .params
            .iter()
            .zip(self.receiver.iter().chain(arguments))
            .map(|(ty, value)| {
                types.argument(ty, value, self.instance, &components.resources, transfers)
            })
            .collect()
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

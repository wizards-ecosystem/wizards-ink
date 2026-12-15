use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use wizc::ast;
use wizc::project::ModuleData;
use wizcomp::link::{Driven, GUEST_FUEL, Serve};
use wizcomp::world::Slot;
use wizcomp::{Components as GuestComponents, Failure, Live, Val, instantiate};
use wizcore::foreign::{Action, ComponentCall, ComponentError, Components, Enter, Target};
use wizcore::value::Value;
use wizexec::authority::Launch;
use wizexec::execution::ComponentFault;
use wizir::foreign::declaration::{Declaration, Function, Wit};
use wizir::language::std_modules;
use wizir::run_world::owner_of;

use super::values::Types;

pub(super) struct Instances {
    declarations: BTreeMap<(u32, u32), (String, Arc<Declaration>)>,
    state: RefCell<State>,
}

struct State {
    components: GuestComponents,
    imports: BTreeMap<u64, Vec<Value>>,
    active: BTreeSet<u64>,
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
        let mut components = GuestComponents::default();
        if let Some(sources) = launch.components() {
            components.set_sources(sources.clone());
        }
        Self {
            declarations,
            state: RefCell::new(State {
                components,
                imports: BTreeMap::new(),
                active: BTreeSet::new(),
            }),
        }
    }

    fn instantiate(
        &self,
        package: &str,
        declaration: &Arc<Declaration>,
        supplied: &[Value],
        enter: &mut Enter<'_>,
        types: Types,
    ) -> Result<Value, ComponentError> {
        let imports = supplied
            .iter()
            .filter_map(|holder| {
                match holder {
                    Value::Datum(wrapper) if wrapper.fields.len() == 1 => wrapper.fields.first(),
                    _ => None,
                }
                .filter(|value| matches!(value, Value::Fn(_) | Value::Closure(_)))
                .cloned()
            })
            .collect::<Vec<_>>();
        if imports.len() != declaration.imports.len() || supplied.len() != imports.len() {
            return Err(ComponentError::Rejected(
                "component contract violated: an import is satisfied by a Wizzy function or closure, one for each declared import".to_owned()
            ));
        }
        let (prepared, engine, instance) = {
            let mut state = self.state.borrow_mut();
            let prepared = state
                .components
                .prepare(package, declaration)
                .map_err(|failure| component_failure(failure, declaration))?;
            let engine = state
                .components
                .engine()
                .ok_or(ComponentError::Invalid(
                    "preparing made no component engine",
                ))?
                .clone();
            let instance = state.components.fresh_id();
            (prepared, engine, instance)
        };
        let mut serve =
            |index, params| serve_import(declaration, &imports, index, params, types, enter);
        match instantiate(&engine, &prepared, &mut serve, &|| false) {
            Driven::Done(live) => {
                let mut state = self.state.borrow_mut();
                state.components.put(instance, live);
                state.imports.insert(instance, imports);
                Ok(Value::Int(instance as i64))
            }
            other => Err(Self::ended(other, declaration, instance)),
        }
    }

    fn drive<T>(
        &self,
        declaration: &Declaration,
        instance: u64,
        transfers: impl IntoIterator<Item = u64>,
        enter: &mut Enter<'_>,
        types: Types,
        run: impl FnOnce(&mut Live, &mut Serve<'_, ComponentError>) -> Driven<T, ComponentError>,
    ) -> Result<T, ComponentError> {
        let (mut live, imports) = {
            let mut state = self.state.borrow_mut();
            let imports = state
                .imports
                .get(&instance)
                .cloned()
                .ok_or(ComponentError::Invalid("a live component has its imports"))?;
            let live = state.components.take(instance).ok_or_else(|| {
                ComponentError::Rejected(format!(
                    "component contract violated: instance {instance} of `{}` is closed, or is already running a call",
                    declaration.name
                ))
            })?;
            for handle in transfers {
                state.components.resources.disown(handle);
            }
            state.active.insert(instance);
            (live, imports)
        };
        let mut serve =
            |index, params| serve_import(declaration, &imports, index, params, types, enter);
        let result = run(&mut live, &mut serve);
        let mut state = self.state.borrow_mut();
        state.active.remove(&instance);
        match result {
            Driven::Done(value) => {
                state.components.put(instance, live);
                Ok(value)
            }
            other => {
                state.components.forget(instance);
                state.imports.remove(&instance);
                Err(Self::ended(other, declaration, instance))
            }
        }
    }

    fn ended<T>(
        driven: Driven<T, ComponentError>,
        declaration: &Declaration,
        instance: u64,
    ) -> ComponentError {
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
            Driven::Raised(error) => error,
            Driven::Interrupted => ComponentError::Invalid("a simulated component was interrupted"),
        }
    }
}

impl Components for Instances {
    fn run(
        &self,
        request: ComponentCall<'_>,
        enter: &mut Enter<'_>,
    ) -> Result<Value, ComponentError> {
        let Some((package, declaration)) = self.declarations.get(&(request.module, request.item))
        else {
            return Err(ComponentError::Invalid(
                "a component call has no declaration",
            ));
        };
        let types = Types {
            option: request.option,
            result: request.result,
        };
        match request.action {
            Action::Instantiate(imports) => {
                self.instantiate(package, declaration, imports, enter, types)
            }
            Action::Call {
                target,
                member,
                arguments,
            } => {
                let (export, params, transfers) = {
                    let state = self.state.borrow();
                    let export = Export::resolve(declaration, &state.components, target, member)?;
                    let mut transfers = BTreeSet::new();
                    let params = export
                        .arguments(types, arguments, &state.components, &mut transfers)
                        .map_err(|error| match error {
                            ComponentError::Panic(message) => ComponentError::Rejected(message),
                            other => other,
                        })?;
                    (export, params, transfers)
                };
                let results = self.drive(
                    declaration,
                    export.instance,
                    transfers,
                    enter,
                    types,
                    |live, serve| live.invoke(export.slot, params, serve, &|| false),
                )?;
                match (&export.function.result, results.into_iter().next()) {
                    (Wit::Own(_), Some(Val::Resource(resource))) => {
                        let id = self
                            .state
                            .borrow_mut()
                            .components
                            .resources
                            .insert(export.instance, resource);
                        Ok(Value::Int(id as i64))
                    }
                    (ty, result) => types.lift(ty, result),
                }
            }
            Action::Close(instance) => {
                let mut state = self.state.borrow_mut();
                if state.active.contains(&instance) {
                    return Err(ComponentError::Rejected(format!(
                        "component contract violated: instance {instance} is already running a call"
                    )));
                }
                state.components.forget(instance);
                state.imports.remove(&instance);
                Ok(Value::unit())
            }
            Action::Release(handle) => {
                let (instance, resource) = {
                    let state = self.state.borrow();
                    let Some(instance) = state.components.resources.owner(handle) else {
                        return Ok(Value::unit());
                    };
                    let resource = state
                        .components
                        .resources
                        .lend(handle, instance)
                        .map_err(|_| ComponentError::Invalid("an owned resource must be live"))?;
                    (instance, resource)
                };
                self.drive(
                    declaration,
                    instance,
                    [handle],
                    enter,
                    types,
                    |live, serve| live.release(resource, serve, &|| false),
                )?;
                Ok(Value::unit())
            }
        }
    }
}

fn serve_import(
    declaration: &Declaration,
    imports: &[Value],
    index: usize,
    params: Vec<Val>,
    types: Types,
    enter: &mut Enter<'_>,
) -> Result<Vec<Val>, ComponentError> {
    let function = declaration
        .imports
        .get(index)
        .ok_or(ComponentError::Invalid(
            "a guest import has its declaration",
        ))?;
    let callable = imports
        .get(index)
        .ok_or(ComponentError::Invalid("a guest import has its callable"))?;
    if function.params.len() != params.len() {
        return Err(ComponentError::Panic(format!(
            "component contract violated: import `{}` takes {} parameters, not {}",
            function.name,
            function.params.len(),
            params.len(),
        )));
    }
    let args = function
        .params
        .iter()
        .zip(params)
        .map(|(ty, value)| types.lift(ty, Some(value)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| import_error(&function.name, error))?;
    let value = enter(callable, args)?;
    if function.result == Wit::Unit {
        return Ok(Vec::new());
    }
    types
        .lower(&function.result, &value)
        .map(|value| vec![value])
        .map_err(|error| import_error(&function.name, error))
}

fn import_error(name: &str, error: ComponentError) -> ComponentError {
    let detail = match error {
        ComponentError::Panic(message) => message
            .strip_prefix("component contract violated: ")
            .unwrap_or(&message)
            .to_owned(),
        ComponentError::Invalid(message) => message.to_owned(),
        other => return other,
    };
    ComponentError::Panic(format!(
        "component contract violated: import `{name}`: {detail}"
    ))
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
        components: &GuestComponents,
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
        components: &GuestComponents,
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

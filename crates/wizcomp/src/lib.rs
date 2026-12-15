//! The component boundary: wasmtime without WASI, instantiated with Wizzy callables and nothing else ([ADR-0196]).

pub mod compiled;
pub mod dispatch;
pub mod link;
pub mod resources;
mod scan;
pub mod values;
pub mod world;

use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

pub use wasmtime::component::Val;
use wasmtime::component::{Instance, ResourceAny};
use wasmtime::{Engine, Store};

use wizexec::authority::Launch;
use wizexec::execution::ComponentFault;
use wizexec::foreign::sources::{Digest32, Sources, hex};
use wizexec::interp::Panic;
use wizexec::interp::value::Value;
use wizir::foreign::declaration::Declaration;

use link::{Driven, Link, Prepared, Serve, drive};
use resources::Resources;
use world::{Refusal, Slot};

/// Why a component call did not return a value.
#[derive(Debug)]
pub enum Failure {
    Refused(Refusal),
    Artifact {
        code: &'static str,
        message: String,
    },
    /// A value or handle the contract does not admit, raised as a panic at the call.
    Contract(String),
    Trap(ComponentFault),
    /// The carrier an import's callable raised, to be re-raised at the call.
    Raised(Box<Panic>),
}

impl Failure {
    pub fn trap(declaration: &Declaration, instance: u64, code: String, message: String) -> Self {
        Self::Trap(ComponentFault {
            component: declaration.name.clone(),
            instance,
            code,
            message,
        })
    }
}

/// An instantiated component, its store, and the callables it was handed.
pub struct Live<Callable = Value> {
    pub prepared: Arc<Prepared>,
    pub imports: Rc<[Callable]>,
    instance: Instance,
    store: Store<Link>,
}

pub struct Components<Callable = Value> {
    sources: Option<Sources>,
    engine: Option<Engine>,
    compiled: BTreeMap<Digest32, Arc<Prepared>>,
    live: BTreeMap<u64, Option<Live<Callable>>>,
    next: u64,
    pub resources: Resources,
}

impl<Callable> Default for Components<Callable> {
    fn default() -> Self {
        Self {
            sources: None,
            engine: None,
            compiled: BTreeMap::new(),
            live: BTreeMap::new(),
            next: 0,
            resources: Resources::default(),
        }
    }
}

pub fn prepare_components(launch: &Launch) -> Result<Components, String> {
    let mut components = Components::default();
    if let Some(sources) = launch.components() {
        for locked in &sources.components {
            let bytes = sources
                .read_component(&locked.path)
                .map_err(|error| format!("cannot read component {}: {error}", locked.artifact))?;
            if wizexec::sha256::sha256(&bytes) != locked.sha256 {
                return Err(format!("component digest mismatch for {}", locked.artifact));
            }
        }
        components.set_sources(sources.clone());
    }
    Ok(components)
}

impl<Callable> std::fmt::Debug for Live<Callable> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Live")
            .field("component", &self.prepared.declaration.name)
            .finish_non_exhaustive()
    }
}

impl<Callable> std::fmt::Debug for Components<Callable> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Components")
            .field("live", &self.live.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl<Callable> Components<Callable> {
    pub fn set_sources(&mut self, sources: Sources) {
        self.sources = Some(sources);
    }

    /// Reads the artifact, checks its digest against the lock and only then compiles it.
    pub fn prepare(
        &mut self,
        package: &str,
        declaration: &Arc<Declaration>,
    ) -> Result<Arc<Prepared>, Failure> {
        let unlocked = |message: String| Failure::Artifact {
            code: "component-unlocked",
            message,
        };
        let sources = self.sources.as_ref().ok_or_else(|| {
            unlocked(format!(
                "component `{}` has no lock: nothing says which `{}` it may run",
                declaration.name, declaration.artifact
            ))
        })?;
        let locked = sources
            .component(package, &declaration.artifact)
            .ok_or_else(|| {
                unlocked(format!(
                    "the lock has no digest for `{}`, the artifact of component `{}`",
                    declaration.artifact, declaration.name
                ))
            })?;
        // The declaration's own spelling may not leave its package; where the package sits is the lock's to say.
        if sources.confined(Path::new(&declaration.artifact)).is_none() {
            return Err(Failure::Artifact {
                code: "component-invalid",
                message: format!(
                    "`{}` is not a path inside the project",
                    declaration.artifact
                ),
            });
        }
        let bytes = sources
            .read_component(&locked.path)
            .map_err(|error| Failure::Artifact {
                code: "component-invalid",
                message: format!(
                    "cannot read `{}`: {}",
                    declaration.artifact,
                    wizexec::io::io_reason(&error)
                ),
            })?;
        let found = wizexec::sha256::sha256(&bytes);
        if found != locked.sha256 {
            return Err(Failure::Artifact {
                code: "component-digest-mismatch",
                message: format!(
                    "`{}` is sha256:{} and the lock says sha256:{}",
                    declaration.artifact,
                    hex(&found),
                    hex(&locked.sha256)
                ),
            });
        }
        if let Some(prepared) = self.compiled.get(&found)
            && *prepared.declaration == **declaration
        {
            return Ok(Arc::clone(prepared));
        }
        if self.engine.is_none() {
            self.engine = Some(link::engine().map_err(|message| Failure::Artifact {
                code: "component-invalid",
                message,
            })?);
        }
        let engine = self.engine.as_ref().expect("the engine was just made");
        let prepared = Arc::new(link::prepare(engine, Arc::clone(declaration), &bytes)?);
        self.compiled.insert(found, Arc::clone(&prepared));
        Ok(prepared)
    }

    pub fn engine(&self) -> Option<&Engine> {
        self.engine.as_ref()
    }

    pub fn fresh_id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    pub fn take(&mut self, id: u64) -> Option<Live<Callable>> {
        self.live.get_mut(&id)?.take()
    }

    pub fn running(&self, id: u64) -> bool {
        matches!(self.live.get(&id), Some(None))
    }

    pub fn put(&mut self, id: u64, live: Live<Callable>) {
        self.live.insert(id, Some(live));
    }

    pub fn forget(&mut self, id: u64) {
        self.live.remove(&id);
        self.resources.forget_instance(id);
    }
}

pub fn instantiate<Callable, E>(
    engine: &Engine,
    prepared: &Arc<Prepared>,
    imports: Rc<[Callable]>,
    serve: &mut Serve<'_, E>,
    interrupted: &dyn Fn() -> bool,
) -> Driven<Live<Callable>, E> {
    let mut store = link::store(engine);
    let linked = Arc::clone(prepared);
    let outcome = drive(&mut store, serve, interrupted, move |store| {
        linked.linker.instantiate(store, &linked.component)
    });
    match outcome {
        Driven::Done(instance) => Driven::Done(Live {
            prepared: Arc::clone(prepared),
            imports,
            instance,
            store,
        }),
        Driven::Trapped { code, message } => Driven::Trapped { code, message },
        Driven::Raised(carrier) => Driven::Raised(carrier),
        Driven::Exhausted => Driven::Exhausted,
        Driven::Interrupted => Driven::Interrupted,
    }
}

impl<Callable> Live<Callable> {
    pub fn invoke<E>(
        &mut self,
        slot: Slot,
        params: Vec<Val>,
        serve: &mut Serve<'_, E>,
        interrupted: &dyn Fn() -> bool,
    ) -> Driven<Vec<Val>, E> {
        let index = self.prepared.resolved.exports[&slot];
        let instance = self.instance;
        drive(&mut self.store, serve, interrupted, move |store| {
            let func = instance
                .get_func(&mut *store, index)
                .ok_or_else(|| wasmtime::Error::msg("the export is gone"))?;
            let mut results = vec![Val::Bool(false); func.ty(&*store).results().len()];
            func.call(&mut *store, &params, &mut results)?;
            Ok(results)
        })
    }

    pub fn release<E>(
        &mut self,
        resource: ResourceAny,
        serve: &mut Serve<'_, E>,
        interrupted: &dyn Fn() -> bool,
    ) -> Driven<(), E> {
        drive(&mut self.store, serve, interrupted, move |store| {
            resource.resource_drop(store)
        })
    }
}

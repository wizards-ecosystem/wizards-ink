//! The component boundary: wasmtime 48 without WASI, instantiated with Wizzy callables and nothing else ([ADR-0196]).

pub mod link;
pub mod resources;
mod scan;
pub mod values;
pub mod world;

use std::collections::BTreeMap;
use std::path::{Component as PathPart, Path, PathBuf};
use std::sync::Arc;

use wasmtime::component::{Instance, ResourceAny, Val};
use wasmtime::{Engine, Store};

use crate::execution::ComponentFault;
use crate::foreign::declaration::Declaration;
use crate::interp::Panic;
use crate::interp::value::Value;

use link::{Driven, Link, Prepared, Serve, drive};
use resources::Resources;
use world::{Refusal, Slot};

pub type Digest32 = [u8; 32];

/// Where artifacts are read from and the digest each must have, which a launcher takes from the lock.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Sources {
    pub root: PathBuf,
    pub digests: BTreeMap<String, Digest32>,
    /// Project-relative places of artifacts the lock holds beyond the project's own files, by artifact name.
    pub locations: BTreeMap<String, String>,
    pub libraries: Vec<LockedLibrary>,
}

/// A native library as the lock holds it for one target: the file to open and the digest it must have.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LockedLibrary {
    pub library: String,
    pub triple: String,
    pub sha256: Digest32,
    pub path: PathBuf,
}

impl Sources {
    pub fn digest_of(bytes: &[u8]) -> Digest32 {
        crate::sha256::sha256(bytes)
    }
}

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
pub struct Live {
    pub prepared: Arc<Prepared>,
    pub imports: Vec<Value>,
    instance: Instance,
    store: Store<Link>,
}

#[derive(Default)]
pub struct Components {
    sources: Option<Sources>,
    engine: Option<Engine>,
    compiled: BTreeMap<Digest32, Arc<Prepared>>,
    live: BTreeMap<u64, Live>,
    next: u64,
    pub resources: Resources,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Live")
            .field("component", &self.prepared.declaration.name)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Components {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Components")
            .field("live", &self.live.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Components {
    pub fn set_sources(&mut self, sources: Sources) {
        self.sources = Some(sources);
    }

    /// Reads the artifact, checks its digest against the lock and only then compiles it.
    pub fn prepare(&mut self, declaration: &Arc<Declaration>) -> Result<Arc<Prepared>, Failure> {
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
        let locked = sources.digests.get(&declaration.artifact).ok_or_else(|| {
            unlocked(format!(
                "the lock has no digest for `{}`, the artifact of component `{}`",
                declaration.artifact, declaration.name
            ))
        })?;
        let relative = sources
            .locations
            .get(&declaration.artifact)
            .unwrap_or(&declaration.artifact);
        let path = confined(&sources.root, relative).ok_or_else(|| Failure::Artifact {
            code: "component-invalid",
            message: format!(
                "`{}` is not a path inside the project",
                declaration.artifact
            ),
        })?;
        let bytes = std::fs::read(&path).map_err(|error| Failure::Artifact {
            code: "component-invalid",
            message: format!("cannot read `{}`: {error}", declaration.artifact),
        })?;
        let found = Sources::digest_of(&bytes);
        if &found != locked {
            return Err(Failure::Artifact {
                code: "component-digest-mismatch",
                message: format!(
                    "`{}` is sha256:{} and the lock says sha256:{}",
                    declaration.artifact,
                    hex(&found),
                    hex(locked)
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

    pub fn take(&mut self, id: u64) -> Option<Live> {
        self.live.remove(&id)
    }

    pub fn put(&mut self, id: u64, live: Live) {
        self.live.insert(id, live);
    }

    pub fn forget(&mut self, id: u64) {
        self.live.remove(&id);
        self.resources.forget_instance(id);
    }
}

pub fn instantiate(
    engine: &Engine,
    prepared: &Arc<Prepared>,
    serve: &mut Serve<'_>,
) -> Driven<Live> {
    let mut store = Store::new(engine, Link::default());
    let linked = Arc::clone(prepared);
    let outcome = drive(&mut store, serve, move |store| {
        linked.linker.instantiate(store, &linked.component)
    });
    match outcome {
        Driven::Done(instance) => Driven::Done(Live {
            prepared: Arc::clone(prepared),
            imports: Vec::new(),
            instance,
            store,
        }),
        Driven::Trapped { code, message } => Driven::Trapped { code, message },
        Driven::Raised(carrier) => Driven::Raised(carrier),
    }
}

impl Live {
    pub fn invoke(
        &mut self,
        slot: Slot,
        params: Vec<Val>,
        serve: &mut Serve<'_>,
    ) -> Driven<Vec<Val>> {
        let index = self.prepared.resolved.exports[&slot];
        let instance = self.instance;
        drive(&mut self.store, serve, move |store| {
            let func = instance
                .get_func(&mut *store, index)
                .ok_or_else(|| wasmtime::Error::msg("the export is gone"))?;
            let mut results = vec![Val::Bool(false); func.ty(&*store).results().len()];
            func.call(&mut *store, &params, &mut results)?;
            Ok(results)
        })
    }

    pub fn release(&mut self, resource: ResourceAny, serve: &mut Serve<'_>) -> Driven<()> {
        drive(&mut self.store, serve, move |store| {
            resource.resource_drop(store)
        })
    }
}

fn confined(root: &Path, artifact: &str) -> Option<PathBuf> {
    let relative = Path::new(artifact);
    relative
        .components()
        .all(|part| matches!(part, PathPart::Normal(_)))
        .then(|| root.join(relative))
}

pub(crate) fn hex(digest: &Digest32) -> String {
    use std::fmt::Write as _;
    digest.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

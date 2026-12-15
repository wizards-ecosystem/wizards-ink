use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

use wasmtime::component::{Component, Linker, Val};
use wasmtime::{Engine, Store, StoreLimits, StoreLimitsBuilder};

use wizexec::interp::Panic;

use wizir::foreign::declaration::Declaration;

use super::world::{Resolved, kebab};

pub(crate) const GUEST_STACK: usize = 8 << 20;
/// The most one linear memory of an instance may hold; growing past it traps.
pub const GUEST_MEMORY: usize = 1 << 30;
const GUEST_MEMORIES: usize = 4;
const GUEST_TABLES: usize = 16;
const GUEST_TABLE_ELEMENTS: usize = 1 << 20;
const GUEST_INSTANCES: usize = 64;
/// The fuel one call into a guest may burn, about one unit per Wasm operator; running out ends the call as a resource limit.
pub const GUEST_FUEL: u64 = 1 << 30;
/// How often a waiting host looks for an interrupt that ends a running guest call.
const INTERRUPT_POLL: Duration = Duration::from_millis(10);

/// What a store carries: the way an import reaches the program that called into the guest, and the guest's limits.
pub struct Link {
    bridge: Option<Bridge>,
    limits: StoreLimits,
}

impl Link {
    fn new() -> Self {
        Self {
            bridge: None,
            limits: StoreLimitsBuilder::new()
                .memory_size(GUEST_MEMORY)
                .memories(GUEST_MEMORIES)
                .tables(GUEST_TABLES)
                .table_elements(GUEST_TABLE_ELEMENTS)
                .instances(GUEST_INSTANCES)
                .trap_on_grow_failure(true)
                .build(),
        }
    }
}

impl std::fmt::Debug for Link {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Link").finish_non_exhaustive()
    }
}

/// A store for one instance, held to the guest limits.
pub fn store(engine: &Engine) -> Store<Link> {
    let mut store = Store::new(engine, Link::new());
    store.limiter(|link| &mut link.limits);
    store
}

#[derive(Debug)]
struct Bridge {
    requests: Sender<Message>,
    replies: Receiver<Reply>,
}

enum Message {
    Import(usize, Vec<Val>),
    Done,
}

enum Reply {
    Values(Vec<Val>),
    Abort,
}

/// The import a program-side callable failed, which the guest sees as the end of its call.
#[derive(Debug)]
struct Aborted;

impl std::fmt::Display for Aborted {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an import failed in the program")
    }
}

impl std::error::Error for Aborted {}

pub struct Prepared {
    pub declaration: std::sync::Arc<Declaration>,
    pub component: Component,
    pub linker: Linker<Link>,
    pub resolved: Resolved,
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Prepared")
            .field("component", &self.declaration.name)
            .finish_non_exhaustive()
    }
}

/// Fuel makes every guest call's budget deterministic, and epoch interruption lets the host end a call from outside.
pub fn engine() -> Result<Engine, String> {
    let mut config = wasmtime::Config::new();
    config.consume_fuel(true).epoch_interruption(true);
    Engine::new(&config).map_err(|error| error.to_string())
}

pub fn prepare(
    engine: &Engine,
    declaration: std::sync::Arc<Declaration>,
    bytes: &[u8],
) -> Result<Prepared, super::Failure> {
    super::scan::refuse_async(bytes).map_err(super::Failure::Refused)?;
    let component = Component::new(engine, bytes).map_err(|error| super::Failure::Artifact {
        code: "component-invalid",
        message: format!(
            "the artifact of component `{}` is not a valid component: {error}",
            declaration.name
        ),
    })?;
    let resolved =
        super::world::resolve(&declaration, &component, engine).map_err(super::Failure::Refused)?;
    let mut linker = Linker::<Link>::new(engine);
    for (index, import) in declaration.imports.iter().enumerate() {
        linker
            .root()
            .func_new(&kebab(&import.name), move |mut cx, _ty, params, results| {
                let bridge = cx
                    .data_mut()
                    .bridge
                    .as_ref()
                    .ok_or_else(|| wasmtime::Error::msg("an import ran outside a call"))?;
                bridge
                    .requests
                    .send(Message::Import(index, params.to_vec()))
                    .map_err(|_| wasmtime::Error::new(Aborted))?;
                match bridge.replies.recv() {
                    Ok(Reply::Values(values)) => {
                        for (slot, value) in results.iter_mut().zip(values) {
                            *slot = value;
                        }
                        Ok(())
                    }
                    Ok(Reply::Abort) | Err(_) => Err(wasmtime::Error::new(Aborted)),
                }
            })
            .map_err(|error| super::Failure::Artifact {
                code: "component-invalid",
                message: error.to_string(),
            })?;
    }
    Ok(Prepared {
        declaration,
        component,
        linker,
        resolved,
    })
}

pub type Serve<'serve, E = Box<Panic>> = dyn FnMut(usize, Vec<Val>) -> Result<Vec<Val>, E> + 'serve;

#[derive(Debug)]
pub enum Driven<R, E = Box<Panic>> {
    Done(R),
    Trapped {
        code: String,
        message: String,
    },
    Raised(E),
    /// The call burned its [`GUEST_FUEL`].
    Exhausted,
    /// `interrupted` held while the call ran, and the host ended it.
    Interrupted,
}

/// Runs `work` on the guest's own thread while this one answers its imports, so the callable behind an import runs on the program's machine and the guest runs on a stack of its own.
/// The call gets a fresh [`GUEST_FUEL`], and ends at its next epoch check once `interrupted` holds.
pub fn drive<R: Send, E>(
    store: &mut Store<Link>,
    serve: &mut Serve<'_, E>,
    interrupted: &dyn Fn() -> bool,
    work: impl FnOnce(&mut Store<Link>) -> wasmtime::Result<R> + Send,
) -> Driven<R, E> {
    if let Err(error) = store.set_fuel(GUEST_FUEL) {
        return Driven::Trapped {
            code: "host-error".to_string(),
            message: error.to_string(),
        };
    }
    store.set_epoch_deadline(1);
    let engine = store.engine().clone();
    let (requests, incoming) = channel();
    let (answer, replies) = channel();
    store.data_mut().bridge = Some(Bridge {
        requests: requests.clone(),
        replies,
    });
    let mut raised = None;
    let mut lost = None;
    let finished = thread::scope(|scope| {
        let guest = thread::Builder::new()
            .stack_size(GUEST_STACK)
            .spawn_scoped(scope, || {
                let result = catch_unwind(AssertUnwindSafe(|| work(&mut *store)));
                let _ = requests.send(Message::Done);
                result
            })
            .map_err(|error| error.to_string())?;
        loop {
            if interrupted() {
                engine.increment_epoch();
            }
            let (index, params) = match incoming.recv_timeout(INTERRUPT_POLL) {
                Ok(Message::Import(index, params)) => (index, params),
                Ok(Message::Done) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => continue,
            };
            // A host panic is carried past the join, or the guest would wait on its reply for ever.
            let reply = match catch_unwind(AssertUnwindSafe(|| serve(index, params))) {
                Ok(Ok(values)) => Reply::Values(values),
                Ok(Err(carrier)) => {
                    raised = Some(carrier);
                    Reply::Abort
                }
                Err(payload) => {
                    lost = Some(payload);
                    Reply::Abort
                }
            };
            if answer.send(reply).is_err() {
                break;
            }
        }
        guest
            .join()
            .map_err(|_| "the guest thread was lost".to_string())
    });
    store.data_mut().bridge = None;
    if let Some(payload) = lost {
        resume_unwind(payload);
    }
    if let Some(carrier) = raised {
        return Driven::Raised(carrier);
    }
    match finished {
        Ok(Ok(Ok(value))) => Driven::Done(value),
        Ok(Ok(Err(error))) => match error.downcast_ref::<wasmtime::Trap>() {
            Some(wasmtime::Trap::OutOfFuel) => Driven::Exhausted,
            Some(wasmtime::Trap::Interrupt) => Driven::Interrupted,
            trap => Driven::Trapped {
                code: trap.map_or_else(|| "host-error".to_string(), |trap| trap_code(*trap)),
                message: error.to_string(),
            },
        },
        Ok(Err(_)) => Driven::Trapped {
            code: "host-error".to_string(),
            message: "the component runtime failed".to_string(),
        },
        Err(message) => Driven::Trapped {
            code: "host-error".to_string(),
            message,
        },
    }
}

fn trap_code(trap: wasmtime::Trap) -> String {
    format!("{trap:?}")
        .chars()
        .enumerate()
        .fold(String::new(), |mut text, (index, character)| {
            if character.is_ascii_uppercase() {
                if index > 0 {
                    text.push('-');
                }
                text.push(character.to_ascii_lowercase());
            } else {
                text.push(character);
            }
            text
        })
}

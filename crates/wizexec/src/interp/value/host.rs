use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use crate::authority::RootGrant;
use crate::execution::{GuestMemory, MemoryLimit, TaskKey};
use wizir::ids::StructId;
use wizir::prelude;

use super::{Heap, HeapPayload, Value};

/// A driver directory handle, handed back to the driver when its last reference drops.
pub(in crate::interp) struct Lease {
    handle: u64,
    released: Rc<RefCell<Vec<u64>>>,
}

impl Lease {
    pub(in crate::interp) fn open(handle: u64, released: Rc<RefCell<Vec<u64>>>) -> Heap<Self> {
        Heap::new(Self { handle, released })
    }

    pub(in crate::interp) fn handle(&self) -> u64 {
        self.handle
    }
}

impl HeapPayload for Lease {
    fn drain_into(&mut self, _work: &mut Vec<Value>) {
        self.released.borrow_mut().push(self.handle);
    }
}

impl fmt::Debug for Lease {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "#{}", self.handle)
    }
}

#[derive(Clone)]
pub(in crate::interp) struct NetHost {
    pub name: String,
    pub private_ports: Vec<Option<u16>>,
    pub rights: i64,
    pub chain: Vec<i64>,
    pub connect: Vec<i64>,
    pub listen: Vec<i64>,
}

impl NetHost {
    fn storage_bytes(&self) -> usize {
        self.name
            .capacity()
            .saturating_add(
                self.chain
                    .capacity()
                    .saturating_mul(std::mem::size_of::<i64>()),
            )
            .saturating_add(
                self.connect
                    .capacity()
                    .saturating_mul(std::mem::size_of::<i64>()),
            )
            .saturating_add(
                self.listen
                    .capacity()
                    .saturating_mul(std::mem::size_of::<i64>()),
            )
            .saturating_add(
                self.private_ports
                    .capacity()
                    .saturating_mul(std::mem::size_of::<Option<u16>>()),
            )
    }
}

pub(in crate::interp) enum HostValue {
    Root(RootGrant),
    Dir {
        lease: Heap<Lease>,
        rights: i64,
        chain: Vec<i64>,
    },
    File {
        handle: u64,
        rights: i64,
        chain: Vec<i64>,
    },
    Vars(Option<Vec<String>>),
    Clock,
    Random,
    Console,
    Secrets,
    Delegated(Value),
    Revoker(i64),
    Runner {
        exes: Option<Vec<String>>,
        id: i64,
    },
    Child {
        handle: u64,
        pipes: [Cell<Option<u64>>; 3],
    },
    Pipe(u64),
    Net(NetHost),
    Listener {
        handle: u64,
        port: u16,
        chain: Vec<i64>,
    },
    Socket {
        handle: u64,
        chain: Vec<i64>,
    },
}

pub struct Handle(Option<HostValue>);

impl Handle {
    fn held(&self) -> &HostValue {
        self.0.as_ref().expect("a live host value")
    }

    pub(super) fn admit(
        handle: &Heap<Self>,
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<(), MemoryLimit> {
        if let HostValue::Dir { lease, .. } = handle.held() {
            lease.admit(memory, task, |_| 0)?;
        }
        handle.admit(memory, task, Self::storage_bytes)
    }

    fn storage_bytes(&self) -> usize {
        match self.held() {
            HostValue::Root(root) => root.storage_bytes(),
            HostValue::Dir { chain, .. }
            | HostValue::File { chain, .. }
            | HostValue::Listener { chain, .. }
            | HostValue::Socket { chain, .. } => {
                chain.capacity().saturating_mul(std::mem::size_of::<i64>())
            }
            HostValue::Vars(Some(names))
            | HostValue::Runner {
                exes: Some(names), ..
            } => string_storage(names, names.capacity()),
            HostValue::Net(host) => host.storage_bytes(),
            HostValue::Vars(None)
            | HostValue::Runner { exes: None, .. }
            | HostValue::Clock
            | HostValue::Random
            | HostValue::Console
            | HostValue::Secrets
            | HostValue::Revoker(_)
            | HostValue::Delegated(_)
            | HostValue::Child { .. }
            | HostValue::Pipe(_) => 0,
        }
    }

    pub fn id(&self) -> StructId {
        match self.held() {
            HostValue::Root(_) => prelude::CAPS,
            HostValue::Dir { .. } => prelude::DIR,
            HostValue::File { .. } => prelude::FILE,
            HostValue::Vars(_) => prelude::VARS,
            HostValue::Clock => prelude::CLOCK,
            HostValue::Random => prelude::SOURCE,
            HostValue::Console => prelude::CONSOLE,
            HostValue::Secrets => prelude::SECRETS_SOURCE,
            HostValue::Delegated(_) => prelude::DELEGATED,
            HostValue::Revoker(_) => prelude::REVOKER,
            HostValue::Runner { .. } => prelude::RUNNER,
            HostValue::Child { .. } => prelude::CHILD,
            HostValue::Pipe(_) => prelude::PIPE,
            HostValue::Net(_) => prelude::HOST,
            HostValue::Listener { .. } => prelude::LISTENER,
            HostValue::Socket { .. } => prelude::SOCKET,
        }
    }

    pub fn delegated(&self) -> Option<&Value> {
        match self.held() {
            HostValue::Delegated(value) => Some(value),
            _ => None,
        }
    }
}

fn string_storage(values: &[String], capacity: usize) -> usize {
    values.iter().fold(
        capacity.saturating_mul(std::mem::size_of::<String>()),
        |bytes, value| bytes.saturating_add(value.capacity()),
    )
}

impl fmt::Debug for Handle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Host").field(&self.id()).finish()
    }
}

impl HeapPayload for Handle {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        if let Some(HostValue::Delegated(value)) = self.0.take() {
            work.push(value);
        }
    }
}

impl Value {
    pub(in crate::interp) fn hold(value: HostValue) -> Self {
        Self::Host(Heap::new(Handle(Some(value))))
    }

    pub(in crate::interp) fn held(&self) -> &HostValue {
        let Self::Host(handle) = self else {
            unreachable!("a checked host value")
        };
        handle.held()
    }
}

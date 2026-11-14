use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::mem;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use super::shapes::{Arg, Class, Lane, Ret, Returns, Value, table};
use crate::foreign::contract::MAX_ARGUMENTS;

type Run = dyn FnMut(&[Arg]) -> Result<Value, ()>;

struct Context {
    token: usize,
    run: NonNull<Run>,
    abort: Value,
    faulted: bool,
    busy: bool,
}

enum Claim {
    Abort(Value),
    Run(NonNull<Run>),
    Misused,
}

// What each call's callback is owed on any thread and after the call: its abort value, and whether a thunk was used where it may not be.
struct Record {
    owner: u64,
    abort: Value,
    misused: bool,
}

struct Records {
    by_token: BTreeMap<usize, Record>,
    retired: VecDeque<usize>,
}

const RETIRED: usize = 4096;

static RECORDS: Mutex<Records> = Mutex::new(Records {
    by_token: BTreeMap::new(),
    retired: VecDeque::new(),
});
static NEXT_TOKEN: AtomicUsize = AtomicUsize::new(1);
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static CONTEXTS: RefCell<Vec<Context>> = const { RefCell::new(Vec::new()) };
}

fn records() -> std::sync::MutexGuard<'static, Records> {
    RECORDS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A fresh identity for one launch, which `take_misuse` asks about.
pub fn new_owner() -> u64 {
    NEXT_OWNER.fetch_add(1, Ordering::Relaxed)
}

/// Whether a callback of `owner` was used re-entrantly, from another thread, or after its call returned; asking clears it.
pub fn take_misuse(owner: u64) -> bool {
    let mut any = false;
    for record in records().by_token.values_mut() {
        if record.owner == owner {
            any |= mem::take(&mut record.misused);
        }
    }
    any
}

struct Registration(usize);

impl Drop for Registration {
    fn drop(&mut self) {
        CONTEXTS.with_borrow_mut(|contexts| contexts.retain(|context| context.token != self.0));
        let mut records = records();
        records.retired.push_back(self.0);
        if records.retired.len() > RETIRED
            && let Some(oldest) = records.retired.pop_front()
        {
            records.by_token.remove(&oldest);
        }
    }
}

pub fn with_context<R>(
    owner: u64,
    run: &mut dyn FnMut(&[Arg]) -> Result<Value, ()>,
    abort: Value,
    outer: impl FnOnce(usize) -> R,
) -> R {
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the registration removes the context before this function returns or unwinds, so the erased borrow never outlives `run`.
    let run = unsafe {
        mem::transmute::<NonNull<dyn FnMut(&[Arg]) -> Result<Value, ()> + '_>, NonNull<Run>>(
            NonNull::from(run),
        )
    };
    records().by_token.insert(
        token,
        Record {
            owner,
            abort,
            misused: false,
        },
    );
    CONTEXTS.with_borrow_mut(|contexts| {
        contexts.push(Context {
            token,
            run,
            abort,
            faulted: false,
            busy: false,
        });
    });
    let _registration = Registration(token);
    outer(token)
}

fn claim(token: usize) -> Claim {
    CONTEXTS.with_borrow_mut(|contexts| {
        let Some(context) = contexts.iter_mut().find(|context| context.token == token) else {
            return Claim::Misused;
        };
        if context.faulted {
            return Claim::Abort(context.abort);
        }
        if context.busy {
            context.faulted = true;
            return Claim::Misused;
        }
        context.busy = true;
        Claim::Run(context.run)
    })
}

fn misuse(token: usize) -> Value {
    records()
        .by_token
        .get_mut(&token)
        .map_or(Value::Void, |record| {
            record.misused = true;
            record.abort
        })
}

fn settle(token: usize, outcome: Result<Value, ()>) -> Value {
    CONTEXTS.with_borrow_mut(|contexts| {
        let context = contexts
            .iter_mut()
            .find(|context| context.token == token)
            .expect("a running context stays registered");
        context.busy = false;
        outcome.unwrap_or_else(|()| {
            context.faulted = true;
            context.abort
        })
    })
}

fn enter(token: usize, args: &[Arg]) -> Value {
    match claim(token) {
        Claim::Misused => misuse(token),
        Claim::Abort(abort) => abort,
        Claim::Run(mut run) => {
            // SAFETY: the context is live on this thread's registry until `with_context` returns, and `busy` keeps this the only borrow.
            let outcome = unsafe { run.as_mut() }(args);
            settle(token, outcome)
        }
    }
}

macro_rules! entry {
    ($r:ty, [$({$t:ident $k:tt $p:ident})*]) => {{
        extern "C" fn thunk(context: usize, $($p: $t),*) -> $r {
            <$r as Ret>::from_value(enter(context, &[$(<$t as Lane>::arg($p)),*]))
        }
        Some(thunk as *const () as usize)
    }};
}

pub fn thunk(params: &[Class], returns: Returns) -> Option<usize> {
    if params.len() >= MAX_ARGUMENTS {
        return None;
    }
    let at = |position: usize| params.get(position).copied();
    table!(entry, None, returns, at, [(0 p0) (1 p1) (2 p2) (3 p3) (4 p4) (5 p5) (6 p6)])
}

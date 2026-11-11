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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::ptr;

    use super::*;

    fn pointer(address: usize) -> *const () {
        ptr::with_exposed_provenance(address)
    }

    fn mixed(address: usize) -> extern "C" fn(usize, u64, f32, f64) -> u64 {
        // SAFETY: the address is a thunk for (I, F32, F64) -> I.
        unsafe { mem::transmute(pointer(address)) }
    }

    fn count(address: usize) -> extern "C" fn(usize, u64) -> u64 {
        // SAFETY: the address is a thunk for (I) -> I.
        unsafe { mem::transmute(pointer(address)) }
    }

    #[test]
    fn a_thunk_hands_the_callback_its_own_params_and_returns_its_value() {
        let mut seen = Vec::new();
        let mut run = |args: &[Arg]| {
            seen.push(args.to_vec());
            Ok(Value::I(77))
        };
        let thunk = thunk(&[Class::I, Class::F32, Class::F64], Returns::I).unwrap();
        let value = with_context(new_owner(), &mut run, Value::I(0), |token| {
            mixed(thunk)(token, 3, 1.5, 2.5)
        });
        assert_eq!(value, 77);
        assert_eq!(seen, [vec![Arg::I(3), Arg::F32(1.5), Arg::F64(2.5)]]);
    }

    #[test]
    fn every_return_class_and_a_wide_param_list_cross() {
        let mut run = |args: &[Arg]| {
            Ok(Value::F64(
                args.iter()
                    .map(|arg| if let Arg::I(v) = arg { *v as f64 } else { 0.0 })
                    .sum(),
            ))
        };
        let wide = thunk(
            &[
                Class::F64,
                Class::I,
                Class::I,
                Class::I,
                Class::I,
                Class::I,
                Class::F32,
            ],
            Returns::F64,
        )
        .unwrap();
        // SAFETY: the address is a thunk for (F64, I x5, F32) -> F64.
        let wide: extern "C" fn(usize, f64, u64, u64, u64, u64, u64, f32) -> f64 =
            unsafe { mem::transmute(pointer(wide)) };
        let value = with_context(new_owner(), &mut run, Value::F64(-1.0), |token| {
            wide(token, 9.0, 1, 2, 3, 4, 5, 9.0)
        });
        assert_eq!(value.to_bits(), 15.0_f64.to_bits());

        let mut run = |_: &[Arg]| Ok(Value::F32(0.25));
        let single = thunk(&[], Returns::F32).unwrap();
        // SAFETY: the address is a thunk for () -> F32.
        let single: extern "C" fn(usize) -> f32 = unsafe { mem::transmute(pointer(single)) };
        let value = with_context(new_owner(), &mut run, Value::F32(0.0), |token| {
            single(token)
        });
        assert_eq!(value.to_bits(), 0.25_f32.to_bits());

        let mut calls = 0;
        let mut run = |_: &[Arg]| {
            calls += 1;
            Ok(Value::Void)
        };
        let void = thunk(&[Class::F32], Returns::Void).unwrap();
        // SAFETY: the address is a thunk for (F32) -> ().
        let void: extern "C" fn(usize, f32) = unsafe { mem::transmute(pointer(void)) };
        with_context(new_owner(), &mut run, Value::Void, |token| {
            void(token, 1.0);
        });
        assert_eq!(calls, 1);
    }

    #[test]
    fn a_fault_aborts_the_rest_of_the_outer_call_without_running_the_callback() {
        let mut calls = 0;
        let mut run = |_: &[Arg]| {
            calls += 1;
            Err(())
        };
        let thunk = thunk(&[Class::I], Returns::I).unwrap();
        let values = with_context(new_owner(), &mut run, Value::I(99), |token| {
            [count(thunk)(token, 1), count(thunk)(token, 2)]
        });
        assert_eq!((values, calls), ([99, 99], 1));
    }

    #[test]
    fn a_thunk_used_after_its_call_or_on_another_thread_aborts_and_is_misuse_of_its_owner() {
        let owner = new_owner();
        let other = new_owner();
        let thunk = thunk(&[Class::I], Returns::I).unwrap();
        let mut run = |_: &[Arg]| Ok(Value::I(5));
        let token = with_context(owner, &mut run, Value::I(9), |token| {
            let elsewhere = std::thread::spawn(move || count(thunk)(token, 1))
                .join()
                .unwrap();
            assert_eq!(
                elsewhere, 9,
                "a live callback on another thread gets the abort value"
            );
            token
        });
        assert!(take_misuse(owner));
        assert!(!take_misuse(owner), "asking clears it");
        assert_eq!(
            count(thunk)(token, 1),
            9,
            "a retired callback still gets the abort value"
        );
        assert!(!take_misuse(other), "another launch is not told");
        assert!(take_misuse(owner));
        assert_eq!(
            count(thunk)(usize::MAX, 1),
            0,
            "a token no call made has no abort value"
        );
    }

    #[test]
    fn a_callback_may_make_a_nested_call_but_re_entering_itself_is_misuse() {
        let owner = new_owner();
        let thunk = thunk(&[Class::I], Returns::I).unwrap();
        let mut inner = |args: &[Arg]| match args {
            [Arg::I(value)] => Ok(Value::I(value * 2)),
            _ => Err(()),
        };
        let outer_token = Cell::new(0);
        let mut outer = |args: &[Arg]| {
            let [Arg::I(value)] = args else {
                return Err(());
            };
            let doubled = with_context(owner, &mut inner, Value::I(0), |token| {
                count(thunk)(token, *value)
            });
            let reentered = count(thunk)(outer_token.get(), 1);
            Ok(Value::I(doubled + reentered * 1000))
        };
        let value = with_context(owner, &mut outer, Value::I(500), |token| {
            outer_token.set(token);
            count(thunk)(token, 21)
        });
        assert_eq!(value, 500_042);
        assert!(take_misuse(owner));
    }

    #[test]
    fn shapes_outside_the_table_have_no_thunk() {
        assert!(thunk(&[Class::I; 8], Returns::I).is_none());
        assert!(thunk(&[Class::F32, Class::F32, Class::F64], Returns::Void).is_none());
        assert!(thunk(&[Class::I; 7], Returns::F32).is_some());
    }
}

use std::cell::RefCell;
use std::mem;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::shapes::{Arg, Class, Lane, MAX_ARGUMENTS, Ret, Returns, Value, table};

type Run = dyn FnMut(&[Arg]) -> Result<Value, ()>;

struct Context {
    token: usize,
    run: NonNull<Run>,
    returns: Returns,
    abort: Value,
    faulted: bool,
    busy: bool,
}

enum Claim {
    Stale,
    Abort(Value),
    Run(NonNull<Run>),
}

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static CONTEXTS: RefCell<Vec<Context>> = const { RefCell::new(Vec::new()) };
}

static NEXT_TOKEN: AtomicUsize = AtomicUsize::new(1);
// A thunk handed a token with no live context on its thread returns zero and sets this process-wide flag.
static RETAINED_USE: AtomicBool = AtomicBool::new(false);

struct Registration(usize);

impl Drop for Registration {
    fn drop(&mut self) {
        CONTEXTS.with_borrow_mut(|contexts| contexts.retain(|context| context.token != self.0));
    }
}

pub fn take_retained_use() -> bool {
    RETAINED_USE.swap(false, Ordering::Relaxed)
}

pub fn with_context<R>(
    run: &mut dyn FnMut(&[Arg]) -> Result<Value, ()>,
    returns: Returns,
    abort: Value,
    outer: impl FnOnce(usize) -> R,
) -> (R, bool) {
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the registration removes the context before this function returns or unwinds, so the erased borrow never outlives `run`.
    let run = unsafe {
        mem::transmute::<NonNull<dyn FnMut(&[Arg]) -> Result<Value, ()> + '_>, NonNull<Run>>(
            NonNull::from(run),
        )
    };
    CONTEXTS.with_borrow_mut(|contexts| {
        contexts.push(Context {
            token,
            run,
            returns,
            abort,
            faulted: false,
            busy: false,
        });
    });
    let _registration = Registration(token);
    let result = outer(token);
    let faulted = CONTEXTS.with_borrow(|contexts| {
        contexts
            .iter()
            .any(|context| context.token == token && context.faulted)
    });
    (result, faulted)
}

fn claim(token: usize, returns: Returns) -> Claim {
    CONTEXTS.with_borrow_mut(|contexts| {
        let Some(context) = contexts.iter_mut().find(|context| context.token == token) else {
            RETAINED_USE.store(true, Ordering::Relaxed);
            return Claim::Stale;
        };
        if context.faulted || context.busy || context.returns != returns {
            context.faulted = true;
            return Claim::Abort(context.abort);
        }
        context.busy = true;
        Claim::Run(context.run)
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

fn enter(token: usize, args: &[Arg], returns: Returns) -> Value {
    match claim(token, returns) {
        Claim::Stale => Value::Void,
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
            <$r as Ret>::from_value(enter(context, &[$(<$t as Lane>::arg($p)),*], <$r as Ret>::CLASS))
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
        let (value, faulted) = with_context(&mut run, Returns::I, Value::I(0), |token| {
            mixed(thunk)(token, 3, 1.5, 2.5)
        });
        assert_eq!((value, faulted), (77, false));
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
        let (value, _) = with_context(&mut run, Returns::F64, Value::F64(-1.0), |token| {
            wide(token, 9.0, 1, 2, 3, 4, 5, 9.0)
        });
        assert_eq!(value.to_bits(), 15.0_f64.to_bits());

        let mut run = |_: &[Arg]| Ok(Value::F32(0.25));
        let single = thunk(&[], Returns::F32).unwrap();
        // SAFETY: the address is a thunk for () -> F32.
        let single: extern "C" fn(usize) -> f32 = unsafe { mem::transmute(pointer(single)) };
        assert_eq!(
            with_context(&mut run, Returns::F32, Value::F32(0.0), |token| single(
                token
            ))
            .0
            .to_bits(),
            0.25_f32.to_bits()
        );

        let mut calls = 0;
        let mut run = |_: &[Arg]| {
            calls += 1;
            Ok(Value::Void)
        };
        let void = thunk(&[Class::F32], Returns::Void).unwrap();
        // SAFETY: the address is a thunk for (F32) -> ().
        let void: extern "C" fn(usize, f32) = unsafe { mem::transmute(pointer(void)) };
        with_context(&mut run, Returns::Void, Value::Void, |token| {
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
        let (values, faulted) = with_context(&mut run, Returns::I, Value::I(99), |token| {
            [count(thunk)(token, 1), count(thunk)(token, 2)]
        });
        assert_eq!((values, faulted, calls), ([99, 99], true, 1));
    }

    #[test]
    fn a_retained_token_is_inert_and_observable() {
        let mut calls = 0;
        let mut run = |_: &[Arg]| {
            calls += 1;
            Ok(Value::I(5))
        };
        let thunk = thunk(&[Class::I], Returns::I).unwrap();
        let (token, _) = with_context(&mut run, Returns::I, Value::I(9), |token| token);
        assert_eq!(count(thunk)(token, 1), 0);
        assert_eq!(count(thunk)(0, 1), 0);
        assert!(take_retained_use());
        let other_thread = std::thread::spawn(move || count(thunk)(token, 1))
            .join()
            .unwrap();
        assert_eq!(other_thread, 0);
        assert_eq!(calls, 0);
    }

    #[test]
    fn a_callback_may_make_a_nested_call_but_not_reenter_itself() {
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
            let (doubled, faulted) = with_context(&mut inner, Returns::I, Value::I(0), |token| {
                count(thunk)(token, *value)
            });
            let reentered = count(thunk)(outer_token.get(), 1);
            Ok(Value::I(doubled + u64::from(faulted) + reentered * 1000))
        };
        let (value, faulted) = with_context(&mut outer, Returns::I, Value::I(500), |token| {
            outer_token.set(token);
            count(thunk)(token, 21)
        });
        assert_eq!((value, faulted), (500_042, true));
    }

    #[test]
    fn a_thunk_of_another_return_class_than_its_context_aborts() {
        let mut calls = 0;
        let mut run = |_: &[Arg]| {
            calls += 1;
            Ok(Value::F64(1.0))
        };
        let thunk = thunk(&[], Returns::F64).unwrap();
        // SAFETY: the address is a thunk for () -> F64.
        let thunk: extern "C" fn(usize) -> f64 = unsafe { mem::transmute(pointer(thunk)) };
        let (value, faulted) =
            with_context(&mut run, Returns::I, Value::F64(-2.0), |token| thunk(token));
        assert_eq!(
            (value.to_bits(), faulted, calls),
            ((-2.0_f64).to_bits(), true, 0)
        );
    }

    #[test]
    fn shapes_outside_the_table_have_no_thunk() {
        assert!(thunk(&[Class::I; 8], Returns::I).is_none());
        assert!(thunk(&[Class::F32, Class::F32, Class::F64], Returns::Void).is_none());
        assert!(thunk(&[Class::I; 7], Returns::F32).is_some());
    }
}

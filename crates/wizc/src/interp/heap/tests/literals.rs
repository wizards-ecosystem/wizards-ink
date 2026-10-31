//! Literal strings rooted for the life of the process ([ADR-0146]).

use std::sync::{Arc, Barrier};

use crate::check::Checked;
use crate::check::types::FnId;
use crate::project::{self, ModuleData};
use crate::runtime::{ProductionDriver, RuntimeDriver};
use crate::vm::{Program, Vm};

use super::super::*;
use super::faults::{arm, disarm};

/// Every text here is unique to one test, so no other test roots it first.
const PROGRAM: &str = r#"fn hold_texts() -> Int {
    var pair = ["literal-tests-cancelled-machine", "literal-tests-cancelled-machine"]
    for i in 0..100000 {
        pair = [pair[0], pair[1]]
        let _ = i
    }
    0
}

fn hold_bools() -> Int {
    var pair = [true, true]
    for i in 0..100000 {
        pair = [pair[0], pair[1]]
        let _ = i
    }
    0
}

fn fail() -> Int {
    panic("literal-tests-cancelling-sibling")
}

fn cancel_texts() {
    scope {
        let holding = spawn hold_texts()
        let _ = spawn fail()
        let _ = holding.join()
    }
}

fn cancel_bools() {
    scope {
        let holding = spawn hold_bools()
        let _ = spawn fail()
        let _ = holding.join()
    }
}

fn panic_texts() -> Int {
    let pair = ["literal-tests-panicking-machine", "literal-tests-panicking-machine"]
    let copy = [pair[0], pair[1]]
    let _ = copy
    panic("literal-tests-machine-panics")
}

fn panic_bools() -> Int {
    let pair = [true, true]
    let copy = [pair[0], pair[1]]
    let _ = copy
    panic("literal-tests-machine-panics")
}

fn load_texts() -> Int {
    var count = 0
    for i in 0..1000 {
        let text = "literal-tests-thousand-loads"
        let _ = text
        let _ = i
        count = count + 1
    }
    count
}

fn load_bools() -> Int {
    var count = 0
    for i in 0..1000 {
        let flag = true
        let _ = flag
        let _ = i
        count = count + 1
    }
    count
}

fn bounded_texts() -> List<String> {
    ["literal-tests-bounded-first", "literal-tests-bounded-second"]
}
"#;

/// Compiling dominates this module's cost under Miri, so the machine tests share one compile.
static COMPILED: LazyLock<(Vec<ModuleData>, Checked, Program)> = LazyLock::new(|| {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", PROGRAM.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .flat_map(|tables| &tables.diagnostics)
            .collect::<Vec<_>>()
    );
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let program = crate::vm::compile(&checked, &units).expect("executable literal program");
    (modules, checked, program)
});

thread_local! {
    static KEPT: RefCell<Option<Keeper>> = const { RefCell::new(None) };
}

struct Keeper {
    text: Value,
    read: Arc<Mutex<Option<String>>>,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        let read = match &self.text {
            Value::Str(text) => text.as_str().to_owned(),
            other => panic!("{other:?} is not a literal string"),
        };
        *self.read.lock().expect("the reader outlives the thread") = Some(read);
    }
}

fn function(checked: &Checked, name: &str) -> FnId {
    FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.module == checked.entry && info.name == name)
            .expect("a literal program function") as u32,
    )
}

/// Runs `name` on a fresh machine, returning its value and this thread's
/// counters after the machine and its driver finish.
fn run(checked: &Checked, program: &Program, name: &str) -> (Option<Value>, RuntimeCounters) {
    let mut output = Vec::new();
    let mut stderr = Vec::new();
    reset_counters();
    let result = {
        let mut driver = ProductionDriver::new(Vec::new(), 41, &mut output, &mut stderr);
        let result = {
            let mut vm =
                Vm::new(program, checked, &mut driver).expect("the program matches its check");
            vm.call_named_fn(function(checked, name)).ok()
        };
        driver.finish();
        result
    };
    (result, counters())
}

fn node_address(value: &Value) -> usize {
    match value {
        Value::Str(text) => text.as_str().as_ptr() as usize,
        other => panic!("{other:?} is not a literal string"),
    }
}

/// The keeper's destructor runs at thread exit, in whatever order the platform
/// picks against the heap's own thread-local state.
fn a_kept_literal_is_read_at_thread_exit(text: &'static str, keeper_first: bool) {
    let read = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&read);
    std::thread::spawn(move || {
        if keeper_first {
            KEPT.with(|kept| assert!(kept.borrow().is_none()));
        }
        reset_counters();
        let literal = Value::interned_str(text);
        KEPT.with(|kept| {
            *kept.borrow_mut() = Some(Keeper {
                text: literal,
                read: sink,
            });
        });
    })
    .join()
    .expect("the keeping thread exits");
    assert_eq!(
        read.lock().expect("the keeper wrote").as_deref(),
        Some(text)
    );
}

#[test]
fn a_literal_kept_in_a_thread_local_is_read_by_its_destructor_in_either_order() {
    a_kept_literal_is_read_at_thread_exit("literal-tests-kept-after-the-heap", false);
    a_kept_literal_is_read_at_thread_exit("literal-tests-kept-before-the-heap", true);
}

#[test]
fn two_threads_loading_one_text_share_one_node() {
    let text = "literal-tests-concurrent-load";
    let barrier = Barrier::new(2);
    let loads: Vec<(usize, String, u64)> = std::thread::scope(|scope| {
        let loaders: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    reset_counters();
                    barrier.wait();
                    let node = Heap::literal(text);
                    (
                        node.ptr.as_ptr() as usize,
                        node.as_str().to_owned(),
                        counters().immortal_allocations,
                    )
                })
            })
            .collect();
        loaders
            .into_iter()
            .map(|loader| loader.join().expect("a loading thread"))
            .collect()
    });
    assert_eq!(loads[0].0, loads[1].0, "both handles point at one node");
    assert!(loads.iter().all(|(_, read, _)| read == text));
    assert_eq!(
        loads
            .iter()
            .map(|(_, _, allocations)| allocations)
            .sum::<u64>(),
        1
    );
}

#[test]
fn a_panicking_thread_leaves_its_literal_rooted() {
    let text = "literal-tests-panicking-thread";
    let failed = std::thread::spawn(move || {
        reset_counters();
        let held = Value::interned_str(text);
        assert_eq!(counters().immortal_allocations, 1);
        panic!("the thread fails holding {held:?}");
    })
    .join();
    assert!(failed.is_err());
    reset_counters();
    let again = Heap::literal(text);
    assert_eq!(again.as_str(), text);
    let counters = counters();
    assert_eq!(
        (counters.immortal_allocations, counters.immortal_hits),
        (0, 1)
    );
}

#[test]
fn a_candidate_for_a_rooted_text_is_freed_once_and_uncounted() {
    let text = "literal-tests-lost-candidate";
    let rooted = Heap::literal(text);
    reset_counters();
    arm(None);
    let candidate = literal_candidate(text);
    let Publication::Lost(found) = publish_literal(text, candidate) else {
        panic!("the text was already rooted")
    };
    let plan = disarm();
    assert_eq!((plan.allocations, plan.frees), (1, 1), "{plan:?}");
    assert_eq!(found.0, rooted.ptr);
    let counters = counters();
    assert_eq!(
        (counters.immortal_allocations, counters.immortal_hits),
        (0, 0)
    );
}

#[test]
fn cancelled_and_panicking_machines_leave_literal_counts_alone() {
    let (_, checked, program) = &*COMPILED;
    for (texts, bools, text) in [
        (
            "cancel_texts",
            "cancel_bools",
            "literal-tests-cancelled-machine",
        ),
        (
            "panic_texts",
            "panic_bools",
            "literal-tests-panicking-machine",
        ),
    ] {
        let (text_result, with_texts) = run(checked, program, texts);
        let (bool_result, with_bools) = run(checked, program, bools);
        assert!(text_result.is_none(), "{texts} fails");
        assert!(bool_result.is_none(), "{bools} fails");
        assert_eq!(
            (with_texts.retains, with_texts.releases),
            (with_bools.retains, with_bools.releases),
            "{texts}: {with_texts:?} against {bools}: {with_bools:?}"
        );
        assert_eq!(with_texts.unbudgeted_drained, 0, "{with_texts:?}");
        assert_eq!(with_bools.unbudgeted_drained, 0, "{with_bools:?}");
        reset_counters();
        assert_eq!(Heap::literal(text).as_str(), text);
        let after = counters();
        assert_eq!(
            (after.immortal_allocations, after.immortal_hits),
            (0, 1),
            "{text} stays rooted"
        );
    }
}

#[test]
fn a_thousand_loads_in_one_machine_publish_once_and_consult_the_root_once() {
    let (_, checked, program) = &*COMPILED;
    arm(None);
    let (loaded, with_texts) = run(checked, program, "load_texts");
    let plan = disarm();
    let (_, with_bools) = run(checked, program, "load_bools");
    assert!(matches!(loaded, Some(Value::Int(1000))), "{loaded:?}");
    assert!(with_texts.immortal_allocations <= 1, "{with_texts:?}");
    assert_eq!(
        with_texts.immortal_allocations + with_texts.immortal_hits,
        1000,
        "{with_texts:?}"
    );
    assert!(plan.root_loads <= 1, "{plan:?}");
    assert_eq!(
        (with_texts.retains, with_texts.releases),
        (with_bools.retains, with_bools.releases),
        "{with_texts:?} against {with_bools:?}"
    );
}

#[test]
fn sixty_four_threads_and_sixty_four_machines_share_one_node_per_text() {
    let (_, checked, program) = &*COMPILED;
    let texts = [
        "literal-tests-bounded-first",
        "literal-tests-bounded-second",
    ];
    let run_once = || {
        let (result, counters) = run(checked, program, "bounded_texts");
        let Some(Value::List(list)) = result else {
            panic!("bounded_texts returns its literals: {result:?}")
        };
        let nodes: Vec<usize> = list.as_slice().iter().map(node_address).collect();
        (nodes, counters.immortal_allocations)
    };
    let threads: Vec<(Vec<usize>, u64)> = std::thread::scope(|scope| {
        (0..64)
            .map(|_| scope.spawn(run_once).join().expect("a bounded thread"))
            .collect()
    });
    let machines: Vec<(Vec<usize>, u64)> = (0..64).map(|_| run_once()).collect();
    let rooted: Vec<usize> = texts
        .iter()
        .map(|text| Heap::literal(text).as_str().as_ptr() as usize)
        .collect();
    assert!(
        threads
            .iter()
            .chain(&machines)
            .all(|(nodes, _)| *nodes == rooted),
        "every run shares the rooted nodes"
    );
    assert_eq!(threads[0].1, texts.len() as u64);
    assert!(
        threads[1..]
            .iter()
            .chain(&machines)
            .all(|(_, allocations)| *allocations == 0),
        "nothing grows with threads or machines"
    );
}

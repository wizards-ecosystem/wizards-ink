//! Allocation failure where the runtime records a copy-on-write separation for an observer.
//! The guest's first print arms it, a four-element list's values prime it, and the next 32-byte block is refused.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use wizc::execution::ExecutionProfile;
use wizc::interp::value::Value;
use wizc::runtime::observations::{
    Backend, Collector, Kind, Limits, ObservedDriver, Refusal, Timing,
};
use wizc::runtime::{EffectEvent, RuntimeDriver, SimulationDriver};

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static PLAN: Cell<Plan> = const {
        Cell::new(Plan {
            armed: false,
            primed: false,
            injected: false,
        })
    };
}

#[global_allocator]
static ALLOCATOR: Injecting = Injecting;

const SOURCE: &str =
    include_str!("fixtures/embedded/programs/separation_allocation_faults/first_growth.wzi");

#[derive(Clone, Copy, Default)]
struct Plan {
    armed: bool,
    primed: bool,
    injected: bool,
}

struct Injecting;

// SAFETY: every method forwards the caller's pointer and layout to `System`
// unchanged; the bookkeeping is thread-local, allocation-free and never unwinds.
unsafe impl GlobalAlloc for Injecting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let refuse = PLAN
            .try_with(|slot| {
                let mut plan = slot.get();
                if !plan.armed || plan.injected {
                    return false;
                }
                let values = 4 * std::mem::size_of::<Value>();
                if (layout.size(), layout.align()) == (values, 8) {
                    plan.primed = true;
                } else if plan.primed && (layout.size(), layout.align()) == (32, 8) {
                    plan.injected = true;
                }
                slot.set(plan);
                plan.injected
            })
            .unwrap_or(false);
        if refuse {
            return std::ptr::null_mut();
        }
        // SAFETY: `GlobalAlloc` gives this method a valid layout.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the caller preserves `System`'s allocation and layout.
        unsafe { System.dealloc(pointer, layout) }
    }
}

struct Arming {
    inner: SimulationDriver,
    arm: bool,
}

impl RuntimeDriver for Arming {
    fn stdout(&mut self, text: &str) -> std::io::Result<()> {
        let result = self.inner.stdout(text);
        if self.arm && text == "start\n" {
            PLAN.with(|slot| {
                slot.set(Plan {
                    armed: true,
                    ..Plan::default()
                });
            });
        }
        result
    }
    fn stderr(&mut self, text: &str) -> std::io::Result<()> {
        self.inner.stderr(text)
    }
    fn read_line(&mut self) -> std::io::Result<Option<String>> {
        self.inner.read_line()
    }
    fn args(&mut self) -> &[String] {
        self.inner.args()
    }
    fn env_var(&mut self, name: &str) -> Option<String> {
        self.inner.env_var(name)
    }
    fn fs_read_text(&mut self, path: &wizc::runtime::files::HostPath) -> std::io::Result<String> {
        self.inner.fs_read_text(path)
    }
    fn fs_write_text(
        &mut self,
        path: &wizc::runtime::files::HostPath,
        text: &str,
    ) -> std::io::Result<()> {
        self.inner.fs_write_text(path, text)
    }
    fn fs_read_bytes(&mut self, path: &wizc::runtime::files::HostPath) -> std::io::Result<Vec<u8>> {
        self.inner.fs_read_bytes(path)
    }
    fn fs_write_bytes(
        &mut self,
        path: &wizc::runtime::files::HostPath,
        bytes: &[u8],
    ) -> std::io::Result<()> {
        self.inner.fs_write_bytes(path, bytes)
    }
    fn fs_exists(&mut self, path: &wizc::runtime::files::HostPath) -> bool {
        self.inner.fs_exists(path)
    }
    fn fs_list_dir(
        &mut self,
        path: &wizc::runtime::files::HostPath,
    ) -> std::io::Result<Vec<String>> {
        self.inner.fs_list_dir(path)
    }
    fn now_ms(&mut self) -> i64 {
        self.inner.now_ms()
    }
    fn monotonic_ms(&mut self) -> i64 {
        self.inner.monotonic_ms()
    }
    fn submit(&mut self, op: wizc::runtime::host::HostOp) -> wizc::runtime::host::OpId {
        self.inner.submit(op)
    }

    fn complete(&mut self, block: bool) -> Vec<wizc::runtime::host::Completion> {
        self.inner.complete(block)
    }

    fn abandon(&mut self, op: wizc::runtime::host::OpId) {
        self.inner.abandon(op);
    }

    fn process(
        &mut self,
        request: wizc::runtime::host::ProcRequest,
    ) -> wizc::runtime::host::ProcOutcome {
        self.inner.process(request)
    }
    fn entropy(&mut self) -> u64 {
        self.inner.entropy()
    }
    fn secret_bytes(&mut self, count: usize) -> std::io::Result<Vec<u8>> {
        self.inner.secret_bytes(count)
    }
    fn loads_native(&self) -> bool {
        self.inner.loads_native()
    }
    fn native(&mut self, call: &str, digest: &str) -> std::io::Result<wizc::runtime::NativeAnswer> {
        self.inner.native(call, digest)
    }
    fn capability(&mut self, event: wizc::authority::audit::CapabilityEvent) {
        self.inner.capability(event);
    }
    fn through(&mut self, capability: &'static str) {
        self.inner.through(capability);
    }
    fn network(&mut self, request: wizc::runtime::NetRequest) -> wizc::runtime::NetOutcome {
        self.inner.network(request)
    }
    fn request_exit(&mut self, code: u8) {
        self.inner.request_exit(code);
    }
    fn choose_task(&mut self, runnable: &[usize], event: u64) -> usize {
        self.inner.choose_task(runnable, event)
    }
    fn effect_trace(&self) -> &[EffectEvent] {
        self.inner.effect_trace()
    }
    fn requested_exits(&self) -> &[u8] {
        self.inner.requested_exits()
    }
}

fn observe(arm: bool) -> (wizc::interp::RunOutcome, Collector, String, Plan) {
    let modules = wizc::project::with_prelude(vec![
        wizc::project::analyze_source("main", "main.wzi", SOURCE.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = wizc::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let launch = wizc::authority::Launch::unflagged(&checked);
    let mut driver = Arming {
        inner: SimulationDriver::new(47),
        arm,
    };
    let mut observed = ObservedDriver::new(
        &mut driver,
        Collector::new(
            &units,
            Backend::Vm,
            47,
            ExecutionProfile::default(),
            Timing::Logical,
            Limits::default(),
        ),
    );
    let outcome = wizc::vm::run_main_with_driver(&checked, &units, &launch, &mut observed);
    let plan = PLAN.with(|slot| slot.replace(Plan::default()));
    let mut collector = observed.collector;
    collector.finish(&outcome);
    (outcome, collector, driver.inner.stdout.clone(), plan)
}

fn separations(collector: &Collector) -> usize {
    collector
        .events
        .iter()
        .filter(|event| matches!(event.observation.kind, Kind::CopyOnWrite { .. }))
        .count()
}

#[test]
fn a_refused_separation_record_refuses_collection_and_the_guest_runs_on() {
    let (outcome, control, stdout, plan) = observe(false);
    assert!(!plan.injected);
    assert_eq!(outcome.code, 0);
    assert_eq!(stdout, "start\n1 2\n");
    assert!(control.complete());
    assert_eq!(separations(&control), 3);

    let (outcome, refused, stdout, plan) = observe(true);
    assert!(plan.injected);
    assert_eq!(outcome.code, 0);
    assert!(outcome.failure.is_none());
    assert_eq!(stdout, "start\n1 2\n");
    assert_eq!(refused.refusal, Some(Refusal::Allocation));
    assert_eq!(separations(&refused), 0);
    assert_eq!(refused.observed, control.observed);
    assert_eq!(
        refused.events.len() as u64,
        refused.observed - refused.omitted
    );
}

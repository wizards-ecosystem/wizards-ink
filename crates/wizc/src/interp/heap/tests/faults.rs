//! Allocation failure at every node allocation the heap makes (FD-07).
//!
//! `handle_alloc_error` aborts, so each injected failure runs in a child copy of
//! this test binary and the parent classifies how it ended.

use std::io::Write;
use std::process::{Command, ExitStatus, Output};

use super::super::*;

const CHILD: &str = "WIZC_HEAP_FAULT_CHILD";

/// Rooted only by the immortal scenario, so the process root cannot hold it early.
const LITERAL: &str = "fault-tests-rooted-literal";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub(super) allocations: u64,
    pub(super) frees: u64,
    pub(super) root_loads: u64,
    fail_at: Option<u64>,
    injected: bool,
}

impl Plan {
    const UNARMED: Self = Self {
        allocations: 0,
        frees: 0,
        root_loads: 0,
        fail_at: None,
        injected: false,
    };
}

thread_local! {
    static PLAN: Cell<Plan> = const { Cell::new(Plan::UNARMED) };
}

/// The platform allocator under this thread's plan: it counts every node
/// allocation and returns null for the planned one.
pub(crate) unsafe fn planned_alloc(layout: Layout) -> *mut u8 {
    let mut plan = PLAN.get();
    plan.allocations += 1;
    let fail = plan.fail_at == Some(plan.allocations);
    plan.injected |= fail;
    PLAN.set(plan);
    if fail {
        mark(&format!(
            "injected failure of allocation {} ({} bytes)",
            plan.allocations,
            layout.size()
        ));
        return std::ptr::null_mut();
    }
    // SAFETY: callers uphold `alloc`'s contract, which this forwards unchanged.
    unsafe { std::alloc::alloc(layout) }
}

/// The platform deallocator, counting every node this thread frees.
pub(crate) unsafe fn planned_dealloc(ptr: *mut u8, layout: Layout) {
    let mut plan = PLAN.get();
    plan.frees += 1;
    PLAN.set(plan);
    // SAFETY: callers uphold `dealloc`'s contract, which this forwards unchanged.
    unsafe { std::alloc::dealloc(ptr, layout) }
}

pub(crate) fn record_root_load() {
    let mut plan = PLAN.get();
    plan.root_loads += 1;
    PLAN.set(plan);
}

pub(super) fn arm(fail_at: Option<u64>) {
    PLAN.set(Plan {
        fail_at,
        ..Plan::UNARMED
    });
}

pub(super) fn disarm() -> Plan {
    PLAN.replace(Plan::UNARMED)
}

fn in_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

fn mark(event: &str) {
    if in_child() {
        writeln!(std::io::stderr(), "fault: {event}").expect("fault child stderr");
    }
}

#[derive(Clone, Copy, Debug)]
enum Site {
    Built,
    Value,
    Immortal,
    BuiltAfterReuse,
    ValueAfterReuse,
}

impl Site {
    /// Node allocations the scenario makes; the last is the target's.
    fn allocations(self) -> u64 {
        match self {
            Site::Built | Site::Value | Site::Immortal => 1,
            Site::BuiltAfterReuse | Site::ValueAfterReuse => 2,
        }
    }

    fn reuses(self) -> bool {
        matches!(self, Site::BuiltAfterReuse | Site::ValueAfterReuse)
    }

    fn builds(self) -> bool {
        matches!(self, Site::Built | Site::BuiltAfterReuse)
    }

    fn node_bytes(self) -> usize {
        match self {
            Site::Immortal => size_of::<Node<String>>(),
            _ => size_of::<Node<Probe>>(),
        }
    }
}

struct Probe {
    name: &'static str,
    drops: Rc<Cell<u32>>,
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
        mark(&format!("dropped {}", self.name));
    }
}

fn no_children(_value: &mut Probe, _work: &mut Vec<Value>) {}

fn replace(slot: &mut Probe, value: Probe) {
    *slot = value;
}

enum Target {
    Probe(Heap<Probe>),
    Literal(Heap<String>),
}

struct Run {
    frame: Option<FrameContext>,
    reused: Option<Heap<Probe>>,
    target: Target,
    builds: Rc<Cell<u32>>,
    drops: Rc<Cell<u32>>,
}

fn construct(
    built: bool,
    name: &'static str,
    builds: &Rc<Cell<u32>>,
    drops: &Rc<Cell<u32>>,
) -> Heap<Probe> {
    let probe = || Probe {
        name,
        drops: Rc::clone(drops),
    };
    if built {
        Heap::new_built(no_children, replace, |previous| {
            builds.set(builds.get() + 1);
            mark(&format!("built {name}"));
            drop(previous);
            probe()
        })
    } else {
        Heap::new_with(probe(), no_children, replace)
    }
}

/// A reuse scenario pools a seed node, reuses its block, then allocates the
/// target with the pool empty. The immortal scenario publishes into the root.
fn scenario(site: Site) -> Run {
    let builds = Rc::new(Cell::new(0));
    let drops = Rc::new(Cell::new(0));
    if let Site::Immortal = site {
        assert!(
            literal_root().get(LITERAL).is_none(),
            "only this scenario roots its literal"
        );
        mark("target");
        return Run {
            frame: None,
            reused: None,
            target: Target::Literal(Heap::literal(LITERAL)),
            builds,
            drops,
        };
    }
    let (frame, reused) = if site.reuses() {
        let frame = FrameContext::new(1);
        drop(construct(false, "seed", &builds, &drops));
        let reused = construct(site.builds(), "reused", &builds, &drops);
        (Some(frame), Some(reused))
    } else {
        (None, None)
    };
    mark("target");
    let target = Target::Probe(construct(site.builds(), "target", &builds, &drops));
    Run {
        frame,
        reused,
        target,
        builds,
        drops,
    }
}

fn completes_and_releases(site: Site) {
    reset_counters();
    arm(None);
    let run = scenario(site);
    let plan = disarm();
    assert_eq!(
        plan.allocations,
        site.allocations(),
        "every node allocation crosses the boundary"
    );
    assert!(!plan.injected);
    let Run {
        frame,
        reused,
        target,
        builds,
        drops,
    } = run;
    let built = match site {
        Site::Built => 1,
        Site::BuiltAfterReuse => 2,
        Site::Value | Site::Immortal | Site::ValueAfterReuse => 0,
    };
    assert_eq!(builds.get(), built);

    let target = match target {
        Target::Probe(target) => target,
        Target::Literal(target) => {
            let rooted = literal_root()
                .get(LITERAL)
                .copied()
                .expect("the published literal is rooted");
            assert_eq!(rooted.0, target.ptr);
            assert_eq!(target.word(), IMMORTAL);
            drop(target.clone());
            drop(target);
            let published = counters();
            assert_eq!(published.immortal_allocations, 1);
            assert_eq!((published.retains, published.releases), (0, 0));
            assert_eq!(published.live, 0);
            reset_counters();
            let again = Heap::literal(LITERAL);
            assert_eq!(again.ptr, rooted.0, "the node stays rooted");
            assert_eq!(again.as_str(), LITERAL, "the node is never dropped");
            assert_eq!(counters().immortal_hits, 1);
            return;
        }
    };
    assert_eq!(target.name, "target");
    drop(target);
    drop(reused);
    if let Some(mut frame) = frame {
        frame.finish();
    }
    let probes = if site.reuses() { 3 } else { 1 };
    assert_eq!(drops.get(), probes, "each value drops exactly once");
    let counters = counters();
    assert_eq!(counters.system_allocations, site.allocations());
    assert_eq!(counters.system_frees, site.allocations());
    assert_eq!(counters.reuses, u64::from(site.reuses()));
    assert_eq!(counters.live, 0);
    assert_eq!(counters.pooled, 0);
}

/// In a child: arm the plan, run the scenario, and panic if the planned
/// failure was never injected.
fn run_child(site: Site, fail_at: u64) {
    arm(Some(fail_at));
    let run = scenario(site);
    mark("constructed");
    let plan = disarm();
    assert!(
        plan.injected,
        "planned failure of allocation {fail_at} was never injected; the scenario made {}",
        plan.allocations
    );
    drop(run);
}

fn spawn_child(test: &str) -> Output {
    let (_, module) = module_path!()
        .split_once("::")
        .expect("crate-qualified module path");
    Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            &format!("{module}::{test}"),
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .env("RUST_BACKTRACE", "0")
        .output()
        .expect("fault child process")
}

#[derive(Debug, PartialEq, Eq)]
enum Exit {
    /// Aborted with nothing after the target began but the injected null and
    /// the standard allocation-failure report.
    AllocationFailure {
        allocation: u64,
        bytes: usize,
    },
    Aborted,
    Signal(i32),
    Panicked,
    Completed,
    Code(Option<i32>),
}

fn classify(output: &Output) -> Exit {
    let stderr = String::from_utf8_lossy(&output.stderr);
    if aborted(output.status) {
        return match boundary_report(&stderr) {
            Some((allocation, bytes)) => Exit::AllocationFailure { allocation, bytes },
            None => Exit::Aborted,
        };
    }
    if let Some(signal) = other_signal(output.status) {
        return Exit::Signal(signal);
    }
    if output.status.success() {
        return Exit::Completed;
    }
    if output.status.code() == Some(101) && stderr.contains("panicked at") {
        return Exit::Panicked;
    }
    Exit::Code(output.status.code())
}

fn boundary_report(stderr: &str) -> Option<(u64, usize)> {
    let (_, tail) = stderr.split_once("fault: target\n")?;
    let (injected, rest) = tail.split_once('\n')?;
    let (reported, rest) = rest.split_once('\n')?;
    // What the default hook prints with backtraces off, as `spawn_child` sets.
    if rest != "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n" {
        return None;
    }
    let (allocation, bytes) = injected
        .strip_prefix("fault: injected failure of allocation ")?
        .strip_suffix(" bytes)")?
        .split_once(" (")?;
    let (allocation, bytes) = (allocation.parse().ok()?, bytes.parse().ok()?);
    (reported == format!("memory allocation of {bytes} bytes failed"))
        .then_some((allocation, bytes))
}

#[cfg(unix)]
fn aborted(status: ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    status.signal() == Some(libc::SIGABRT)
}

/// `std::process::abort` is `__fastfail`, which exits with STATUS_STACK_BUFFER_OVERRUN.
#[cfg(windows)]
fn aborted(status: ExitStatus) -> bool {
    status.code() == Some(0xC000_0409_u32 as i32)
}

#[cfg(unix)]
fn other_signal(status: ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.signal()
}

#[cfg(windows)]
fn other_signal(_status: ExitStatus) -> Option<i32> {
    None
}

fn describe(output: &Output) -> String {
    format!(
        "{:?}\n--- stdout\n{}\n--- stderr\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn fails_at_the_boundary(test: &str, site: Site) {
    if in_child() {
        run_child(site, site.allocations());
        return;
    }
    let output = spawn_child(test);
    assert_eq!(
        classify(&output),
        Exit::AllocationFailure {
            allocation: site.allocations(),
            bytes: site.node_bytes(),
        },
        "{}",
        describe(&output)
    );
}

fn unreached_failure_is_reported(test: &str, site: Site) {
    let fail_at = site.allocations() + 1;
    if in_child() {
        run_child(site, fail_at);
        return;
    }
    let output = spawn_child(test);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(classify(&output), Exit::Panicked, "{}", describe(&output));
    assert!(
        stderr.contains("fault: constructed\n")
            && !stderr.contains("fault: injected")
            && stderr.contains(&format!(
                "planned failure of allocation {fail_at} was never injected; the scenario made {}",
                site.allocations()
            )),
        "{}",
        describe(&output)
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot spawn the child process")]
fn fresh_built_allocation_failure_aborts_before_building() {
    fails_at_the_boundary(
        "fresh_built_allocation_failure_aborts_before_building",
        Site::Built,
    );
}

#[test]
fn fresh_built_construction_completes_and_releases() {
    completes_and_releases(Site::Built);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot spawn the child process")]
fn unreached_fresh_built_failure_is_reported() {
    unreached_failure_is_reported("unreached_fresh_built_failure_is_reported", Site::Built);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot spawn the child process")]
fn fresh_value_allocation_failure_aborts_before_writing() {
    fails_at_the_boundary(
        "fresh_value_allocation_failure_aborts_before_writing",
        Site::Value,
    );
}

#[test]
fn fresh_value_construction_completes_and_releases() {
    completes_and_releases(Site::Value);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot spawn the child process")]
fn unreached_fresh_value_failure_is_reported() {
    unreached_failure_is_reported("unreached_fresh_value_failure_is_reported", Site::Value);
}

/// The child aborts at the candidate's allocation, before the root's lock is taken.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot spawn the child process")]
fn rooted_literal_allocation_failure_aborts_before_publication() {
    fails_at_the_boundary(
        "rooted_literal_allocation_failure_aborts_before_publication",
        Site::Immortal,
    );
}

#[test]
fn rooted_literal_publication_completes_and_stays_rooted() {
    completes_and_releases(Site::Immortal);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot spawn the child process")]
fn unreached_rooted_literal_failure_is_reported() {
    unreached_failure_is_reported(
        "unreached_rooted_literal_failure_is_reported",
        Site::Immortal,
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot spawn the child process")]
fn built_allocation_after_reuse_failure_aborts_before_building() {
    fails_at_the_boundary(
        "built_allocation_after_reuse_failure_aborts_before_building",
        Site::BuiltAfterReuse,
    );
}

#[test]
fn built_construction_after_reuse_completes_and_releases() {
    completes_and_releases(Site::BuiltAfterReuse);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot spawn the child process")]
fn unreached_built_failure_after_reuse_is_reported() {
    unreached_failure_is_reported(
        "unreached_built_failure_after_reuse_is_reported",
        Site::BuiltAfterReuse,
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot spawn the child process")]
fn value_allocation_after_reuse_failure_aborts_before_writing() {
    fails_at_the_boundary(
        "value_allocation_after_reuse_failure_aborts_before_writing",
        Site::ValueAfterReuse,
    );
}

#[test]
fn value_construction_after_reuse_completes_and_releases() {
    completes_and_releases(Site::ValueAfterReuse);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot spawn the child process")]
fn unreached_value_failure_after_reuse_is_reported() {
    unreached_failure_is_reported(
        "unreached_value_failure_after_reuse_is_reported",
        Site::ValueAfterReuse,
    );
}

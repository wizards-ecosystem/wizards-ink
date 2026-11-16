use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::check::Checked;
use crate::check::effects::BehaviorFacet;
use crate::project::{self, ModuleData};
use crate::vm::code::{
    Body, BodyId, Callee, Mode as OperandMode, Op, OwnershipClass, Program, Reg, local_operand,
};

use super::dispatch::{
    ClosureSets, Form, Site, branch_entries, callee_body, form_body, reachable_bodies, sites,
};
use super::liveness::{Flow, body_flows, solve_liveness};
use super::releases::in_range;
use super::{Tables, copy_load_classes, plan_owned_registers};

pub(crate) enum Source {
    File(PathBuf),
    Project(PathBuf),
}

pub(crate) struct Member {
    pub(crate) label: String,
    pub(crate) source: Source,
    pub(crate) args: Vec<String>,
    pub(crate) files: BTreeMap<String, Vec<u8>>,
}

pub(crate) fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root")
}

fn wzi_files(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "wzi"))
        .collect();
    found.sort();
    found
}

fn label_of(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
        .replace('\\', "/")
}

pub(crate) fn population() -> Vec<Member> {
    let root = repo();
    let mut members = Vec::new();
    let file = |path: PathBuf, args: Vec<String>| Member {
        label: label_of(&root, &path),
        source: Source::File(path),
        args,
        files: BTreeMap::new(),
    };
    for dir in ["examples/v0.1", "examples/v0.2", "examples/v0.3"] {
        for path in wzi_files(&root.join(dir)) {
            let stem = path
                .file_stem()
                .expect("a file name")
                .to_string_lossy()
                .to_string();
            members.push(file(path, vec![format!("{stem}.wzi")]));
        }
    }
    let mut projects: Vec<_> = std::fs::read_dir(root.join("examples/v0.3/packages"))
        .expect("packages")
        .map(|entry| entry.expect("package").path())
        .collect();
    projects.sort();
    projects.push(root.join("generated/selfhost"));
    for path in projects {
        members.push(Member {
            label: label_of(&root, &path),
            source: Source::Project(path),
            args: Vec::new(),
            files: BTreeMap::new(),
        });
    }
    let leetcode = root.join("evals/leetcode");
    let suite: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(leetcode.join("suite.json")).expect("suite"))
            .expect("suite is JSON");
    for entry in suite.as_array().expect("suite entries") {
        let text = |key: &str| entry[key].as_str().expect("suite text").to_string();
        let driver = leetcode
            .join("comparisons")
            .join(text("family"))
            .join(text("name"))
            .join("main.wzi");
        let label = label_of(&root, &driver);
        let mut member = file(driver, vec![label, "input.txt".to_string()]);
        member.files.insert(
            "input.txt".to_string(),
            format!("{}\n", text("input")).into_bytes(),
        );
        members.push(member);
    }
    members.push(file(
        root.join("evals/backend-artifact-store/main.wzi"),
        vec!["main.wzi".to_string()],
    ));
    for dir in ["benchmarks/memory", "benchmarks/runtime"] {
        for path in wzi_files(&root.join(dir)) {
            members.push(file(path, Vec::new()));
        }
    }
    members
}

pub(crate) fn load(member: &Member) -> Result<(Vec<ModuleData>, Checked), String> {
    let (modules, entry) = match &member.source {
        Source::File(path) => (
            project::load_program(path).map_err(|error| error.to_string())?,
            0,
        ),
        Source::Project(root) => project::load_project(root).map_err(|error| error.to_string())?,
    };
    let checked = project::check_modules(&modules, entry).map_err(|error| error.to_string())?;
    if checked.has_errors() {
        return Err("does not check clean".to_string());
    }
    Ok((modules, checked))
}

fn seating_load(
    body: &Body,
    entries: &[bool],
    flows: &[Flow],
    call: usize,
    mut reg: Reg,
) -> Option<(usize, Reg, OperandMode)> {
    for pc in (0..call).rev() {
        if entries[pc + 1] {
            return None;
        }
        if flows[pc].defs.contains(&reg) {
            match body.code[pc] {
                Op::Load(dst, local_operand!(owner, mode)) if dst == reg => {
                    return Some((pc, owner, mode));
                }
                Op::Assign(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move))
                    if dst == reg =>
                {
                    reg = src;
                }
                _ => return None,
            }
        }
    }
    None
}

pub(crate) struct E5Site {
    pub(crate) body: String,
    pub(crate) pc: usize,
    pub(crate) load: usize,
    pub(crate) callee: String,
    pub(crate) effectful: bool,
}

#[derive(Default)]
pub(crate) struct E5Census {
    pub(crate) borrowed: usize,
    pub(crate) moved: usize,
    pub(crate) copied_dead: usize,
    pub(crate) sites: Vec<E5Site>,
}

pub(crate) fn e5_sites(program: &Program, checked: &Checked, reachable: &[bool]) -> E5Census {
    let mut census = E5Census::default();
    let tables = Tables::of(program);
    let effects = &checked.effects().fns;
    for (index, body) in program.bodies.iter().enumerate() {
        if !reachable[index] {
            continue;
        }
        let flows = body_flows(body, tables);
        let (_, live_out) = solve_liveness(&body.code, &flows, body.registers as usize);
        let unwound = plan_owned_registers(tables, body);
        let classes = copy_load_classes(program, body);
        let entries = branch_entries(&body.code);
        for (pc, &op) in body.code.iter().enumerate() {
            let Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, wb) =
                op
            else {
                continue;
            };
            let function = program.function(callee).expect("a named call target");
            let summary = &effects[function.0 as usize];
            let effectful = summary.unknown
                || [
                    BehaviorFacet::State,
                    BehaviorFacet::Suspend,
                    BehaviorFacet::Terminate,
                ]
                .into_iter()
                .any(|facet| summary.facets.contains(facet));
            let written: Vec<u32> = program.writebacks[wb as usize]
                .iter()
                .map(|writeback| writeback.param)
                .collect();
            for param in (0..count).filter(|param| !written.contains(param)) {
                let Some((load, owner, mode)) =
                    seating_load(body, &entries, &flows, pc, start + param)
                else {
                    continue;
                };
                match mode {
                    OperandMode::Borrow => {
                        census.borrowed += 1;
                        continue;
                    }
                    OperandMode::Move => {
                        census.moved += 1;
                        continue;
                    }
                    OperandMode::Copy => {}
                }
                if body.cells.contains(&owner)
                    || classes[load] != OwnershipClass::Counted
                    || unwound.contains(&owner)
                    || in_range(owner, start, count)
                {
                    continue;
                }
                if !live_out[pc][owner as usize] {
                    census.copied_dead += 1;
                    continue;
                }
                census.sites.push(E5Site {
                    body: body.name.clone(),
                    pc,
                    load,
                    callee: checked.world.fn_info(function).name.clone(),
                    effectful,
                });
            }
        }
    }
    census
}

fn open_callers(program: &Program, sets: &ClosureSets<'_>, body: usize) -> String {
    if sets.external[body] {
        return "external".to_string();
    }
    let params = program.bodies[body].param_count();
    let mut found = Vec::new();
    for (caller, code) in program.bodies.iter().enumerate() {
        for (pc, &op) in code.code.iter().enumerate() {
            let Op::Call(_, callee, start, count, _) = op else {
                continue;
            };
            let targets: Vec<usize> = match callee {
                Callee::Fn(_) | Callee::Dictionary(_) => callee_body(program, callee)
                    .map(|target| target.0 as usize)
                    .into_iter()
                    .collect(),
                Callee::Value(reg) => sets
                    .at(caller, pc, reg)
                    .forms
                    .iter()
                    .map(|form| form_body(program, *form).0 as usize)
                    .collect(),
                _ => Vec::new(),
            };
            if !targets.contains(&body) {
                continue;
            }
            for param in 0..count.min(params) {
                if sets.at(caller, pc, start + param).open {
                    let before = definition_before(&code.code, pc, start + param);
                    found.push(format!("{}@{pc}#{param}<{before}>", code.name));
                }
            }
        }
    }
    found.join(" ")
}

fn definition_before(code: &[Op], call: usize, reg: Reg) -> String {
    code[..call]
        .iter()
        .rev()
        .find(|op| op.assigned_reg() == Some(reg))
        .map_or_else(|| "?".to_string(), |op| format!("{op:?}"))
}
fn why(program: &Program, sets: &ClosureSets<'_>, site: &Site) -> String {
    if site.reaching.open {
        open_callers(program, sets, site.body.0 as usize)
    } else {
        String::new()
    }
}

fn form_name(program: &Program, checked: &Checked, form: Form) -> String {
    match form {
        Form::Closure(body) => program.bodies[body.0 as usize].name.clone(),
        Form::Fn(id) => checked.world.fn_info(id).name.clone(),
    }
}

pub(crate) fn compiled(member: &Member) -> Result<(Vec<ModuleData>, Checked, Program), String> {
    let (modules, checked) = load(member)?;
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let program = crate::vm::compile(&checked, &units).map_err(|error| error.to_string())?;
    drop(units);
    Ok((modules, checked, program))
}

#[test]
#[ignore = "experiment classifier, run by hand"]
fn classify_population() {
    let mut out = std::io::stdout().lock();
    let mut e5_programs = Vec::new();
    let mut e6_programs = Vec::new();
    let mut failed = Vec::new();
    let members = population();
    for member in &members {
        let (_, checked, program) = match compiled(member) {
            Ok(built) => built,
            Err(error) => {
                writeln!(out, "SKIP\t{}\t{error}", member.label).expect("stdout");
                failed.push(member.label.clone());
                continue;
            }
        };
        let Some(main) = checked.main_fn() else {
            writeln!(out, "SKIP\t{}\tno main", member.label).expect("stdout");
            failed.push(member.label.clone());
            continue;
        };
        let main = program.fns[main.0 as usize];
        let reachable = reachable_bodies(&program, main);
        let census = e5_sites(&program, &checked, &reachable);
        let e5 = &census.sites;
        let e5_pure = e5.iter().filter(|site| !site.effectful).count();
        for site in e5 {
            writeln!(
                out,
                "E5SITE\t{}\t{}\tpc {}\tload {}\tcalls {}\t{}",
                member.label,
                site.body,
                site.pc,
                site.load,
                site.callee,
                if site.effectful {
                    "effectful"
                } else {
                    "qualifies"
                }
            )
            .expect("stdout");
        }
        let (sets, e6) = sites(&program, main, &reachable);
        let e6_qualifying = e6.iter().filter(|site| site.qualifies()).count();
        for site in &e6 {
            let forms: Vec<_> = site
                .reaching
                .forms
                .iter()
                .map(|form| form_name(&program, &checked, *form))
                .collect();
            writeln!(
                out,
                "E6SITE\t{}\t{}\tpc {}\t{:?}\thot {}\topen {}\tforms {}\t{}\t{}",
                member.label,
                program.bodies[site.body.0 as usize].name,
                site.pc,
                site.origin,
                site.hot,
                site.reaching.open,
                forms.join(","),
                if site.qualifies() {
                    "qualifies"
                } else {
                    "control"
                },
                why(&program, &sets, site)
            )
            .expect("stdout");
        }
        writeln!(
            out,
            "PROGRAM\t{}\te5 {} of {}\tlent {} moved {} copied_dead {}\te6 {} of {}",
            member.label,
            e5_pure,
            e5.len(),
            census.borrowed,
            census.moved,
            census.copied_dead,
            e6_qualifying,
            e6.len()
        )
        .expect("stdout");
        if e5_pure > 0 {
            e5_programs.push(member.label.clone());
        }
        if e6_qualifying > 0 {
            e6_programs.push(member.label.clone());
        }
    }
    writeln!(
        out,
        "SUMMARY\tpopulation {}\tcompiled {}\te5 opportunity {}\te6 opportunity {}",
        members.len(),
        members.len() - failed.len(),
        e5_programs.len(),
        e6_programs.len()
    )
    .expect("stdout");
    writeln!(out, "E5PROGRAMS\t{}", e5_programs.join(" ")).expect("stdout");
    writeln!(out, "E6PROGRAMS\t{}", e6_programs.join(" ")).expect("stdout");
}

pub(crate) struct Run {
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) exit: u8,
}

impl Run {
    fn same(&self, other: &Self) -> bool {
        (&self.stdout, &self.stderr, self.exit) == (&other.stdout, &other.stderr, other.exit)
    }
}

pub(crate) fn run(
    checked: &Checked,
    modules: &[ModuleData],
    program: &Program,
    member: &Member,
    native: Option<&crate::native::NativeProgram>,
) -> Run {
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let launch = crate::authority::Launch::unflagged(checked);
    let profile = crate::execution::ExecutionProfile::default();
    let mut driver =
        crate::runtime::SimulationDriver::with_profile(crate::interp::eval::TEST_SEED, profile);
    driver.strategy = crate::runtime::ScheduleStrategy::Fifo;
    driver.roots.insert("/".to_string());
    driver.args.clone_from(&member.args);
    driver.files.clone_from(&member.files);
    let main = checked.main_entry().expect("a program with main");
    let machine = match native {
        Some(native) => {
            crate::vm::Vm::new_native_with_profile(program, checked, &mut driver, native, profile)
        }
        None => crate::vm::Vm::new_with_profile(program, checked, &mut driver, profile),
    };
    let prepared = machine.map(|mut vm| -> Result<_, String> {
        vm.link(&launch)
            .map_err(|refusal| format!("error[{}]: {}", refusal.code, refusal.message))?;
        let args = crate::interp::entry_args(checked, main, &launch);
        Ok(vm.call_named_fn_with(main.function, args))
    });
    let outcome = match prepared {
        Ok(Ok(result)) => crate::interp::main_outcome(result, checked, &units, &mut driver),
        Ok(Err(refusal)) => crate::interp::RunOutcome::failed(refusal),
        Err(error) => crate::interp::RunOutcome::failed(format!("error: {error}")),
    };
    let mut stderr = driver.stderr.clone();
    if let Some(message) = outcome.failure.or(outcome.entry_error) {
        stderr.push_str(&message);
        stderr.push('\n');
    }
    Run {
        stdout: driver.stdout.clone(),
        stderr,
        exit: outcome.code,
    }
}

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;

fn grew(size: usize) {
    let live = LIVE.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

// SAFETY: atomic accounting cannot unwind; every call keeps `System`'s contract.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `GlobalAlloc` gives this method a valid layout.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grew(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `GlobalAlloc` gives this method a valid layout.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            grew(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller hands back `System`'s block with its layout.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller supplies `System`'s block, its layout and the new size.
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if !moved.is_null() {
            LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
            grew(new_size);
        }
        moved
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

pub(crate) struct Evidence {
    pub(crate) run: Run,
    pub(crate) counters: crate::memory::RuntimeCounters,
    pub(crate) peak_bytes: usize,
}

pub(crate) fn evidence(
    checked: &Checked,
    modules: &[ModuleData],
    program: &Program,
    member: &Member,
    native: Option<&crate::native::NativeProgram>,
) -> Evidence {
    crate::memory::reset_runtime_counters();
    let floor = LIVE.load(Ordering::Relaxed);
    PEAK.store(floor, Ordering::Relaxed);
    let run = run(checked, modules, program, member, native);
    let peak_bytes = PEAK.load(Ordering::Relaxed) - floor;
    let counters = crate::memory::runtime_counters();
    crate::memory::stop_runtime_counters();
    Evidence {
        run,
        counters,
        peak_bytes,
    }
}

/// The operation counts of one run; level counters such as `live` carry the thread's earlier runs.
pub(crate) fn operations(counters: &crate::memory::RuntimeCounters) -> [u64; 9] {
    [
        counters.retains,
        counters.releases,
        counters.reuses,
        counters.allocations,
        counters.logical_frees,
        counters.cow_clones,
        counters.bytes_copied,
        counters.crossing_moves,
        counters.crossing_copies,
    ]
}

pub(crate) struct Timing {
    pub(crate) median: f64,
    pub(crate) min: f64,
    pub(crate) max: f64,
}

impl std::fmt::Display for Timing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:.0} [{:.0}..{:.0}]", self.median, self.min, self.max)
    }
}

pub(crate) const SAMPLES: usize = 5;

pub(crate) fn timed(mut work: impl FnMut()) -> Timing {
    work();
    let mut samples: Vec<f64> = (0..SAMPLES)
        .map(|_| {
            let started = Instant::now();
            let mut iterations = 0_u32;
            while iterations == 0 || started.elapsed() < Duration::from_millis(250) {
                work();
                iterations += 1;
            }
            started.elapsed().as_nanos() as f64 / f64::from(iterations)
        })
        .collect();
    samples.sort_by(f64::total_cmp);
    Timing {
        median: samples[SAMPLES / 2],
        min: samples[0],
        max: samples[SAMPLES - 1],
    }
}

pub(crate) fn bytecode_bytes(program: &Program) -> usize {
    let code: usize = program.bodies.iter().map(|body| body.code.len()).sum();
    let paths: usize = program.paths.iter().map(Vec::len).sum();
    let captures: usize = program.captures.iter().map(Vec::len).sum();
    let writebacks: usize = program.writebacks.iter().map(Vec::len).sum();
    let cleanups: usize = program
        .cleanups
        .iter()
        .map(|plan| plan.entries.len() + plan.vacancies.len())
        .sum();
    code * size_of::<Op>()
        + paths * size_of::<crate::vm::code::Proj>()
        + captures * size_of::<crate::vm::code::CaptureSrc>()
        + writebacks * size_of::<crate::vm::code::Writeback>()
        + cleanups * size_of::<crate::vm::code::CleanupDrop>()
}

pub(crate) fn instructions(program: &Program) -> usize {
    program.bodies.iter().map(|body| body.code.len()).sum()
}

pub(crate) fn same_code(left: &Program, right: &Program) -> bool {
    left.bodies.len() == right.bodies.len()
        && left
            .bodies
            .iter()
            .zip(&right.bodies)
            .all(|(left, right)| left.code == right.code)
}

#[test]
#[ignore = "experiment timing, run by hand with WIZZY_E56_PROGRAM"]
fn time_program() {
    let path = PathBuf::from(std::env::var_os("WIZZY_E56_PROGRAM").expect("WIZZY_E56_PROGRAM"));
    let member = Member {
        label: path.display().to_string(),
        source: Source::File(path),
        args: Vec::new(),
        files: BTreeMap::new(),
    };
    let (modules, checked, program) = compiled(&member).expect("the program compiles");
    let first = evidence(&checked, &modules, &program, &member, None);
    let timing = timed(|| {
        run(&checked, &modules, &program, &member, None);
    });
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "TIME\t{}\tns {timing}\tstdout {:?}\tretains {}\treleases {}\tallocations {}\tpeak_bytes {}",
        member.label,
        first.run.stdout.trim_end(),
        first.counters.retains,
        first.counters.releases,
        first.counters.allocations,
        first.peak_bytes
    )
    .expect("stdout");
}

fn native_of(program: &Program) -> Result<(crate::native::NativeProgram, usize), String> {
    crate::native::CODE_BYTES.set(0);
    let native = crate::native::NativeProgram::compile(program)?;
    Ok((native, crate::native::CODE_BYTES.get()))
}

fn rewrites_only_value_calls(baseline: &Program, candidate: &Program) -> bool {
    baseline.bodies.len() == candidate.bodies.len()
        && baseline
            .bodies
            .iter()
            .zip(&candidate.bodies)
            .all(|(left, right)| {
                left.code.len() == right.code.len()
                    && left.code.iter().zip(&right.code).all(|(&before, &after)| {
                        before == after
                            || matches!(
                                (before, after),
                                (
                                    Op::Call(dst, Callee::Value(reg), start, count, writebacks),
                                    Op::Call(dst_after, Callee::Known(reg_after, _), start_after, count_after, writebacks_after)
                                ) if (dst, reg, start, count, writebacks)
                                    == (dst_after, reg_after, start_after, count_after, writebacks_after)
                            )
                    })
            })
}

fn storage(program: &Program, native_bytes: usize) -> usize {
    bytecode_bytes(program)
        + program.known_calls.iter().map(Vec::len).sum::<usize>()
            * size_of::<crate::vm::code::KnownForm>()
        + native_bytes
}

#[test]
#[ignore = "experiment E-6 measurement, run by hand"]
fn measure_e6() {
    let mut out = std::io::stdout().lock();
    let only = std::env::var("WIZZY_E56_ONLY").ok();
    for member in population() {
        if only
            .as_ref()
            .is_some_and(|only| !member.label.contains(only.as_str()))
        {
            continue;
        }
        let Ok((modules, checked)) = load(&member) else {
            continue;
        };
        let Some(main) = checked.main_fn() else {
            continue;
        };
        let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
        let build = |dispatch: bool| {
            crate::vm::compile::compile_with(&checked, &units, dispatch)
                .expect("the program compiles")
        };
        let baseline = build(false);
        let candidate = build(true);
        let main_body = baseline.fns[main.0 as usize];
        let reachable = reachable_bodies(&baseline, main_body);
        let (sets, found) = sites(&baseline, main_body, &reachable);
        let rounds = sets.rounds;
        drop(sets);
        let qualifying = found.iter().filter(|site| site.qualifies()).count();
        let opportunity = qualifying > 0;
        let identical = same_code(&baseline, &candidate) && candidate.known_calls.is_empty();
        let shape = if opportunity {
            rewrites_only_value_calls(&baseline, &candidate)
                && candidate.known_calls.len() == qualifying
        } else {
            identical
        };
        let lowered = instructions(
            &crate::vm::compile::lowered(&checked, &units).expect("the program lowers"),
        );
        let optimized = instructions(&baseline);
        let work_base = lowered;
        let work_candidate = lowered + rounds * optimized;
        let (native_base, native_base_bytes) = native_of(&baseline).expect("native baseline");
        let (native_candidate, native_candidate_bytes) =
            native_of(&candidate).expect("native candidate");
        let eligibility = (0..baseline.bodies.len() as u32).all(|body| {
            native_base.supports(BodyId(body)) == native_candidate.supports(BodyId(body))
        });
        let first = [false, true].map(|dispatch| {
            let program = if dispatch { &candidate } else { &baseline };
            let one = evidence(&checked, &modules, program, &member, None);
            let two = evidence(&checked, &modules, program, &member, None);
            let deterministic =
                one.run.same(&two.run) && operations(&one.counters) == operations(&two.counters);
            (two, deterministic)
        });
        let [(base, base_det), (cand, cand_det)] = &first;
        let natively = [&baseline, &candidate].map(|program| {
            let (native, _) = native_of(program).expect("native");
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                evidence(&checked, &modules, program, &member, Some(&native))
            }))
            .ok()
        });
        let native_panics = natively.iter().map(Option::is_none).collect::<Vec<_>>();
        let [Some(native_base), Some(native_candidate)] = &natively else {
            writeln!(
                out,
                "E6PANIC	{}	native-enabled run panics (baseline, candidate) {native_panics:?}	vm observations {}	vm counters {}",
                member.label,
                base.run.same(&cand.run),
                operations(&base.counters) == operations(&cand.counters)
            )
            .expect("stdout");
            continue;
        };
        let observations = base.run.same(&cand.run)
            && native_base.run.same(&native_candidate.run)
            && native_base.run.same(&base.run);
        let counters = operations(&base.counters) == operations(&cand.counters);
        let native_counters =
            operations(&native_base.counters) == operations(&native_candidate.counters);
        let tiers_agree = operations(&native_base.counters) == operations(&base.counters);
        let compile_base = timed(|| {
            build(false);
        });
        let compile_candidate = timed(|| {
            build(true);
        });
        let mut timing = String::new();
        if opportunity {
            let first = timed(|| {
                run(&checked, &modules, &baseline, &member, None);
            });
            let with = timed(|| {
                run(&checked, &modules, &candidate, &member, None);
            });
            let second = timed(|| {
                run(&checked, &modules, &baseline, &member, None);
            });
            let calibration = (first.median - second.median).abs() / first.median;
            let base_median = f64::midpoint(first.median, second.median);
            timing = format!(
                "\tbase {first} / {second}\tcandidate {with}\tgain {:.2}%\ttolerance {:.2}%",
                100.0 * (base_median - with.median) / base_median,
                100.0 * calibration
            );
        }
        writeln!(
            out,
            "E6\t{}\t{}\tsites {qualifying}\tshape {shape}\tobservations {observations}\tcounters {counters}\tnative_counters {native_counters}\ttiers_agree_at_baseline {tiers_agree}\tdeterministic {}\tnative_eligibility {eligibility}\tretains {} releases {} allocations {}\tpeak {} / {}\tinstructions {} / {}\tstorage {} / {}\tnative_bytes {native_base_bytes} / {native_candidate_bytes}\twork {work_base} / {work_candidate} ({rounds} rounds)\tcompile {compile_base} / {compile_candidate}{timing}",
            member.label,
            if opportunity { "opportunity" } else { "control" },
            *base_det && *cand_det,
            base.counters.retains,
            base.counters.releases,
            base.counters.allocations,
            base.peak_bytes,
            cand.peak_bytes,
            optimized,
            instructions(&candidate),
            storage(&baseline, native_base_bytes),
            storage(&candidate, native_candidate_bytes),
        )
        .expect("stdout");
    }
}

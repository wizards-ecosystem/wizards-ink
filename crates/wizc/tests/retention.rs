//! What a long-lived editor session still owns after many operations; with the project fixed, retained state plateaus.
//! `WIZZY_RETENTION_SOAK=1` runs the full workload counts and prints one JSON record for `benchmarks/editor-retention`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use wizc::api::{ArenaCounts, RetainedCounts, RetainedSemanticOwners, Session};
use wizc::compiler_control::{
    CancellationHandle, CompilerLimits, CompilerProfile, CompilerRequest,
};

static LIVE: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const OUTSIDE_FILE: &str =
    include_str!("fixtures/embedded/programs/retention/retained_editor_state_plateaus-01.wzi");

const OUTSIDE_BUFFERS: [&str; 8] = [
    include_str!("fixtures/embedded/programs/retention/retained_editor_state_plateaus-02.wzi"),
    include_str!("fixtures/embedded/programs/retention/retained_editor_state_plateaus-03.wzi"),
    include_str!("fixtures/embedded/programs/retention/retained_editor_state_plateaus-04.wzi"),
    include_str!("fixtures/embedded/programs/retention/retained_editor_state_plateaus-05.wzi"),
    include_str!("fixtures/embedded/programs/retention/retained_editor_state_plateaus-06.wzi"),
    include_str!("fixtures/embedded/programs/retention/retained_editor_state_plateaus-07.wzi"),
    include_str!("fixtures/embedded/programs/retention/retained_editor_state_plateaus-08.wzi"),
    include_str!("fixtures/embedded/programs/retention/retained_editor_state_plateaus-09.wzi"),
];

/// Live allocated bytes; resident set size carries the operating system's noise.
struct Counting;

// SAFETY: atomic accounting cannot unwind; calls preserve `System`'s contract.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `GlobalAlloc` gives this method a valid layout.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller preserves `System`'s allocation and layout.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller supplies `System`'s block, layout, and new size.
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if !moved.is_null() {
            LIVE.fetch_add(new_size, Ordering::Relaxed);
            LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        moved
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `GlobalAlloc` gives this method a valid layout.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        }
        pointer
    }
}

struct Project {
    root: PathBuf,
    modules: usize,
    functions: usize,
}

impl Project {
    fn write(name: &str, modules: usize, functions: usize) -> Self {
        let root = std::env::temp_dir().join(format!(
            "wizzy-retention-{}-{name}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let src = root.join("src");
        std::fs::create_dir_all(&src).expect("scratch project directory");
        for module in 0..modules {
            std::fs::write(
                src.join(format!("lib{module}.wzi")),
                library(module, functions),
            )
            .expect("library module");
        }
        std::fs::write(src.join("main.wzi"), entry(modules)).expect("entry module");
        Self {
            root,
            modules,
            functions,
        }
    }

    fn session(&self) -> Session {
        let session = Session::open_project(&self.root).expect("the generated project checks");
        assert!(
            session.diagnostics().unwrap().is_empty(),
            "{:?}",
            session.diagnostics().unwrap()
        );
        session
    }

    fn file(session: &Session, module: usize) -> String {
        let ending = format!("lib{module}.wzi");
        session
            .files()
            .unwrap()
            .into_iter()
            .find(|file| file.replace('\\', "/").ends_with(&ending))
            .unwrap_or_else(|| panic!("project has {ending}"))
    }
}

impl Project {
    /// A same-size body for a module; digits start at 2 because editing to the text it already has is the no-op path.
    fn variant(&self, index: usize, round: usize) -> String {
        let mut source = library(index, self.functions);
        let digit = char::from(b'2' + u8::try_from(round % 8).expect("one digit"));
        let last = source
            .rfind("y - 1")
            .expect("the generated body has a constant to vary");
        source.replace_range(last + 4..last + 5, &digit.to_string());
        source
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[derive(Clone, Copy)]
struct Sample {
    operations: usize,
    live_bytes: usize,
    retained: RetainedCounts,
}

struct Measurement {
    name: &'static str,
    samples: Vec<Sample>,
    elapsed_ms: u128,
    outcomes: Option<Withdrawals>,
}

impl Measurement {
    /// The floor growth the byte rule tolerates over the window, and so the smallest sustained growth it detects.
    fn allowance(early_floor: usize) -> usize {
        early_floor / 64 + 65_536
    }

    fn second_half_operations(&self) -> usize {
        let (early, late) = self.samples.split_at(self.samples.len() / 2);
        let at = |samples: &[Sample]| samples.last().map_or(0, |sample| sample.operations);
        at(late).saturating_sub(at(early))
    }

    /// The plateau rule compares floors because bytes are bimodal: a leak raises the floor, a warm candidate does not.
    fn floors(&self) -> (usize, usize) {
        let (early, late) = self.samples.split_at(self.samples.len() / 2);
        let floor = |samples: &[Sample]| {
            samples
                .iter()
                .map(|sample| sample.live_bytes)
                .min()
                .expect("a non-empty half")
        };
        (floor(early), floor(late))
    }

    /// The same rule with no allowance; a leak stopping before the first sample leaves floors equal, so the bounds stay.
    fn owner_floors_hold(&self) -> Result<(), String> {
        let (early, late) = self.samples.split_at(self.samples.len() / 2);
        let floors = |samples: &[Sample]| {
            let mut floors = owner_dimensions(samples[0].retained);
            for sample in samples {
                for (floor, (_, value)) in floors.iter_mut().zip(owner_dimensions(sample.retained))
                {
                    floor.1 = floor.1.min(value);
                }
            }
            floors
        };
        for ((owner, first), (_, second)) in floors(early).into_iter().zip(floors(late)) {
            if second > first {
                return Err(format!(
                    "{}: retained {owner} grew with operation count: a floor of {first} over the \
                     first half, {second} over the second",
                    self.name
                ));
            }
        }
        Ok(())
    }

    fn plateaus(&self) -> Result<(), String> {
        let (early, late) = self.floors();
        let allowed = Self::allowance(early);
        if late > early + allowed {
            let per_operation = allowed.div_ceil(self.second_half_operations().max(1));
            return Err(format!(
                "{}: the retained floor grew with operation count: {early} over the first half, \
                 {late} over the second, {allowed} allowed, which is {per_operation} bytes per \
                 operation of the second half",
                self.name
            ));
        }
        self.owner_floors_hold()?;
        let first = self.samples[0].retained;
        for sample in &self.samples {
            if let Some(owner) = grown_owner(first, sample.retained) {
                return Err(format!(
                    "{}: retained {owner} left their warmed bound at {} operations: {:?} after {:?}",
                    self.name, sample.operations, sample.retained, first
                ));
            }
        }
        Ok(())
    }

    fn json(&self) -> String {
        let mut json = String::new();
        let _ = write!(
            json,
            "{{\"workload\":\"{}\",\"elapsedMs\":{},",
            self.name, self.elapsed_ms
        );
        if let Some(outcomes) = &self.outcomes {
            let _ = write!(
                json,
                "\"outcomes\":{{\"completed\":{},\"withdrawnDuringCheck\":{},\
                 \"withdrawnBeforePublication\":{}}},",
                outcomes.completed,
                outcomes.withdrawn_during_check,
                outcomes.withdrawn_before_publication
            );
        }
        json.push_str("\"samples\":[");
        for (index, sample) in self.samples.iter().enumerate() {
            let separator = if index == 0 { "" } else { "," };
            let arenas = sample.retained.arenas;
            let _ = write!(
                json,
                "{separator}{{\"operations\":{},\"liveBytes\":{},\"moduleInputs\":{},\
                 \"traitTables\":{},\"arenaTexts\":{},\"arenaSources\":{},\"arenaModules\":{},\
                 \"arenaPrograms\":{},\"arenaRoles\":{},\"arenaRoots\":{},\"arenaCacheCells\":{},\
                 \"arenaBuckets\":{},\"arenaFreeSlots\":{},\"arenaLogicalCapacity\":{}",
                sample.operations,
                sample.live_bytes,
                sample.retained.module_inputs,
                sample.retained.trait_tables,
                arenas.texts,
                arenas.sources,
                arenas.modules,
                arenas.programs,
                arenas.roles,
                arenas.roots,
                arenas.cache_cells,
                arenas.buckets,
                arenas.free_slots,
                arenas.logical_capacity,
            );
            let json_names: [&str; 21] = [
                "semanticArchives",
                "inferenceBodies",
                "inferenceRetirementBills",
                "frozenBodies",
                "linearityResults",
                "linearityRetirementBills",
                "effectResults",
                "effectRetirementBills",
                "assemblyInputs",
                "coordinateData",
                "identityBindings",
                "projections",
                "assemblyWorldAnchors",
                "namespaceAnchors",
                "projectionWorldAnchors",
                "projectionCoordinateAnchors",
                "initialCatalogs",
                "catalogFacts",
                "initialCatalogVersions",
                "catalogWorldAnchors",
                "catalogCoordinateAnchors",
            ];
            for (owner, (_, count)) in json_names
                .into_iter()
                .zip(semantic_dimensions(sample.retained.semantic))
            {
                let _ = write!(json, ",\"{owner}\":{count}");
            }
            json.push('}');
        }
        json.push_str("]}");
        json
    }
}

/// What the withdrawn edits came to, classified from each exact result and
/// from whether the withdrawal reached a running operation, never from the
/// fact of an error.
#[derive(Default, Debug)]
struct Withdrawals {
    completed: usize,
    withdrawn_during_check: usize,
    withdrawn_before_publication: usize,
}

fn live_bytes() -> usize {
    LIVE.load(Ordering::Relaxed)
}

/// Small modules on purpose: a one-token edit re-checks the whole program, so the gate pays for every function.
fn library(index: usize, functions: usize) -> String {
    let mut source = String::new();
    let _ = writeln!(source, "struct StepValue{index} {{ value: Int }}");
    let _ = writeln!(source);
    for step in 0..functions {
        let _ = writeln!(source, "pub fn step{step}(x: Int) -> Int {{");
        let _ = writeln!(
            source,
            "    let y = StepValue{index}(value: x).value + {step}"
        );
        let _ = writeln!(source, "    if y > 0 {{ y * 2 }} else {{ y - 1 }}");
        let _ = writeln!(source, "}}");
        let _ = writeln!(source);
    }
    source.pop();
    source
}

fn entry(modules: usize) -> String {
    let mut source = String::new();
    for module in 0..modules {
        let _ = writeln!(source, "import lib{module}");
    }
    let _ = writeln!(source);
    let _ = writeln!(source, "fn main() uses io {{");
    let _ = writeln!(source, "    var total = 0");
    for module in 0..modules {
        let _ = writeln!(source, "    total += lib{module}.step0({module})");
    }
    let _ = writeln!(source, "    print(\"{{total}}\")");
    let _ = writeln!(source, "}}");
    source
}

/// The owner dimension that left its warmed bound; a fixed project keeps module inputs and trait tables constant.
/// Between operations the arenas hold what the two roots own: programs differing in at most one input, each
/// input's three names, each version's four phase cells, each program's check cell, one bucket per live text or program.
fn grown_owner(first: RetainedCounts, now: RetainedCounts) -> Option<&'static str> {
    if now.module_inputs != first.module_inputs {
        return Some("module inputs");
    }
    if now.trait_tables != first.trait_tables {
        return Some("trait tables");
    }
    if now.semantic.archives > 2 {
        return Some("semantic archives");
    }
    for (owner, count) in [
        ("assembly inputs", now.semantic.assembly_inputs),
        ("coordinate data", now.semantic.coordinate_data),
        ("identity bindings", now.semantic.identity_bindings),
        (
            "assembly world anchors",
            now.semantic.assembly_world_anchors,
        ),
    ] {
        if count > now.semantic.archives {
            return Some(owner);
        }
    }
    if now.semantic.initial_catalogs > now.semantic.assembly_inputs {
        return Some("initial catalogs");
    }
    if now.semantic.catalog_facts > now.semantic.assembly_inputs {
        return Some("catalog facts");
    }
    if now.semantic.catalog_world_anchors > now.semantic.assembly_inputs {
        return Some("catalog world anchors");
    }
    if now.semantic.catalog_coordinate_anchors > now.semantic.assembly_inputs {
        return Some("catalog coordinate anchors");
    }
    if now.semantic.frozen_bodies > now.semantic.inference_bodies {
        return Some("frozen bodies");
    }
    if now.semantic.inference_retirement_bills != now.semantic.inference_bodies {
        return Some(
            if now.semantic.inference_bodies != first.semantic.inference_bodies
                && now.semantic.inference_retirement_bills
                    == first.semantic.inference_retirement_bills
            {
                "inference bodies"
            } else {
                "inference retirement bills"
            },
        );
    }
    if now.semantic.inference_retirement_bills != now.semantic.frozen_bodies {
        return Some("frozen bodies");
    }
    for (owner, bill, first_owner, first_bill, owner_name, bill_name) in [
        (
            now.semantic.linearity_results,
            now.semantic.linearity_retirement_bills,
            first.semantic.linearity_results,
            first.semantic.linearity_retirement_bills,
            "linearity results",
            "linearity retirement bills",
        ),
        (
            now.semantic.effect_results,
            now.semantic.effect_retirement_bills,
            first.semantic.effect_results,
            first.semantic.effect_retirement_bills,
            "effect results",
            "effect retirement bills",
        ),
    ] {
        if bill != owner {
            return Some(if owner != first_owner && bill == first_bill {
                owner_name
            } else {
                bill_name
            });
        }
    }
    if now.semantic.namespace_anchors > now.semantic.inference_bodies {
        return Some("namespace anchors");
    }
    for (owner, count) in [
        (
            "projection world anchors",
            now.semantic.projection_world_anchors,
        ),
        (
            "projection coordinate anchors",
            now.semantic.projection_coordinate_anchors,
        ),
    ] {
        if count > now.semantic.projections {
            return Some(owner);
        }
    }
    let first_semantic = semantic_dimensions(first.semantic);
    let current_semantic = semantic_dimensions(now.semantic);
    let archives = first.semantic.archives.max(1);
    for ((owner, first), (_, now)) in first_semantic.into_iter().zip(current_semantic) {
        let bound = first.div_ceil(archives).saturating_mul(2);
        if now > bound {
            return Some(owner);
        }
    }
    let arenas = now.arenas;
    let versions = first.module_inputs + 1;
    if arenas.roots > 2 {
        return Some("arena roots");
    }
    if arenas.roles != 0 {
        return Some("arena roles");
    }
    if arenas.programs > 2 {
        return Some("arena programs");
    }
    if arenas.sources > versions {
        return Some("arena sources");
    }
    if arenas.modules > versions {
        return Some("arena modules");
    }
    if arenas.texts > 3 * first.module_inputs + versions {
        return Some("arena texts");
    }
    if arenas.cache_cells > 4 * versions + arenas.programs {
        return Some("arena cache cells");
    }
    if arenas.buckets > arenas.texts + arenas.programs {
        return Some("arena buckets");
    }
    if arenas.logical_capacity != first.arenas.logical_capacity {
        return Some("arena logical capacity");
    }
    let live = arenas.texts
        + arenas.sources
        + arenas.modules
        + arenas.programs
        + arenas.roles
        + arenas.roots;
    if (arenas.free_slots + live) as u64 > arenas.logical_capacity {
        return Some("arena free slots");
    }
    None
}

fn semantic_dimensions(owners: RetainedSemanticOwners) -> [(&'static str, u64); 21] {
    [
        ("semantic archives", owners.archives),
        ("inference bodies", owners.inference_bodies),
        (
            "inference retirement bills",
            owners.inference_retirement_bills,
        ),
        ("frozen bodies", owners.frozen_bodies),
        ("linearity results", owners.linearity_results),
        (
            "linearity retirement bills",
            owners.linearity_retirement_bills,
        ),
        ("effect results", owners.effect_results),
        ("effect retirement bills", owners.effect_retirement_bills),
        ("assembly inputs", owners.assembly_inputs),
        ("coordinate data", owners.coordinate_data),
        ("identity bindings", owners.identity_bindings),
        ("projections", owners.projections),
        ("assembly world anchors", owners.assembly_world_anchors),
        ("namespace anchors", owners.namespace_anchors),
        ("projection world anchors", owners.projection_world_anchors),
        (
            "projection coordinate anchors",
            owners.projection_coordinate_anchors,
        ),
        ("initial catalogs", owners.initial_catalogs),
        ("catalog facts", owners.catalog_facts),
        ("initial catalog versions", owners.initial_catalog_versions),
        ("catalog world anchors", owners.catalog_world_anchors),
        (
            "catalog coordinate anchors",
            owners.catalog_coordinate_anchors,
        ),
    ]
}

fn owner_dimensions(retained: RetainedCounts) -> [(&'static str, u64); 33] {
    let arenas = retained.arenas;
    let count = |value: usize| value as u64;
    [
        ("module inputs", count(retained.module_inputs)),
        ("trait tables", count(retained.trait_tables)),
        ("arena texts", count(arenas.texts)),
        ("arena sources", count(arenas.sources)),
        ("arena modules", count(arenas.modules)),
        ("arena programs", count(arenas.programs)),
        ("arena roles", count(arenas.roles)),
        ("arena roots", count(arenas.roots)),
        ("arena cache cells", count(arenas.cache_cells)),
        ("arena buckets", count(arenas.buckets)),
        ("arena free slots", count(arenas.free_slots)),
        ("arena logical capacity", arenas.logical_capacity),
        ("semantic archives", retained.semantic.archives),
        ("inference bodies", retained.semantic.inference_bodies),
        (
            "inference retirement bills",
            retained.semantic.inference_retirement_bills,
        ),
        ("frozen bodies", retained.semantic.frozen_bodies),
        ("linearity results", retained.semantic.linearity_results),
        (
            "linearity retirement bills",
            retained.semantic.linearity_retirement_bills,
        ),
        ("effect results", retained.semantic.effect_results),
        (
            "effect retirement bills",
            retained.semantic.effect_retirement_bills,
        ),
        ("assembly inputs", retained.semantic.assembly_inputs),
        ("coordinate data", retained.semantic.coordinate_data),
        ("identity bindings", retained.semantic.identity_bindings),
        ("projections", retained.semantic.projections),
        (
            "assembly world anchors",
            retained.semantic.assembly_world_anchors,
        ),
        ("namespace anchors", retained.semantic.namespace_anchors),
        (
            "projection world anchors",
            retained.semantic.projection_world_anchors,
        ),
        (
            "projection coordinate anchors",
            retained.semantic.projection_coordinate_anchors,
        ),
        ("initial catalogs", retained.semantic.initial_catalogs),
        ("catalog facts", retained.semantic.catalog_facts),
        (
            "initial catalog versions",
            retained.semantic.initial_catalog_versions,
        ),
        (
            "catalog world anchors",
            retained.semantic.catalog_world_anchors,
        ),
        (
            "catalog coordinate anchors",
            retained.semantic.catalog_coordinate_anchors,
        ),
    ]
}

/// Samples at thirty-two intervals after a warmup of `working_set` operations or an eighth of the run, if larger.
/// A first check of each operation fills caches, and sampling that fill-up would read it as growth.
fn measure(
    name: &'static str,
    cycles: usize,
    working_set: usize,
    session: &mut Session,
    mut step: impl FnMut(&mut Session, usize),
) -> Measurement {
    let started = Instant::now();
    let warmup = (cycles / 8).max(working_set * 2).max(1);
    assert!(warmup * 2 < cycles, "{name}: too few cycles to warm up");
    let interval = ((cycles - warmup) / 32).max(1);
    // Every sample slot exists before the first sample, so the harness's storage is not measured.
    let mut samples = Vec::with_capacity((cycles - warmup).div_ceil(interval) + 1);
    let capacity = samples.capacity();
    for cycle in 0..cycles {
        step(session, cycle);
        if cycle >= warmup && (cycle - warmup).is_multiple_of(interval) {
            samples.push(Sample {
                operations: cycle + 1,
                live_bytes: live_bytes(),
                retained: session.retained(),
            });
        }
    }
    samples.push(Sample {
        operations: cycles,
        live_bytes: live_bytes(),
        retained: session.retained(),
    });
    assert_eq!(
        samples.capacity(),
        capacity,
        "{name}: the harness's sample vector grew inside the window it measures"
    );
    Measurement {
        name,
        samples,
        elapsed_ms: started.elapsed().as_millis(),
        outcomes: None,
    }
}

fn alternating_edits(project: &Project, cycles: usize) -> Measurement {
    let mut session = project.session();
    let file = Project::file(&session, 0);
    measure(
        "alternating-edits",
        cycles,
        2,
        &mut session,
        |session, cycle| {
            session
                .edit(&file, &project.variant(0, cycle % 2))
                .expect("an ordinary edit");
        },
    )
}

fn prepared_and_discarded(project: &Project, cycles: usize) -> Measurement {
    let mut session = project.session();
    let file = Project::file(&session, 0);
    measure(
        "prepared-and-discarded",
        cycles,
        8,
        &mut session,
        |session, cycle| {
            let prepared = session
                .prepare_edit(&file, &project.variant(0, cycle % 8))
                .expect("a prepared edit")
                .expect("the file is in this program");
            let _ = prepared.view().diagnostics().unwrap().len();
            drop(prepared);
        },
    )
}

fn edit_fits(session: &mut Session, file: &str, source: &str, work: u64) -> bool {
    let profile = CompilerLimits {
        work,
        ..CompilerLimits::V1
    }
    .validate()
    .expect("a smaller profile is inside V1");
    let request = CompilerRequest::new(profile);
    session
        .prepare_edit_with_request(&request, file, source)
        .is_ok()
}

/// One unit of work short of the cheapest edit, so every refusal happens partway through an edit.
/// Each source is measured twice: a second prepare finds the spare the first staged, whose cells answer its check.
fn refusal_work(project: &Project, session: &mut Session, file: &str) -> u64 {
    // The first prepare claims this file's spare input, so calibrating before it would calibrate another operation.
    assert!(edit_fits(
        session,
        file,
        &project.variant(0, 9),
        CompilerLimits::V1.work
    ));

    let mut least = u64::MAX;
    for round in 0..8 {
        for _ in 0..2 {
            let request = CompilerRequest::new(CompilerProfile::default());
            let prepared = session
                .prepare_edit_with_request(&request, file, &project.variant(0, round))
                .expect("an unconstrained edit")
                .expect("the file is in this program");
            drop(prepared);
            least = least.min(request.usage().work);
        }
    }
    least - 1
}

fn budget_failures(project: &Project, cycles: usize) -> Measurement {
    let mut session = project.session();
    let file = Project::file(&session, 0);
    let profile = CompilerLimits {
        work: refusal_work(project, &mut session, &file),
        ..CompilerLimits::V1
    }
    .validate()
    .expect("a smaller profile is inside V1");
    measure(
        "budget-failures",
        cycles,
        8,
        &mut session,
        |session, cycle| {
            let request = CompilerRequest::new(profile);
            let refused = session
                .prepare_edit_with_request(&request, &file, &project.variant(0, cycle % 8))
                .expect_err("one unit short of the cheapest edit cannot finish one");
            assert_eq!(refused.code(), "compiler-budget-exceeded");
        },
    )
}

/// One uncancelled edit's duration, so the sweep is a fraction of the work, not a spin count that differs by build.
fn edit_duration(project: &Project, session: &mut Session, file: &str) -> Duration {
    let mut shortest = Duration::MAX;
    for round in 0..8 {
        let request = CompilerRequest::new(CompilerProfile::default());
        let started = Instant::now();
        session
            .prepare_edit_with_request(&request, file, &project.variant(0, round))
            .expect("an unconstrained edit");
        shortest = shortest.min(started.elapsed());
    }
    shortest
}

/// Each request withdrawn after a different fraction of one edit's work: before, during and after the check.
/// The rendezvous starts the delay with the edit, and the loop awaits each report so a sample counts no backlog.
fn cancelled_edits(project: &Project, cycles: usize) -> Measurement {
    let mut session = project.session();
    let file = Project::file(&session, 0);
    let edit = edit_duration(project, &mut session, &file);
    let (requests, incoming) = mpsc::sync_channel::<(CancellationHandle, Duration)>(0);
    let (report, reports) = mpsc::channel::<bool>();
    let withdrawer = std::thread::spawn(move || {
        for (handle, delay) in incoming {
            let started = Instant::now();
            while started.elapsed() < delay {
                std::hint::spin_loop();
            }
            if report.send(handle.cancel()).is_err() {
                return;
            }
        }
    });
    let mut outcomes = Withdrawals::default();
    let mut measurement = measure(
        "cancelled-edits",
        cycles,
        8,
        &mut session,
        |session, cycle| {
            let request = CompilerRequest::new(CompilerProfile::default());
            let delay = edit.mul_f64(cycle as f64 % 8.0 / 4.0);
            requests
                .send((request.cancel_handle(), delay))
                .expect("the withdrawer");
            // Nothing is committed either way; publication only shows which side the withdrawal landed on.
            let checked = session
                .prepare_edit_with_request(&request, &file, &project.variant(0, cycle % 8))
                .map(|prepared| {
                    let _ = prepared.expect("the file is in this program");
                })
                .map_err(|error| error.code());
            let published = checked
                .is_ok()
                .then(|| request.try_publish().map_err(|error| error.code()));
            let reached = reports
                .recv()
                .expect("the withdrawer reports every request");
            match (checked, published, reached) {
                (Ok(()), Some(Ok(())), false) => outcomes.completed += 1,
                (Ok(()), Some(Err("compiler-cancelled")), true) => {
                    outcomes.withdrawn_before_publication += 1;
                }
                (Err("compiler-cancelled"), None, true) => outcomes.withdrawn_during_check += 1,
                other => panic!("cancelled-edits: an outcome outside the three classes: {other:?}"),
            }
        },
    );
    drop(requests);
    withdrawer.join().expect("the withdrawer");
    assert!(
        outcomes.withdrawn_during_check > 0 && outcomes.completed > 0,
        "the sweep must straddle the check: {outcomes:?}"
    );
    measurement.outcomes = Some(outcomes);
    measurement
}

fn file_cycling(project: &Project, cycles: usize) -> Measurement {
    let mut session = project.session();
    let files: Vec<String> = (0..project.modules)
        .map(|module| Project::file(&session, module))
        .collect();
    measure(
        "file-cycling",
        cycles,
        files.len(),
        &mut session,
        |session, cycle| {
            let module = cycle % files.len();
            session
                .edit(
                    &files[module],
                    &project.variant(module, cycle / files.len()),
                )
                .expect("an ordinary edit");
        },
    )
}

/// A held file's buffer commits an edit and closing reloads from disk; an unheld file's gets its own session.
fn buffer_open_and_close(project: &Project, cycles: usize) -> Measurement {
    let mut session = project.session();
    let file = Project::file(&session, 0);
    let outside = project.root.join("scratch.wzi");
    std::fs::write(&outside, OUTSIDE_FILE).expect("a file outside the project");
    let outside_key = outside.to_string_lossy().into_owned();
    measure(
        "buffer-open-close",
        cycles,
        8,
        &mut session,
        |session, cycle| {
            assert!(
                session
                    .edit(&file, &project.variant(0, cycle % 8))
                    .expect("an opened buffer")
            );
            let disk = Session::open_project(&project.root).expect("the project on disk");
            session
                .prepare_refresh(disk)
                .expect("a closed buffer")
                .commit();
            let buffer = OUTSIDE_BUFFERS[cycle % 8].to_owned();
            let anchored = Session::open_from_sources(&outside, &[(outside_key.clone(), buffer)])
                .expect("a buffer outside the project");
            let _ = anchored.diagnostics().unwrap().len();
            drop(anchored);
        },
    )
}

/// A whole session per cycle: opened, edited, dropped. Nothing may survive it.
fn session_cycles(project: &Project, cycles: usize) -> Measurement {
    let mut held = project.session();
    let file = Project::file(&held, 0);
    measure("session-cycles", cycles, 8, &mut held, |_, cycle| {
        let mut session = project.session();
        session
            .edit(&file, &project.variant(0, cycle % 8))
            .expect("an ordinary edit");
        drop(session);
    })
}

fn soak() -> bool {
    std::env::var_os("WIZZY_RETENTION_SOAK").is_some_and(|value| value != "0")
}

fn counts() -> [usize; 7] {
    if soak() {
        [100_000, 100_000, 25_000, 25_000, 50_000, 25_000, 50_000]
    } else {
        [2_000, 500, 1_000, 300, 600, 200, 200]
    }
}

#[test]
fn retained_editor_state_plateaus() {
    let [
        alternating,
        prepared,
        budget,
        cancelled,
        cycling,
        buffers,
        sessions,
    ] = counts();
    let small = Project::write("small", 8, 4);
    let wide = Project::write("wide", 100, 1);

    let measurements = [
        alternating_edits(&small, alternating),
        prepared_and_discarded(&small, prepared),
        budget_failures(&small, budget),
        cancelled_edits(&small, cancelled),
        file_cycling(&wide, cycling),
        buffer_open_and_close(&small, buffers),
        session_cycles(&small, sessions),
    ];

    println!("{{\"soak\":{},\"workloads\":[", soak());
    for (index, measurement) in measurements.iter().enumerate() {
        let separator = if index == 0 { "" } else { "," };
        println!("{separator}{}", measurement.json());
    }
    println!("]}}");

    let failures: Vec<String> = measurements
        .iter()
        .filter_map(|measurement| measurement.plateaus().err())
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Withdrawal during the check is the sweep's job, which asserts that it happened and classifies it exactly.
#[test]
fn withdrawal_is_classified_by_the_phase_it_reaches() {
    let project = Project::write("phases", 2, 2);
    let mut session = project.session();
    let file = Project::file(&session, 0);
    let before = session
        .revision(&file)
        .unwrap()
        .expect("the file is in the session");

    // Before work: the first poll refuses, nothing is prepared, the revision stands.
    let request = CompilerRequest::new(CompilerProfile::default());
    let early = request.cancel_handle();
    assert!(early.cancel());
    let refused = session
        .prepare_edit_with_request(&request, &file, &project.variant(0, 0))
        .expect_err("a withdrawn request refuses before work");
    assert_eq!(refused.code(), "compiler-cancelled");
    assert_eq!(
        request.try_publish().map_err(|error| error.code()),
        Err("compiler-cancelled")
    );
    assert_eq!(session.revision(&file).unwrap(), Some(before));
    assert!(
        !early.cancel(),
        "a stopped operation cannot be withdrawn twice"
    );

    // At publication: the withdrawal lands first, so the finished candidate is refused and discarded.
    let request = CompilerRequest::new(CompilerProfile::default());
    let handle = request.cancel_handle();
    let prepared = session
        .prepare_edit_with_request(&request, &file, &project.variant(0, 1))
        .expect("an unconstrained edit")
        .expect("the file is in this program");
    assert!(
        handle.cancel(),
        "the operation is still running after its check"
    );
    assert_eq!(
        request.try_publish().map_err(|error| error.code()),
        Err("compiler-cancelled")
    );
    drop(prepared);
    assert_eq!(session.revision(&file).unwrap(), Some(before));

    // After completion: publication wins, a late withdrawal reaches nothing, and the revision advances by one.
    let request = CompilerRequest::new(CompilerProfile::default());
    let late = request.cancel_handle();
    let prepared = session
        .prepare_edit_with_request(&request, &file, &project.variant(0, 2))
        .expect("an unconstrained edit")
        .expect("the file is in this program");
    request.try_publish().expect("a finished check publishes");
    assert!(!late.cancel(), "a published operation cannot be withdrawn");
    prepared.commit();
    assert_eq!(session.revision(&file).unwrap(), Some(before + 1));

    // Stale handles name retired operations only, never the next one.
    let request = CompilerRequest::new(CompilerProfile::default());
    let prepared = session
        .prepare_edit_with_request(&request, &file, &project.variant(0, 3))
        .expect("an unconstrained edit")
        .expect("the file is in this program");
    assert!(!early.cancel());
    assert!(!late.cancel());
    request
        .try_publish()
        .expect("the stale handles reached nothing");
    prepared.commit();
    assert_eq!(session.revision(&file).unwrap(), Some(before + 2));
}

#[test]
fn retention_projects_exercise_stored_semantic_phase_owners() {
    let project = Project::write("semantic-owners", 2, 2);
    let session = project.session();
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{:?}",
        session.diagnostics().unwrap()
    );
    let owners = session.retained().semantic;
    assert!(owners.inference_retirement_bills > 0, "{owners:?}");
    assert_eq!(owners.inference_retirement_bills, owners.inference_bodies);
    assert!(owners.initial_catalogs > 0, "{owners:?}");
    assert!(owners.catalog_facts > 0, "{owners:?}");
    assert!(owners.initial_catalog_versions > 0, "{owners:?}");
    assert!(owners.catalog_world_anchors > 0, "{owners:?}");
    assert!(owners.catalog_coordinate_anchors > 0, "{owners:?}");

    assert!(owners.linearity_results > 0, "{owners:?}");
    assert_eq!(owners.linearity_retirement_bills, owners.linearity_results);
    assert!(owners.effect_results > 0, "{owners:?}");
    assert_eq!(owners.effect_retirement_bills, owners.effect_results);
}


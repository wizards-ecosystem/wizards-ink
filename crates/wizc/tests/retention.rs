//! What a long-lived editor session still owns after many operations.
//!
//! The gate is not a byte ceiling. It is a plateau: with the live project size
//! fixed, retained bytes, owner counts and logical capacity must stop growing,
//! so nothing is proportional to how many edits have gone by, and the owner
//! counts must also stay inside the bounds the session's two versions set. The
//! default run is the fast gate; `WIZZY_RETENTION_SOAK=1` runs the full workload
//! counts and prints one JSON record for `benchmarks/editor-retention`.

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

/// Live allocated bytes, which is the quantity the plateau is about. Resident
/// set size answers a different question and answers it with the operating
/// system's noise in it.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);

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

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn live_bytes() -> usize {
    LIVE.load(Ordering::Relaxed)
}

// ---- the project under edit ----

/// Small modules on purpose: this measures what a session retains per
/// operation, not how long one check takes. A one-token edit re-checks the
/// whole program today, so every function here is one the gate pays for.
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
        let _ = writeln!(source, "import lib{module} as lib{module}");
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

    fn file(&self, session: &Session, module: usize) -> String {
        let ending = format!("lib{module}.wzi");
        session
            .files()
            .unwrap()
            .into_iter()
            .find(|file| file.replace('\\', "/").ends_with(&ending))
            .unwrap_or_else(|| panic!("project has {ending}"))
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Project {
    /// A same-size body for a module, so the live project never grows. The
    /// digits start at 2 because `1` is what the file already says, and an edit
    /// to the text a module already has is the no-op path, not an edit.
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

// ---- sampling ----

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

/// What the withdrawn edits came to, classified from each exact result and
/// from whether the withdrawal reached a running operation, never from the
/// fact of an error.
#[derive(Debug, Default)]
struct Withdrawals {
    completed: usize,
    withdrawn_during_check: usize,
    withdrawn_before_publication: usize,
}

/// The owner dimension that left its warmed bound, if any. With the live
/// project fixed, a warmed session owns a constant number of module inputs
/// and trait tables.
///
/// Between operations the arenas hold only what the session's two roots own: the active and
/// spare programs, which differ in at most one input, so the active version of every input and
/// the spare's one other version, each input's three names, the four phase cells of every
/// version and each program's check cell, and one fingerprint bucket per live text or program;
/// the rest die with a request.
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
        (
            now.semantic.reach_results,
            now.semantic.reach_retirement_bills,
            first.semantic.reach_results,
            first.semantic.reach_retirement_bills,
            "reach results",
            "reach retirement bills",
        ),
        (
            now.semantic.determinism_results,
            now.semantic.determinism_retirement_bills,
            first.semantic.determinism_results,
            first.semantic.determinism_retirement_bills,
            "determinism results",
            "determinism retirement bills",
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

/// Every owner count a sample reports, and the logical capacity, by the name
/// the gate gives it.
fn semantic_dimensions(owners: RetainedSemanticOwners) -> [(&'static str, u64); 26] {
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
        ("reach results", owners.reach_results),
        ("reach retirement bills", owners.reach_retirement_bills),
        ("determinism results", owners.determinism_results),
        (
            "determinism retirement bills",
            owners.determinism_retirement_bills,
        ),
        ("shape results", owners.shape_results),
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

fn owner_dimensions(retained: RetainedCounts) -> [(&'static str, u64); 38] {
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
        ("reach results", retained.semantic.reach_results),
        (
            "reach retirement bills",
            retained.semantic.reach_retirement_bills,
        ),
        ("determinism results", retained.semantic.determinism_results),
        (
            "determinism retirement bills",
            retained.semantic.determinism_retirement_bills,
        ),
        ("shape results", retained.semantic.shape_results),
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

impl Measurement {
    /// The floor growth the byte rule tolerates over the window, which is also
    /// the smallest sustained growth it can detect: the rule bounds growth per
    /// window, and a leak below the allowance divided by the second half's
    /// operations is invisible to it.
    fn allowance(early_floor: usize) -> usize {
        early_floor / 64 + 65_536
    }

    fn second_half_operations(&self) -> usize {
        let (early, late) = self.samples.split_at(self.samples.len() / 2);
        let at = |samples: &[Sample]| samples.last().map_or(0, |sample| sample.operations);
        at(late).saturating_sub(at(early))
    }

    /// The plateau rule: doubling the operations behind a sample must not
    /// materially raise what is retained, which needs no absolute ceiling.
    ///
    /// It compares floors, not individual samples. Retained bytes are bimodal
    /// in the workloads whose operations sometimes leave a warm candidate
    /// behind and sometimes refuse before making one, so any single sample says
    /// as much about which kind of operation it followed as about retention. A
    /// leak raises the floor of that distribution; a warm candidate does not.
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

    /// The same rule for every owner count and the logical capacity, with no
    /// allowance: one record more on the second half's floor is growth. A leak
    /// that stops growing before the first sample leaves both floors equal, so
    /// the structural bounds below stay beside this rule; they are what catches
    /// such a leak.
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
        let mut out = String::new();
        let _ = write!(
            out,
            "{{\"workload\":\"{}\",\"elapsedMs\":{},",
            self.name, self.elapsed_ms
        );
        if let Some(outcomes) = &self.outcomes {
            let _ = write!(
                out,
                "\"outcomes\":{{\"completed\":{},\"withdrawnDuringCheck\":{},\
                 \"withdrawnBeforePublication\":{}}},",
                outcomes.completed,
                outcomes.withdrawn_during_check,
                outcomes.withdrawn_before_publication
            );
        }
        out.push_str("\"samples\":[");
        for (index, sample) in self.samples.iter().enumerate() {
            let separator = if index == 0 { "" } else { "," };
            let arenas = sample.retained.arenas;
            let _ = write!(
                out,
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
            let json_names: [&str; 26] = [
                "semanticArchives",
                "inferenceBodies",
                "inferenceRetirementBills",
                "frozenBodies",
                "linearityResults",
                "linearityRetirementBills",
                "effectResults",
                "effectRetirementBills",
                "reachResults",
                "reachRetirementBills",
                "determinismResults",
                "determinismRetirementBills",
                "shapeResults",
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
                let _ = write!(out, ",\"{owner}\":{count}");
            }
            out.push('}');
        }
        out.push_str("]}");
        out
    }
}

/// Runs `step` `cycles` times, recording what the session retains at thirty-two
/// intervals over what follows the warmup.
///
/// `working_set` is how many operations it takes to touch everything the
/// workload touches; a session's first check of each of them populates caches
/// that exist to be populated, and sampling that fill-up would read it as
/// growth. The warmup is that, or an eighth of the run, whichever is larger.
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
    // Every sample slot exists before the first sample is taken, so the
    // harness's own storage is not part of what the window measures.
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

// ---- workloads ----

fn alternating_edits(project: &Project, cycles: usize) -> Measurement {
    let mut session = project.session();
    let file = project.file(&session, 0);
    measure(
        "alternating-edits",
        cycles,
        2,
        &mut session,
        |session, cycle| {
            session
                .edit(&file, project.variant(0, cycle % 2))
                .expect("an ordinary edit");
        },
    )
}

fn prepared_and_discarded(project: &Project, cycles: usize) -> Measurement {
    let mut session = project.session();
    let file = project.file(&session, 0);
    measure(
        "prepared-and-discarded",
        cycles,
        8,
        &mut session,
        |session, cycle| {
            let prepared = session
                .prepare_edit(&file, project.variant(0, cycle % 8))
                .expect("a prepared edit")
                .expect("the file is in this program");
            let _ = prepared.view().diagnostics().unwrap().len();
            drop(prepared);
        },
    )
}

fn edit_fits(session: &mut Session, file: &str, source: String, work: u64) -> bool {
    let profile = CompilerLimits {
        work,
        ..CompilerLimits::V1
    }
    .validate()
    .expect("a smaller profile is inside V1");
    let request = CompilerRequest::new(profile);
    session
        .prepare_edit_with_request(&request, file, &source)
        .is_ok()
}

/// One unit of work short of the cheapest edit the workload can make, so every
/// refusal happens partway through an edit rather than at its first charge.
///
/// Each source is measured twice, because an edit's bill depends on what the
/// session retains: the first prepare of a source checks it, and a second
/// prepare of the same source finds the version the first staged as the spare,
/// whose cells answer its check. A request's usage is exactly the least work
/// limit it fits, so the bills are read, not searched for.
fn refusal_work(project: &Project, session: &mut Session, file: &str) -> u64 {
    // The first prepare claims this file's spare input, which later ones reuse;
    // calibrating before that would calibrate a different operation.
    assert!(edit_fits(
        session,
        file,
        project.variant(0, 9),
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
    let file = project.file(&session, 0);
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
                .err()
                .expect("one unit short of the cheapest edit cannot finish one");
            assert_eq!(refused.code(), "compiler-budget-exceeded");
        },
    )
}

/// How long one uncancelled edit takes here, so the withdrawal sweep below is
/// stated as a fraction of the work rather than as a number of spins that means
/// something different in a debug build than in a release one.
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

/// Withdraws each request after a different fraction of one edit's work, so the
/// workload covers withdrawal before, during, and after the check rather than at
/// one arbitrary point of one race.
///
/// The withdrawer takes each request over a rendezvous channel immediately
/// before its edit starts, so the delay is measured from that start, and the
/// edit loop waits for its report before the sample is taken, so the withdrawer
/// never holds a backlog of handles that the sample would count. Every outcome
/// is one of three classes, and anything else fails the workload.
fn cancelled_edits(project: &Project, cycles: usize) -> Measurement {
    let mut session = project.session();
    let file = project.file(&session, 0);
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
            // Nothing is committed either way. Publication is attempted only
            // to learn which side of that boundary the withdrawal landed on.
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
                    outcomes.withdrawn_before_publication += 1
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
        .map(|module| project.file(&session, module))
        .collect();
    measure(
        "file-cycling",
        cycles,
        files.len(),
        &mut session,
        |session, cycle| {
            let module = cycle % files.len();
            session
                .edit(&files[module], project.variant(module, cycle / files.len()))
                .expect("an ordinary edit");
        },
    )
}

const OUTSIDE_FILE: &str = include_str!(
    "fixtures/embedded/programs/retention/an_outside_file_anchors_a_buffer_session-01.wzi"
);

const OUTSIDE_BUFFERS: [&str; 8] = [
    include_str!(
        "fixtures/embedded/programs/retention/a_buffer_outside_the_project_has_its_own_session-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/retention/a_buffer_outside_the_project_has_its_own_session-02.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/retention/a_buffer_outside_the_project_has_its_own_session-03.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/retention/a_buffer_outside_the_project_has_its_own_session-04.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/retention/a_buffer_outside_the_project_has_its_own_session-05.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/retention/a_buffer_outside_the_project_has_its_own_session-06.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/retention/a_buffer_outside_the_project_has_its_own_session-07.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/retention/a_buffer_outside_the_project_has_its_own_session-08.wzi"
    ),
];

/// Editor buffers opened and closed as the language service handles them. A
/// buffer over a file the program already holds is committed as an edit when
/// it opens, and closing it reloads the project from disk and refreshes the
/// session with that, replacing its graph; a buffer over a file no program
/// holds gets a session of its own, which closing drops.
fn buffer_open_and_close(project: &Project, cycles: usize) -> Measurement {
    let mut session = project.session();
    let file = project.file(&session, 0);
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
                    .edit(&file, project.variant(0, cycle % 8))
                    .expect("an opened buffer")
            );
            let disk = Session::open_project(&project.root).expect("the project on disk");
            session
                .prepare_refresh(disk)
                .expect("a closed buffer")
                .commit();
            let buffer = OUTSIDE_BUFFERS[cycle % 8].to_owned();
            let anchored = Session::open_with_sources(&outside, &[(outside_key.clone(), buffer)])
                .expect("a buffer outside the project");
            let _ = anchored.diagnostics().unwrap().len();
            drop(anchored);
        },
    )
}

/// A whole session per cycle: opened, edited, dropped. Nothing may survive it.
fn session_cycles(project: &Project, cycles: usize) -> Measurement {
    let mut held = project.session();
    let file = project.file(&held, 0);
    measure("session-cycles", cycles, 8, &mut held, |_, cycle| {
        let mut session = project.session();
        session
            .edit(&file, project.variant(0, cycle % 8))
            .expect("an ordinary edit");
        drop(session);
    })
}

// ---- the gate ----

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

/// The withdrawal phases that can be held still without a seam inside the
/// checker: before any work, at the publication boundary, and after
/// completion. Withdrawal during the check is the sweep's job above, which
/// asserts that it happened and classifies it exactly.
#[test]
fn withdrawal_is_classified_by_the_phase_it_reaches() {
    let project = Project::write("phases", 2, 2);
    let mut session = project.session();
    let file = project.file(&session, 0);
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
        .err()
        .expect("a withdrawn request refuses before work");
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

    // At publication: the check finished, the withdrawal lands first, and the
    // finished candidate is refused publication and discarded.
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

    // After completion: publication wins, a late withdrawal reaches nothing,
    // and the commit advances the revision by one.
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

/// A warmed session at every arena bound, so one more of anything trips it.
const WARMED: RetainedCounts = RetainedCounts {
    module_inputs: 10,
    trait_tables: 5,
    semantic: RetainedSemanticOwners {
        archives: 2,
        inference_bodies: 10,
        inference_retirement_bills: 10,
        frozen_bodies: 10,
        linearity_results: 10,
        linearity_retirement_bills: 10,
        effect_results: 10,
        effect_retirement_bills: 10,
        reach_results: 10,
        reach_retirement_bills: 10,
        determinism_results: 10,
        determinism_retirement_bills: 10,
        shape_results: 10,
        assembly_inputs: 2,
        coordinate_data: 2,
        identity_bindings: 2,
        projections: 10,
        assembly_world_anchors: 2,
        namespace_anchors: 10,
        projection_world_anchors: 10,
        projection_coordinate_anchors: 10,
        initial_catalogs: 2,
        catalog_facts: 2,
        initial_catalog_versions: 10,
        catalog_world_anchors: 2,
        catalog_coordinate_anchors: 2,
    },
    arenas: ArenaCounts {
        texts: 3 * 10 + 11,
        sources: 11,
        modules: 11,
        programs: 2,
        roles: 0,
        roots: 2,
        cache_cells: 4 * 11 + 2,
        buckets: 41 + 2,
        free_slots: 3,
        // Every live text, source, module, program and root, and the three free slots.
        logical_capacity: 41 + 11 + 11 + 2 + 2 + 3,
    },
};

fn synthetic(
    bytes: impl Fn(usize) -> usize,
    retained: impl Fn(usize) -> RetainedCounts,
) -> Measurement {
    Measurement {
        name: "synthetic",
        elapsed_ms: 0,
        outcomes: None,
        samples: (1..=16)
            .map(|step| Sample {
                operations: step * 1_000,
                live_bytes: bytes(step),
                retained: retained(step),
            })
            .collect(),
    }
}

/// The plateau rule has to be able to fail, or it measures nothing.
#[test]
fn the_plateau_rule_rejects_linear_growth() {
    assert!(
        synthetic(|step| step * 8 * 1_048_576, |_| WARMED)
            .plateaus()
            .is_err()
    );
    assert!(synthetic(|_| 64 * 1_048_576, |_| WARMED).plateaus().is_ok());
}

/// The byte rule's sensitivity is the allowance: a floor that rises by exactly
/// the allowance passes, one byte more fails, and the review's 16 KiB of
/// sustained growth on a 1 MiB floor is inside it. The allowance is what the
/// method documents, not a leak the gate has excluded.
#[test]
fn the_byte_rule_detects_growth_past_its_allowance_and_nothing_below_it() {
    let floor = 1_048_576;
    let allowance = Measurement::allowance(floor);
    let grown = |delta: usize| {
        synthetic(
            move |step| if step <= 8 { floor } else { floor + delta },
            |_| WARMED,
        )
    };
    assert!(grown(allowance).plateaus().is_ok());
    assert!(grown(16_384).plateaus().is_ok());
    let error = grown(allowance + 1)
        .plateaus()
        .expect_err("one byte past the allowance");
    assert!(error.contains(&format!("{allowance} allowed")), "{error}");
    assert!(
        error.contains("bytes per operation of the second half"),
        "{error}"
    );
}

type Grow = fn(&mut RetainedCounts);

/// Every owner dimension the session reports is gated, and the failure names it.
#[test]
fn every_retained_owner_dimension_is_gated() {
    let grown: [(&str, Grow); 38] = [
        ("semantic archives", |counts| counts.semantic.archives += 1),
        ("inference bodies", |counts| {
            counts.semantic.inference_bodies += 1
        }),
        ("inference retirement bills", |counts| {
            counts.semantic.inference_retirement_bills += 1
        }),
        ("frozen bodies", |counts| counts.semantic.frozen_bodies += 1),
        ("linearity results", |counts| {
            counts.semantic.linearity_results += 1
        }),
        ("effect results", |counts| {
            counts.semantic.effect_results += 1
        }),
        ("reach results", |counts| counts.semantic.reach_results += 1),
        ("determinism results", |counts| {
            counts.semantic.determinism_results += 1
        }),
        ("linearity retirement bills", |counts| {
            counts.semantic.linearity_retirement_bills += 1
        }),
        ("effect retirement bills", |counts| {
            counts.semantic.effect_retirement_bills += 1
        }),
        ("reach retirement bills", |counts| {
            counts.semantic.reach_retirement_bills += 1
        }),
        ("determinism retirement bills", |counts| {
            counts.semantic.determinism_retirement_bills += 1
        }),
        ("shape results", |counts| counts.semantic.shape_results += 1),
        ("assembly inputs", |counts| {
            counts.semantic.assembly_inputs += 1
        }),
        ("coordinate data", |counts| {
            counts.semantic.coordinate_data += 1
        }),
        ("identity bindings", |counts| {
            counts.semantic.identity_bindings += 1
        }),
        ("projections", |counts| counts.semantic.projections += 1),
        ("assembly world anchors", |counts| {
            counts.semantic.assembly_world_anchors += 1
        }),
        ("namespace anchors", |counts| {
            counts.semantic.namespace_anchors += 1
        }),
        ("projection world anchors", |counts| {
            counts.semantic.projection_world_anchors += 1
        }),
        ("projection coordinate anchors", |counts| {
            counts.semantic.projection_coordinate_anchors += 1
        }),
        ("initial catalogs", |counts| {
            counts.semantic.initial_catalogs += 1
        }),
        ("catalog facts", |counts| counts.semantic.catalog_facts += 1),
        ("initial catalog versions", |counts| {
            counts.semantic.initial_catalog_versions += 1
        }),
        ("catalog world anchors", |counts| {
            counts.semantic.catalog_world_anchors += 1
        }),
        ("catalog coordinate anchors", |counts| {
            counts.semantic.catalog_coordinate_anchors += 1
        }),
        ("module inputs", |counts| counts.module_inputs += 1),
        ("trait tables", |counts| counts.trait_tables += 1),
        ("arena texts", |counts| counts.arenas.texts += 1),
        ("arena sources", |counts| counts.arenas.sources += 1),
        ("arena modules", |counts| counts.arenas.modules += 1),
        ("arena programs", |counts| counts.arenas.programs += 1),
        ("arena roles", |counts| counts.arenas.roles = 1),
        ("arena roots", |counts| counts.arenas.roots += 1),
        ("arena cache cells", |counts| counts.arenas.cache_cells += 1),
        ("arena buckets", |counts| counts.arenas.buckets += 1),
        ("arena free slots", |counts| counts.arenas.free_slots += 1),
        ("arena logical capacity", |counts| {
            counts.arenas.logical_capacity += 1
        }),
    ];
    for (owner, grow) in grown {
        let measurement = synthetic(
            |_| 64 * 1_048_576,
            |step| {
                let mut counts = WARMED;
                if step == 16 {
                    grow(&mut counts);
                }
                counts
            },
        );
        let error = measurement.plateaus().expect_err(owner);
        assert!(error.contains(owner), "{error}");
    }
}

/// A count that rises inside its structural bound is growth all the same: the
/// session below holds one version over the first half and two over the second,
/// which the bounds allow and the floors do not.
#[test]
fn an_owner_count_that_rises_inside_its_bound_fails_the_floor_rule() {
    let lean = RetainedCounts {
        arenas: ArenaCounts {
            programs: 1,
            roots: 1,
            cache_cells: WARMED.arenas.cache_cells - 1,
            buckets: WARMED.arenas.buckets - 1,
            ..WARMED.arenas
        },
        ..WARMED
    };
    let grown = synthetic(
        |_| 64 * 1_048_576,
        |step| if step <= 8 { lean } else { WARMED },
    );
    let error = grown
        .plateaus()
        .expect_err("a second version taken mid-run");
    assert!(error.contains("grew with operation count"), "{error}");
    assert!(error.contains("arena programs"), "{error}");
    let flat = synthetic(|_| 64 * 1_048_576, |_| lean);
    assert!(flat.plateaus().is_ok());
}

/// A leak that stops growing before the first sample leaves every floor flat,
/// so only the structural bounds catch it, as they caught the review's
/// saturating leak of module versions.
#[test]
fn a_leak_that_stopped_before_the_first_sample_is_caught_by_a_bound() {
    let saturated = RetainedCounts {
        arenas: ArenaCounts {
            programs: 3,
            ..WARMED.arenas
        },
        ..WARMED
    };
    let measurement = synthetic(|_| 64 * 1_048_576, |_| saturated);
    assert!(measurement.owner_floors_hold().is_ok());
    let error = measurement
        .plateaus()
        .expect_err("three programs is one more than two versions hold");
    assert!(error.contains("left their warmed bound"), "{error}");
    assert!(error.contains("arena programs"), "{error}");
}

/// A large session that stays the same size is not growth: the wide project's
/// arenas hold the two versions of the program, bounded by the project.
#[test]
fn a_large_but_bounded_retained_state_passes() {
    let wide = RetainedCounts {
        module_inputs: 102,
        trait_tables: 5,
        semantic: WARMED.semantic,
        arenas: ArenaCounts {
            texts: 3 * 102 + 103,
            sources: 103,
            modules: 103,
            programs: 2,
            roles: 0,
            roots: 2,
            cache_cells: 4 * 103 + 2,
            buckets: 3 * 102 + 103 + 2,
            free_slots: 24,
            logical_capacity: 1024,
        },
    };
    assert!(synthetic(|_| 512 * 1_048_576, |_| wide).plateaus().is_ok());
}

#[test]
fn semantic_owner_json_reports_every_gated_dimension() {
    let owners = RetainedSemanticOwners {
        archives: 1,
        inference_bodies: 2,
        inference_retirement_bills: 2,
        frozen_bodies: 2,
        linearity_results: 3,
        linearity_retirement_bills: 3,
        effect_results: 4,
        effect_retirement_bills: 4,
        reach_results: 5,
        reach_retirement_bills: 5,
        determinism_results: 6,
        determinism_retirement_bills: 6,
        shape_results: 7,
        assembly_inputs: 8,
        coordinate_data: 9,
        identity_bindings: 10,
        projections: 11,
        assembly_world_anchors: 12,
        namespace_anchors: 13,
        projection_world_anchors: 14,
        projection_coordinate_anchors: 15,
        initial_catalogs: 16,
        catalog_facts: 17,
        initial_catalog_versions: 18,
        catalog_world_anchors: 19,
        catalog_coordinate_anchors: 20,
    };
    let value: serde_json::Value = serde_json::from_str(
        &synthetic(
            |_| 1024,
            |_| RetainedCounts {
                semantic: owners,
                ..WARMED
            },
        )
        .json(),
    )
    .unwrap();
    let names: [(&str, u64); 26] = [
        ("semanticArchives", owners.archives),
        ("inferenceBodies", owners.inference_bodies),
        (
            "inferenceRetirementBills",
            owners.inference_retirement_bills,
        ),
        ("frozenBodies", owners.frozen_bodies),
        ("linearityResults", owners.linearity_results),
        (
            "linearityRetirementBills",
            owners.linearity_retirement_bills,
        ),
        ("effectResults", owners.effect_results),
        ("effectRetirementBills", owners.effect_retirement_bills),
        ("reachResults", owners.reach_results),
        ("reachRetirementBills", owners.reach_retirement_bills),
        ("determinismResults", owners.determinism_results),
        (
            "determinismRetirementBills",
            owners.determinism_retirement_bills,
        ),
        ("shapeResults", owners.shape_results),
        ("assemblyInputs", owners.assembly_inputs),
        ("coordinateData", owners.coordinate_data),
        ("identityBindings", owners.identity_bindings),
        ("projections", owners.projections),
        ("assemblyWorldAnchors", owners.assembly_world_anchors),
        ("namespaceAnchors", owners.namespace_anchors),
        ("projectionWorldAnchors", owners.projection_world_anchors),
        (
            "projectionCoordinateAnchors",
            owners.projection_coordinate_anchors,
        ),
        ("initialCatalogs", owners.initial_catalogs),
        ("catalogFacts", owners.catalog_facts),
        ("initialCatalogVersions", owners.initial_catalog_versions),
        ("catalogWorldAnchors", owners.catalog_world_anchors),
        (
            "catalogCoordinateAnchors",
            owners.catalog_coordinate_anchors,
        ),
    ];
    for sample in value["samples"].as_array().unwrap() {
        assert_eq!(sample.as_object().unwrap().len(), 40);
        for (name, count) in names {
            assert_eq!(sample[name].as_u64(), Some(count), "{name}");
        }
        assert_eq!(
            sample["inferenceRetirementBills"],
            sample["inferenceBodies"]
        );
        assert_eq!(sample["inferenceRetirementBills"], sample["frozenBodies"]);
        assert_eq!(
            sample["determinismRetirementBills"],
            sample["determinismResults"]
        );
        assert_eq!(sample["reachRetirementBills"], sample["reachResults"]);
        assert_eq!(sample["effectRetirementBills"], sample["effectResults"]);
        assert_eq!(
            sample["linearityRetirementBills"],
            sample["linearityResults"]
        );
    }
}

#[test]
fn semantic_root_bounds_reject_leaks_that_stopped_before_sampling() {
    for owner in [
        "semantic archives",
        "assembly inputs",
        "coordinate data",
        "identity bindings",
        "assembly world anchors",
        "frozen bodies",
        "inference retirement bills",
        "namespace anchors",
        "initial catalogs",
        "catalog facts",
        "catalog world anchors",
        "catalog coordinate anchors",
    ] {
        let mut counts = WARMED;
        match owner {
            "semantic archives" => counts.semantic.archives = 3,
            "assembly inputs" => counts.semantic.assembly_inputs = 3,
            "coordinate data" => counts.semantic.coordinate_data = 3,
            "identity bindings" => counts.semantic.identity_bindings = 3,
            "assembly world anchors" => counts.semantic.assembly_world_anchors = 3,
            "frozen bodies" => counts.semantic.frozen_bodies = 11,
            "inference retirement bills" => counts.semantic.inference_retirement_bills = 11,
            "namespace anchors" => counts.semantic.namespace_anchors = 11,
            "initial catalogs" => counts.semantic.initial_catalogs = 3,
            "catalog facts" => counts.semantic.catalog_facts = 3,
            "catalog world anchors" => counts.semantic.catalog_world_anchors = 3,
            "catalog coordinate anchors" => counts.semantic.catalog_coordinate_anchors = 3,

            _ => unreachable!(),
        }
        let error = synthetic(|_| 1024, |_| counts).plateaus().expect_err(owner);
        assert!(error.contains(owner), "{error}");
    }
}

#[test]
fn semantic_owner_json_reads_each_distinct_field() {
    let owners = RetainedSemanticOwners {
        archives: 1,
        inference_bodies: 2,
        inference_retirement_bills: 3,
        frozen_bodies: 4,
        linearity_results: 5,
        linearity_retirement_bills: 6,
        effect_results: 7,
        effect_retirement_bills: 8,
        reach_results: 9,
        reach_retirement_bills: 10,
        determinism_results: 11,
        determinism_retirement_bills: 12,
        shape_results: 13,
        assembly_inputs: 14,
        coordinate_data: 15,
        identity_bindings: 16,
        projections: 17,
        assembly_world_anchors: 18,
        namespace_anchors: 19,
        projection_world_anchors: 20,
        projection_coordinate_anchors: 21,
        initial_catalogs: 22,
        catalog_facts: 23,
        initial_catalog_versions: 24,
        catalog_world_anchors: 25,
        catalog_coordinate_anchors: 26,
    };
    let value: serde_json::Value = serde_json::from_str(
        &synthetic(
            |_| 1024,
            |_| RetainedCounts {
                semantic: owners,
                ..WARMED
            },
        )
        .json(),
    )
    .unwrap();
    let names = [
        "semanticArchives",
        "inferenceBodies",
        "inferenceRetirementBills",
        "frozenBodies",
        "linearityResults",
        "linearityRetirementBills",
        "effectResults",
        "effectRetirementBills",
        "reachResults",
        "reachRetirementBills",
        "determinismResults",
        "determinismRetirementBills",
        "shapeResults",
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
    for sample in value["samples"].as_array().unwrap() {
        assert_eq!(sample.as_object().unwrap().len(), 40);
        for (index, name) in names.iter().enumerate() {
            assert_eq!(sample[name].as_u64(), Some(index as u64 + 1), "{name}");
        }
    }
}

#[test]
fn retirement_bill_bounds_reject_missing_occurrences() {
    for owner in [
        "inference bodies",
        "inference retirement bills",
        "frozen bodies",
    ] {
        let mut counts = WARMED;
        match owner {
            "inference bodies" => counts.semantic.inference_bodies -= 1,
            "inference retirement bills" => counts.semantic.inference_retirement_bills -= 1,
            "frozen bodies" => counts.semantic.frozen_bodies -= 1,
            _ => unreachable!(),
        }
        let error = synthetic(|_| 1024, |_| counts).plateaus().unwrap_err();
        let attribution = if owner == "inference bodies" {
            "frozen bodies"
        } else {
            owner
        };
        assert!(error.contains(attribution), "{error}");
    }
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
    assert!(owners.shape_results > 0, "{owners:?}");
    assert!(owners.initial_catalogs > 0, "{owners:?}");
    assert!(owners.catalog_facts > 0, "{owners:?}");
    assert!(owners.initial_catalog_versions > 0, "{owners:?}");
    assert!(owners.catalog_world_anchors > 0, "{owners:?}");
    assert!(owners.catalog_coordinate_anchors > 0, "{owners:?}");

    assert!(owners.linearity_results > 0, "{owners:?}");
    assert_eq!(owners.linearity_retirement_bills, owners.linearity_results);
    assert!(owners.effect_results > 0, "{owners:?}");
    assert_eq!(owners.effect_retirement_bills, owners.effect_results);
    assert!(owners.reach_results > 0, "{owners:?}");
    assert_eq!(owners.reach_retirement_bills, owners.reach_results);
    assert!(owners.determinism_results > 0, "{owners:?}");
    assert_eq!(
        owners.determinism_retirement_bills,
        owners.determinism_results
    );
}

#[test]
fn phase_retirement_bill_bounds_reject_both_mismatch_directions() {
    let dimensions: [(&str, Grow); 8] = [
        ("linearity results", |counts| {
            counts.semantic.linearity_results -= 1
        }),
        ("linearity retirement bills", |counts| {
            counts.semantic.linearity_retirement_bills -= 1
        }),
        ("effect results", |counts| {
            counts.semantic.effect_results -= 1
        }),
        ("effect retirement bills", |counts| {
            counts.semantic.effect_retirement_bills -= 1
        }),
        ("reach results", |counts| counts.semantic.reach_results -= 1),
        ("reach retirement bills", |counts| {
            counts.semantic.reach_retirement_bills -= 1
        }),
        ("determinism results", |counts| {
            counts.semantic.determinism_results -= 1
        }),
        ("determinism retirement bills", |counts| {
            counts.semantic.determinism_retirement_bills -= 1
        }),
    ];
    for (owner, change) in dimensions {
        let error = synthetic(
            |_| 1024,
            |step| {
                let mut counts = WARMED;
                if step == 16 {
                    change(&mut counts);
                }
                counts
            },
        )
        .plateaus()
        .unwrap_err();
        assert!(error.contains(owner), "{error}");
    }
}

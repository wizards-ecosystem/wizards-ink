//! What a long-lived editor session still owns after many operations.
//!
//! The gate is not a byte ceiling. It is a plateau: with the live project size
//! fixed, retained bytes and retained owner counts must stop growing, so nothing
//! is proportional to how many edits have gone by. The default run is the fast
//! gate; `WIZZY_RETENTION_SOAK=1` runs the full workload counts and prints one
//! JSON record for `benchmarks/editor-retention`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use wizc::api::{RetainedCounts, Session};
use wizc::compiler_control::{
    CancellationHandle, CompilerLimits, CompilerProfile, CompilerRequest,
};

/// Live allocated bytes, which is the quantity the plateau is about. Resident
/// set size answers a different question and answers it with the operating
/// system's noise in it.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if !moved.is_null() {
            LIVE.fetch_add(new_size, Ordering::Relaxed);
            LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        moved
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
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
    for step in 0..functions {
        let _ = writeln!(source, "pub fn step{index}_{step}(x: Int) -> Int {{");
        let _ = writeln!(source, "    let y = x + {step}");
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
        let _ = writeln!(source, "    total += lib{module}.step{module}_0({module})");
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
        Session::open_project(&self.root).expect("the generated project checks")
    }

    fn file(&self, session: &Session, module: usize) -> String {
        let ending = format!("lib{module}.wzi");
        session
            .files()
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
}

impl Measurement {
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

    fn plateaus(&self) -> Result<(), String> {
        let (early, late) = self.floors();
        let allowed = early / 64 + 65_536;
        if late > early + allowed {
            return Err(format!(
                "{}: the retained floor grew with operation count: {early} over the first half, \
                 {late} over the second, {allowed} allowed",
                self.name
            ));
        }
        let first = self.samples[0].retained;
        for sample in &self.samples {
            if sample.retained.spare_source_inputs > sample.retained.source_inputs
                || sample.retained.spare_program_inputs > 1
                || sample.retained.source_inputs != first.source_inputs
            {
                return Err(format!(
                    "{}: retained owner counts are unbounded at {} operations: {:?}",
                    self.name, sample.operations, sample.retained
                ));
            }
        }
        Ok(())
    }

    fn json(&self) -> String {
        let mut out = String::new();
        let _ = write!(
            out,
            "{{\"workload\":\"{}\",\"elapsedMs\":{},\"samples\":[",
            self.name, self.elapsed_ms
        );
        for (index, sample) in self.samples.iter().enumerate() {
            let separator = if index == 0 { "" } else { "," };
            let _ = write!(
                out,
                "{separator}{{\"operations\":{},\"liveBytes\":{},\"sourceInputs\":{},\
                 \"spareSourceInputs\":{},\"programInputs\":{},\"spareProgramInputs\":{},\
                 \"traitTables\":{}}}",
                sample.operations,
                sample.live_bytes,
                sample.retained.source_inputs,
                sample.retained.spare_source_inputs,
                sample.retained.program_inputs,
                sample.retained.spare_program_inputs,
                sample.retained.trait_tables,
            );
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
    let mut samples = Vec::new();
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
    Measurement {
        name,
        samples,
        elapsed_ms: started.elapsed().as_millis(),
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
            let _ = prepared.view().diagnostics().len();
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
        .prepare_edit_with_request(&request, file, source)
        .is_ok()
}

/// One unit of work short of the cheapest source the workload edits, so every
/// refusal happens partway through checking rather than at the first charge.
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
        let (mut refuses, mut fits) = (0, 1_024);
        while !edit_fits(session, file, project.variant(0, round), fits) {
            refuses = fits;
            fits = fits
                .checked_mul(2)
                .expect("an edit costs less than the whole V1 work limit");
        }
        while refuses + 1 < fits {
            let middle = refuses + (fits - refuses) / 2;
            match edit_fits(session, file, project.variant(0, round), middle) {
                true => fits = middle,
                false => refuses = middle,
            }
        }
        least = least.min(fits);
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
                .prepare_edit_with_request(&request, &file, project.variant(0, cycle % 8))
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
            .prepare_edit_with_request(&request, file, project.variant(0, round))
            .expect("an unconstrained edit");
        shortest = shortest.min(started.elapsed());
    }
    shortest
}

/// Withdraws each request after a different fraction of one edit's work, so the
/// workload covers withdrawal before, during, and after the check rather than at
/// one arbitrary point of one race.
fn cancelled_edits(project: &Project, cycles: usize) -> Measurement {
    let mut session = project.session();
    let file = project.file(&session, 0);
    let edit = edit_duration(project, &mut session, &file);
    let (sender, receiver) = mpsc::channel::<(CancellationHandle, Duration)>();
    let canceller = std::thread::spawn(move || {
        for (handle, delay) in receiver {
            let started = Instant::now();
            while started.elapsed() < delay {
                std::hint::spin_loop();
            }
            handle.cancel();
        }
    });
    let mut refused = 0usize;
    let mut completed = 0usize;
    let measurement = measure(
        "cancelled-edits",
        cycles,
        8,
        &mut session,
        |session, cycle| {
            let request = CompilerRequest::new(CompilerProfile::default());
            let delay = edit.mul_f64(cycle as f64 % 8.0 / 4.0);
            sender
                .send((request.cancel_handle(), delay))
                .expect("the canceller");
            // Committing is what must never happen; either outcome is discarded.
            match session.prepare_edit_with_request(&request, &file, project.variant(0, cycle % 8))
            {
                Ok(_) => completed += 1,
                Err(_) => refused += 1,
            }
        },
    );
    drop(sender);
    canceller.join().expect("the canceller");
    assert!(
        refused > 0 && completed > 0,
        "the sweep must straddle the work: {refused} refused, {completed} completed"
    );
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

fn counts() -> [usize; 6] {
    if soak() {
        [100_000, 100_000, 25_000, 25_000, 50_000, 50_000]
    } else {
        [2_000, 500, 1_000, 300, 600, 200]
    }
}

#[test]
fn retained_editor_state_plateaus() {
    let [alternating, prepared, budget, cancelled, cycling, sessions] = counts();
    let small = Project::write("small", 8, 4);
    let wide = Project::write("wide", 100, 1);

    let measurements = [
        alternating_edits(&small, alternating),
        prepared_and_discarded(&small, prepared),
        budget_failures(&small, budget),
        cancelled_edits(&small, cancelled),
        file_cycling(&wide, cycling),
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

/// The plateau rule has to be able to fail, or it measures nothing.
#[test]
fn the_plateau_rule_rejects_linear_growth() {
    let growing = Measurement {
        name: "synthetic",
        elapsed_ms: 0,
        samples: (1..=16)
            .map(|step| Sample {
                operations: step * 1_000,
                live_bytes: step * 8 * 1_048_576,
                retained: RetainedCounts {
                    source_inputs: 1,
                    ..RetainedCounts::default()
                },
            })
            .collect(),
    };
    assert!(growing.plateaus().is_err());

    let flat = Measurement {
        name: "synthetic",
        elapsed_ms: 0,
        samples: (1..=16)
            .map(|step| Sample {
                operations: step * 1_000,
                live_bytes: 64 * 1_048_576,
                retained: RetainedCounts {
                    source_inputs: 1,
                    ..RetainedCounts::default()
                },
            })
            .collect(),
    };
    assert!(flat.plateaus().is_ok());
}

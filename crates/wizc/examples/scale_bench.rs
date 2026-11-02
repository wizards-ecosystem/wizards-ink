//! The compiler scalability measurement behind `benchmarks/scale`: times the scale gate's session
//! operations on a generated project and prints one JSON object of single samples.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wizc::api::Session;
use wizc::check::{InferenceResult, ShapeResult};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::{QueryCounts, SemanticQueryCounts};

const GROUPS_PER_MODULE: usize = 70;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Regular,
    Irregular,
    Holes,
    Selfhost,
}

impl Shape {
    fn parse(name: &str) -> Result<Self, String> {
        match name {
            "regular" => Ok(Self::Regular),
            "irregular" => Ok(Self::Irregular),
            "holes" => Ok(Self::Holes),
            "selfhost" => Ok(Self::Selfhost),
            _ => Err("shape must be regular, irregular, holes or selfhost".into()),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Regular => "regular",
            Self::Irregular => "irregular",
            Self::Holes => "holes",
            Self::Selfhost => "selfhost",
        }
    }
}

struct Options {
    lines: usize,
    shape: Shape,
    repeats: usize,
    clients: usize,
    repository: PathBuf,
    input_checkpoint: bool,
}

#[derive(Default)]
struct SourceTotals {
    modules: usize,
    lines: usize,
    bytes: usize,
}

struct Project {
    root: PathBuf,
    sources: SourceTotals,
}

struct Probes {
    edited_file: &'static str,
    edited_text: &'static str,
    implementation_text: &'static str,
    sample_text: fn(usize) -> String,
    type_anchor: &'static str,
    fit_anchor: &'static str,
    fit_skip: &'static str,
    fit_expected: &'static str,
    rename_target: &'static str,
    rename_anchor: &'static str,
    pairing_file: &'static str,
    pairing_needle: String,
}

impl Probes {
    fn of(shape: Shape) -> Self {
        if shape == Shape::Selfhost {
            Self {
                edited_file: "/src/samples.wzi",
                edited_text: "\"arithmetic and recursion\"",
                implementation_text: "\"arithmetic and recursive calls\"",
                sample_text: |index| format!("\"arithmetic sample {index}\""),
                type_anchor: "Sample(name:",
                fit_anchor: "Sample(name:",
                fit_skip: "Sample(name: ",
                fit_expected: "String",
                rename_target: "all",
                rename_anchor: "pub fn all(",
                pairing_file: "/src/pipeline.wzi",
                pairing_needle: "Ok(answer) => lines.push(".to_string(),
            }
        } else {
            Self {
                edited_file: "/src/lib0.wzi",
                edited_text: "let y = x + 0\n",
                implementation_text: "let y = x + 1\n",
                sample_text: |index| format!("let y = x + {}\n", index + 2),
                type_anchor: "y * 2",
                fit_anchor: "step0(make0(x).id)",
                fit_skip: "step0(",
                fit_expected: "Int",
                rename_target: "step0",
                rename_anchor: "pub fn step0(",
                pairing_file: "/src/lib0.wzi",
                pairing_needle: format!("    step{}(", GROUPS_PER_MODULE - 1),
            }
        }
    }
}

struct ClientSubmission {
    client: usize,
    submitted_at: Receiver<Instant>,
    reply: SyncSender<Value>,
}

fn main() {
    let options = match options(std::env::args().skip(1)) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    println!("{}", serde_json::to_string(&run(&options)).unwrap());
}

fn input_checkpoint(
    project: &Project,
    options: &Options,
    output: &mut impl std::io::Write,
    input: &mut impl std::io::Read,
) -> std::io::Result<()> {
    let descriptor = json!([
        "wizzy-scale-input-ready",
        1,
        project.root,
        options.shape.name(),
        options.lines,
        project.sources.modules,
        project.sources.lines,
        project.sources.bytes
    ]);
    serde_json::to_writer(&mut *output, &descriptor).map_err(std::io::Error::other)?;
    output.write_all(b"\n")?;
    output.flush()?;
    let mut acknowledgment = [0; 7];
    let mut count = 0;
    while count < acknowledgment.len() {
        let read = input.read(&mut acknowledgment[count..])?;
        if read == 0 {
            break;
        }
        count += read;
    }
    if &acknowledgment[..count] != b"start\n" {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "input checkpoint requires exactly start followed by LF and EOF",
        ));
    }
    Ok(())
}

fn options(arguments: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut lines = 10_000;
    let mut shape = "regular".to_string();
    let mut repeats = 8;
    let mut clients = 4;
    let mut repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut input_checkpoint = false;
    let mut args = arguments.into_iter().peekable();
    let mut seen = std::collections::HashSet::new();
    if args.peek().is_some_and(|arg| !arg.starts_with('-')) {
        seen.insert("--lines".to_string());
        lines = args
            .next()
            .unwrap()
            .parse()
            .map_err(|_| "invalid line count")?;
    }
    while let Some(name) = args.next() {
        if !matches!(
            name.as_str(),
            "--lines"
                | "--shape"
                | "--repeats"
                | "--clients"
                | "--repository"
                | "--input-checkpoint"
        ) {
            return Err(format!("unknown option {name}"));
        }
        if !seen.insert(name.clone()) {
            return Err(format!("duplicate option {name}"));
        }
        if name == "--input-checkpoint" {
            input_checkpoint = true;
            continue;
        }
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {name}"))?;
        match name.as_str() {
            "--lines" => lines = value.parse().map_err(|_| "invalid line count")?,
            "--shape" => shape = value,
            "--repeats" => repeats = value.parse().map_err(|_| "invalid repeat count")?,
            "--clients" => clients = value.parse().map_err(|_| "invalid client count")?,
            "--repository" => repository = PathBuf::from(value),
            _ => unreachable!("a checked option name"),
        }
    }
    if lines == 0 || !(1..=1000).contains(&repeats) || !(1..=64).contains(&clients) {
        return Err("lines must be positive; repeats 1..1000; clients 1..64".into());
    }
    let shape = Shape::parse(&shape)?;
    if shape == Shape::Selfhost && !repository.join("generated/selfhost/src/main.wzi").is_file() {
        return Err("repository has no self-hosting rehearsal".into());
    }
    if !repository.join("Cargo.toml").is_file() {
        return Err("repository is not a compiler workspace".into());
    }
    Ok(Options {
        lines,
        shape,
        repeats,
        clients,
        repository,
        input_checkpoint,
    })
}

fn run(options: &Options) -> Value {
    let project = match write_project(options) {
        Ok(value) => value,
        Err(error) => return json!({"status":"harness-io-error","message":error.to_string()}),
    };
    let report = measure_project(&project, options);
    retire_project(&project, options);
    report
}

fn write_project(options: &Options) -> std::io::Result<Project> {
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(std::io::Error::other)?
        .as_nanos();
    let root = std::env::temp_dir().join(format!("wizzy-scale-{}-{created}", std::process::id()));
    if root.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "scratch path already exists",
        ));
    }
    write_project_at(options, root)
}

fn measure_project(project: &Project, options: &Options) -> Value {
    if options.input_checkpoint
        && let Err(error) = input_checkpoint(
            project,
            options,
            &mut std::io::stderr(),
            &mut std::io::stdin(),
        )
    {
        return json!({
            "schema": 2,
            "shape": options.shape.name(),
            "target_lines": options.lines,
            "root": project.root,
            "modules": project.sources.modules,
            "lines": project.sources.lines,
            "source_bytes": project.sources.bytes,
            "status": "input-checkpoint-refused",
            "message": error.to_string(),
        });
    }
    let request = new_request();
    let (opened, cold_ns) = timed_published(&request, || {
        Session::open_project_with_request(&request, &project.root)
    });
    let mut report = json!({
        "schema": 2,
        "shape": options.shape.name(),
        "target_lines": options.lines,
        "modules": project.sources.modules,
        "lines": project.sources.lines,
        "source_bytes": project.sources.bytes,
        "root": project.root,
        "cold_open_ns": cold_ns,
        "compiler_profile": format!("{:?}", CompilerProfile::default()),
        "accounting_version": CompilerProfile::default().accounting_version(),
        "cold_compiler_usage": usage(&request),
        "semantic_query_counts": Value::Null,
    });
    let mut session = match opened {
        Ok(session) => session,
        Err(error) => {
            report["cold_open"] = failure(&error);
            report["cancellation"] = cancellation(&project.root);
            return report;
        }
    };
    report["semantic_query_counts"] = semantic_counts(session.semantic_query_counts());
    report["cold_open"] = diagnostics(&session).unwrap_or_else(|error| failure(&error));
    if report["cold_open"]["errors"]
        .as_u64()
        .is_none_or(|errors| errors != 0)
    {
        report["status"] = json!("diagnostic-refusal");
        report["cancellation"] = cancellation(&project.root);
        return report;
    }
    measure_session(&mut report, &mut session, options);
    report["cancellation"] = cancellation(&project.root);
    report["status"] = json!("measured");
    report
}

// A coordinator snapshots the input after the exit, so under a checkpoint the project is its to remove.
fn retire_project(project: &Project, options: &Options) {
    if !options.input_checkpoint
        && let Err(error) = std::fs::remove_dir_all(&project.root)
    {
        eprintln!("cannot remove {}: {error}", project.root.display());
    }
}

fn write_project_at(options: &Options, root: PathBuf) -> std::io::Result<Project> {
    match write_sources(options, &root).and_then(|()| source_totals(&root)) {
        Ok(sources) => Ok(Project { root, sources }),
        Err(error) => {
            if let Err(cleanup) = std::fs::remove_dir_all(&root)
                && cleanup.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!("cannot remove {}: {cleanup}", root.display());
            }
            Err(error)
        }
    }
}

fn new_request() -> CompilerRequest {
    CompilerRequest::new(CompilerProfile::default())
}

fn timed_published<T, E: From<CompilerError>>(
    request: &CompilerRequest,
    work: impl FnOnce() -> Result<T, E>,
) -> (Result<T, E>, u128) {
    timed(|| work().and_then(|value| request.try_publish().map(|()| value).map_err(E::from)))
}

fn usage(request: &CompilerRequest) -> Value {
    let value = request.usage();
    json!({
        "operation_source_bytes": value.operation_source_bytes,
        "modules": value.modules,
        "import_edges": value.import_edges,
        "program_targets": value.program_targets,
        "work": value.work,
        "storage": value.storage,
        "diagnostics": value.diagnostics,
        "answer_bytes": value.answer_bytes,
    })
}

fn failure(error: &CompilerError) -> Value {
    json!({"status":"refused", "code":error.code(), "message":error.to_string()})
}

fn cancellation(root: &Path) -> Value {
    let request = new_request();
    let handle = request.cancel_handle();
    let root = root.to_path_buf();
    let (started_tx, started_rx) = sync_channel(0);
    let worker = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        let start = Instant::now();
        (
            Session::open_project_with_request(&request, &root)
                .and_then(|session| request.try_publish().map(|()| session))
                .map(|_| ())
                .map_err(|error| error.code()),
            start.elapsed().as_nanos(),
        )
    });
    started_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(25));
    let instant = Instant::now();
    let signalled = handle.cancel();
    match worker.join() {
        Ok((outcome, ran_ns)) => json!({
            "signalled": signalled,
            "outcome": outcome.map_or_else(|code| code, |()| "completed"),
            "answer_after_cancel_ns": instant.elapsed().as_nanos(),
            "ran_ns": ran_ns,
        }),
        Err(_) => json!({"status":"worker-panic","signalled":signalled}),
    }
}

fn semantic_counts(value: SemanticQueryCounts) -> Value {
    json!({
        "inference_executions": value.inference_executions,
        "inference_reuses": value.inference_reuses,
        "linearity_executions": value.linearity_executions,
        "linearity_reuses": value.linearity_reuses,
        "effect_executions": value.effect_executions,
        "effect_reuses": value.effect_reuses,
        "effect_iterations": value.effect_iterations,
        "effect_component_solves": value.effect_component_solves,
        "reach_executions": value.reach_executions,
        "reach_reuses": value.reach_reuses,
        "determinism_executions": value.determinism_executions,
        "determinism_reuses": value.determinism_reuses,
        "channel_shape_executions": value.shape_executions,
        "channel_shape_reuses": value.shape_reuses,
        "channel_shape_iterations": value.shape_iterations,
        "channel_shape_component_solves": value.shape_component_solves,
    })
}

fn diagnostics(session: &Session) -> Result<Value, CompilerError> {
    let request = new_request();
    let entries = session.diagnostics_with_request(&request)?;
    request.try_publish()?;
    let errors = entries
        .iter()
        .filter(|entry| entry.diagnostic.severity == wizc::diagnostics::Severity::Error)
        .count();
    let listed = entries
        .iter()
        .map(|entry| {
            json!({
                "file": entry.file,
                "code": entry.diagnostic.code,
                "severity": format!("{:?}", entry.diagnostic.severity),
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "status": "completed",
        "errors": errors,
        "compiler_usage": usage(&request),
        "diagnostics": listed,
    }))
}

fn measure_session(report: &mut Value, session: &mut Session, options: &Options) {
    let probes = Probes::of(options.shape);
    let file = file_ending(session, probes.edited_file).unwrap();
    let source = published_source(session, &file);
    let changed = source.replacen(probes.edited_text, probes.implementation_text, 1);
    assert_ne!(source, changed, "implementation edit must change source");
    let noop = edit_sample(session, &file, &source);
    report["warm_noop_edit_ns"] = noop["elapsed_ns"].clone();
    report["warm_noop_checks"] = noop["query_counts"]["check"].clone();
    report["no_op"] = noop;
    let edited = edit_sample(session, &file, &changed);
    report["function_edit_ns"] = edited["elapsed_ns"].clone();
    report["function_edit_checks"] = edited["query_counts"]["check"].clone();
    report["implementation_edit"] = edited;
    report["repeated_edits"] = repeated_edits(session, &probes, &file, &source, options.repeats);
    let current = published_source(session, &file);
    let type_offset = current.find(probes.type_anchor).unwrap() as u32;
    measure_hover(report, session, &file, type_offset);
    let fit_offset = (current.find(probes.fit_anchor).unwrap() + probes.fit_skip.len()) as u32;
    measure_completion(report, session, &file, fit_offset, probes.fit_expected);
    report["prefix_pairing"] = prefix_pairing(session, &probes, options.repeats);
    measure_holes(report, session);
    measure_format(report, session, &file, &current);
    let rename_offset = (current.find(probes.rename_anchor).unwrap() + "pub fn ".len()) as u32;
    measure_rename(report, session, &file, rename_offset, probes.rename_target);
    report["concurrent_clients"] = concurrent(
        session,
        &file,
        type_offset,
        options.clients,
        options.repeats,
    );
    measure_candidates(report, session, &file, &source);
    if options.shape != Shape::Selfhost {
        measure_structural_edits(report, session, &file, &source);
    }
    report["semantic_query_counts_total"] = semantic_counts(session.semantic_query_counts());
    report["query_counts_total"] = json!(format!("{:?}", session.query_counts()));
    report["retained_owners"] = json!(format!("{:?}", session.retained()));
}

fn write_sources(options: &Options, root: &Path) -> std::io::Result<()> {
    if options.shape == Shape::Selfhost {
        copy_tree(&options.repository.join("generated/selfhost"), root)?;
    } else {
        let sources = root.join("src");
        std::fs::create_dir_all(&sources)?;
        let modules = options.lines.div_ceil(library(0).lines().count()).max(1);
        for module in 0..modules {
            std::fs::write(
                sources.join(format!("lib{module}.wzi")),
                generated_module(options.shape, module),
            )?;
        }
        std::fs::write(sources.join("main.wzi"), entry(modules))?;
    }
    Ok(())
}

fn source_totals(root: &Path) -> std::io::Result<SourceTotals> {
    let mut totals = SourceTotals::default();
    for item in std::fs::read_dir(root)? {
        let item = item?;
        if item.file_type()?.is_dir() {
            let nested = source_totals(&item.path())?;
            totals.modules += nested.modules;
            totals.lines += nested.lines;
            totals.bytes += nested.bytes;
        } else if item
            .path()
            .extension()
            .is_some_and(|extension| extension == "wzi")
        {
            let source = std::fs::read_to_string(item.path())?;
            totals.modules += 1;
            totals.lines += source.lines().count();
            totals.bytes += source.len();
        }
    }
    Ok(totals)
}

fn timed<T>(work: impl FnOnce() -> T) -> (T, u128) {
    let started = Instant::now();
    let value = work();
    (value, started.elapsed().as_nanos())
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
        let last = GROUPS_PER_MODULE - 1;
        let _ = writeln!(source, "    total += lib{module}.chain{last}({module})");
    }
    let _ = writeln!(source, "    print(\"{{total}}\")");
    let _ = writeln!(source, "}}");
    source
}

fn file_ending(session: &Session, ending: &str) -> Option<String> {
    session
        .files()
        .unwrap()
        .into_iter()
        .find(|file| file.replace('\\', "/").ends_with(ending))
}

fn published_source(session: &Session, file: &str) -> String {
    session.source(file).unwrap().unwrap().to_string()
}

fn edit_sample(session: &mut Session, file: &str, source: &str) -> Value {
    let before = session.query_counts();
    let semantic_before = session.semantic_query_counts();
    let before_identity = identities(session);
    let before_shapes = shape_identities(session);
    let revision = session.revision(file).ok().flatten();
    let request = new_request();
    let (outcome, ns) = timed(|| {
        let Some(prepared) = session.prepare_edit_with_request(&request, file, source)? else {
            return Ok(json!({"status":"missing-file"}));
        };
        request.try_publish()?;
        prepared.commit();
        diagnostics(session)
    });
    let identity = compared_identities(
        before_identity,
        identities(session),
        before_shapes,
        shape_identities(session),
    );
    json!({
        "elapsed_ns": ns,
        "outcome": outcome.unwrap_or_else(|error| failure(&error)),
        "query_counts": query_delta(before, session.query_counts()),
        "semantic_query_counts": semantic_delta(semantic_before, session.semantic_query_counts()),
        "result_identities": identity,
        "revision_before": revision,
        "revision_after": session.revision(file).ok().flatten(),
        "compiler_usage": usage(&request),
        "compiler_usage_scope": "candidate preparation and publication; outcome.compiler_usage records the subsequent separate diagnostics request",
    })
}

fn repeated_edits(
    session: &mut Session,
    probes: &Probes,
    file: &str,
    source: &str,
    repeats: usize,
) -> Value {
    let mut raw = Vec::new();
    let mut successful = Vec::new();
    for index in 0..repeats {
        let next = source.replacen(probes.edited_text, &(probes.sample_text)(index), 1);
        let sample = edit_sample(session, file, &next);
        if sample["outcome"]["status"] == "completed" && sample["outcome"]["errors"] == 0 {
            successful.push(u128::from(sample["elapsed_ns"].as_u64().unwrap()));
        }
        raw.push(sample);
    }
    json!({
        "requested": repeats,
        "successful": successful.len(),
        "source_policy": "distinct implementation source for every sample; no alternating whole-program cache hits",
        "latency": distribution(&successful),
        "raw": raw,
    })
}

fn measure_hover(report: &mut Value, session: &Session, file: &str, offset: u32) {
    let request = new_request();
    let (shown, ns) = timed_published(&request, || {
        session.type_at_with_request(&request, file, offset)
    });
    report["type_at_ns"] = json!(ns);
    report["hover"] = type_answer(shown);
    report["hover"]["compiler_usage"] = usage(&request);
}

fn measure_completion(
    report: &mut Value,
    session: &Session,
    file: &str,
    offset: u32,
    expected: &str,
) {
    let request = new_request();
    let (fits, ns) = timed_published(&request, || {
        session.fits_with_request(&request, file, offset)
    });
    report["fits_ns"] = json!(ns);
    report["completion"] = match fits {
        Ok(Some(value)) => {
            let meaningful = value.expected == expected && !value.fits.is_empty();
            json!({
                "status": if meaningful { "completed" } else { "unexpected-answer" },
                "expected": value.expected,
                "required_expected": expected,
                "candidates": value.fits.len(),
            })
        }
        Ok(None) => json!({"status":"no-answer"}),
        Err(error) => failure(&error),
    };
    report["completion"]["compiler_usage"] = usage(&request);
}

fn prefix_pairing(session: &Session, probes: &Probes, repeats: usize) -> Value {
    let ending = probes.pairing_file;
    let needle = &probes.pairing_needle;
    let Some(file) = file_ending(session, ending) else {
        return json!({"status":"no-file","file":ending});
    };
    let source = published_source(session, &file);
    let Some(found) = source.rfind(needle) else {
        return json!({"status":"no-position","needle":needle});
    };
    let offset = (found + needle.len()) as u32;
    let revision = session.revision(&file).unwrap().unwrap();
    let mut expected = Vec::new();
    let mut prefix = Vec::new();
    let mut expected_answer = Value::Null;
    let mut prefix_answer = Value::Null;
    for _ in 0..repeats.max(1) {
        let request = new_request();
        let (answer, ns) = timed_published(&request, || {
            session.expected_type_with_request(&request, &file, offset)
        });
        match answer {
            Ok(value) => {
                expected.push(ns);
                expected_answer = json!({"status":"completed","expected_type":value,"compiler_usage":usage(&request)});
            }
            Err(error) => expected_answer = failure(&error),
        }
        let request = new_request();
        let (answer, ns) = timed_published(&request, || {
            session.prefix_typability_with_request(&request, &file, offset, revision)
        });
        match answer {
            Ok(Some(value)) => {
                prefix.push(ns);
                prefix_answer =
                    json!({"status":"completed","answer":value,"compiler_usage":usage(&request)});
            }
            Ok(None) => prefix_answer = json!({"status":"no-answer"}),
            Err(error) => prefix_answer = failure(&error),
        }
    }
    let expected_latency = distribution(&expected);
    let prefix_latency = distribution(&prefix);
    let ratio = match (
        expected_latency["p50_ns"].as_u64(),
        prefix_latency["p50_ns"].as_u64(),
    ) {
        (Some(expected), Some(prefix)) if expected > 0 => json!(prefix as f64 / expected as f64),
        _ => Value::Null,
    };
    let within = ratio.as_f64().map(|ratio| ratio <= 2.0);
    json!({
        "status": if expected.len() == prefix.len() && !prefix.is_empty() { "completed" } else { "incomplete" },
        "file": file,
        "offset": offset,
        "revision": revision,
        "sample_order": "expectedType then prefixTypability, alternating, fresh request each",
        "expected_type": {"latency": expected_latency, "last": expected_answer},
        "prefix_typability": {"latency": prefix_latency, "last": prefix_answer},
        "p50_ratio": ratio,
        "within_twice_expected_type": within,
    })
}

fn measure_holes(report: &mut Value, session: &Session) {
    let request = new_request();
    let (holes, ns) = timed_published(&request, || session.holes_with_request(&request));
    report["holes"] = holes.map_or_else(
        |error| failure(&error),
        |value| json!({"status":"completed","elapsed_ns":ns,"count":value.len()}),
    );
    report["holes"]["compiler_usage"] = usage(&request);
}

fn measure_format(report: &mut Value, session: &Session, file: &str, current: &str) {
    let request = new_request();
    let (formatted, ns) = timed_published(&request, || session.format_with_request(&request, file));
    report["format_ns"] = json!(ns);
    report["format"] = formatted.map_or_else(
        |error| json!({"status":"refused","error":format!("{error:?}")}),
        |value| json!({"status":"completed","changed":value.is_some_and(|text|text!=current)}),
    );
    report["format"]["compiler_usage"] = usage(&request);
}

fn measure_rename(report: &mut Value, session: &Session, file: &str, offset: u32, name: &str) {
    let request = new_request();
    let (renamed, ns) = timed_published(&request, || {
        session.rename_with_request(&request, file, offset, &format!("measured_{name}"))
    });
    report["rename_ns"] = json!(ns);
    report["rename"] = renamed.map_or_else(
        |error| json!({"status":"refused","error":format!("{error:?}")}),
        |change| {
            let edits = change
                .edits
                .iter()
                .map(|file| file.edits.len())
                .sum::<usize>();
            json!({
                "status": if edits > 0 { "completed" } else { "no-answer" },
                "files": change.edits.len(),
                "edits": edits,
            })
        },
    );
    report["rename"]["compiler_usage"] = usage(&request);
}

fn concurrent(session: &Session, file: &str, offset: u32, clients: usize, repeats: usize) -> Value {
    let before = session.query_counts();
    let started = Instant::now();
    let barrier = Barrier::new(clients);
    let (sender, receiver) = sync_channel::<ClientSubmission>(clients);
    let results = std::thread::scope(|scope| {
        let workers = (0..clients)
            .map(|client| {
                let sender = sender.clone();
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    client_samples(client, repeats, &sender)
                })
            })
            .collect::<Vec<_>>();
        drop(sender);
        for submission in receiver {
            serve_client(session, file, offset, submission);
        }
        workers
            .into_iter()
            .enumerate()
            .flat_map(|(client, worker)| client_result(client, worker.join()))
            .collect::<Vec<_>>()
    });
    json!({
        "ownership": "Concurrent client threads; one published Session owner; bounded channel; serialized compiler queries because Session is !Sync",
        "clients": clients,
        "repeats": repeats,
        "channel_capacity": clients,
        "wall_ns": started.elapsed().as_nanos(),
        "samples": results,
        "query_counts": query_delta(before, session.query_counts()),
    })
}

fn measure_candidates(report: &mut Value, session: &mut Session, file: &str, source: &str) {
    let revision = session.revision(file).unwrap();
    let published = published_source(session, file);
    for kind in ["cancelled", "budget-refused", "discarded"] {
        let mut limits = CompilerProfile::default().limits();
        if kind == "budget-refused" {
            limits.work = 0;
        }
        let request = CompilerRequest::new(limits.validate().unwrap());
        if kind == "cancelled" {
            request.cancel_handle().cancel();
        }
        let before = session.query_counts();
        let semantic_before = session.semantic_query_counts();
        let (outcome, ns) = timed(|| {
            session
                .prepare_edit_with_request(&request, file, source)
                .map(|candidate| {
                    let present = candidate.is_some();
                    drop(candidate);
                    present
                })
        });
        report[format!("candidate_{kind}")] = json!({
            "elapsed_ns": ns,
            "outcome": outcome.map_or_else(
                |error| failure(&error),
                |present| json!({"status":"discarded","candidate":present}),
            ),
            "source_preserved": session.source(file).unwrap() == Some(published.as_str()),
            "revision_preserved": session.revision(file).unwrap() == revision,
            "query_counts": query_delta(before, session.query_counts()),
            "semantic_query_counts": semantic_delta(semantic_before, session.semantic_query_counts()),
            "compiler_usage": usage(&request),
        });
    }
}

fn measure_structural_edits(report: &mut Value, session: &mut Session, file: &str, source: &str) {
    for (class, changed) in [
        ("exported_type", exported_type_edit(source)),
        (
            "semantic_summary",
            source.replacen(
                "pub fn step0(x: Int) -> Int {",
                "pub fn step0(x: Int) -> Int uses io {\n    print(\"summary probe\")",
                1,
            ),
        ),
        (
            "recursive_component",
            source.replacen("odd(n - 1)", "odd(n - 2)", 1),
        ),
    ] {
        if changed == source {
            report[class] = json!({
                "status": "not-applicable",
                "reason": "this shape has no mutually recursive definition component",
            });
            continue;
        }
        let restore = edit_sample(session, file, source);
        let sample = edit_sample(session, file, &changed);
        report[class] = json!({"restore":restore,"edit":sample});
    }
    let main = file_ending(session, "/src/main.wzi").unwrap();
    let original = published_source(session, &main);
    let changed = original
        .lines()
        .filter(|line| !line.contains("lib0"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    report["import_graph"] = edit_sample(session, &main, &changed);
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for item in std::fs::read_dir(from)? {
        let item = item?;
        if item.file_type()?.is_dir() {
            copy_tree(&item.path(), &to.join(item.file_name()))?;
        } else {
            std::fs::copy(item.path(), to.join(item.file_name()))?;
        }
    }
    Ok(())
}

fn library(index: usize) -> String {
    let mut source = String::new();
    for group in 0..GROUPS_PER_MODULE {
        let _ = writeln!(source, "pub struct Rec{group} {{");
        let _ = writeln!(source, "    id: Int");
        let _ = writeln!(source, "    label: String");
        let _ = writeln!(source, "}}");
        let _ = writeln!(source);
        let _ = writeln!(source, "pub fn make{group}(id: Int) -> Rec{group} {{");
        let _ = writeln!(source, "    Rec{group}(id: id, label: \"record\")");
        let _ = writeln!(source, "}}");
        let _ = writeln!(source);
        let _ = writeln!(source, "pub fn step{group}(x: Int) -> Int {{");
        let _ = writeln!(source, "    let y = x + {}", group + index);
        let _ = writeln!(source, "    if y > 0 {{ y * 2 }} else {{ y - 1 }}");
        let _ = writeln!(source, "}}");
        let _ = writeln!(source);
        let _ = writeln!(source, "pub fn chain{group}(x: Int) -> Int {{");
        match group.checked_sub(1) {
            Some(previous) => {
                let _ = writeln!(source, "    step{group}(chain{previous}(x))");
            }
            None => {
                let _ = writeln!(source, "    step{group}(make{group}(x).id)");
            }
        }
        let _ = writeln!(source, "}}");
        let _ = writeln!(source);
    }
    source.pop();
    source
}

fn generated_module(shape: Shape, module: usize) -> String {
    let mut source = library(module);
    if shape == Shape::Irregular {
        let mut imports = String::new();
        for dependency in
            (0..module).filter(|index| *index == 0 || *index + 1 == module || index % 7 == 0)
        {
            let _ = writeln!(imports, "import lib{dependency} as dep{dependency}");
        }
        if module > 0 {
            let _ = writeln!(
                source,
                "\npub fn fan_in(x: Int) -> Int {{ dep0.step0(x) + dep{} .step0(x) }}",
                module - 1
            );
        }
        source = imports + "\n" + &source;
        let _ = writeln!(
            source,
            "\npub fn even(n: Int) -> Bool {{ if n == 0 {{ true }} else {{ odd(n - 1) }} }}\npub fn odd(n: Int) -> Bool {{ if n == 0 {{ false }} else {{ even(n - 1) }} }}"
        );
    }
    if shape == Shape::Holes {
        let _ = writeln!(source, "\npub fn unfinished(x: Int) -> Int {{ ??? }}");
    }
    source
}

fn identities(session: &Session) -> Result<(Vec<InferenceResult>, Value), CompilerError> {
    identity_rows(|request| session.inference_results_with_request(request))
}

fn shape_identities(session: &Session) -> Result<(Vec<ShapeResult>, Value), CompilerError> {
    identity_rows(|request| session.shape_results_with_request(request))
}

fn compared_identities(
    before: Result<(Vec<InferenceResult>, Value), CompilerError>,
    after: Result<(Vec<InferenceResult>, Value), CompilerError>,
    before_shapes: Result<(Vec<ShapeResult>, Value), CompilerError>,
    after_shapes: Result<(Vec<ShapeResult>, Value), CompilerError>,
) -> Value {
    match (before, after, before_shapes, after_shapes) {
        (
            Ok((before, before_measurement)),
            Ok((after, after_measurement)),
            Ok((before_shapes, before_shape_measurement)),
            Ok((after_shapes, after_shape_measurement)),
        ) => {
            let mut compared = identity_comparison(&before, &after);
            compared["phases"]["channel_shape"] =
                shape_identity_comparison(&before_shapes, &after_shapes);
            compared["before_measurement"] = before_measurement;
            compared["after_measurement"] = after_measurement;
            compared["before_shape_measurement"] = before_shape_measurement;
            compared["after_shape_measurement"] = after_shape_measurement;
            compared["timing_scope"] = json!(
                "snapshot collection and comparison excluded from elapsed_ns; snapshots released here"
            );
            compared
        }
        (Err(error), _, _, _)
        | (_, Err(error), _, _)
        | (_, _, Err(error), _)
        | (_, _, _, Err(error)) => failure(&error),
    }
}

fn query_delta(before: QueryCounts, after: QueryCounts) -> Value {
    json!({
        "lex": after.lex - before.lex,
        "parse": after.parse - before.parse,
        "lower": after.lower - before.lower,
        "analyze": after.analyze - before.analyze,
        "check": after.check - before.check,
    })
}

fn semantic_delta(before: SemanticQueryCounts, after: SemanticQueryCounts) -> Value {
    let before = semantic_counts(before);
    let after = semantic_counts(after);
    Value::Object(
        after
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, value)| {
                (
                    name.clone(),
                    json!(value.as_u64().unwrap() - before[name].as_u64().unwrap()),
                )
            })
            .collect(),
    )
}

fn distribution(values: &[u128]) -> Value {
    if values.is_empty() {
        return json!({"status":"missing", "samples":[]});
    }
    let mut ordered = values.to_vec();
    ordered.sort_unstable();
    let percentile =
        |percent: usize| ordered[(percent * ordered.len()).div_ceil(100).saturating_sub(1)];
    json!({
        "samples": values,
        "minimum_ns": ordered[0],
        "p50_ns": percentile(50),
        "p95_ns": percentile(95),
        "p99_ns": percentile(99),
        "maximum_ns": ordered[ordered.len() - 1],
        "percentile_method": "nearest rank: sorted[ceil(p*N)-1]",
    })
}

fn type_answer(answer: Result<Option<String>, CompilerError>) -> Value {
    match answer {
        Ok(Some(value)) => json!({"status":"completed","type":value}),
        Ok(None) => json!({"status":"no-answer"}),
        Err(error) => failure(&error),
    }
}

fn client_samples(
    client: usize,
    repeats: usize,
    sender: &SyncSender<ClientSubmission>,
) -> Vec<Value> {
    let mut samples = Vec::new();
    for repeat in 0..repeats {
        let closed = |status: &str| json!({"client":client,"repeat":repeat,"status":status});
        let (reply, answer) = sync_channel(0);
        let (ready, submitted_at) = sync_channel(1);
        let began = Instant::now();
        let submission = ClientSubmission {
            client,
            submitted_at,
            reply,
        };
        if sender.send(submission).is_err() {
            samples.push(closed("request-channel-closed"));
            break;
        }
        let submitted = began.elapsed().as_nanos();
        if ready.send(Instant::now()).is_err() {
            samples.push(closed("submission-channel-closed"));
            break;
        }
        let Ok(mut sample) = answer.recv() else {
            samples.push(closed("reply-channel-closed"));
            break;
        };
        sample["repeat"] = json!(repeat);
        sample["end_to_end_ns"] = json!(began.elapsed().as_nanos());
        sample["submission_with_backpressure_ns"] = json!(submitted);
        samples.push(sample);
    }
    samples
}

fn serve_client(session: &Session, file: &str, offset: u32, submission: ClientSubmission) {
    let ClientSubmission {
        client,
        submitted_at,
        reply,
    } = submission;
    let Ok(submitted) = submitted_at.recv() else {
        let _ = reply.send(json!({"client":client,"status":"submission-channel-closed"}));
        return;
    };
    let queue = submitted.elapsed().as_nanos();
    let request = new_request();
    let (answer, ns) = timed_published(&request, || {
        session.type_at_with_request(&request, file, offset)
    });
    let _ = reply.send(json!({
        "client": client,
        "queue_ns": queue,
        "service_ns": ns,
        "outcome": type_answer(answer),
        "compiler_usage": usage(&request),
    }));
}

fn client_result(client: usize, result: std::thread::Result<Vec<Value>>) -> Vec<Value> {
    result.unwrap_or_else(|_| vec![json!({"client":client,"repeat":null,"status":"worker-panic"})])
}

fn exported_type_edit(source: &str) -> String {
    source.replacen("label: String", "label: Bool", 1).replacen(
        "label: \"record\"",
        "label: true",
        1,
    )
}

fn identity_rows<R>(
    query: impl FnOnce(&CompilerRequest) -> Result<Vec<R>, CompilerError>,
) -> Result<(Vec<R>, Value), CompilerError> {
    let request = new_request();
    let (rows, elapsed) = timed(|| query(&request));
    let rows = rows?;
    request.try_publish()?;
    Ok((
        rows,
        json!({"elapsed_ns":elapsed,"compiler_usage":usage(&request)}),
    ))
}

fn identity_comparison(before: &[InferenceResult], after: &[InferenceResult]) -> Value {
    let inference = phase_identity_comparison(before, after, |row| Some(&row.identity));
    let mut report = inference.clone();
    report["phases"] = json!({
        "inference":inference,
        "linearity":phase_identity_comparison(before, after, |row| row.linearity_identity.as_ref()),
        "effect":phase_identity_comparison(before, after, |row| row.effect_identity.as_ref()),
        "reach":phase_identity_comparison(before, after, |row| row.reach_identity.as_ref()),
        "determinism":phase_identity_comparison(before, after, |row| row.determinism_identity.as_ref())
    });
    report["identity"] = json!(
        "actual opaque Arc-backed result equality; one-to-one within module/name/kind, including overloads; absent optional owners reported separately"
    );
    report["retention"] = json!(
        "all explicit identity snapshots and comparison groups released before later resident-memory samples"
    );
    report
}

fn shape_identity_comparison(before: &[ShapeResult], after: &[ShapeResult]) -> Value {
    owner_identity_comparison(
        before,
        after,
        |row| (&row.module, &row.name, format!("{:?}", row.kind)),
        |row| Some(&row.identity),
    )
}

fn phase_identity_comparison<T: PartialEq>(
    before: &[InferenceResult],
    after: &[InferenceResult],
    select: fn(&InferenceResult) -> Option<&T>,
) -> Value {
    owner_identity_comparison(
        before,
        after,
        |row| (&row.module, &row.name, format!("{:?}", row.kind)),
        select,
    )
}

fn owner_identity_comparison<R, T: PartialEq>(
    before: &[R],
    after: &[R],
    key: fn(&R) -> (&str, &str, String),
    select: fn(&R) -> Option<&T>,
) -> Value {
    let mut groups = std::collections::HashMap::<_, Vec<_>>::new();
    let mut present_before = 0;
    for row in before {
        let Some(identity) = select(row) else {
            continue;
        };
        present_before += 1;
        groups.entry(key(row)).or_default().push(identity);
    }
    let mut retained = 0;
    let mut present_after = 0;
    for row in after {
        let Some(identity) = select(row) else {
            continue;
        };
        present_after += 1;
        if let Some(previous) = groups.get_mut(&key(row))
            && let Some(index) = previous.iter().position(|old| *old == identity)
        {
            previous.swap_remove(index);
            retained += 1;
        }
    }
    json!({
        "status": "completed",
        "before": present_before,
        "after": present_after,
        "absent_before": before.len() - present_before,
        "absent_after": after.len() - present_after,
        "same_immutable_result": retained,
        "unmatched_before": present_before - retained,
        "unmatched_after": present_after - retained,
    })
}

#[cfg(test)]
#[path = "scale_bench/tests.rs"]
mod tests;

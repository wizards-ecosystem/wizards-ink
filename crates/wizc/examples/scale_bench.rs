//! The compiler scalability measurement behind `benchmarks/scale`.
//!
//! Generates a synthetic project of the requested size, opens it through the
//! public session API and times the operations the roadmap's scale gate names,
//! printing one JSON object. Every number is one sample on the machine that ran
//! it; the retained records say which.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wizc::api::Session;
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

const GROUPS_PER_MODULE: usize = 70;

fn timed<T>(work: impl FnOnce() -> T) -> (T, u128) {
    let started = Instant::now();
    let value = work();
    (value, started.elapsed().as_nanos())
}

fn library(index: usize) -> String {
    let mut source = String::new();
    for group in 0..GROUPS_PER_MODULE {
        let previous = group.checked_sub(1);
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
        match previous {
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

fn exported_type_edit(source: &str) -> String {
    source.replacen("label: String", "label: Bool", 1).replacen(
        "label: \"record\"",
        "label: true",
        1,
    )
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
        let last = GROUPS_PER_MODULE - 1;
        let _ = writeln!(source, "    total += lib{module}.chain{last}({module})");
    }
    let _ = writeln!(source, "    print(\"{{total}}\")");
    let _ = writeln!(source, "}}");
    source
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Options {
    lines: usize,
    shape: String,
    repeats: usize,
    clients: usize,
    repository: PathBuf,
    input_checkpoint: bool,
}

fn options(arguments: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut result = Options {
        lines: 10_000,
        shape: "regular".into(),
        repeats: 8,
        clients: 4,
        repository: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."),
        input_checkpoint: false,
    };
    let mut args = arguments.into_iter().peekable();
    let mut seen = std::collections::HashSet::new();
    if args.peek().is_some_and(|arg| !arg.starts_with('-')) {
        seen.insert("--lines".to_string());
        result.lines = args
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
            result.input_checkpoint = true;
            continue;
        }
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {name}"))?;
        match name.as_str() {
            "--lines" => result.lines = value.parse().map_err(|_| "invalid line count")?,
            "--shape" => result.shape = value,
            "--repeats" => result.repeats = value.parse().map_err(|_| "invalid repeat count")?,
            "--clients" => result.clients = value.parse().map_err(|_| "invalid client count")?,
            "--repository" => result.repository = PathBuf::from(value),
            _ => unreachable!(),
        }
    }
    if result.lines == 0
        || !(1..=1000).contains(&result.repeats)
        || !(1..=64).contains(&result.clients)
    {
        return Err("lines must be positive; repeats 1..1000; clients 1..64".into());
    }
    if !matches!(
        result.shape.as_str(),
        "regular" | "irregular" | "holes" | "selfhost"
    ) {
        return Err("shape must be regular, irregular, holes or selfhost".into());
    }
    if result.shape == "selfhost"
        && !result
            .repository
            .join("generated/selfhost/src/main.wzi")
            .is_file()
    {
        return Err("repository has no self-hosting rehearsal".into());
    }
    if !result.repository.join("Cargo.toml").is_file() {
        return Err("repository is not a compiler workspace".into());
    }
    Ok(result)
}

struct Project {
    root: PathBuf,
    modules: usize,
    lines: usize,
    bytes: usize,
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

fn source_totals(root: &Path) -> std::io::Result<(usize, usize, usize)> {
    let (mut modules, mut lines, mut bytes) = (0, 0, 0);
    for item in std::fs::read_dir(root)? {
        let item = item?;
        if item.file_type()?.is_dir() {
            let totals = source_totals(&item.path())?;
            modules += totals.0;
            lines += totals.1;
            bytes += totals.2;
        } else if item
            .path()
            .extension()
            .is_some_and(|extension| extension == "wzi")
        {
            let source = std::fs::read_to_string(item.path())?;
            modules += 1;
            lines += source.lines().count();
            bytes += source.len();
        }
    }
    Ok((modules, lines, bytes))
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
    if options.shape == "selfhost" {
        copy_tree(&options.repository.join("generated/selfhost"), &root)?;
    } else {
        let src = root.join("src");
        std::fs::create_dir_all(&src)?;
        let modules = options.lines.div_ceil(library(0).lines().count()).max(1);
        for module in 0..modules {
            let mut source = library(module);
            if options.shape == "irregular" {
                let mut imports = String::new();
                for dependency in (0..module)
                    .filter(|index| *index == 0 || *index + 1 == module || index % 7 == 0)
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
            if options.shape == "holes" {
                let _ = writeln!(source, "\npub fn unfinished(x: Int) -> Int {{ ??? }}");
            }
            std::fs::write(src.join(format!("lib{module}.wzi")), source)?;
        }
        std::fs::write(src.join("main.wzi"), entry(modules))?;
    }
    let (modules, lines, bytes) = source_totals(&root)?;
    Ok(Project {
        root,
        modules,
        lines,
        bytes,
    })
}

fn failure(error: &CompilerError) -> Value {
    json!({"status":"refused", "code":error.code(), "message":error.to_string()})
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
        options.shape,
        options.lines,
        project.modules,
        project.lines,
        project.bytes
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

fn type_answer(answer: Result<Option<String>, CompilerError>) -> Value {
    match answer {
        Ok(Some(value)) => json!({"status":"completed","type":value}),
        Ok(None) => json!({"status":"no-answer"}),
        Err(error) => failure(&error),
    }
}

fn usage(request: &CompilerRequest) -> Value {
    let value = request.usage();
    json!({"operation_source_bytes":value.operation_source_bytes,"modules":value.modules,"import_edges":value.import_edges,"program_targets":value.program_targets,"work":value.work,"storage":value.storage,"diagnostics":value.diagnostics,"answer_bytes":value.answer_bytes})
}

macro_rules! counts {
    ($before:expr, $after:expr) => {{
        let before=$before;let after=$after;
        json!({"lex":after.lex-before.lex,"parse":after.parse-before.parse,"lower":after.lower-before.lower,"analyze":after.analyze-before.analyze,"check":after.check-before.check})
    }};
}

fn semantic_counts(value: wizc::SemanticQueryCounts) -> Value {
    json!({"inference_executions":value.inference_executions,"inference_reuses":value.inference_reuses,
        "linearity_executions":value.linearity_executions,"linearity_reuses":value.linearity_reuses,
        "effect_executions":value.effect_executions,"effect_reuses":value.effect_reuses,
        "effect_iterations":value.effect_iterations,"effect_component_solves":value.effect_component_solves,
        "reach_executions":value.reach_executions,"reach_reuses":value.reach_reuses,
        "determinism_executions":value.determinism_executions,"determinism_reuses":value.determinism_reuses,
        "channel_shape_executions":value.shape_executions,"channel_shape_reuses":value.shape_reuses,
        "channel_shape_iterations":value.shape_iterations,"channel_shape_component_solves":value.shape_component_solves})
}

fn semantic_delta(before: wizc::SemanticQueryCounts, after: wizc::SemanticQueryCounts) -> Value {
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

fn identities(
    session: &Session,
) -> Result<(Vec<wizc::check::InferenceResult>, Value), CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let (rows, elapsed) = timed(|| session.inference_results_with_request(&request));
    let rows = rows?;
    request.try_publish()?;
    Ok((
        rows,
        json!({"elapsed_ns":elapsed,"compiler_usage":usage(&request)}),
    ))
}

fn phase_identity_comparison<T: PartialEq>(
    before: &[wizc::check::InferenceResult],
    after: &[wizc::check::InferenceResult],
    select: fn(&wizc::check::InferenceResult) -> Option<&T>,
) -> Value {
    owner_identity_comparison(
        before,
        after,
        |row| (&row.module, &row.name, format!("{:?}", row.kind)),
        select,
    )
}

fn shape_identities(
    session: &Session,
) -> Result<(Vec<wizc::check::ShapeResult>, Value), CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let (rows, elapsed) = timed(|| session.shape_results_with_request(&request));
    let rows = rows?;
    request.try_publish()?;
    Ok((
        rows,
        json!({"elapsed_ns":elapsed,"compiler_usage":usage(&request)}),
    ))
}

fn shape_identity_comparison(
    before: Vec<wizc::check::ShapeResult>,
    after: Vec<wizc::check::ShapeResult>,
) -> Value {
    owner_identity_comparison(
        &before,
        &after,
        |row| (&row.module, &row.name, format!("{:?}", row.kind)),
        |row| Some(&row.identity),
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
    json!({"status":"completed","before":present_before,"after":present_after,
        "absent_before":before.len()-present_before,"absent_after":after.len()-present_after,
        "same_immutable_result":retained,"unmatched_before":present_before-retained,"unmatched_after":present_after-retained})
}

fn identity_comparison(
    before: Vec<wizc::check::InferenceResult>,
    after: Vec<wizc::check::InferenceResult>,
) -> Value {
    let inference = phase_identity_comparison(&before, &after, |row| Some(&row.identity));
    let mut report = inference.clone();
    report["phases"] = json!({
        "inference":inference,
        "linearity":phase_identity_comparison(&before, &after, |row| row.linearity_identity.as_ref()),
        "effect":phase_identity_comparison(&before, &after, |row| row.effect_identity.as_ref()),
        "reach":phase_identity_comparison(&before, &after, |row| row.reach_identity.as_ref()),
        "determinism":phase_identity_comparison(&before, &after, |row| row.determinism_identity.as_ref())
    });
    report["identity"] = json!(
        "actual opaque Arc-backed result equality; one-to-one within module/name/kind, including overloads; absent optional owners reported separately"
    );
    report["retention"] = json!(
        "all explicit identity snapshots and comparison groups released before later resident-memory samples"
    );
    report
}

fn distribution(values: &[u128]) -> Value {
    if values.is_empty() {
        return json!({"status":"missing", "samples":[]});
    }
    let mut ordered = values.to_vec();
    ordered.sort_unstable();
    let percentile = |p: usize| ordered[(p * ordered.len()).div_ceil(100).saturating_sub(1)];
    json!({"samples":values,"minimum_ns":ordered[0],"p50_ns":percentile(50),"p95_ns":percentile(95),"p99_ns":percentile(99),"maximum_ns":ordered[ordered.len()-1],"percentile_method":"nearest rank: sorted[ceil(p*N)-1]"})
}

fn diagnostics(session: &Session) -> Result<Value, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let entries = session.diagnostics_with_request(&request)?;
    request.try_publish()?;
    Ok(
        json!({"status":"completed","errors":entries.iter().filter(|entry| entry.diagnostic.severity==wizc::diagnostics::Severity::Error).count(),"compiler_usage":usage(&request),"diagnostics":entries.iter().map(|entry| json!({"file":entry.file,"code":entry.diagnostic.code,"severity":format!("{:?}",entry.diagnostic.severity)})).collect::<Vec<_>>()}),
    )
}

fn edit_sample(session: &mut Session, file: &str, source: &str) -> Value {
    let before = session.query_counts();
    let semantic_before = session.semantic_query_counts();
    let before_identity = identities(session);
    let before_shapes = shape_identities(session);
    let revision = session.revision(file).ok().flatten();
    let request = CompilerRequest::new(CompilerProfile::default());
    let (outcome, ns) = timed(|| {
        let prepared = session.prepare_edit_with_request(&request, file, source)?;
        match prepared {
            Some(prepared) => {
                request.try_publish()?;
                prepared.commit();
            }
            None => return Ok(json!({"status":"missing-file"})),
        }
        diagnostics(session)
    });
    let identity = match (
        before_identity,
        identities(session),
        before_shapes,
        shape_identities(session),
    ) {
        (
            Ok((before, before_measurement)),
            Ok((after, after_measurement)),
            Ok((before_shapes, before_shape_measurement)),
            Ok((after_shapes, after_shape_measurement)),
        ) => {
            let mut compared = identity_comparison(before, after);
            compared["phases"]["channel_shape"] =
                shape_identity_comparison(before_shapes, after_shapes);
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
    };
    json!({"elapsed_ns":ns,"outcome":outcome.unwrap_or_else(|error|failure(&error)),"query_counts":counts!(before,session.query_counts()),"semantic_query_counts":semantic_delta(semantic_before,session.semantic_query_counts()),"result_identities":identity,"revision_before":revision,"revision_after":session.revision(file).ok().flatten(),"compiler_usage":usage(&request),"compiler_usage_scope":"candidate preparation and publication; outcome.compiler_usage records the subsequent separate diagnostics request"})
}

fn cancellation(root: &Path) -> Value {
    let request = CompilerRequest::new(CompilerProfile::default());
    let handle = request.cancel_handle();
    let root = root.to_path_buf();
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0);
    let worker = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        let start = Instant::now();
        (
            Session::open_project_with_request(&request, &root)
                .and_then(|session| request.try_publish().map(|_| session))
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
        Ok((outcome, ran_ns)) => {
            json!({"signalled":signalled,"outcome":outcome.map(|_|"completed").unwrap_or_else(|code|code),"answer_after_cancel_ns":instant.elapsed().as_nanos(),"ran_ns":ran_ns})
        }
        Err(_) => json!({"status":"worker-panic","signalled":signalled}),
    }
}

fn client_result(client: usize, result: std::thread::Result<Vec<Value>>) -> Vec<Value> {
    result.unwrap_or_else(|_| vec![json!({"client":client,"repeat":null,"status":"worker-panic"})])
}

fn concurrent(session: &Session, file: &str, offset: u32, clients: usize, repeats: usize) -> Value {
    let before = session.query_counts();
    let started = Instant::now();
    let barrier = std::sync::Barrier::new(clients);
    let (sender, receiver) = std::sync::mpsc::sync_channel::<(
        usize,
        std::sync::mpsc::Receiver<Instant>,
        std::sync::mpsc::SyncSender<Value>,
    )>(clients);
    let results = std::thread::scope(|scope| {
        let workers = (0..clients)
            .map(|client| {
                let sender = sender.clone();
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    let mut samples = Vec::new();
                    for repeat in 0..repeats {
                        let (reply, answer) = std::sync::mpsc::sync_channel(0);
                        let (ready, submitted_at) = std::sync::mpsc::sync_channel(1);
                        let began = Instant::now();
                        if sender.send((client, submitted_at, reply)).is_err() {
                            samples
                                .push(json!({"client":client,"repeat":repeat,"status":"request-channel-closed"}));
                            break;
                        }
                        let submitted = began.elapsed().as_nanos();
                        if ready.send(Instant::now()).is_err() {
                            samples.push(
                                json!({"client":client,"repeat":repeat,"status":"submission-channel-closed"}),
                            );
                            break;
                        }
                        match answer.recv() {
                            Ok(mut sample) => {
                                sample["repeat"] = json!(repeat);
                                sample["end_to_end_ns"] = json!(began.elapsed().as_nanos());
                                sample["submission_with_backpressure_ns"] = json!(submitted);
                                samples.push(sample);
                            }
                            Err(_) => {
                                samples
                                    .push(json!({"client":client,"repeat":repeat,"status":"reply-channel-closed"}));
                                break;
                            }
                        }
                    }
                    samples
                })
            })
            .collect::<Vec<_>>();
        drop(sender);
        for (client, submitted, reply) in receiver {
            let Ok(submitted) = submitted.recv() else {
                let _ = reply.send(json!({"client":client,"status":"submission-channel-closed"}));
                continue;
            };
            let queue = submitted.elapsed().as_nanos();
            let request = CompilerRequest::new(CompilerProfile::default());
            let (answer, ns) = timed(|| {
                session
                    .type_at_with_request(&request, file, offset)
                    .and_then(|value| request.try_publish().map(|_| value))
            });
            let _=reply.send(json!({"client":client,"queue_ns":queue,"service_ns":ns,"outcome":type_answer(answer),"compiler_usage":usage(&request)}));
        }
        workers
            .into_iter()
            .enumerate()
            .flat_map(|(client, worker)| client_result(client, worker.join()))
            .collect::<Vec<_>>()
    });
    json!({"ownership":"Concurrent client threads; one published Session owner; bounded channel; serialized compiler queries because Session is !Sync","clients":clients,"repeats":repeats,"channel_capacity":clients,"wall_ns":started.elapsed().as_nanos(),"samples":results,"query_counts":counts!(before,session.query_counts())})
}

/// The prefix-typability answer beside `expectedType` at one between-token value
/// position of the last function of a module, sampled alternately.
fn prefix_pairing(session: &Session, options: &Options) -> Value {
    let (ending, needle) = if options.shape == "selfhost" {
        ("/src/pipeline.wzi", "Ok(answer) => lines.push(".to_string())
    } else {
        (
            "/src/lib0.wzi",
            format!("    step{}(", GROUPS_PER_MODULE - 1),
        )
    };
    let Some(file) = session
        .files()
        .unwrap()
        .into_iter()
        .find(|file| file.replace('\\', "/").ends_with(ending))
    else {
        return json!({"status":"no-file","file":ending});
    };
    let source = session.source(&file).unwrap().unwrap().to_string();
    let Some(found) = source.rfind(&needle) else {
        return json!({"status":"no-position","needle":needle});
    };
    let offset = (found + needle.len()) as u32;
    let revision = session.revision(&file).unwrap().unwrap();
    let mut expected = Vec::new();
    let mut prefix = Vec::new();
    let mut expected_answer = Value::Null;
    let mut prefix_answer = Value::Null;
    for _ in 0..options.repeats.max(1) {
        let request = CompilerRequest::new(CompilerProfile::default());
        let (answer, ns) = timed(|| {
            session
                .expected_type_with_request(&request, &file, offset)
                .and_then(|value| request.try_publish().map(|_| value))
        });
        match answer {
            Ok(value) => {
                expected.push(ns);
                expected_answer = json!({"status":"completed","expected_type":value,"compiler_usage":usage(&request)});
            }
            Err(error) => expected_answer = failure(&error),
        }
        let request = CompilerRequest::new(CompilerProfile::default());
        let (answer, ns) = timed(|| {
            session
                .prefix_typability_with_request(&request, &file, offset, revision)
                .and_then(|value| request.try_publish().map(|_| value))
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

fn run(options: &Options) -> Value {
    let project = match write_project(options) {
        Ok(value) => value,
        Err(error) => return json!({"status":"harness-io-error","message":error.to_string()}),
    };
    if options.input_checkpoint
        && let Err(error) = input_checkpoint(
            &project,
            options,
            &mut std::io::stderr(),
            &mut std::io::stdin(),
        )
    {
        return json!({"schema":2,"shape":options.shape,"target_lines":options.lines,"root":project.root,"modules":project.modules,"lines":project.lines,"source_bytes":project.bytes,"status":"input-checkpoint-refused","message":error.to_string()});
    }
    let request = CompilerRequest::new(CompilerProfile::default());
    let (opened, cold_ns) = timed(|| {
        Session::open_project_with_request(&request, &project.root)
            .and_then(|session| request.try_publish().map(|_| session))
    });
    let mut report = json!({"schema":2,"shape":options.shape,"target_lines":options.lines,"modules":project.modules,"lines":project.lines,"source_bytes":project.bytes,"root":project.root,"cold_open_ns":cold_ns,"compiler_profile":format!("{:?}",CompilerProfile::default()),"accounting_version":CompilerProfile::default().accounting_version(),"cold_compiler_usage":usage(&request),"semantic_query_counts":Value::Null});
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
    let ending = if options.shape == "selfhost" {
        "/src/samples.wzi"
    } else {
        "/src/lib0.wzi"
    };
    let file = session
        .files()
        .unwrap()
        .into_iter()
        .find(|file| file.replace('\\', "/").ends_with(ending))
        .unwrap();
    let source = session.source(&file).unwrap().unwrap().to_string();
    let changed = if options.shape == "selfhost" {
        source.replacen(
            "\"arithmetic and recursion\"",
            "\"arithmetic and recursive calls\"",
            1,
        )
    } else {
        source.replacen("let y = x + 0\n", "let y = x + 1\n", 1)
    };
    assert_ne!(source, changed, "implementation edit must change source");
    let noop = edit_sample(&mut session, &file, &source);
    report["warm_noop_edit_ns"] = noop["elapsed_ns"].clone();
    report["warm_noop_checks"] = noop["query_counts"]["check"].clone();
    report["no_op"] = noop;
    let edited = edit_sample(&mut session, &file, &changed);
    report["function_edit_ns"] = edited["elapsed_ns"].clone();
    report["function_edit_checks"] = edited["query_counts"]["check"].clone();
    report["implementation_edit"] = edited;
    let mut raw = Vec::new();
    let mut successful = Vec::new();
    for index in 0..options.repeats {
        let next = if options.shape == "selfhost" {
            source.replacen(
                "\"arithmetic and recursion\"",
                &format!("\"arithmetic sample {index}\""),
                1,
            )
        } else {
            source.replacen(
                "let y = x + 0\n",
                &format!("let y = x + {}\n", index + 2),
                1,
            )
        };
        let sample = edit_sample(&mut session, &file, &next);
        if sample["outcome"]["status"] == "completed" && sample["outcome"]["errors"] == 0 {
            successful.push(sample["elapsed_ns"].as_u64().unwrap() as u128);
        }
        raw.push(sample);
    }
    report["repeated_edits"] = json!({"requested":options.repeats,"successful":successful.len(),"source_policy":"distinct implementation source for every sample; no alternating whole-program cache hits","latency":distribution(&successful),"raw":raw});
    let current = session.source(&file).unwrap().unwrap().to_string();
    let type_offset = if options.shape == "selfhost" {
        current.find("Sample(name:").unwrap()
    } else {
        current.find("y * 2").unwrap()
    } as u32;
    let request = CompilerRequest::new(CompilerProfile::default());
    let (shown, ns) = timed(|| {
        session
            .type_at_with_request(&request, &file, type_offset)
            .and_then(|value| request.try_publish().map(|_| value))
    });
    report["type_at_ns"] = json!(ns);
    report["hover"] = type_answer(shown);
    report["hover"]["compiler_usage"] = usage(&request);
    let fit_offset = if options.shape == "selfhost" {
        current.find("Sample(name:").unwrap() + "Sample(name: ".len()
    } else {
        current.find("step0(make0(x).id)").unwrap() + "step0(".len()
    } as u32;
    let request = CompilerRequest::new(CompilerProfile::default());
    let (fits, ns) = timed(|| {
        session
            .fits_with_request(&request, &file, fit_offset)
            .and_then(|value| request.try_publish().map(|_| value))
    });
    report["fits_ns"] = json!(ns);
    report["completion"] = match fits {
        Ok(Some(value)) => {
            let expected = if options.shape == "selfhost" {
                "String"
            } else {
                "Int"
            };
            let meaningful = value.expected == expected && !value.fits.is_empty();
            json!({"status":if meaningful {"completed"} else {"unexpected-answer"},"expected":value.expected,"required_expected":expected,"candidates":value.fits.len()})
        }
        Ok(None) => json!({"status":"no-answer"}),
        Err(error) => failure(&error),
    };
    report["completion"]["compiler_usage"] = usage(&request);
    report["prefix_pairing"] = prefix_pairing(&session, options);
    let request = CompilerRequest::new(CompilerProfile::default());
    let (holes, ns) = timed(|| {
        session
            .holes_with_request(&request)
            .and_then(|value| request.try_publish().map(|_| value))
    });
    report["holes"] = holes
        .map(|value| json!({"status":"completed","elapsed_ns":ns,"count":value.len()}))
        .unwrap_or_else(|error| failure(&error));
    report["holes"]["compiler_usage"] = usage(&request);
    let request = CompilerRequest::new(CompilerProfile::default());
    let (formatted, ns) = timed(|| {
        session
            .format_with_request(&request, &file)
            .and_then(|value| request.try_publish().map(|_| value).map_err(Into::into))
    });
    report["format_ns"] = json!(ns);
    report["format"] = formatted
        .map(|value| json!({"status":"completed","changed":value.is_some_and(|text|text!=current)}))
        .unwrap_or_else(|error| json!({"status":"refused","error":format!("{error:?}")}));
    report["format"]["compiler_usage"] = usage(&request);
    let (name, rename_offset) = if options.shape == "selfhost" {
        ("all", current.find("pub fn all(").unwrap() + 7)
    } else {
        ("step0", current.find("pub fn step0(").unwrap() + 7)
    };
    let request = CompilerRequest::new(CompilerProfile::default());
    let (renamed, ns) = timed(|| {
        session
            .rename_with_request(
                &request,
                &file,
                rename_offset as u32,
                &format!("measured_{name}"),
            )
            .and_then(|value| request.try_publish().map(|_| value).map_err(Into::into))
    });
    report["rename_ns"] = json!(ns);
    report["rename"]=renamed.map(|change|{let edits=change.edits.iter().map(|file|file.edits.len()).sum::<usize>();json!({"status":if edits>0 {"completed"} else {"no-answer"},"files":change.edits.len(),"edits":edits})}).unwrap_or_else(|error|json!({"status":"refused","error":format!("{error:?}")}));
    report["rename"]["compiler_usage"] = usage(&request);
    report["concurrent_clients"] = concurrent(
        &session,
        &file,
        type_offset,
        options.clients,
        options.repeats,
    );
    let revision = session.revision(&file).unwrap();
    let published = session.source(&file).unwrap().unwrap().to_string();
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
                .prepare_edit_with_request(&request, &file, &source)
                .map(|candidate| {
                    let present = candidate.is_some();
                    drop(candidate);
                    present
                })
        });
        report[format!("candidate_{kind}")] = json!({"elapsed_ns":ns,"outcome":outcome.map(|present|json!({"status":"discarded","candidate":present})).unwrap_or_else(|error|failure(&error)),"source_preserved":session.source(&file).unwrap()==Some(published.as_str()),"revision_preserved":session.revision(&file).unwrap()==revision,"query_counts":counts!(before,session.query_counts()),"semantic_query_counts":semantic_delta(semantic_before,session.semantic_query_counts()),"compiler_usage":usage(&request)});
    }
    if options.shape != "selfhost" {
        for (class, changed) in [
            ("exported_type", exported_type_edit(&source)),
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
                report[class] = json!({"status":"not-applicable","reason":"this shape has no mutually recursive definition component"});
                continue;
            }
            let restore = edit_sample(&mut session, &file, &source);
            let sample = edit_sample(&mut session, &file, &changed);
            report[class] = json!({"restore":restore,"edit":sample});
        }
        let main = session
            .files()
            .unwrap()
            .into_iter()
            .find(|file| file.replace('\\', "/").ends_with("/src/main.wzi"))
            .unwrap();
        let original = session.source(&main).unwrap().unwrap().to_string();
        let changed = original
            .lines()
            .filter(|line| !line.contains("lib0"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        report["import_graph"] = edit_sample(&mut session, &main, &changed);
    }
    report["semantic_query_counts_total"] = semantic_counts(session.semantic_query_counts());
    report["query_counts_total"] = json!(format!("{:?}", session.query_counts()));
    report["retained_owners"] = json!(format!("{:?}", session.retained()));
    report["cancellation"] = cancellation(&project.root);
    report["status"] = json!("measured");
    report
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn options_validate_every_surface() {
        let parse = |args: &[&str]| options(args.iter().map(|arg| (*arg).to_string()));
        assert!(parse(&["--input-checkpoint"]).unwrap().input_checkpoint);
        assert!(!parse(&[]).unwrap().input_checkpoint);
        assert_eq!(
            parse(&["100000", "--shape", "holes", "--clients", "2"])
                .unwrap()
                .lines,
            100000
        );
        for args in [
            vec!["--unknown", "1"],
            vec!["--lines", "0"],
            vec!["--clients", "0"],
            vec!["--repeats", "1001"],
            vec!["--shape", "unknown"],
            vec!["--shape"],
            vec!["--clients", "2", "--clients", "3"],
            vec!["1000", "--lines", "2000"],
            vec!["--input-checkpoint", "--input-checkpoint"],
            vec!["--input-checkpoint", "true"],
        ] {
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn input_checkpoint_requires_complete_flush_and_exact_bounded_acknowledgment() {
        let options = options(Vec::new()).unwrap();
        let project = Project {
            root: PathBuf::from("prepared"),
            modules: 1,
            lines: 2,
            bytes: 3,
        };
        for acknowledgment in [
            b"start\n".as_slice(),
            b"",
            b"start",
            b"start\r\n",
            b"start\nextra",
            b" start\n",
        ] {
            let mut output = Vec::new();
            let mut input = std::io::Cursor::new(acknowledgment);
            let result = input_checkpoint(&project, &options, &mut output, &mut input);
            assert_eq!(result.is_ok(), acknowledgment == b"start\n");
            assert_eq!(output.last(), Some(&b'\n'));
            assert_eq!(
                serde_json::from_slice::<Value>(&output).unwrap(),
                json!([
                    "wizzy-scale-input-ready",
                    1,
                    "prepared",
                    "regular",
                    10000,
                    1,
                    2,
                    3
                ])
            );
            assert!(input.position() <= 7);
        }
    }

    #[test]
    fn input_checkpoint_io_failure_and_panic_precede_acknowledgment() {
        struct BrokenIo(bool);
        impl std::io::Write for BrokenIo {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                if self.0 {
                    Ok(data.len())
                } else {
                    Err(std::io::Error::other("write"))
                }
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::other("flush"))
            }
        }
        impl std::io::Read for BrokenIo {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                if self.0 {
                    panic!("input checkpoint stop")
                }
                Err(std::io::Error::other("read"))
            }
        }
        let options = options(Vec::new()).unwrap();
        let project = Project {
            root: PathBuf::from("prepared"),
            modules: 1,
            lines: 2,
            bytes: 3,
        };
        for flushed in [false, true] {
            let mut input = std::io::Cursor::new(b"start\n");
            assert!(
                input_checkpoint(&project, &options, &mut BrokenIo(flushed), &mut input).is_err()
            );
            assert_eq!(input.position(), 0);
        }
        assert!(
            input_checkpoint(&project, &options, &mut Vec::new(), &mut BrokenIo(false)).is_err()
        );
        assert!(
            std::panic::catch_unwind(|| input_checkpoint(
                &project,
                &options,
                &mut Vec::new(),
                &mut BrokenIo(true)
            ))
            .is_err()
        );
    }
    #[test]
    fn percentile_samples_preserve_raw_order_and_missing_is_not_zero() {
        let value = distribution(&[9, 1, 7, 3]);
        assert_eq!(value["samples"], json!([9, 1, 7, 3]));
        assert_eq!(value["p50_ns"], 3);
        assert_eq!(value["p95_ns"], 9);
        assert_eq!(distribution(&[])["status"], "missing");
    }
    #[test]
    fn compiler_refusal_has_no_success_latency() {
        assert_eq!(type_answer(Ok(None))["status"], "no-answer");
        assert_eq!(type_answer(Ok(Some("Int".into())))["status"], "completed");
        assert_eq!(failure(&CompilerError::Cancelled)["status"], "refused");
        assert!(
            failure(&CompilerError::Cancelled)
                .get("elapsed_ns")
                .is_none()
        );
    }

    #[test]
    fn measured_edit_and_shared_clients_preserve_failure_boundaries() {
        let request = CompilerRequest::new(CompilerProfile::default());
        let source = "fn answer() -> Int { 1 }\nfn main() { let _ = answer() }\n";
        let mut session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
        let edit = edit_sample(
            &mut session,
            "main.wzi",
            "fn answer() -> Int { 2 }\nfn main() { let _ = answer() }\n",
        );
        assert_eq!(edit["outcome"]["errors"], 0);
        assert_eq!(edit["query_counts"]["check"], 1);
        assert_eq!(edit["semantic_query_counts"]["inference_executions"], 1);
        assert!(
            edit["semantic_query_counts"]["inference_reuses"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert_eq!(edit["result_identities"]["status"], "completed");
        assert!(
            edit["result_identities"]["same_immutable_result"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert_eq!(edit["result_identities"]["unmatched_after"], 1);
        for phase in ["inference", "linearity", "effect", "reach", "determinism"] {
            let counts = &edit["semantic_query_counts"];
            assert_eq!(counts[format!("{phase}_executions")], 1);
            assert!(counts[format!("{phase}_reuses")].as_u64().unwrap() > 0);
            let owners = &edit["result_identities"]["phases"][phase];
            assert_eq!(owners["status"], "completed");
            assert!(owners["same_immutable_result"].as_u64().unwrap() > 0);
            assert_eq!(owners["unmatched_after"], 1);
        }
        assert_eq!(
            edit["result_identities"]["phases"]["channel_shape"]["status"],
            "completed"
        );
        assert_eq!(edit["semantic_query_counts"]["channel_shape_executions"], 0);
        assert!(
            edit["semantic_query_counts"]["channel_shape_reuses"]
                .as_u64()
                .unwrap()
                > 0
        );
        let shapes = &edit["result_identities"]["phases"]["channel_shape"];
        assert!(shapes["same_immutable_result"].as_u64().unwrap() > 0);
        assert_eq!(shapes["before"], shapes["same_immutable_result"]);
        assert_eq!(shapes["after"], shapes["same_immutable_result"]);

        let published = session.source("main.wzi").unwrap().unwrap().to_string();
        let revision = session.revision("main.wzi").unwrap();
        for cancelled in [false, true] {
            let mut limits = CompilerProfile::default().limits();
            if !cancelled {
                limits.work = 0;
            }
            let request = CompilerRequest::new(limits.validate().unwrap());
            if cancelled {
                request.cancel_handle().cancel();
            }
            let error = match session.prepare_edit_with_request(&request, "main.wzi", source) {
                Err(error) => error,
                Ok(_) => panic!("stopped candidate must refuse"),
            };
            assert_eq!(
                error.code(),
                if cancelled {
                    "compiler-cancelled"
                } else {
                    "compiler-budget-exceeded"
                }
            );
            assert_eq!(
                session.source("main.wzi").unwrap(),
                Some(published.as_str())
            );
            assert_eq!(session.revision("main.wzi").unwrap(), revision);
        }
        let clients = concurrent(&session, "main.wzi", 20, 2, 2);
        assert_eq!(clients["samples"].as_array().unwrap().len(), 4);
        for client in [0, 1] {
            assert_eq!(
                clients["samples"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|sample| sample["client"] == client)
                    .count(),
                2
            );
        }
        let missing = concurrent(&session, "absent.wzi", 0, 2, 1);
        assert!(
            missing["samples"]
                .as_array()
                .unwrap()
                .iter()
                .all(|sample| sample["outcome"]["status"] == "no-answer")
        );
        let failed = std::thread::spawn(|| -> Vec<Value> { panic!("client control") }).join();
        assert_eq!(
            client_result(7, failed),
            vec![json!({"client":7,"repeat":null,"status":"worker-panic"})]
        );
    }

    #[test]
    fn generated_exported_type_edit_is_well_typed_and_replaces_a_real_shape() {
        let source = format!("{}\nfn main() {{}}\n", library(0));
        let request = CompilerRequest::new(CompilerProfile::default());
        let mut session = Session::from_buffer_with_request(&request, "main.wzi", &source).unwrap();
        request.try_publish().unwrap();
        let changed = exported_type_edit(&source);
        assert_ne!(source, changed);
        let edit = edit_sample(&mut session, "main.wzi", &changed);
        assert_eq!(edit["outcome"]["errors"], 0, "{edit}");
        assert_eq!(edit["semantic_query_counts"]["channel_shape_executions"], 1);
        let shapes = &edit["result_identities"]["phases"]["channel_shape"];
        assert_eq!(shapes["unmatched_before"], 1);
        assert_eq!(shapes["unmatched_after"], 1);
        assert!(shapes["same_immutable_result"].as_u64().unwrap() > 0);
        let fresh_request = CompilerRequest::new(CompilerProfile::default());
        let fresh =
            Session::from_buffer_with_request(&fresh_request, "main.wzi", &changed).unwrap();
        fresh_request.try_publish().unwrap();
        assert_eq!(
            session.checked.module_tables(),
            fresh.checked.module_tables()
        );
    }

    #[test]
    fn nominal_shape_queries_preserve_published_owners_and_measure_real_edits() {
        let source = "struct Item { value: Int }\nenum Choice { Empty, Full(Item) }\nfn answer() -> Int { 1 }\nfn main() {}\n";
        let request = CompilerRequest::new(CompilerProfile::default());
        let mut session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
        request.try_publish().unwrap();
        let (original, _) = shape_identities(&session).unwrap();
        assert_eq!(
            original.iter().filter(|row| row.module == "main").count(),
            2
        );
        assert!(
            original
                .iter()
                .any(|row| row.name == "Item" && row.kind == wizc::check::ShapeKind::Struct)
        );
        assert!(
            original
                .iter()
                .any(|row| row.name == "Choice" && row.kind == wizc::check::ShapeKind::Enum)
        );

        let measured = CompilerRequest::new(CompilerProfile::default());
        let rows = session.shape_results_with_request(&measured).unwrap();
        measured.try_publish().unwrap();
        let measured_usage = measured.usage();
        drop(rows);
        for (work, storage, succeeds) in [
            (measured_usage.work, measured_usage.storage, true),
            (measured_usage.work - 1, measured_usage.storage, false),
            (measured_usage.work, measured_usage.storage - 1, false),
        ] {
            let mut limits = CompilerProfile::default().limits();
            limits.work = work;
            limits.storage = storage;
            let request = CompilerRequest::new(limits.validate().unwrap());
            let result = session.shape_results_with_request(&request);
            if succeeds {
                let rows = result.unwrap();
                request.try_publish().unwrap();
                assert_eq!(request.usage(), measured_usage);
                assert_eq!(rows.len(), original.len());
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
                assert!(request.try_publish().is_err());
            }
        }
        let cancelled = CompilerRequest::new(CompilerProfile::default());
        cancelled.cancel_handle().cancel();
        assert!(matches!(
            session.shape_results_with_request(&cancelled),
            Err(CompilerError::Cancelled)
        ));
        let withdrawn = CompilerRequest::new(CompilerProfile::default());
        let rows = session.shape_results_with_request(&withdrawn).unwrap();
        withdrawn.cancel_handle().cancel();
        assert!(matches!(
            withdrawn.try_publish(),
            Err(CompilerError::Cancelled)
        ));
        drop(rows);
        let (unchanged, _) = shape_identities(&session).unwrap();
        let compared = shape_identity_comparison(original, unchanged);
        assert_eq!(compared["before"], compared["same_immutable_result"]);
        assert_eq!(compared["after"], compared["same_immutable_result"]);

        let changed = source.replace("value: Int", "value: Channel<Int>");
        let edit = edit_sample(&mut session, "main.wzi", &changed);
        assert_eq!(edit["outcome"]["errors"], 0);
        let counts = &edit["semantic_query_counts"];
        assert_eq!(counts["channel_shape_executions"], 2);
        assert_eq!(counts["channel_shape_component_solves"], 2);
        assert!(counts["channel_shape_iterations"].as_u64().unwrap() >= 2);
        let owners = &edit["result_identities"]["phases"]["channel_shape"];
        assert_eq!(owners["unmatched_before"], 2);
        assert_eq!(owners["unmatched_after"], 2);
        assert!(owners["same_immutable_result"].as_u64().unwrap() > 0);
        let fresh_request = CompilerRequest::new(CompilerProfile::default());
        let fresh =
            Session::from_buffer_with_request(&fresh_request, "main.wzi", &changed).unwrap();
        fresh_request.try_publish().unwrap();
        assert_eq!(
            session.checked.module_tables(),
            fresh.checked.module_tables()
        );
        assert_eq!(session.checked.effects().fns, fresh.checked.effects().fns);
    }

    #[test]
    fn phase_owner_matching_is_one_to_one_and_reports_absent_owners() {
        let request = CompilerRequest::new(CompilerProfile::default());
        let session = Session::from_buffer_with_request(&request, "main.wzi",
            "let number: Int = 1\nfn pick(x: Int) -> Int { x }\nfn pick(x: String) -> String { x }\nfn main() {\nlet _ = pick(number)\nlet _ = pick(\"a\")\n}\n").unwrap();
        let (rows, _) = identities(&session).unwrap();
        let found = diagnostics(&session).unwrap();
        assert_eq!(found["errors"], 0, "{found}");
        let duplicate = |row: &wizc::check::InferenceResult| wizc::check::InferenceResult {
            module: row.module.clone(),
            name: row.name.clone(),
            kind: row.kind,
            declaration: row.declaration,
            identity: row.identity.clone(),
            linearity_identity: row.linearity_identity.clone(),
            effect_identity: row.effect_identity.clone(),
            reach_identity: row.reach_identity.clone(),
            determinism_identity: row.determinism_identity.clone(),
        };
        let picks: Vec<_> = rows
            .iter()
            .filter(|row| row.module == "main" && row.name == "pick")
            .collect();
        assert_eq!(picks.len(), 2);
        let before = vec![duplicate(picks[0]), duplicate(picks[1])];
        let after = vec![duplicate(picks[0]), duplicate(picks[0])];
        let report = identity_comparison(before, after);
        for phase in ["inference", "linearity", "effect", "reach", "determinism"] {
            assert_eq!(
                report["phases"][phase]["same_immutable_result"], 1,
                "{phase}: {report}"
            );
            assert_eq!(report["phases"][phase]["unmatched_before"], 1);
            assert_eq!(report["phases"][phase]["unmatched_after"], 1);
        }
        let constant = rows.iter().find(|row| row.name == "number").unwrap();
        let report = identity_comparison(vec![duplicate(constant)], vec![duplicate(constant)]);
        assert_eq!(report["phases"]["inference"]["same_immutable_result"], 1);
        assert_eq!(report["phases"]["reach"]["before"], 0);
        assert_eq!(report["phases"]["reach"]["absent_before"], 1);
        assert_eq!(report["phases"]["reach"]["absent_after"], 1);
    }

    #[test]
    fn known_completion_and_rename_sites_return_real_answers() {
        let source = "fn identity(x: Int) -> Int { x }\nfn main() {\n    let value = 1\n    let _ = identity(value)\n}\n";
        let request = CompilerRequest::new(CompilerProfile::default());
        let session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
        let offset = source.find("identity(value)").unwrap() + "identity(".len();
        let answer = session.fits("main.wzi", offset as u32).unwrap().unwrap();
        assert_eq!(answer.expected, "Int");
        assert!(
            answer
                .fits
                .iter()
                .any(|fit| fit.text == "value" && fit.ty == "Int")
        );
        let mut config = options(std::iter::empty()).unwrap();
        config.lines = 1;
        let project = write_project(&config).unwrap();
        std::fs::write(project.root.join("src/main.wzi"), source).unwrap();
        let session = Session::open_project(&project.root).unwrap();
        let file = session
            .files()
            .unwrap()
            .into_iter()
            .find(|file| file.replace('\\', "/").ends_with("/src/main.wzi"))
            .unwrap();
        let changed = session.rename(&file, 3, "measured_identity").unwrap();
        assert_eq!(
            changed
                .edits
                .iter()
                .map(|file| file.edits.len())
                .sum::<usize>(),
            2
        );
    }
}

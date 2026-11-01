//! The graded algorithm catalogue required by [ADR-0068].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use wizc::diagnostics::Severity;
use wizc::interp::{self, ModuleUnit, TestRun};
use wizc::inventory::InventoryEntry;
use wizc::project;
use wizc::vm;

const CATEGORIES: [&str; 14] = [
    "arrays",
    "strings",
    "hashing",
    "two_pointers",
    "sliding_window",
    "stack",
    "binary_search",
    "trees",
    "graphs",
    "dynamic_programming",
    "heaps",
    "intervals",
    "bit_manipulation",
    "design",
];

const MINIMUM_CATALOGUE_RECORDS: usize = 36;

#[derive(PartialEq, Eq, Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum BoundGrade {
    Meets,
    Misses,
}

#[derive(PartialEq, Eq, Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReadingGrade {
    Better,
    Comparable,
    Worse,
}

#[derive(PartialEq, Eq, Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum FindingKind {
    Complexity,
    StandardLibrary,
    Syntax,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Category {
    name: String,
    justification: String,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReferenceComplexity {
    approach: String,
    time: String,
    space: String,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AchievedComplexity {
    approach: String,
    time: String,
    space: String,
    machinery: Vec<String>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Comparison {
    grade: ReadingGrade,
    note: String,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    python: Comparison,
    rust: Comparison,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AbsentSurface {
    scope: String,
    name: String,
    signature: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RejectedProgram {
    source: String,
    codes: Vec<String>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimChecks {
    #[serde(default)]
    absent: Vec<AbsentSurface>,
    #[serde(default)]
    rejects: Vec<RejectedProgram>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Finding {
    kind: FindingKind,
    summary: String,
    evidence: String,
    checks: ClaimChecks,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: u32,
    id: String,
    problem: String,
    source: String,
    solution: String,
    categories: Vec<Category>,
    reference: ReferenceComplexity,
    achieved: AchievedComplexity,
    bound: BoundGrade,
    reading: Reading,
    bucket_three: Vec<Finding>,
}

struct Entry {
    record_path: PathBuf,
    solution_path: PathBuf,
    record: Record,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../generated/problems")
}

fn files_with_extension(root: &Path, extension: &str) -> Vec<PathBuf> {
    let mut pending = vec![root.to_path_buf()];
    let mut found = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", directory.display()))
        {
            let path = entry.expect("readable catalogue entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|found| found == extension) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

fn entries() -> Vec<Entry> {
    let root = root();
    let records = files_with_extension(&root, "json");
    assert!(
        records.len() >= MINIMUM_CATALOGUE_RECORDS,
        "the graded catalogue regressed from its established {MINIMUM_CATALOGUE_RECORDS} records to {}",
        records.len()
    );
    records
        .into_iter()
        .map(|record_path| {
            let text = std::fs::read_to_string(&record_path)
                .unwrap_or_else(|error| panic!("cannot read {}: {error}", record_path.display()));
            let record: Record = serde_json::from_str(&text).unwrap_or_else(|error| {
                panic!(
                    "invalid catalogue record {}: {error}",
                    record_path.display()
                )
            });
            let solution = Path::new(&record.solution);
            assert!(
                matches!(
                    solution.components().collect::<Vec<_>>().as_slice(),
                    [Component::Normal(_)]
                ) && solution
                    .extension()
                    .is_some_and(|extension| extension == "wzi"),
                "{}: solution must be one sibling .wzi filename",
                record_path.display()
            );
            let solution_path = record_path
                .parent()
                .expect("record directory")
                .join(solution);
            assert!(
                solution_path.is_file(),
                "{}: missing solution {}",
                record_path.display(),
                solution_path.display()
            );
            Entry {
                record_path,
                solution_path,
                record,
            }
        })
        .collect()
}

fn assert_present(label: &str, value: &str, path: &Path) {
    assert!(
        !value.trim().is_empty() && !value.contains(['\r', '\n']),
        "{}: {label} must be one non-empty line",
        path.display()
    );
}

fn assert_complexity(label: &str, value: &str, path: &Path) {
    assert_present(label, value, path);
    assert!(
        value.starts_with("O(") && value.ends_with(')'),
        "{}: {label} must use O(...) notation",
        path.display()
    );
}

fn rejected_codes(source: &str) -> BTreeSet<String> {
    let modules = project::with_prelude(vec![
        project::analyze_source("claim", "claim.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let mut codes = BTreeSet::new();
    for module in &modules {
        codes.extend(
            module
                .syntax_diagnostics()
                .iter()
                .filter(|diagnostic| diagnostic.severity == Severity::Error)
                .map(|diagnostic| diagnostic.code.to_string()),
        );
    }
    if !codes.is_empty() {
        return codes;
    }
    let checked = project::check_modules(&modules, 0).unwrap();
    for tables in checked.module_tables() {
        codes.extend(
            tables
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == Severity::Error)
                .map(|diagnostic| diagnostic.code.to_string()),
        );
    }
    codes
}

fn assert_valid(entry: &Entry, inventory: &[InventoryEntry]) {
    let record = &entry.record;
    let path = &entry.record_path;
    assert_eq!(record.schema, 2, "{}: unsupported schema", path.display());
    let canonical_id = record.id.split('_').all(|word| {
        word.starts_with(|character: char| character.is_ascii_lowercase())
            && word
                .chars()
                .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
    });
    assert!(canonical_id, "{}: id must be snake_case", path.display());
    assert_eq!(
        entry
            .solution_path
            .file_stem()
            .and_then(|stem| stem.to_str()),
        Some(record.id.as_str()),
        "{}: id and solution stem must agree",
        path.display()
    );
    assert_present("problem", &record.problem, path);
    assert_present("source", &record.source, path);
    assert!(
        (1..=2).contains(&record.categories.len()),
        "{}: a record must cover one or two categories",
        path.display()
    );
    let mut local_categories = BTreeSet::new();
    for category in &record.categories {
        assert!(
            CATEGORIES.contains(&category.name.as_str()),
            "{}: unknown category {}",
            path.display(),
            category.name
        );
        assert!(
            local_categories.insert(category.name.as_str()),
            "{}: duplicate category {}",
            path.display(),
            category.name
        );
        assert_present("category justification", &category.justification, path);
    }
    assert_present("reference approach", &record.reference.approach, path);
    assert_present("achieved approach", &record.achieved.approach, path);
    assert_complexity("reference time", &record.reference.time, path);
    assert_complexity("reference space", &record.reference.space, path);
    assert_complexity("achieved time", &record.achieved.time, path);
    assert_complexity("achieved space", &record.achieved.space, path);
    assert!(
        !record.achieved.machinery.is_empty(),
        "{}: achieved machinery is empty",
        path.display()
    );
    for item in &record.achieved.machinery {
        assert_present("machinery item", item, path);
    }
    if record.bound == BoundGrade::Meets {
        assert_eq!(
            (
                record.achieved.time.as_str(),
                record.achieved.space.as_str()
            ),
            (
                record.reference.time.as_str(),
                record.reference.space.as_str()
            ),
            "{}: a `meets` grade must match both recorded bounds",
            path.display()
        );
    } else {
        assert_ne!(
            (
                record.achieved.time.as_str(),
                record.achieved.space.as_str()
            ),
            (
                record.reference.time.as_str(),
                record.reference.space.as_str()
            ),
            "{}: a `misses` grade needs a recorded bound difference",
            path.display()
        );
    }
    assert_present("Python reading note", &record.reading.python.note, path);
    assert_present("Rust reading note", &record.reading.rust.note, path);
    let bound_miss = record.bound == BoundGrade::Misses;
    let needs_finding = bound_miss
        || record.reading.python.grade == ReadingGrade::Worse
        || record.reading.rust.grade == ReadingGrade::Worse;
    assert_eq!(
        needs_finding,
        !record.bucket_three.is_empty(),
        "{}: bucket-three records and bound/reading misses must agree",
        path.display()
    );
    assert!(
        !bound_miss
            || record
                .bucket_three
                .iter()
                .any(|finding| finding.kind == FindingKind::Complexity),
        "{}: a bound miss needs a complexity finding",
        path.display()
    );
    for finding in &record.bucket_three {
        assert_present("finding summary", &finding.summary, path);
        assert_present("finding evidence", &finding.evidence, path);
        assert!(
            !finding.checks.absent.is_empty() || !finding.checks.rejects.is_empty(),
            "{}: every finding needs a falsifiable check",
            path.display()
        );
        for absent in &finding.checks.absent {
            assert_present("absent scope", &absent.scope, path);
            assert_present("absent name", &absent.name, path);
            if let Some(signature) = &absent.signature {
                assert_present("absent signature", signature, path);
            }
            let found = inventory.iter().find(|entry| {
                entry.scope == absent.scope
                    && entry.name == absent.name
                    && absent
                        .signature
                        .as_ref()
                        .is_none_or(|signature| entry.signature == *signature)
            });
            assert!(
                found.is_none(),
                "{}: finding is stale because `{}` now exists: {found:?}",
                path.display(),
                absent.name
            );
        }
        for rejected in &finding.checks.rejects {
            assert!(
                !rejected.source.trim().is_empty(),
                "{}: rejected probe source is empty",
                path.display()
            );
            let expected: BTreeSet<_> = rejected.codes.iter().cloned().collect();
            assert!(
                !expected.is_empty() && expected.len() == rejected.codes.len(),
                "{}: rejected probe codes must be non-empty and unique",
                path.display()
            );
            let actual = rejected_codes(&rejected.source);
            assert_eq!(
                actual,
                expected,
                "{}: a finding's rejected probe changed:\n{}",
                path.display(),
                rejected.source
            );
        }
    }
}

fn units(modules: &[project::ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

#[test]
fn catalogue_records_are_complete() {
    let entries = entries();
    let inventory = wizc::inventory::standard_inventory().unwrap();
    let mut ids = BTreeSet::new();
    let mut solutions = BTreeSet::new();
    let mut coverage: BTreeMap<&str, usize> = CATEGORIES
        .into_iter()
        .map(|category| (category, 0))
        .collect();
    for entry in &entries {
        assert_valid(entry, &inventory);
        assert!(
            ids.insert(entry.record.id.as_str()),
            "duplicate catalogue id {}",
            entry.record.id
        );
        let solution = entry
            .solution_path
            .canonicalize()
            .expect("canonical solution path");
        assert!(
            solutions.insert(solution),
            "solution {} is referenced twice",
            entry.solution_path.display()
        );
        for category in &entry.record.categories {
            *coverage.get_mut(category.name.as_str()).unwrap() += 1;
        }
    }
    let missing: Vec<_> = coverage
        .iter()
        .filter_map(|(category, count)| (*count == 0).then_some(*category))
        .collect();
    assert!(missing.is_empty(), "uncovered categories: {missing:?}");

    let all_solutions: BTreeSet<_> = files_with_extension(&root(), "wzi")
        .into_iter()
        .map(|path| path.canonicalize().expect("canonical catalogue path"))
        .collect();
    assert_eq!(
        solutions, all_solutions,
        "every catalogue solution must have exactly one record"
    );
}

#[test]
fn catalogue_solutions_pass_both_backends() {
    for entry in entries() {
        let path = entry.solution_path;
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
        let formatted = wizc::fmt::format(&source)
            .unwrap_or_else(|diagnostics| panic!("{}: {diagnostics:?}", path.display()));
        assert_eq!(source, formatted, "{} is not canonical", path.display());
        let label = path.display().to_string();
        let outcome =
            std::thread::spawn(move || {
                let modules = project::with_prelude(vec![
                    project::analyze_source("main", &path.display().to_string(), source).unwrap(),
                ])
                .unwrap();
                let mut diagnostics = Vec::new();
                for module in &modules {
                    diagnostics.extend(
                        module.syntax_diagnostics().iter().map(|diagnostic| {
                            format!("[{}] {}", diagnostic.code, diagnostic.message)
                        }),
                    );
                }
                let checked = project::check_modules(&modules, 0).unwrap();
                for tables in checked.module_tables() {
                    diagnostics.extend(
                        tables.diagnostics.iter().map(|diagnostic| {
                            format!("[{}] {}", diagnostic.code, diagnostic.message)
                        }),
                    );
                }
                if !diagnostics.is_empty() {
                    return Err(diagnostics);
                }
                let units = units(&modules);
                let walked = interp::run_tests(&checked, &units, interp::eval::TEST_SEED, None)
                    .map_err(|error| vec![error.to_string()])?;
                let compiled = vm::run_tests(&checked, &units, interp::eval::TEST_SEED, None)
                    .map_err(|error| vec![error.to_string()])?;
                Ok((walked.tests, compiled.tests))
            })
            .join();
        let Ok(outcome) = outcome else {
            panic!("{label}: compiler or backend panicked");
        };
        let (walked, compiled) = match outcome {
            Ok(tests) => tests,
            Err(diagnostics) => panic!("{label}: rejected:\n{}", diagnostics.join("\n")),
        };
        assert!(!walked.is_empty(), "{label} has no tests");
        assert_eq!(walked, compiled, "{label}: backend test results differ");
        let failures: Vec<&TestRun> = walked
            .iter()
            .filter(|test| test.failure.is_some())
            .collect();
        assert!(failures.is_empty(), "{label}: {failures:?}");
    }
}

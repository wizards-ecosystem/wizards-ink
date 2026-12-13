//! `wzi fix --to` over generated programs that use what the move to the next language level rewrites.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use wizc::RootDatabase;
use wizc::api::{FixError, Session};
use wizc::compiler_control::{CompilerProfile, CompilerRequest};
use wizc::level::{self, Level};
use wizc::{project, syntax, vm};

use super::generated::{
    Choices, Part, Piece, Rng, SEEDS, assemble, first_line, per_seed, probed, program,
};
use super::shrink;

const SAMPLE_CASES: usize = 4;

/// What a generated program asks of the move: a rename onto a name the module already has, or a call that is
/// a targeted error at the new level, each of which must be refused with nothing written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Expected {
    Moves,
    Refused(&'static str),
}

/// A generated program with what the move rewrites: `var` bindings, and sometimes a name `cell` on a local, a
/// function or a field, `var` and `cell` inside a comment and a string, or a refusal's trigger.
fn migratable(rng: &mut impl Choices) -> (Vec<Piece>, Expected) {
    let mut pieces = program(rng);
    let mut expected = Expected::Moves;
    match rng.below(10) {
        0..=2 => rename(&mut pieces, rng, "cell"),
        3 => {
            pieces.push(Piece::item(
                "struct Holder2 {\n    cell: Int\n}\n\nfn cell(held: Holder2) -> Int {\n    held.cell + 1\n}\n",
            ));
            pieces.push(Piece::statement(
                "    let held = Holder2(cell: 4)\n    print(\"{held.cell} {cell(held)}\")\n",
            ));
        }
        4 => pieces.push(Piece::statement(
            "    // var cell = 1 is not code\n    print(\"var cell {1}\")\n",
        )),
        5 => {
            rename(&mut pieces, rng, "cell_value");
            if pieces
                .iter()
                .any(|piece| piece.code.names().any(|name| name == "cell_value"))
            {
                expected = Expected::Refused("migration-needs-a-decision");
            }
        }
        6 => {
            pieces.push(Piece::statement(
                "    let word = \"déf\"\n    print(\"{word.byte_count()}\")\n",
            ));
            expected = Expected::Refused("migration-left-errors");
        }
        _ => {}
    }
    (probed(&pieces), expected)
}

/// Every place one generated name is bound and read, renamed to `to`.
fn rename(pieces: &mut [Piece], rng: &mut impl Choices, to: &str) {
    let mut names: Vec<String> = pieces
        .iter()
        .flat_map(|piece| piece.code.names().map(str::to_string))
        .collect();
    names.sort();
    names.dedup();
    if names.is_empty() {
        return;
    }
    let from = names[rng.below(names.len())].clone();
    for piece in pieces {
        for part in &mut piece.code.parts {
            if let Part::Local(name, _) | Part::Function(name) = part
                && *name == from
            {
                *name = to.to_string();
            }
        }
        for (name, _) in &mut piece.binds {
            if *name == from {
                *name = to.to_string();
            }
        }
    }
}

static PROJECTS: AtomicUsize = AtomicUsize::new(0);

/// A package project of one module at `level`, in a directory of its own.
fn project_with(source: &str, level: Level) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "wizc-migration-{}-{}",
        std::process::id(),
        PROJECTS.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("a project directory");
    std::fs::write(
        root.join("wzi.toml"),
        format!("[package]\nname = \"moved\"\nversion = \"0.1.0\"\nlevel = \"{level}\"\n"),
    )
    .expect("a manifest");
    std::fs::write(root.join("src/main.wzi"), source).expect("a module");
    root
}

/// The project's module after `wzi fix` settles it, or its text unchanged.
fn settled(root: &Path, source: &str) -> Result<String, String> {
    let session = Session::open_project(root).map_err(|error| error.to_string())?;
    let request = CompilerRequest::new(CompilerProfile::default());
    let fixes = session
        .fix_all_with_request(&request)
        .map_err(|error| format!("{error:?}"))?;
    Ok(fixes
        .changed
        .into_iter()
        .next()
        .map_or_else(|| source.to_string(), |changed| changed.source))
}

/// `main`'s output and the first line of its panic on the VM, its module read at `level`, or why it does not check.
fn run_at(source: &str, level: Level) -> Result<(String, String), String> {
    let source = source.to_string();
    std::thread::spawn(move || {
        let request = CompilerRequest::new(CompilerProfile::default());
        let module = project::analyze_source_with_request(
            &request,
            &RootDatabase::default(),
            "main",
            "main.wzi",
            source,
            level,
        )
        .map_err(|error| error.to_string())?;
        let modules = project::with_prelude(vec![module]).map_err(|error| error.to_string())?;
        let checked = project::check_modules(&modules, 0).map_err(|error| error.to_string())?;
        let mut refused: Vec<String> = modules
            .iter()
            .flat_map(|module| module.syntax_diagnostics())
            .chain(
                checked
                    .module_tables()
                    .iter()
                    .flat_map(|tables| tables.diagnostics.iter().cloned()),
            )
            .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
            .map(|diagnostic| format!("{}: {}", diagnostic.code, diagnostic.message))
            .collect();
        if !refused.is_empty() {
            refused.sort();
            return Err(format!("does not check at `{level}`: {refused:?}"));
        }
        let units: Vec<_> = modules.iter().map(project::ModuleData::unit).collect();
        let mut out = Vec::new();
        let panic = vm::run_main(
            &checked,
            &units,
            vec!["main.wzi".to_string()],
            wizc::interp::eval::TEST_SEED,
            &mut out,
        )
        .err()
        .unwrap_or_default();
        Ok((
            String::from_utf8(out).expect("utf-8"),
            first_line(&panic).to_string(),
        ))
    })
    .join()
    .expect("the compiler thread finishes")
}

/// What one move did: how many edits it computed, and the first property it broke.
struct Moved {
    edits: usize,
    broken: Option<String>,
}

// Properties of a semantics-preserving rewrite, as EMI holds a variant to its original's output (Le et al.,
// PLDI 2014): the moved program checks at the new level and runs as the original ran; its edits are disjoint
// and apply alike in any order; a program with nothing to rewrite is unchanged; the result is settled, so
// fixing it again writes nothing; a refusal writes nothing.
fn move_once(pieces: &[Piece], expected: Expected, rng: &mut Rng) -> Moved {
    let to = Level::CURRENT
        .next()
        .expect("the rehearsal level is above the current one");
    let broken = |what: String| Moved {
        edits: 0,
        broken: Some(what),
    };
    let written = assemble(pieces);
    let draft = project_with(&written, Level::CURRENT);
    let source = match settled(&draft, &written).map(|fixed| wizc::fmt::format(&fixed)) {
        Ok(Ok(source)) => source,
        Ok(Err(why)) => return broken(format!("the generated program does not format: {why:?}")),
        Err(why) => return broken(format!("the generated program does not settle: {why}")),
    };
    let _ = std::fs::remove_dir_all(&draft);
    let before = match run_at(&source, Level::CURRENT) {
        Ok(ran) => ran,
        Err(why) => return broken(format!("the generated program {why}")),
    };
    let lexed = syntax::lex(&source, Level::CURRENT).expect("the program lexes");
    let edits =
        level::migration_edits(Level::CURRENT, to, &lexed, &source).unwrap_or_default();
    let mut spans: Vec<_> = edits.iter().map(|edit| edit.span).collect();
    spans.sort_by_key(|span| (span.start, span.end));
    if spans.windows(2).any(|pair| pair[1].start < pair[0].end) {
        return broken(format!("two edits overlap: {spans:?}"));
    }
    let applied = wizc::diagnostics::apply(&source, &edits).expect("applying edits");
    let mut shuffled = edits.clone();
    for at in (1..shuffled.len()).rev() {
        shuffled.swap(at, rng.below(at + 1));
    }
    if wizc::diagnostics::apply(&source, &shuffled).expect("applying edits") != applied {
        return broken("the edits apply differently in another order".to_string());
    }
    let root = project_with(&source, Level::CURRENT);
    let session = match Session::open_project(&root) {
        Ok(session) => session,
        Err(error) => return broken(format!("the project does not open: {error}")),
    };
    let request = CompilerRequest::new(CompilerProfile::default());
    let migrated = session.migrate_with_request(&request, to);
    let on_disk = std::fs::read_to_string(root.join("src/main.wzi")).expect("the module");
    let _ = std::fs::remove_dir_all(&root);
    if on_disk != source {
        return broken("the move wrote the module".to_string());
    }
    let count = edits.len();
    let moved = match (migrated, expected) {
        (Err(FixError::Refused { code, .. }), Expected::Refused(wanted)) if code == wanted => {
            return Moved {
                edits: count,
                broken: None,
            };
        }
        (Ok(fixes), Expected::Moves) => fixes
            .changed
            .into_iter()
            .next()
            .map_or_else(|| source.clone(), |changed| changed.source),
        (Ok(_), Expected::Refused(wanted)) => {
            return broken(format!("the move was made where `{wanted}` refuses it"));
        }
        (Err(FixError::Refused { code, message }), _) => {
            return broken(format!("the move was refused: {code}: {message}"));
        }
        (Err(FixError::Compiler(error)), _) => {
            return broken(format!("the move failed: {error}"));
        }
    };
    let outcome = |what: String| Moved {
        edits: count,
        broken: Some(what),
    };
    if count == 0 && moved != source {
        return outcome(format!(
            "a program with nothing to move changed: {}",
            first_difference(&source, &moved)
        ));
    }
    let formatted = applied
        .as_deref()
        .and_then(|applied| wizc::fmt::format_at(applied, to).ok());
    if formatted.as_ref() != Some(&moved) {
        return outcome(format!(
            "the move is not its edits, formatted\n--- moved\n{moved}"
        ));
    }
    match run_at(&moved, to) {
        Ok(after) if after == before => {}
        Ok(after) => {
            return outcome(format!(
                "the moved program runs differently\n  before: {before:?}\n  after:  {after:?}\n--- moved\n{moved}"
            ));
        }
        Err(why) => return outcome(format!("the moved program {why}\n--- moved\n{moved}")),
    }
    let again = project_with(&moved, to);
    let resettled = settled(&again, &moved);
    let _ = std::fs::remove_dir_all(&again);
    match resettled {
        Ok(resettled) if resettled == moved => Moved {
            edits: count,
            broken: None,
        },
        Ok(resettled) => outcome(format!(
            "fixing the moved program again rewrites it\n--- moved\n{moved}\n--- again\n{resettled}"
        )),
        Err(why) => outcome(format!("the moved program does not settle: {why}")),
    }
}

fn first_difference(before: &str, after: &str) -> String {
    let at = before
        .lines()
        .zip(after.lines())
        .position(|(left, right)| left != right)
        .unwrap_or_else(|| before.lines().count().min(after.lines().count()));
    format!(
        "line {}\n  before: {:?}\n  after:  {:?}",
        at + 1,
        before.lines().nth(at),
        after.lines().nth(at)
    )
}

fn assert_moves(cases: usize) {
    let counts = per_seed(SEEDS, |seed| {
        let mut rng = Rng(seed ^ 0x4c45_5645_4c);
        let (mut edited, mut refused) = (0, 0);
        for case in 0..cases {
            let (pieces, expected) = migratable(&mut rng);
            let moved = move_once(&pieces, expected, &mut Rng(seed));
            if let Some(why) = moved.broken {
                let kind = why.lines().next().unwrap_or_default().to_string();
                let smallest = shrink::smallest(&pieces, |kept| {
                    move_once(kept, expected, &mut Rng(seed))
                        .broken
                        .is_some_and(|again| again.starts_with(&kind))
                });
                let why = move_once(&smallest, expected, &mut Rng(seed))
                    .broken
                    .unwrap_or(why);
                panic!(
                    "seed {seed}, case {case}: {why}\n--- program\n{}",
                    assemble(&smallest)
                );
            }
            edited += usize::from(moved.edits > 0);
            refused += usize::from(expected != Expected::Moves);
        }
        (edited, refused)
    });
    let edited: usize = counts.iter().map(|(edited, _)| edited).sum();
    let refused: usize = counts.iter().map(|(_, refused)| refused).sum();
    eprintln!(
        "migration: {edited} of {} generated programs received an edit, {refused} were refused",
        SEEDS.len() * cases
    );
}

#[test]
fn moving_a_generated_program_to_the_next_level_keeps_what_it_does() {
    assert_moves(SAMPLE_CASES);
}

#[test]
#[ignore = "long migration soak"]
fn moving_generated_programs_to_the_next_level_keeps_what_they_do_in_a_larger_corpus() {
    assert_moves(60);
}

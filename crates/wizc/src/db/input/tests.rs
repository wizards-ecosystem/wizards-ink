use super::*;

use std::sync::Arc;

use crate::compiler_control::{CompilerLimits, CompilerUsage};
use crate::db::{ArenaCounts, Database};
use crate::project;
use crate::project::PRELUDE;

type Make = fn(&CompilerRequest, &Database) -> Result<(), CompilerError>;

fn request() -> CompilerRequest {
    CompilerRequest::new(Default::default())
}

fn request_for(usage: CompilerUsage) -> CompilerRequest {
    CompilerRequest::new(
        CompilerLimits {
            operation_source_bytes: usage.operation_source_bytes,
            modules: usage.modules,
            import_edges: usage.import_edges,
            program_targets: usage.program_targets,
            work: usage.work,
            storage: usage.storage,
            diagnostics: usage.diagnostics,
            answer_bytes: usage.answer_bytes,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn assert_prelude(module: &project::ModuleData) {
    assert!(module.is_standard());
    assert_eq!(module.name, PRELUDE);
    assert_eq!(module.path, PRELUDE);
    assert_eq!(module.source, PRELUDE_SOURCE);
}

/// The texts, sources, modules, programs and roots a store holds.
fn live(db: &Database) -> [usize; 5] {
    let counts = db.arena_store().counts();
    [
        counts.texts,
        counts.sources,
        counts.modules,
        counts.programs,
        counts.roots,
    ]
}

/// Each constructor admits its input to the request and retains the record
/// under the request's root: the exact bill succeeds, one unit short of it
/// refuses, and either way nothing is left once the request drops; a stopped
/// request touches nothing.
#[test]
fn input_constructors_have_exact_bills_and_leave_nothing_behind_their_requests() {
    let constructors: [(&str, Make); 4] = [
        ("source", |request, db| {
            SourceFile::new(request, db, "main.wzi".into(), "fn main() {}".into()).map(drop)
        }),
        ("module", |request, db| {
            ModuleFile::new(request, db, "main.wzi", "fn main() {}", "main").map(drop)
        }),
        ("prelude", |request, db| {
            ModuleFile::prelude(request, db).map(drop)
        }),
        ("program", |request, db| {
            let main = ModuleFile::new(request, db, "main.wzi", "fn main() {}", "main")?;
            Program::new(request, db, &[main], 0).map(drop)
        }),
    ];
    for (name, make) in constructors {
        let measured_db = Database::default();
        let measured = request();
        make(&measured, &measured_db).unwrap();
        let usage = measured.usage();

        let db = Database::default();
        let exact = request_for(usage);
        make(&exact, &db).unwrap();
        assert_eq!(exact.usage(), usage, "{name}");
        assert_eq!(live(&db), live(&measured_db), "{name}");
        exact.try_publish().unwrap();
        drop(exact);
        assert_eq!(live(&db), [0; 5], "{name}");

        for short in [
            CompilerUsage {
                work: usage.work - 1,
                ..usage
            },
            CompilerUsage {
                storage: usage.storage - 1,
                ..usage
            },
        ] {
            let db = Database::default();
            let refused = request_for(short);
            let error = make(&refused, &db).unwrap_err();
            assert!(
                matches!(error, CompilerError::BudgetExceeded { .. }),
                "{name}"
            );
            assert_eq!(refused.try_publish(), Err(error));
            drop(refused);
            assert_eq!(live(&db), [0; 5], "{name}");
        }

        let db = Database::default();
        let cancelled = request();
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            make(&cancelled, &db),
            Err(CompilerError::Cancelled),
            "{name}"
        );
        assert_eq!(db.arena_store().counts(), ArenaCounts::default(), "{name}");
    }
}

/// Inputs are keyed by their content: two spellings of one file with one text
/// are one source version, and a module or program version is one record
/// however many requests construct it, owned by each of them.
#[test]
fn equal_inputs_are_one_record_owned_by_every_request_that_made_it() {
    let db = Database::default();
    let first = request();
    let second = request();
    let source = SourceFile::new(&first, &db, "main.wzi".into(), "".into()).unwrap();
    let alias = SourceFile::new(&second, &db, "./main.wzi".into(), "".into()).unwrap();
    assert_eq!(source, alias);
    let changed = SourceFile::new(&second, &db, "main.wzi".into(), "\n".into()).unwrap();
    assert_ne!(changed, source);
    let module = ModuleFile::new(&first, &db, "main.wzi", "", "main").unwrap();
    assert_eq!(
        ModuleFile::new(&second, &db, "main.wzi", "", "main").unwrap(),
        module
    );
    assert_ne!(
        ModuleFile::new(&second, &db, "./main.wzi", "", "main").unwrap(),
        module
    );
    let program = Program::new(&first, &db, &[module], 0).unwrap();
    assert_eq!(Program::new(&second, &db, &[module], 0).unwrap(), program);
    assert_ne!(Program::new(&second, &db, &[module], 1).unwrap(), program);
    let counts = db.arena_store().counts();
    assert_eq!(
        (
            counts.sources,
            counts.modules,
            counts.programs,
            counts.roots
        ),
        (3, 3, 2, 2)
    );
    drop(second);
    let counts = db.arena_store().counts();
    assert_eq!(
        (
            counts.sources,
            counts.modules,
            counts.programs,
            counts.roots
        ),
        (2, 2, 1, 1)
    );
    drop(first);
    assert_eq!(live(&db), [0; 5]);
}

#[test]
fn a_program_names_the_implicit_prelude_only_when_none_of_its_files_is_the_prelude() {
    let db = Database::default();
    let owner = request();
    let main = ModuleFile::new(&owner, &db, "main.wzi", "", "main").unwrap();
    let prelude = ModuleFile::prelude(&owner, &db).unwrap();
    let implicit = Program::new(&owner, &db, &[main], 0).unwrap();
    let explicit = Program::new(&owner, &db, &[main, prelude], 0).unwrap();
    assert_ne!(explicit, implicit);
    let store = db.arena_store();
    let parts = |program: Program| store.resolve_program(owner.control(), program.0).unwrap();
    assert_eq!(parts(implicit).modules, [main.0]);
    assert_eq!(parts(implicit).implicit_prelude, Some(prelude.0));
    assert_eq!(parts(explicit).modules, [main.0, prelude.0]);
    assert_eq!(parts(explicit).implicit_prelude, None);
}

/// Only `ModuleFile::prelude` makes a prelude: an ordinary module with the
/// prelude's name, path and text is another record with its own analysis,
/// sharing the source's lowering.
#[test]
fn ordinary_construction_never_confers_prelude_origin() {
    let db = Database::default();
    let owner = request();
    let ordinary = ModuleFile::new(&owner, &db, PRELUDE, PRELUDE_SOURCE, PRELUDE).unwrap();
    let prelude = ModuleFile::prelude(&owner, &db).unwrap();
    assert_ne!(ordinary, prelude);
    let first = request();
    let plain = first.analyze(&db, ordinary).unwrap();
    assert!(!plain.is_standard());
    let analyzed = first.analyze(&db, prelude).unwrap();
    assert_prelude(&analyzed);
    assert!(!Arc::ptr_eq(&plain, &analyzed));
    assert!(Arc::ptr_eq(&plain.lowered, &analyzed.lowered));
    first.try_publish().unwrap();
    let counts = db.query_counts();

    let again = request();
    assert_eq!(ModuleFile::prelude(&again, &db).unwrap(), prelude);
    assert!(Arc::ptr_eq(
        &again.analyze(&db, prelude).unwrap(),
        &analyzed
    ));
    assert_eq!(db.query_counts(), counts);
    again.try_publish().unwrap();
}

#[test]
fn reconstructing_flagged_module_data_uses_the_compiler_owned_input() {
    let mut prelude = project::with_prelude(Vec::new()).unwrap().pop().unwrap();
    prelude.name = "display".into();
    prelude.path = "display.wzi".into();
    prelude.source = "\n".into();
    let session = crate::api::Session::from_modules(vec![prelude], 0).unwrap();
    assert_eq!(session.modules.len(), 1);
    assert_prelude(&session.modules[0]);
}

use super::*;
use crate::project::analyze_source;

const MAIN: &str = "import values as values\nfn main() { let _: Int = values.answer() }\n";
const VALUES: &str = "pub fn answer() -> Int { 41 }\n";
const CHANGED: &str = "pub fn answer() -> Str { \"changed\" }\n";

fn session() -> Session {
    Session::from_modules(
        vec![
            analyze_source("main", "main.wzi", MAIN.to_string()),
            analyze_source("values", "values.wzi", VALUES.to_string()),
        ],
        0,
    )
}

fn answers(session: &Session) -> serde_json::Value {
    serde_json::json!({
        "files": session.files(),
        "diagnostics": session.diagnostics(),
        "effects": session.effects(),
        "holes": session.holes(),
    })
}

fn assert_fresh(session: &Session) {
    let fresh = Session::from_modules(session.modules.clone(), session.entry);
    assert_eq!(answers(session), answers(&fresh));
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    let binding = session.checked.execution_modules().expect("bound check");
    assert_eq!(binding.len(), session.modules.len());
    for (checked, module) in binding.iter().zip(&session.modules) {
        assert_eq!(checked.source, module.source);
        assert_eq!(checked.ast.0, std::ptr::from_ref(module.ast()) as usize);
        assert!(Arc::ptr_eq(&checked.assembly, module.execution_identity()));
    }
}

#[test]
fn dropping_a_prepared_edit_preserves_the_published_assembly() {
    let mut session = session();
    let before = answers(&session);
    let modules = session.modules.clone();
    let checked = Arc::clone(&session.checked);
    let revisions = session.revisions.clone();
    let counts = session.query_counts();
    let active = session
        .module_files
        .iter()
        .map(|slot| slot.active)
        .collect::<Vec<_>>();
    let program = session.program.active;

    drop(
        session
            .prepare_edit("values.wzi", CHANGED.to_string())
            .expect("known module"),
    );

    assert_eq!(answers(&session), before);
    assert!(Arc::ptr_eq(&session.checked, &checked));
    assert_eq!(session.revisions, revisions);
    assert!(session.program.active == program);
    for ((old, new), (slot, active)) in modules
        .iter()
        .zip(&session.modules)
        .zip(session.module_files.iter().zip(active))
    {
        assert!(slot.active == active);
        assert!(Arc::ptr_eq(&old.lexed, &new.lexed));
        assert!(Arc::ptr_eq(&old.parsed, &new.parsed));
        assert!(Arc::ptr_eq(&old.lowered, &new.lowered));
        assert!(Arc::ptr_eq(
            old.execution_identity(),
            new.execution_identity()
        ));
    }
    assert!(session.query_counts().check > counts.check);
    let prepared_counts = session.query_counts();
    session
        .prepare_edit("values.wzi", CHANGED.to_string())
        .expect("retry")
        .commit();
    assert_eq!(
        session.query_counts(),
        prepared_counts,
        "the checked candidate can be reused"
    );
    assert_eq!(session.revision("values.wzi"), Some(1));
    assert!(
        !session.diagnostics().is_empty(),
        "the changed return type is checked"
    );
    assert!(Arc::ptr_eq(
        &modules[0].lowered,
        &session.modules[0].lowered
    ));
    assert_fresh(&session);
}

#[test]
fn unchanged_and_unknown_preparations_do_not_allocate_or_query() {
    let mut session = session();
    let counts = session.query_counts();
    let checked = Arc::clone(&session.checked);
    drop(
        session
            .prepare_edit("main.wzi", MAIN.to_string())
            .expect("no-op"),
    );
    session
        .prepare_edit("values.wzi", VALUES.to_string())
        .expect("no-op")
        .commit();
    assert!(session.prepare_edit("absent.wzi", String::new()).is_none());
    assert!(session.module_files.iter().all(|slot| slot.spare.is_none()));
    assert!(session.program.spare.is_none());
    assert!(session.revisions.iter().all(|revision| *revision == 0));
    assert_eq!(session.query_counts(), counts);
    assert!(Arc::ptr_eq(&session.checked, &checked));
}

#[test]
fn later_candidates_use_only_current_modules_and_reuse_two_input_slots() {
    let mut session = session();
    let mut module_ids = vec![Vec::new(); session.modules.len()];
    let mut source_ids = vec![Vec::new(); session.modules.len()];
    let mut programs = Vec::new();
    let mut expected = [MAIN.to_string(), VALUES.to_string()];
    let mut revisions = [0, 0];
    for step in 0..32 {
        let index = step % 2;
        let file = ["main.wzi", "values.wzi"][index];
        let next = if index == 0 {
            format!("{MAIN}\n// revision {step}\n")
        } else {
            format!("pub fn answer() -> Int {{ {step} }}\n")
        };
        let prepared = session
            .prepare_edit(file, next.clone())
            .expect("known module");
        for (index, slots) in prepared.session.module_files.iter().enumerate() {
            for module in std::iter::once(slots.active).chain(slots.spare) {
                if !module_ids[index].contains(&module) {
                    module_ids[index].push(module);
                }
                let source = module.source(&prepared.session.db);
                if !source_ids[index].contains(&source) {
                    source_ids[index].push(source);
                }
            }
        }
        for program in
            std::iter::once(prepared.session.program.active).chain(prepared.session.program.spare)
        {
            if !programs.contains(&program) {
                programs.push(program);
            }
        }
        if step % 3 == 0 {
            drop(prepared);
        } else {
            prepared.commit();
            expected[index] = next;
            revisions[index] += 1;
        }
        for index in 0..2 {
            assert_eq!(session.modules[index].source, expected[index]);
            assert_eq!(session.revisions[index], revisions[index]);
        }
        let files = session.program.active.files(&session.db);
        assert!(
            files
                == &session
                    .module_files
                    .iter()
                    .map(|slots| slots.active)
                    .collect::<Vec<_>>()
        );
        assert_fresh(&session);
    }
    assert_eq!(programs.len(), 2);
    assert_eq!(
        module_ids.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![2, 2, 1]
    );
    assert_eq!(
        source_ids.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![2, 2, 1]
    );
    assert!(session.edit("main.wzi", MAIN.to_string()));
    assert_eq!(session.revision("main.wzi"), Some(revisions[0] + 1));
    assert_fresh(&session);
}

#[test]
fn a_prepared_graph_refresh_publishes_revision_mapping_only_on_commit() {
    let mut session = session();
    assert!(session.edit("values.wzi", CHANGED.to_string()));
    let before = answers(&session);
    let revisions = session.revisions.clone();
    let checked = Arc::clone(&session.checked);
    let next = || {
        Session::from_modules(
            vec![
                analyze_source("values", "values.wzi", CHANGED.to_string()),
                analyze_source("main", "main.wzi", format!("{MAIN}\n")),
                analyze_source(
                    "extra",
                    "extra.wzi",
                    "pub fn extra() -> Int { 1 }\n".to_string(),
                ),
            ],
            1,
        )
    };
    drop(session.prepare_refresh(next()));
    assert_eq!(answers(&session), before);
    assert_eq!(session.revisions, revisions);
    assert!(Arc::ptr_eq(&checked, &session.checked));
    session.prepare_refresh(next()).commit();
    assert_eq!(session.revision("values.wzi"), Some(1));
    assert_eq!(session.revision("main.wzi"), Some(1));
    assert_eq!(session.revision("extra.wzi"), Some(0));
    assert_eq!(session.entry, 1);
    assert_fresh(&session);
}

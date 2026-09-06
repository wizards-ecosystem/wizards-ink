use std::sync::Arc;

use salsa::Setter;

use super::*;
use crate::{RootDatabase, project};

fn request() -> CompilerRequest {
    CompilerRequest::new(Default::default())
}

fn assert_prelude(module: &project::ModuleData) {
    assert!(module.is_prelude());
    assert_eq!(module.name, PRELUDE);
    assert_eq!(module.path, PRELUDE);
    assert_eq!(module.source, PRELUDE_SOURCE);
}

#[test]
fn ordinary_construction_and_builder_defaults_do_not_confer_prelude_origin() {
    let db = RootDatabase::default();
    let source = SourceFile::new(&db, PRELUDE.into(), PRELUDE_SOURCE.into());
    let ordinary = ModuleFile::new(&db, source, PRELUDE.into());
    let built = ModuleFile::builder(source, PRELUDE.into())
        .origin(Default::default())
        .new(&db);
    let request = request();
    let first = request.analyze(&db, ordinary).unwrap();
    let second = request.analyze(&db, built).unwrap();
    assert!(!first.is_prelude());
    assert!(Arc::ptr_eq(&first, &second));

    let authentic = project::prelude_input(&request, &db).unwrap();
    let prelude = request.analyze(&db, authentic).unwrap();
    assert_prelude(&prelude);
    assert!(!Arc::ptr_eq(&first, &prelude));
    assert!(Arc::ptr_eq(&first.lowered, &prelude.lowered));
    let counts = db.query_counts();
    assert!(project::prelude_input(&request, &db).unwrap() == authentic);
    assert!(Arc::ptr_eq(
        &request.analyze(&db, authentic).unwrap(),
        &prelude
    ));
    assert_eq!(db.query_counts(), counts);
    request.try_publish().unwrap();
}

#[test]
fn changing_the_private_origin_revalidates_an_unchanged_canonical_source() {
    let mut db = RootDatabase::default();
    let first = request();
    let authentic = project::prelude_input(&first, &db).unwrap();
    let ordinary = ModuleFile::new(&db, authentic.source(&db), PRELUDE.into());
    let expected = first.analyze(&db, ordinary).unwrap();
    let previous = first.analyze(&db, authentic).unwrap();
    assert_prelude(&previous);
    let counts = db.query_counts();
    first.try_publish().unwrap();

    authentic.set_origin(&mut db).to(ModuleOrigin::default());
    let fresh = request();
    let actual = fresh.analyze(&db, authentic).unwrap();
    assert!(!actual.is_prelude());
    assert!(!Arc::ptr_eq(&actual, &previous));
    assert!(Arc::ptr_eq(&actual.lowered, &expected.lowered));
    let next = db.query_counts();
    assert_eq!(
        (next.lex, next.parse, next.lower),
        (counts.lex, counts.parse, counts.lower)
    );
    assert_eq!(next.analyze, counts.analyze + 1);
    fresh.try_publish().unwrap();
}

#[test]
fn stopped_cached_prelude_lookup_refuses_without_poisoning_a_fresh_request() {
    let db = RootDatabase::default();
    let first = request();
    let input = project::prelude_input(&first, &db).unwrap();
    let expected = first.analyze(&db, input).unwrap();
    first.try_publish().unwrap();
    let counts = db.query_counts();

    let stopped = request();
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(
        project::prelude_input(&stopped, &db).err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(stopped.try_publish(), Err(CompilerError::Cancelled));
    let fresh = request();
    assert!(project::prelude_input(&fresh, &db).unwrap() == input);
    assert!(Arc::ptr_eq(&fresh.analyze(&db, input).unwrap(), &expected));
    assert_eq!(db.query_counts(), counts);
    fresh.try_publish().unwrap();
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

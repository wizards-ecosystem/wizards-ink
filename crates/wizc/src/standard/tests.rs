use super::*;

use crate::compiler_control::{CompilerProfile, CompilerRequest};

#[test]
fn a_standard_module_is_found_by_its_import_and_its_name() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let budget = request.control();
    assert_eq!(imported(budget, "json").unwrap().unwrap().name, "std.json");
    assert!(imported(budget, "fs").unwrap().is_none());
    assert!(imported(budget, "prelude").unwrap().is_none());
    assert_eq!(named(budget, PRELUDE).unwrap().unwrap().path, PRELUDE);
    assert_eq!(
        named(budget, "std.json").unwrap().unwrap().path,
        "<std.json>"
    );
    assert!(named(budget, "json").unwrap().is_none());
}

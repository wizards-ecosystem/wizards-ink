use super::*;

use crate::check::types::Ty;
use crate::compiler_control::{CompilerControl, CompilerProfile};
use crate::span::Span;

#[test]
fn table_retirement_counts_owned_payloads_without_scanning_text() {
    let control = CompilerControl::new(CompilerProfile::default());
    let mut tables = ModuleTables::default();
    assert_eq!(tables.retirement_work_in(&control).unwrap(), 29);
    tables.bindings.push(Binding {
        name: "ordinary name".into(),
        ty: Ty::Int,
        declaration: Span::new(0, 1),
        visible_from: 0,
        over: Span::new(0, 1),
        assignable: false,
        parameter: false,
    });
    assert_eq!(tables.retirement_work_in(&control).unwrap(), 32);
    tables.bindings[0].name = "a different ordinary name".into();
    assert_eq!(tables.retirement_work_in(&control).unwrap(), 32);
    tables.bindings[0].ty = Ty::List(Box::new(Ty::Bool));
    assert_eq!(tables.retirement_work_in(&control).unwrap(), 34);
    assert_eq!(tables.bindings[0].name, "a different ordinary name");
}

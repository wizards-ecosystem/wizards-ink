use super::*;

use crate::check::BodyInfo;
use crate::compiler_control::CompilerProfile;
use crate::compiler_control::{CompilerControl, CompilerLimits};

fn append(module: &mut ast::Module, kind: ExprKind) -> ExprId {
    let id = ExprId(module.exprs.len() as u32);
    module.exprs.push(ast::Expr {
        kind,
        span: Span::new(0, 0),
    });
    id
}

fn deep_scopes() -> (ast::Module, ModuleTables, ExprId) {
    let mut module = ast::Module::default();
    let mut body = append(
        &mut module,
        ExprKind::Int(crate::numeric::Exact::from_i64(0)),
    );
    for _ in 0..20_000 {
        body = append(
            &mut module,
            ExprKind::Scope {
                body,
                deterministic: false,
            },
        );
    }
    let mut tables = ModuleTables::default();
    tables.bodies.insert(body, BodyInfo::default());
    (module, tables, body)
}

#[test]
fn deep_scopes_fit_the_ordinary_thread_stack_and_stop_on_budget() {
    std::thread::spawn(|| {
        let (module, tables, body) = deep_scopes();
        let world = World::new();
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut diagnostics = TransferredVec::new(&budget).unwrap();
        check_body(
            &budget,
            &world,
            ModuleId(crate::check::world::STD_MODULES as u32),
            &module,
            &tables,
            body,
            &mut diagnostics,
        )
        .unwrap();
        assert!(diagnostics.as_slice().is_empty());

        let stopped = CompilerControl::new(
            CompilerLimits {
                work: 1_000,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut diagnostics = TransferredVec::new(&stopped).unwrap();
        let error = check_body(
            &stopped,
            &world,
            ModuleId(crate::check::world::STD_MODULES as u32),
            &module,
            &tables,
            body,
            &mut diagnostics,
        )
        .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    })
    .join()
    .expect("the handle walk fits the ordinary thread stack");
}

#[test]
fn an_inout_target_that_cannot_hold_a_handle_keeps_none() {
    for (source, expected) in [
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/escape/an_inout_target_that_cannot_hold_a_handle_keeps_none-01.wzi"
            ),
            &[][..],
        ),
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/escape/an_inout_target_that_cannot_hold_a_handle_keeps_none-02.wzi"
            ),
            &[][..],
        ),
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/escape/an_inout_target_that_cannot_hold_a_handle_keeps_none-03.wzi"
            ),
            &["task-escapes-scope"][..],
        ),
    ] {
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let codes = checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == crate::diagnostics::Severity::Error)
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>();
        assert_eq!(codes, expected);
    }
}

#[test]
fn a_tuple_assignment_cannot_keep_a_handle_past_its_scope() {
    let declarations = "fn work() -> Int { 1 }\n";
    for (body, refused) in [
        (
            "fn main() { var outer = None\nvar x = 0\nscope {\n(outer, x) = (Some(spawn work()), 1)\n}\n}",
            true,
        ),
        (
            "fn main() { var outer = None\nvar x = 0\nvar y = 0\nscope {\n((outer, x), y) = ((Some(spawn work()), 1), 2)\n}\n}",
            true,
        ),
        (
            "fn main() { var outer = None\nvar x = 0\nscope {\nlet pair = (Some(spawn work()), 1)\n(outer, x) = pair\n}\n}",
            true,
        ),
        (
            "fn main() { var x = 0\nscope {\nvar inner = None\n(inner, x) = (Some(spawn work()), 1)\n}\n}",
            false,
        ),
        (
            "fn main() { var x = 0\nscope {\nvar inner = None\nlet pair = (Some(spawn work()), 1)\n(inner, x) = pair\n}\n}",
            false,
        ),
        (
            "fn main() { var total = 0\nvar other = 0\nscope {\nlet (h, n) = (spawn work(), 5)\n(total, other) = (n, 1)\nlet _ = h.join()\n}\nlet _ = total + other\n}",
            false,
        ),
        (
            "fn main() { var total = 0\nscope {\nlet (h, n) = (spawn work(), 5)\ntotal = n\nlet _ = h.join()\n}\nlet _ = total\n}",
            false,
        ),
        (
            "fn main() { var total = 0\nscope {\nmatch (spawn work(), 5) {\n(h, n) => {\ntotal = n\nlet _ = h.join()\n}\n}\n}\nlet _ = total\n}",
            false,
        ),
        (
            "fn main() { var outer = None\nscope {\nlet (h, n) = (Some(spawn work()), 5)\nouter = h\nlet _ = n\n}\n}",
            true,
        ),
        (
            "fn main() { var outer = None\nscope {\nlet pair = (Some(spawn work()), 5)\nmatch pair {\n(h, _) => {\nouter = h\n}\n}\n}\n}",
            true,
        ),
    ] {
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", format!("{declarations}{body}\n"))
                .unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let codes = checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == crate::diagnostics::Severity::Error)
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>();
        let expected: &[&str] = if refused {
            &["task-escapes-scope"]
        } else {
            &[]
        };
        assert_eq!(codes, expected, "{body}");
    }
}

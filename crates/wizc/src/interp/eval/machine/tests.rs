use super::*;

use crate::check::PatRes;
use crate::execution::FailureCause;
use crate::interp::StackEntry;
use crate::interp::eval::TEST_SEED;
use crate::interp::eval::tests::{failure, load, named, profile};
use crate::project::ModuleData;

#[test]
fn failed_delivery_cleans_remaining_finals_result_and_restored_caller_in_order() {
    let source = r#"
resource Marker { name: String }
fn helper() uses io { print("helper") }
fn close(value: Marker) uses io {
match value { Marker(name: name) => {
    print("closed {name}")
    if name == "third" { helper() }
} }
}
fn transfer(first: inout Marker, second: inout Marker, third: inout Marker) -> Marker uses io {
Marker(name: "result")
}
fn main() uses io {
var first = Marker(name: "first")
var values = [Marker(name: "second")]
var third = Marker(name: "third")
let guard = Marker(name: "guard")
let result = transfer(&first, &values[0], &third)
}
"#;
    let (modules, checked) = load(source);
    let module = checked.entry;
    let main = named(&checked, "main");
    let transfer = named(&checked, "transfer");
    let tables = checked.tables(module);
    let ast = modules[0].ast();
    let call = *tables
        .call_resolutions
        .iter()
        .find(|(_, resolution)| resolution.target == CallTarget::Fn(transfer))
        .unwrap()
        .0;
    let slot = |name: &str| {
        tables
            .name_resolutions
            .iter()
            .find_map(|(expr, resolution)| {
                let span = ast.expr(*expr).span;
                match resolution {
                    NameRes::Local(slot)
                        if &source[span.start as usize..span.end as usize] == name =>
                    {
                        Some(*slot)
                    }
                    _ => None,
                }
            })
            .or_else(|| {
                tables
                    .pattern_resolutions
                    .iter()
                    .find_map(|(pat, resolution)| {
                        let span = ast.pat(*pat).span;
                        match resolution {
                            PatRes::Binding(slot)
                                if &source[span.start as usize..span.end as usize] == name =>
                            {
                                Some(*slot)
                            }
                            _ => None,
                        }
                    })
            })
            .unwrap()
    };
    let marker = checked
        .world
        .structs
        .iter()
        .position(|info| info.name == "Marker")
        .unwrap();
    let value = |name: &str| Value::Struct {
        id: crate::check::types::StructId(marker as u32),
        fields: Heap::new(vec![Value::str(name)]),
    };
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    for limit in [1, 4] {
        let mut output = Vec::new();
        let mut stderr = Vec::new();
        let result = {
            let mut driver = crate::runtime::ProductionDriver::new(
                Vec::new(),
                TEST_SEED,
                &mut output,
                &mut stderr,
            );
            let mut interp =
                Interp::with_profile(&checked, &units, &mut driver, profile(limit)).unwrap();
            let mut root = interp.new_frame(module, checked.world.fn_info(main).body);
            interp.write_slot(&mut root, slot("first"), Value::unit());
            interp.write_slot(
                &mut root,
                slot("values"),
                Value::List(WzList::new(Vec::new())),
            );
            interp.write_slot(&mut root, slot("third"), Value::unit());
            interp.write_slot(&mut root, slot("guard"), value("guard"));
            let mut callee = interp.new_frame(module, checked.world.fn_info(transfer).body);
            for (param, name) in ["first", "second", "third"].into_iter().enumerate() {
                interp.write_slot(&mut callee, param as u32, value(name));
            }
            interp.stack.push(StackEntry {
                name: "transfer".into(),
                module,
                span: ast.expr(call).span,
            });
            let ownership = interp.depth.enter(CallAdmission::Guest).unwrap();
            let mut machine = Machine::new(&mut interp, root);
            machine.frames.push(callee);
            let writebacks = ["first", "values", "third"]
                .into_iter()
                .enumerate()
                .map(|(param, name)| {
                    (
                        param,
                        Place {
                            root: NameRes::Local(slot(name)),
                            projs: if param == 1 {
                                vec![Proj::ListIdx(0)]
                            } else {
                                Vec::new()
                            },
                            span: ast.expr(call).span,
                        },
                    )
                })
                .collect();
            let action = machine.finish_call(
                CallBoundary {
                    expr: Some(call),
                    writebacks,
                    module,
                    span: ast.expr(call).span,
                    ownership,
                },
                value("result"),
            );
            let (result, _) = machine.run_action(action);
            assert_eq!(interp.depth.active(), 0);
            assert!(interp.stack.is_empty());
            result
        };
        let panic = failure(result);
        assert!(panic.message.contains("out of bounds"));
        assert_eq!(panic.suppressed.len(), usize::from(limit == 1));
        if limit == 1 {
            assert!(matches!(
                panic.suppressed[0].cause,
                FailureCause::ResourceLimit(_)
            ));
        }
        assert_eq!(
            String::from_utf8(output).unwrap(),
            if limit == 1 {
                "closed third\nclosed second\nclosed result\nclosed guard\nclosed first\n"
            } else {
                "closed third\nhelper\nclosed second\nclosed result\nclosed guard\nclosed first\n"
            }
        );
        assert!(stderr.is_empty());
    }
}

#[test]
fn preflight_failure_keeps_move_sources_and_retires_completed_defaults() {
    let source = r#"
resource Marker { name: String }
fn close(value: Marker) uses io {
match value { Marker(name: name) => print("closed {name}") }
}
fn take(first: inout Marker, number: inout Int, supplied: Marker, made: Marker = Marker(name: "default")) uses io {
number += 1
}
fn main() uses io {
var first = Marker(name: "first")
var values = [1]
let guard = Marker(name: "guard")
take(&first, &values[0], Marker(name: "supplied"))
}
"#;
    let (modules, checked) = load(source);
    let module = checked.entry;
    let main = named(&checked, "main");
    let take = named(&checked, "take");
    let tables = checked.tables(module);
    let ast = modules[0].ast();
    let (call, resolution) = tables
        .call_resolutions
        .iter()
        .find(|(_, resolution)| resolution.target == CallTarget::Fn(take))
        .unwrap();
    let call = *call;
    let ast::ExprKind::Call { args, .. } = ast.expr(call).kind.clone() else {
        panic!("named fixture call")
    };
    let slot = |name: &str| {
        tables
            .pattern_resolutions
            .iter()
            .find_map(|(pat, resolution)| {
                let span = ast.pat(*pat).span;
                match resolution {
                    PatRes::Binding(slot)
                        if &source[span.start as usize..span.end as usize] == name =>
                    {
                        Some(*slot)
                    }
                    _ => None,
                }
            })
            .unwrap()
    };
    let marker = checked
        .world
        .structs
        .iter()
        .position(|info| info.name == "Marker")
        .unwrap();
    let value = |name: &str| Value::Struct {
        id: crate::check::types::StructId(marker as u32),
        fields: Heap::new(vec![Value::str(name)]),
    };
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    for invalidated in [false, true] {
        let mut output = Vec::new();
        let mut stderr = Vec::new();
        let result = {
            let mut driver = crate::runtime::ProductionDriver::new(
                Vec::new(),
                TEST_SEED,
                &mut output,
                &mut stderr,
            );
            let mut interp =
                Interp::with_profile(&checked, &units, &mut driver, profile(4)).unwrap();
            let mut root = interp.new_frame(module, checked.world.fn_info(main).body);
            interp.write_slot(&mut root, slot("first"), value("first"));
            interp.write_slot(
                &mut root,
                slot("values"),
                Value::List(WzList::new(if invalidated {
                    Vec::new()
                } else {
                    vec![Value::Int(1)]
                })),
            );
            interp.write_slot(&mut root, slot("guard"), value("guard"));
            let supplied = tables.linear_temps[&args[2].value];
            interp.write_slot(&mut root, supplied, value("supplied"));
            let mut state = ResolvedCall::new(
                call,
                resolution.clone(),
                None,
                args.clone(),
                false,
                ast.expr(call).span,
            );
            state.next_param = resolution.args.len();
            state.params = vec![
                Value::unit(),
                Value::unit(),
                value("supplied"),
                value("default"),
            ];
            state.writebacks = vec![
                (
                    0,
                    Place {
                        root: NameRes::Local(slot("first")),
                        projs: Vec::new(),
                        span: ast.expr(args[0].value).span,
                    },
                ),
                (
                    1,
                    Place {
                        root: NameRes::Local(slot("values")),
                        projs: vec![Proj::ListIdx(0)],
                        span: ast.expr(args[1].value).span,
                    },
                ),
            ];
            let mut machine = Machine::new(&mut interp, root);
            let action = machine.next_param(state);
            let (result, _) = machine.run_action(action);
            assert_eq!(interp.depth.active(), 0);
            assert!(interp.stack.is_empty());
            result
        };
        if invalidated {
            let panic = failure(result);
            assert!(panic.message.contains("out of bounds"));
            assert_eq!(panic.span, ast.expr(args[1].value).span);
            assert_eq!(
                String::from_utf8(output).unwrap(),
                "closed default\nclosed supplied\nclosed guard\nclosed first\n"
            );
        } else {
            assert!(result.is_ok());
            assert_eq!(
                String::from_utf8(output).unwrap(),
                "closed default\nclosed supplied\n"
            );
        }
        assert!(stderr.is_empty());
    }
}

#[test]
fn failed_builtin_delivery_uses_its_canonical_caller_plan() {
    let source = r#"
resource Marker { name: String }
fn close(value: Marker) uses io {
match value { Marker(name: name) => print("closed {name}") }
}
fn main() uses io {
var rows = [[Marker(name: "first")]]
let guard = Marker(name: "guard")
push(&rows[0], Marker(name: "new"))
}
"#;
    let (modules, checked) = load(source);
    let module = checked.entry;
    let main = named(&checked, "main");
    let tables = checked.tables(module);
    let ast = modules[0].ast();
    let (call, resolution) = tables
        .call_resolutions
        .iter()
        .find(|(_, resolution)| match resolution.target {
            CallTarget::Builtin(id) => {
                checked.world.builtin(id).kind == crate::check::world::Builtin::ListPush
            }
            _ => false,
        })
        .unwrap();
    let call = *call;
    let ast::ExprKind::Call { args, .. } = ast.expr(call).kind.clone() else {
        panic!("builtin fixture call")
    };
    let receiver = args[0].value;
    let slot = |name: &str| {
        tables
            .pattern_resolutions
            .iter()
            .find_map(|(pat, resolution)| {
                let span = ast.pat(*pat).span;
                match resolution {
                    PatRes::Binding(slot)
                        if &source[span.start as usize..span.end as usize] == name =>
                    {
                        Some(*slot)
                    }
                    _ => None,
                }
            })
            .unwrap()
    };
    let marker = checked
        .world
        .structs
        .iter()
        .position(|info| info.name == "Marker")
        .unwrap();
    let value = |name: &str| Value::Struct {
        id: crate::check::types::StructId(marker as u32),
        fields: Heap::new(vec![Value::str(name)]),
    };
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let mut output = Vec::new();
    let mut stderr = Vec::new();
    let result = {
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), TEST_SEED, &mut output, &mut stderr);
        let mut interp = Interp::with_profile(&checked, &units, &mut driver, profile(4)).unwrap();
        let mut root = interp.new_frame(module, checked.world.fn_info(main).body);
        interp.write_slot(
            &mut root,
            slot("rows"),
            Value::List(WzList::new(Vec::new())),
        );
        interp.write_slot(&mut root, slot("guard"), value("guard"));
        let mut state = ResolvedCall::new(
            call,
            resolution.clone(),
            None,
            args,
            false,
            ast.expr(call).span,
        );
        state.params = vec![Value::List(WzList::new(vec![value("first")])), value("new")];
        state.writebacks = vec![(
            0,
            Place {
                root: NameRes::Local(slot("rows")),
                projs: vec![Proj::ListIdx(0)],
                span: ast.expr(receiver).span,
            },
        )];
        let mut machine = Machine::new(&mut interp, root);
        let action = machine.dispatch_resolved(state);
        let (result, _) = machine.run_action(action);
        assert_eq!(interp.depth.active(), 0);
        assert!(interp.stack.is_empty());
        result
    };
    let panic = failure(result);
    assert!(panic.message.contains("out of bounds"));
    assert_eq!(panic.span, ast.expr(receiver).span);
    assert_eq!(
        String::from_utf8(output).unwrap(),
        "closed new\nclosed first\nclosed guard\n"
    );
    assert!(stderr.is_empty());
}

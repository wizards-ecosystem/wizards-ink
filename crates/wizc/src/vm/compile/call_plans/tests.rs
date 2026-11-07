use super::*;

use crate::ast::ExprKind;
use crate::check::CallTarget;
use crate::vm::code::{Callee, Mode as OperandMode, OwnershipClass, Place, PlanKind, Root};
use crate::vm::compile::compile;

#[test]
fn defaults_and_named_arguments_keep_source_acquisition_order() {
    let source = include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_calls/defaults_and_named_arguments_keep_source_acquisition_order-01.wzi"
    );
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let tables = &checked.module_tables()[0];
    let (expr, target) = tables
        .call_resolutions
        .iter()
        .find_map(|(&expr, call)| {
            let CallTarget::Fn(id) = call.target else {
                return None;
            };
            (checked.world.fn_info(id).name == "take").then_some((expr, id))
        })
        .expect("checked named call");
    let ExprKind::Call { args, .. } = &modules[0].ast().expr(expr).kind else {
        panic!("direct call")
    };
    let before = &tables.pre_call_drops[&expr];
    assert_eq!(before.len(), 3);
    assert_eq!(before[0].slot, tables.linear_temps[&args[1].value]);
    assert_eq!(before[1].slot, tables.linear_temps[&args[0].value]);
    let outer = before[2].slot;
    let post = &tables.unwind_drops[&modules[0].ast().expr(expr).span];
    assert_eq!(
        post.iter().map(|drop| drop.slot).collect::<Vec<_>>(),
        [outer]
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = compile(&checked, &units).expect("structurally verified bytecode");
    let body = program
        .bodies
        .iter()
        .find(|body| body.name == "main")
        .unwrap();
    let (call_pc, start) = body
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match op {
            Op::Call(_, Callee::Fn(id), start, 4, _) if *id == target => Some((pc, *start)),
            _ => None,
        })
        .unwrap();
    let slots = |plan: &CleanupPlan| {
        plan.entries
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>()
    };
    // A seat, default or call holds its argument owners before dispatch, then resumes at its span.
    let plans = |pc: usize| {
        let plan = &program.cleanups[body.unwind[pc] as usize];
        let PlanKind::PendingCall { resume } = plan.kind else {
            panic!("an instruction holding argument owners names a pending-call plan")
        };
        (slots(plan), slots(&program.cleanups[resume as usize]))
    };
    assert_eq!(
        plans(call_pc),
        (
            vec![start + 3, start + 2, start, start + 1, outer],
            vec![outer]
        )
    );
    let defaults: Vec<_> = body
        .code
        .iter()
        .enumerate()
        .filter_map(|(pc, op)| match op {
            Op::CallDefault(dst, default) => Some((pc, *dst, *default)),
            _ => None,
        })
        .collect();
    assert_eq!(defaults.len(), 2);
    assert_eq!(
        plans(defaults[0].0),
        (vec![start, start + 1, outer], vec![outer])
    );
    assert_eq!(
        plans(defaults[1].0),
        (vec![start + 2, start, start + 1, outer], vec![outer])
    );
    for (_, _, default) in defaults {
        let body = program.body(default);
        assert_eq!(body.param_count(), 0);
        assert!(body.registers > 0);
    }
    for param in &checked.world.fn_info(target).params[2..] {
        let default = param.default.unwrap();
        let layout = &tables.bodies[&default];
        assert!(!tables.closures.contains_key(&default));
        assert!(layout.slots > 0);
        assert_eq!(
            layout.param_bounds,
            tables.bodies[&checked.world.fn_info(target).body].param_bounds
        );
        assert!(tables.linear_temps[&default] < layout.slots);
    }
}

#[test]
fn inout_arguments_stay_in_their_source_places_until_call() {
    let source = include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_tree/transferred-01.wzi"
    );
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = compile(&checked, &units).unwrap();
    let body = program
        .bodies
        .iter()
        .find(|body| body.name == "main")
        .unwrap();
    let (pc, start, writeback) = body
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match op {
            Op::Call(_, Callee::Fn(id), start, 2, table)
                if checked.world.fn_info(*id).name == "take" =>
            {
                Some((pc, *start, *table))
            }
            _ => None,
        })
        .unwrap();
    let writebacks = &program.writebacks[writeback as usize];
    assert_eq!(writebacks.len(), 1);
    let Root::Local(borrowed) = writebacks[0].source.place.root else {
        panic!("local owner")
    };
    assert!(!body.code[..pc].iter().any(|op| matches!(op,
        Op::Load(_, Operand { place: Place { root: Root::Local(source), .. }, mode: OperandMode::Move }) if *source == borrowed
    )));
    assert_eq!(writebacks[0].param, 1);
    let plan = &program.cleanups[body.unwind[pc] as usize];
    assert!(matches!(plan.kind, PlanKind::PendingCall { .. }));
    let plan = &plan.entries;
    assert_eq!(plan.len(), 3);
    assert_eq!(plan[0].slot, start);
    assert_eq!(plan[1].slot, borrowed);
    assert!(!plan.iter().any(|drop| drop.slot == start + 1));
}

#[test]
fn exhausted_consuming_cursor_has_an_explicit_residue_disposition() {
    let source = r#"
resource Token { n: Int }
fn close(token: Token) uses io { match token { Token(n: n) => print("closed {n}") } }
fn main() uses io { for token in [Token(n: 1), Token(n: 2)] { close(token) } }
"#;
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = compile(&checked, &units).unwrap();
    let body = program
        .bodies
        .iter()
        .find(|body| body.name == "main")
        .unwrap();
    let (take, collection) = body
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match op {
            Op::IterElem(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(collection),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
                _,
            ) => Some((pc, *collection)),
            _ => None,
        })
        .expect("consuming cursor");
    assert!(
        body.code[take + 1..].iter().any(|op| match op {
            Op::Cleanup(_, plan) => program.cleanups[*plan as usize]
                .entries
                .iter()
                .any(|drop| drop.slot == collection),
            _ => false,
        }),
        "cursor {collection} has no normal residue disposition: {body:#?}"
    );
}

#[test]
fn whole_transfers_preserve_the_pointwise_source_class() {
    let source = r#"fn main() uses io {
 let values = [1, 2]
 print("{values}")
}"#;
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = compile(&checked, &units).unwrap();
    for body in &program.bodies {
        let flow = crate::vm::memory::OwnershipFlow::new(&program, body);
        flow.walk(&program, body, |pc, classes| {
            if let Op::Assign(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(source),
                            path: 0,
                        },
                    ..
                },
            )
            | Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(source),
                            path: 0,
                        },
                    ..
                },
            ) = body.code[pc]
            {
                assert_eq!(
                    body.result_ownership[pc], classes[source as usize],
                    "{} pc{pc}",
                    body.name
                );
            }
        });
    }
}

#[test]
fn linear_register_tables_agree_with_the_replayed_ownership_flow() {
    let mut linear_pcs = 0;
    for version in ["v0.1", "v0.2", "v0.3"] {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(version);
        for entry in std::fs::read_dir(root).expect("example corpus") {
            let path = entry.expect("entry").path();
            if path.extension().is_none_or(|extension| extension != "wzi") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read example");
            let modules = crate::project::with_prelude(vec![
                crate::project::analyze_source("main", "main.wzi", source).unwrap(),
            ])
            .unwrap();
            let checked = crate::project::check_modules(&modules, 0).unwrap();
            assert!(!checked.has_errors(), "{}", path.display());
            let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
            let program = compile(&checked, &units).unwrap();
            for body in &program.bodies {
                let flow = crate::vm::memory::OwnershipFlow::new(&program, body);
                let table = crate::vm::memory::LinearRegisters::of(&program, body);
                for pc in 0..body.code.len() {
                    let replayed: Vec<u32> = flow
                        .state_before(&program, body, pc)
                        .iter()
                        .enumerate()
                        .filter(|(_, class)| **class == OwnershipClass::Linear)
                        .map(|(reg, _)| reg as u32)
                        .collect();
                    linear_pcs += usize::from(!replayed.is_empty());
                    assert_eq!(
                        table.before(pc),
                        replayed,
                        "{} {} pc{pc}",
                        path.display(),
                        body.name
                    );
                }
            }
        }
    }
    assert!(linear_pcs > 0, "the corpus holds no linear value");
}

#[test]
fn structured_parameter_prologue_preserves_preoperation_owners() {
    let source = r#"
resource Token { n: Int }
fn close(token: Token) uses io { match token { Token(n: n) => print("closed {n}") } }
fn consume((left, right): (Token, Token)) uses io {
 close(left)
 close(right)
}
fn main() uses io { consume((Token(n: 1), Token(n: 2))) }
"#;
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = compile(&checked, &units).unwrap();
    let body = program
        .bodies
        .iter()
        .find(|body| body.name == "consume")
        .unwrap();
    let classes =
        crate::vm::memory::OwnershipFlow::new(&program, body).state_before(&program, body, 1);
    let plan = &program.cleanups[body.unwind[1] as usize];
    for (reg, class) in classes.iter().enumerate() {
        if *class == OwnershipClass::Linear {
            assert!(
                plan.entries.iter().any(|drop| drop.slot == reg as u32),
                "prologue pc1 omits owner {reg}; plan={plan:?}; body={body:#?}"
            );
        }
    }
}

#[test]
fn tuple_delivery_records_actual_selected_classes_under_lexical_bounds() {
    let source = r#"
resource Token { n: Int }
fn close(token: Token) uses io { match token { Token(n: n) => print("closed {n}") } }
fn assign<resource T>(value: T) uses io {
 var index = 0
 var text = ""
 var payload = value
 let moved = payload
 (index, text, payload) = (1, "hello", moved)
 let _ = payload
 print("{index} {text}")
}
fn copy_assign<T>(value: T) {
 var index = 0
 var text = ""
 var payload = value
 (index, text, payload) = (1, "hello", value)
}
fn main() uses io { assign(Token(n: 1))
 copy_assign("value") }
"#;
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = compile(&checked, &units).unwrap();
    for (name, last) in [
        ("assign", OwnershipClass::Linear),
        ("copy_assign", OwnershipClass::Counted),
    ] {
        let body = program
            .bodies
            .iter()
            .find(|body| body.name == name)
            .unwrap();
        let classes: Vec<_> = body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::TupleWrite(_, _, _, _, class) => Some(*class),
                _ => None,
            })
            .collect();
        assert_eq!(
            classes,
            [OwnershipClass::None, OwnershipClass::Counted, last]
        );
    }
}

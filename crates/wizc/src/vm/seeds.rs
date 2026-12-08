//! The image seeds of the `wirm_image` fuzz target, which `examples/image_seeds.rs` writes.

use crate::check::MainAbi;
use crate::check::world::Close;
use crate::project;
use crate::vm::code::{Body, Callee, Op, Reg};

use super::Program;

/// A one-module program from source, compiled as `wzi run` compiles it; panics on source that does not check.
pub fn compile_source(source: &str) -> Program {
    let module =
        project::analyze_source("main", "main.wzi", source.into()).expect("the source parses");
    assert!(module.syntax_diagnostics().is_empty());
    let modules = project::with_prelude(vec![module]).expect("the prelude loads");
    let checked = project::check_modules(&modules, 0).expect("the source checks");
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .map(|tables| &tables.diagnostics)
            .collect::<Vec<_>>()
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    super::compile(&checked, &units).expect("checked source has structural bytecode")
}

const BOUND: &str = "interface Area {\n fn area(value: Self) -> Int\n}\n\
     struct Square {\n side: Int\n}\n\
     struct Rect {\n width: Int\n height: Int\n}\n\
     conform Square to Area {\n fn area(value: Square) -> Int {\n value.side * value.side\n }\n}\n\
     conform Rect to Area {\n fn area(value: Rect) -> Int {\n value.width * value.height\n }\n}\n\
     fn total<T: Area>(value: T) -> Int {\n value.area()\n}\n\
     fn main() uses io {\n print(\"{total(Square(side: 2)) + total(Rect(width: 2, height: 3))}\")\n}\n";

const SUPERVISED: &str = "fn flaky() -> Int {\n panic(\"always\")\n}\n\
     fn five(n: Int) -> Int {\n n + 3\n}\n\
     fn main() uses io {\n print(\"{five(2)}\")\n match supervise restart(limit: 2) {\n flaky()\n } {\n\
     Ok(value) => print(\"{value}\")\n Err(fault) => print(fault.summary())\n }\n}\n";

const RESOURCE: &str = "resource Handle {\n id: Int\n}\n\
     fn close(h: Handle) uses io {\n match h {\n Handle(id: id) => print(\"closed {id}\")\n }\n}\n\
     fn main() uses io {\n let h = Handle(id: 1)\n print(\"{h.id}\")\n}\n";

type Change = fn(&mut Program);

/// The malformed image seeds of the `wirm_image` fuzz target, by name: each is refused by the
/// verifier, or verifies and traps with the named message where the verifier cannot see a register's type.
pub fn malformed_image_seeds() -> Vec<(&'static str, Vec<u8>, Option<&'static str>)> {
    const DICTIONARY: Option<&str> = Some("invalid WIR dictionary for a bound call");
    const SUPERVISE: Option<&str> = Some("invalid WIR operand for `supervise`");
    let changes: [(&str, &str, Change, Option<&str>); 12] = [
        (
            "bound_conformance_negative",
            BOUND,
            |program| dictionary_ints(program, -1),
            DICTIONARY,
        ),
        (
            "bound_slots_out_of_range",
            BOUND,
            |program| program.conformance_slots.fill(99),
            DICTIONARY,
        ),
        ("bound_dictionary_int", BOUND, dictionary_int, None),
        (
            "supervise_closure_read_after",
            SUPERVISED,
            |program| read_after(program, false),
            None,
        ),
        (
            "supervise_policy_read_after",
            SUPERVISED,
            |program| read_after(program, true),
            None,
        ),
        (
            "supervise_policy_int",
            SUPERVISED,
            |program| policy_as(program, Policy::Int),
            None,
        ),
        (
            "supervise_policy_without_fields",
            SUPERVISED,
            |program| policy_as(program, Policy::WithoutFields),
            None,
        ),
        (
            "supervise_policy_negative",
            SUPERVISED,
            |program| policy_as(program, Policy::Limit(-1)),
            SUPERVISE,
        ),
        ("supervise_closure_int", SUPERVISED, closure_int, None),
        ("cleanup_skips_a_resource", RESOURCE, skip_resources, None),
        (
            "main_passes_caps_to_no_parameter",
            RESOURCE,
            |program| {
                program
                    .main
                    .as_mut()
                    .expect("the seed program has the shape its change reads")
                    .abi = MainAbi::RootCaps;
            },
            None,
        ),
        ("close_takes_no_parameter", RESOURCE, close_main, None),
    ];
    changes
        .into_iter()
        .map(|(name, source, change, trap)| {
            let mut program = compile_source(source);
            change(&mut program);
            wizir::types::settle(&mut program);
            (
                name,
                crate::vm::image::encode(&program).expect("a changed program still encodes"),
                trap,
            )
        })
        .collect()
}

fn dictionary_ints(program: &mut Program, value: i64) {
    for body in &mut program.bodies {
        let tuples: Vec<Reg> = body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Tuple(_, start, 1) => Some(*start),
                _ => None,
            })
            .collect();
        for op in &mut body.code {
            if let Op::Int(reg, _) = *op
                && tuples.contains(&reg)
            {
                *op = Op::Int(reg, value);
            }
        }
    }
}

fn dictionary_int(program: &mut Program) {
    for body in &mut program.bodies {
        let dictionaries: Vec<Reg> = body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Call(_, Callee::Bound(dictionary, _), ..) => Some(*dictionary),
                _ => None,
            })
            .collect();
        for op in &mut body.code {
            if let Op::Load(reg, _) = *op
                && dictionaries.contains(&reg)
            {
                *op = Op::Int(reg, 7);
            }
        }
    }
}

/// `main`'s supervise instruction, its pc and its closure and policy registers.
fn supervised(program: &mut Program) -> (&mut Body, usize, Reg, Reg) {
    let body = program
        .bodies
        .iter_mut()
        .find(|body| &*body.name == "main")
        .expect("the seed program has the shape its change reads");
    let (pc, closure, policy) = body
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::Supervise(_, closure, Some(policy)) => Some((pc, closure, policy)),
            _ => None,
        })
        .expect("the seed program has the shape its change reads");
    (body, pc, closure, policy)
}

fn read_after(program: &mut Program, policy_read: bool) {
    let (body, pc, closure, policy) = supervised(program);
    let Op::IsVariant(dst, _, id, variant) = body.code[pc + 1] else {
        panic!("a supervise result is matched next");
    };
    let read = if policy_read { policy } else { closure };
    body.code[pc + 1] = Op::IsVariant(dst, read, id, variant);
}

/// Each change keeps the instruction's kind, so its failure probes still match.
#[derive(Clone, Copy)]
enum Policy {
    Int,
    WithoutFields,
    Limit(i64),
}

fn policy_as(program: &mut Program, policy: Policy) {
    if let Policy::Int = policy {
        let five = program
            .bodies
            .iter()
            .position(|body| &*body.name == "five")
            .expect("the seed program has the shape its change reads");
        let five = crate::check::types::FnId(
            program
                .fns
                .iter()
                .position(|body| body.0 as usize == five)
                .expect("the seed program has the shape its change reads") as u32,
        );
        let (body, pc, _, policy) = supervised(program);
        let at = body.code[..pc]
            .iter()
            .rposition(|op| matches!(*op, Op::Call(dst, Callee::Fn(_), ..) if dst == policy))
            .expect("the seed program has the shape its change reads");
        let Op::Call(dst, _, start, count, writebacks) = body.code[at] else {
            unreachable!("matched as a call")
        };
        body.code[at] = Op::Call(dst, Callee::Fn(five), start, count, writebacks);
        return;
    }
    let body = program
        .bodies
        .iter_mut()
        .find(|body| &*body.name == "restart")
        .expect("the seed program has the shape its change reads");
    let at = body
        .code
        .iter()
        .position(|op| matches!(op, Op::Call(_, Callee::Struct(_), ..)))
        .expect("the seed program has the shape its change reads");
    let Op::Call(dst, callee, start, _, writebacks) = body.code[at] else {
        unreachable!("matched as a call")
    };
    match policy {
        Policy::Int => unreachable!("handled above"),
        Policy::WithoutFields => body.code[at] = Op::Call(dst, callee, start, 0, writebacks),
        Policy::Limit(limit) => {
            let writer = body.code[..at]
                .iter()
                .rposition(|op| op.assigned_reg() == Some(start))
                .expect("the seed program has the shape its change reads");
            body.code[writer] = Op::Int(start, limit);
        }
    }
}

fn closure_int(program: &mut Program) {
    let (body, pc, closure, _) = supervised(program);
    let at = body.code[..pc]
        .iter()
        .rposition(|op| matches!(*op, Op::Closure(dst, ..) if dst == closure))
        .expect("the seed program has the shape its change reads");
    body.code[at] = Op::Int(closure, 1);
}

fn skip_resources(program: &mut Program) {
    for drop in program
        .cleanups
        .iter_mut()
        .flat_map(|plan| &mut plan.entries)
    {
        drop.holds_resource = false;
    }
}

fn close_main(program: &mut Program) {
    let main = program
        .main
        .expect("the seed program has the shape its change reads")
        .function;
    for info in &mut program.world.structs {
        if let Some(Close::Fn(_)) = info.close {
            info.close = Some(Close::Fn(main));
        }
    }
}

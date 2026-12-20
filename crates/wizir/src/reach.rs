//! What a verified program can do from one entry, read from its code alone ([ADR-0237]): the host operations and
//! native bindings of every body an operand of a reached body names, as a WebAssembly module's imports are its
//! authority.

use std::collections::BTreeSet;

use crate::builtin::Builtin;
use crate::code::{Body, BodyId, Callee, Op, Program};
use crate::ids::{BuiltinId, Close, FnId};
use crate::verify::hosts::leads;

/// Where a launch starts: `fn main()` or one `test` block, by its place among the program's tests.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Entry {
    Main,
    Test(usize),
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Reach {
    /// Every effect a reached host operation carries.
    pub effects: BTreeSet<&'static str>,
    /// The effects a reached host operation exercises without a capability argument.
    pub ambient: BTreeSet<&'static str>,
    /// The binding declarations, by module and item, whose native calls are reached.
    pub bindings: BTreeSet<(u32, u32)>,
}

/// The reach of `entry` in a verified program: nothing when it has no `main`. A struct's `close` is reached exactly when
/// a value of the struct can exist in the run: a reached instruction constructs it (a binding's or component's wrapper
/// constructs the resource it returns), it is the root `Caps`, or a reached builtin's row can produce it, by the types
/// its result names and through the fields of the language's own types. A reference outside the program's tables is
/// no verified program, and panics rather than being skipped.
pub fn reach(program: &Program, entry: Entry) -> Reach {
    let start = match entry {
        Entry::Main => match program.main_fn() {
            Some(main) => fn_body(program, main),
            None => return Reach::default(),
        },
        Entry::Test(index) => program.tests[index],
    };
    let mut walk = Walk {
        program,
        reach: Reach::default(),
        seen: vec![false; program.bodies.len()],
        pending: Vec::new(),
        made: vec![false; program.world.structs.len()],
        builtins: BTreeSet::new(),
    };
    walk.construct(program.world.caps);
    walk.body(start);
    while let Some(body) = walk.pending.pop() {
        walk.visit(body);
    }
    walk.reach
}

fn fn_body(program: &Program, id: FnId) -> BodyId {
    program.fns[id.0 as usize]
}

struct Walk<'program> {
    program: &'program Program,
    reach: Reach,
    seen: Vec<bool>,
    pending: Vec<BodyId>,
    /// The structs a value of which can exist in the run.
    made: Vec<bool>,
    builtins: BTreeSet<BuiltinId>,
}

impl Walk<'_> {
    fn body(&mut self, id: BodyId) {
        let seen = &mut self.seen[id.0 as usize];
        if !*seen {
            *seen = true;
            self.pending.push(id);
        }
    }

    fn function(&mut self, id: FnId) {
        self.body(fn_body(self.program, id));
    }

    /// A value of the struct can exist, so its `close` can run.
    fn construct(&mut self, id: crate::ids::StructId) {
        let made = &mut self.made[id.0 as usize];
        if *made {
            return;
        }
        *made = true;
        match self.program.world.structs[id.0 as usize].close {
            Some(Close::Fn(close)) => self.function(close),
            Some(Close::Builtin(close)) => self.builtin(close),
            None => {}
        }
    }

    fn builtin(&mut self, id: BuiltinId) {
        if !self.builtins.insert(id) {
            return;
        }
        let builtin = self.program.world.builtins[id.0 as usize];
        for &produced in crate::types::catalogue::result_structs(builtin.id) {
            self.construct(produced);
        }
        let row = builtin.row;
        let capability = matches!(row.kind, Builtin::Cap(op) if !op.is_ambient());
        for &effect in &row.effects {
            self.reach.effects.insert(effect);
            if !capability {
                self.reach.ambient.insert(effect);
            }
        }
    }

    fn callee(&mut self, callee: Callee) {
        let program = self.program;
        match callee {
            Callee::Fn(id) => self.function(id),
            Callee::Dictionary(index) => {
                self.function(program.dictionary_calls[index as usize].function);
            }
            Callee::Bound(_, index) => {
                for &arm in &program.bound_calls[index as usize].arms {
                    self.function(program.dictionary_calls[arm as usize].function);
                }
            }
            Callee::Builtin(id) => self.builtin(id),
            Callee::Struct(id) => self.construct(id),
            Callee::Variant(..) | Callee::Value(_) => {}
        }
    }

    fn visit(&mut self, id: BodyId) {
        let program = self.program;
        let body = &program.bodies[id.0 as usize];
        let mut native = false;
        for &op in &body.code {
            // Exhaustive, so an instruction added to the table is classified here before any image can use it.
            match op {
                Op::Call(_, callee, ..) => {
                    native |= matches!(callee, Callee::Builtin(id) if native_call(program, id));
                    self.callee(callee);
                }
                Op::FnRef(_, function) => self.function(function),
                Op::BuiltinRef(_, builtin) => self.builtin(builtin),
                Op::StructCtorRef(_, id) => self.construct(id),
                Op::ConstRef(_, constant) => self.body(program.consts[constant.0 as usize]),
                Op::Closure(_, closure, _) => {
                    self.body(closure);
                    if let Some((module, site, instance)) = program.bodies[closure.0 as usize].site
                        && let Some(&target) =
                            program.closure_bodies.get(&(module.0, site, instance))
                    {
                        self.body(target);
                    }
                }
                Op::CallDefault(_, body) => self.body(body),
                Op::Int(..)
                | Op::Float(..)
                | Op::Number(..)
                | Op::Bool(..)
                | Op::Str(..)
                | Op::Unit(..)
                | Op::Assign(..)
                | Op::Release(..)
                | Op::VariantRef(..)
                | Op::Load(..)
                | Op::Store(..)
                | Op::AddInt(..)
                | Op::SubInt(..)
                | Op::MulInt(..)
                | Op::DivInt(..)
                | Op::RemInt(..)
                | Op::AddIntImm(..)
                | Op::SubIntImm(..)
                | Op::MulIntImm(..)
                | Op::DivIntImm(..)
                | Op::RemIntImm(..)
                | Op::NegInt(..)
                | Op::AddFloat(..)
                | Op::SubFloat(..)
                | Op::MulFloat(..)
                | Op::DivFloat(..)
                | Op::RemFloat(..)
                | Op::NegFloat(..)
                | Op::Numeric(..)
                | Op::NumericUnary(..)
                | Op::Not(..)
                | Op::Eq(..)
                | Op::Ne(..)
                | Op::Lt(..)
                | Op::Le(..)
                | Op::Gt(..)
                | Op::Ge(..)
                | Op::Jump(..)
                | Op::JumpIfFalse(..)
                | Op::JumpIfTrue(..)
                | Op::JumpIfIntGe(..)
                | Op::IncrementInt(..)
                | Op::Return(..)
                | Op::Cleanup(..)
                | Op::List(..)
                | Op::Tuple(..)
                | Op::Dictionary(..)
                | Op::Set(..)
                | Op::Deque(..)
                | Op::MapLit(..)
                | Op::ReadPath(..)
                | Op::WritePath(..)
                | Op::TupleWrite(..)
                | Op::CheckPlace(..)
                | Op::Decompose(..)
                | Op::Concat(..)
                | Op::Format(..)
                | Op::IsVariant(..)
                | Op::Some(..)
                | Op::None(..)
                | Op::IterLen(..)
                | Op::IterAdvance(..)
                | Op::IterElem(..)
                | Op::Panic(..)
                | Op::Unreachable
                | Op::Spawn(..)
                | Op::Supervise(..)
                | Op::ScopeEnter
                | Op::ScopeExit
                | Op::BackEdge(..) => {}
            }
        }
        if native {
            self.reach.bindings.extend(bindings_called(program, body));
        }
    }
}

fn native_call(program: &Program, id: BuiltinId) -> bool {
    program.world.builtins[id.0 as usize].row.kind == Builtin::NativeCall
}

/// The bindings a body's native calls name: each wrapper writes its binding's item as the first constant of the call's
/// operand tuple in the call's block, which the verifier requires of every reachable native call on a host that loads
/// bindings.
fn bindings_called(program: &Program, body: &Body) -> BTreeSet<(u32, u32)> {
    leads(program, body)
        .into_iter()
        .filter(|&(pc, _)| {
            matches!(body.code[pc], Op::Call(_, Callee::Builtin(builtin), ..) if native_call(program, builtin))
        })
        .filter_map(|(_, [item, ..])| item.and_then(|item| u32::try_from(item).ok()))
        .map(|item| (body.module.0, item))
        .collect()
}

//! What a verified program can do from one entry, read from its code alone ([ADR-0237]): the host operations and
//! native bindings of every body an operand of a reached body names, as a WebAssembly module's imports are its
//! authority.

use std::collections::{BTreeMap, BTreeSet};

use crate::builtin::Builtin;
use crate::code::{Body, BodyId, Callee, Mode, Op, Program, Reg, Root};
use crate::ids::{BuiltinId, Close, FnId, StructId};
use crate::verify::{block_starts, successors};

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

/// The reach of `entry`, or `None` when the program has no such entry.
pub fn reach(program: &Program, entry: Entry) -> Option<Reach> {
    let start = match entry {
        Entry::Main => program.fn_body(program.main_fn()?)?,
        Entry::Test(index) => *program.tests.get(index)?,
    };
    let mut walk = Walk {
        program,
        reach: Reach::default(),
        seen: vec![false; program.bodies.len()],
        pending: Vec::new(),
    };
    for info in &program.world.structs {
        if let Some(Close::Builtin(id)) = info.close {
            walk.builtin(id);
        }
    }
    walk.body(start);
    while let Some(body) = walk.pending.pop() {
        walk.visit(body);
    }
    Some(walk.reach)
}

struct Walk<'program> {
    program: &'program Program,
    reach: Reach,
    seen: Vec<bool>,
    pending: Vec<BodyId>,
}

impl Walk<'_> {
    fn body(&mut self, id: BodyId) {
        if let Some(seen) = self.seen.get_mut(id.0 as usize)
            && !*seen
        {
            *seen = true;
            self.pending.push(id);
        }
    }

    fn function(&mut self, id: FnId) {
        if let Some(body) = self.program.fn_body(id) {
            self.body(body);
        }
    }

    fn builtin(&mut self, id: BuiltinId) {
        let Some(declaration) = self.program.world.builtins.get(id.0 as usize) else {
            return;
        };
        let row = declaration.row;
        let capability = matches!(row.kind, Builtin::Cap(op) if !op.is_ambient());
        for &effect in &row.effects {
            self.reach.effects.insert(effect);
            if !capability {
                self.reach.ambient.insert(effect);
            }
        }
    }

    /// A value of a resource struct is abandoned to its `close`, so making one reaches it.
    fn construct(&mut self, id: StructId) {
        match self
            .program
            .world
            .structs
            .get(id.0 as usize)
            .and_then(|info| info.close)
        {
            Some(Close::Fn(close)) => self.function(close),
            Some(Close::Builtin(close)) => self.builtin(close),
            None => {}
        }
    }

    fn callee(&mut self, callee: Callee) {
        let program = self.program;
        match callee {
            Callee::Fn(_) | Callee::Dictionary(_) => {
                if let Some(id) = program.function(callee) {
                    self.function(id);
                }
            }
            Callee::Bound(_, index) => {
                let arms = program
                    .bound_calls
                    .get(index as usize)
                    .map_or(&[][..], |call| call.arms.as_slice());
                for &arm in arms {
                    if let Some(call) = program.dictionary_calls.get(arm as usize) {
                        self.function(call.function);
                    }
                }
            }
            Callee::Builtin(id) => self.builtin(id),
            Callee::Struct(id) => self.construct(id),
            Callee::Variant(..) | Callee::Value(_) => {}
        }
    }

    fn visit(&mut self, id: BodyId) {
        let program = self.program;
        let Some(body) = program.bodies.get(id.0 as usize) else {
            return;
        };
        let mut native = false;
        for &op in &body.code {
            // Exhaustive, so an instruction added to the table is classified here before any image can use it.
            match op {
                Op::Call(_, callee, ..) => {
                    native |= matches!(callee, Callee::Builtin(id) if native_call(program, id));
                    self.callee(callee);
                }
                Op::FnRef(_, function) => self.function(function),
                Op::BuiltinRef(_, builtin) => {
                    native |= native_call(program, builtin);
                    self.builtin(builtin);
                }
                Op::StructCtorRef(_, id) => self.construct(id),
                Op::ConstRef(_, constant) => {
                    if let Some(&body) = program.consts.get(constant.0 as usize) {
                        self.body(body);
                    }
                }
                Op::Closure(_, closure, _) => {
                    self.body(closure);
                    if let Some(&(module, site, instance)) = program
                        .bodies
                        .get(closure.0 as usize)
                        .and_then(|body| body.site.as_ref())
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
    program
        .world
        .builtins
        .get(id.0 as usize)
        .is_some_and(|declaration| declaration.row.kind == Builtin::NativeCall)
}

/// A native call's operand tuple begins with its binding's item, a constant in every wrapper; a call whose item is no
/// constant here is charged with every binding its module declares, as the runtime resolves it in that module.
fn bindings_called(program: &Program, body: &Body) -> BTreeSet<(u32, u32)> {
    let module = body.module.0;
    let every = || declared_in(program, module);
    let mut called = BTreeSet::new();
    let starts = block_starts(body);
    let mut entering: BTreeMap<usize, Facts> = BTreeMap::from([(0, Facts::new())]);
    let mut work = vec![0];
    while let Some(start) = work.pop() {
        let Some(mut facts) = entering.get(&start).cloned() else {
            continue;
        };
        let end = starts
            .iter()
            .copied()
            .find(|&next| next > start)
            .unwrap_or(body.code.len());
        for pc in start..end {
            let op = body.code[pc];
            if let Op::Call(_, Callee::Builtin(builtin), window, _, _) = op
                && native_call(program, builtin)
            {
                match facts.get(&window) {
                    Some(&Fact::Head(item)) => match u32::try_from(item) {
                        Ok(item) => {
                            called.insert((module, item));
                        }
                        Err(_) => called.extend(every()),
                    },
                    _ => called.extend(every()),
                }
            } else if let Op::BuiltinRef(_, builtin) = op
                && native_call(program, builtin)
            {
                called.extend(every());
            }
            step(program, op, &mut facts);
            if pc + 1 == end {
                for next in successors(op, pc + 1).into_iter().flatten() {
                    if next >= body.code.len() {
                        continue;
                    }
                    let joined = match entering.get(&next) {
                        None => facts.clone(),
                        Some(known) => meet(known, &facts),
                    };
                    if entering.get(&next) != Some(&joined) {
                        entering.insert(next, joined);
                        work.push(next);
                    }
                }
            }
        }
    }
    called
}

#[cfg(not(target_family = "wasm"))]
fn declared_in(program: &Program, module: u32) -> Vec<(u32, u32)> {
    program
        .bindings
        .iter()
        .filter(|site| site.module.0 == module)
        .map(|site| (module, site.item))
        .collect()
}

#[cfg(target_family = "wasm")]
fn declared_in(_: &Program, _: u32) -> Vec<(u32, u32)> {
    Vec::new()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fact {
    Int(i64),
    /// A tuple whose first field is this integer.
    Head(i64),
}

type Facts = BTreeMap<Reg, Fact>;

fn meet(left: &Facts, right: &Facts) -> Facts {
    left.iter()
        .filter(|(reg, fact)| right.get(reg) == Some(fact))
        .map(|(&reg, &fact)| (reg, fact))
        .collect()
}

fn step(program: &Program, op: Op, facts: &mut Facts) {
    let made = match op {
        Op::Int(_, value) => Some(Fact::Int(value)),
        Op::Assign(_, source) | Op::Load(_, source)
            if program
                .paths
                .get(source.place.path as usize)
                .is_some_and(Vec::is_empty)
                && matches!(source.mode, Mode::Copy | Mode::Move) =>
        {
            match source.place.root {
                Root::Local(reg) => facts.get(&reg).copied(),
                Root::Capture(_) => None,
            }
        }
        Op::Tuple(_, start, count) if count > 0 => match facts.get(&start) {
            Some(&Fact::Int(value)) => Some(Fact::Head(value)),
            _ => None,
        },
        _ => None,
    };
    for reg in op.effects(program.tables()).changes() {
        facts.remove(&reg);
    }
    let dst = match op {
        Op::Int(dst, _) | Op::Assign(dst, _) | Op::Load(dst, _) | Op::Tuple(dst, _, _) => Some(dst),
        _ => None,
    };
    if let (Some(dst), Some(fact)) = (dst, made) {
        facts.insert(dst, fact);
    }
}

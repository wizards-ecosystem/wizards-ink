//! What a verified program can do from one entry, read from its code alone ([ADR-0237]): the host operations and
//! native bindings of every body an operand of a reached body names, as a WebAssembly module's imports are its
//! authority.

use std::collections::{BTreeMap, BTreeSet};

use crate::builtin::Builtin;
use crate::code::{Body, BodyId, Callee, Mode, Op, Program, Reg, Root};
use crate::ids::{BuiltinId, Close, FnId};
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
        produced: BTreeSet::new(),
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
    /// The type names a reached builtin can produce a value of.
    produced: BTreeSet<&'static str>,
}

/// The identifiers a type or declaration text names.
fn names(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c == '_' || c.is_ascii_alphanumeric()))
        .filter(|word| word.starts_with(|c: char| c.is_ascii_uppercase()))
}

/// The language's own type a name declares, by the word after its kind.
fn declaration(name: &str) -> Option<&'static str> {
    crate::language::types().iter().find_map(|ty| {
        let text: &'static str = ty.declaration.as_ref();
        let mut words = text.split_whitespace();
        words
            .find(|word| matches!(*word, "struct" | "resource" | "enum"))
            .and_then(|_| words.next())
            .map(|word| word.trim_end_matches(|c: char| !(c == '_' || c.is_ascii_alphanumeric())))
            .is_some_and(|declared| declared == name)
            .then_some(text)
    })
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

    /// The structs a type text names, and the ones the language's own types it names hold in their fields.
    fn produce(&mut self, text: &'static str) {
        let mut pending: Vec<&'static str> = names(text).collect();
        while let Some(name) = pending.pop() {
            if !self.produced.insert(name) {
                continue;
            }
            if let Some(declared) = declaration(name) {
                pending.extend(names(declared));
            }
            let structs = &self.program.world.structs;
            let named: Vec<_> = (0..structs.len())
                .filter(|&at| structs[at].name.rsplit('.').next() == Some(name))
                .collect();
            for at in named {
                self.construct(crate::ids::StructId(at as u32));
            }
        }
    }

    fn builtin(&mut self, id: BuiltinId) {
        let row = self.program.world.builtins[id.0 as usize].row;
        self.produce(row.result.as_ref());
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
                Op::BuiltinRef(_, builtin) => {
                    native |= native_call(program, builtin);
                    self.builtin(builtin);
                }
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
            if program.paths[source.place.path as usize].is_empty()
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

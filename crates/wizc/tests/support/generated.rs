//! Programs nobody wrote: the generator, the facts it records about every
//! piece it writes, and the runner that executes a program on each backend.
//!
//! No generated form suspends: the generator writes no `spawn`, `scope`,
//! channel or sleep, so a piece's effects are its output and its traps.

#![allow(
    dead_code,
    reason = "each test binary that includes this module uses a different part of it"
)]

use std::any::Any;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use wizc::interp::{self, ModuleUnit};
use wizc::{project, vm};

/// The declarations every program starts with.
pub(crate) const PRELUDE: &str =
    include_str!("../fixtures/embedded/programs/differential/below-01.wzi");

const SHAPES: &str = include_str!("../fixtures/embedded/templates/differential/program-05.wzi");

const SHAPE: &[Ty] = &[
    Ty::Duo,
    Ty::Pair,
    Ty::PairOpt,
    Ty::Node,
    Ty::NodeOpt,
    Ty::IntOpt,
    Ty::Holder,
    Ty::BoxInt,
    Ty::BoxPair,
];

/// The shapes a direct body can hold without calling a helper that is never
/// direct.
const DIRECT_SHAPE: &[Ty] = &[Ty::Pair, Ty::PairOpt, Ty::Node, Ty::IntOpt, Ty::Duo];

pub(crate) const ANY: &[Ty] = &[
    Ty::Int,
    Ty::Float,
    Ty::Bool,
    Ty::Str,
    Ty::Ints,
    Ty::Rec,
    Ty::Tag,
    Ty::Pair,
    Ty::PairOpt,
    Ty::Node,
    Ty::NodeOpt,
    Ty::IntOpt,
    Ty::Holder,
    Ty::BoxInt,
    Ty::BoxPair,
    Ty::Duo,
];

/// Seeds, not a count: each names a run that can be re-run on its own.
pub(crate) const SEEDS: &[u64] = &[1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 233];

/// What one program did on each backend: `(output, panic)`.
pub(crate) type Ran = ((String, String), (String, String));

#[cfg(not(target_family = "wasm"))]
pub(crate) type NativeObserved = (String, String, String);

#[cfg(not(target_family = "wasm"))]
pub(crate) type NativeRan = (NativeObserved, NativeObserved);

pub(crate) trait Choices {
    fn below(&mut self, n: usize) -> usize;

    fn pick<'from>(&mut self, from: &[&'from str]) -> &'from str {
        from[self.below(from.len())]
    }
}

/// splitmix64, so a failure reproduces from its seed and nothing else.
pub(crate) struct Rng(pub u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

impl Choices for Rng {
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Always the first choice: the generator's simplest form of each type.
struct First;

impl Choices for First {
    fn below(&mut self, _: usize) -> usize {
        0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Ty {
    Int,
    Float,
    Bool,
    Str,
    Ints,
    /// The two declared types every generated program carries, so the
    /// generator never has to invent a name: a struct with a field of each
    /// interesting kind, and an enum with an empty variant and two payloads.
    Rec,
    Tag,
    /// The recursive shapes of `SHAPES`: a struct whose `Option` fields hold
    /// itself, an enum whose variants nest, a struct holding both, and a
    /// generic payload holding a scalar or a tree: the value shapes whose
    /// projections the native tier has mis-tagged.
    Pair,
    PairOpt,
    Node,
    NodeOpt,
    IntOpt,
    Holder,
    BoxInt,
    BoxPair,
    /// An all-scalar struct of two fields, which the native tier fuses when
    /// it is bound and projected at once.
    Duo,
}

impl Ty {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Int => "Int",
            Self::Float => "Float",
            Self::Bool => "Bool",
            Self::Str => "String",
            Self::Ints => "List<Int>",
            Self::Rec => "P",
            Self::Tag => "E",
            Self::Pair => "Pair",
            Self::PairOpt => "Pair?",
            Self::Node => "Node",
            Self::NodeOpt => "Node?",
            Self::IntOpt => "Int?",
            Self::Holder => "Holder",
            Self::BoxInt => "Box<Int>",
            Self::BoxPair => "Box<Pair>",
            Self::Duo => "Duo",
        }
    }
}

/// One stretch of generated text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Part {
    Text(String),
    /// A local binding the generator wrote, where it is bound or read.
    Local(String, Ty),
    /// A function the generator declared beside `main`, where it is declared
    /// or called.
    Function(String),
}

/// Generated text with its names kept apart, so a transformation can rename
/// or substitute a binding without parsing the program again.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub(crate) struct Code {
    pub parts: Vec<Part>,
    /// Whether running it may panic: `Int` arithmetic that can overflow or
    /// divide by zero, or a call to a function whose body may.
    pub traps: bool,
}

impl Code {
    pub(crate) fn text(text: impl Into<String>) -> Self {
        Self {
            parts: vec![Part::Text(text.into())],
            traps: false,
        }
    }

    pub(crate) fn local(name: &str, ty: Ty) -> Self {
        Self {
            parts: vec![Part::Local(name.to_string(), ty)],
            traps: false,
        }
    }

    pub(crate) fn function(name: &str) -> Self {
        Self {
            parts: vec![Part::Function(name.to_string())],
            traps: false,
        }
    }

    pub(crate) fn push(&mut self, other: Self) {
        self.traps |= other.traps;
        for part in other.parts {
            match (self.parts.last_mut(), part) {
                (Some(Part::Text(last)), Part::Text(text)) => last.push_str(&text),
                (_, part) => self.parts.push(part),
            }
        }
    }

    pub(crate) fn render(&self) -> String {
        self.parts
            .iter()
            .map(|part| match part {
                Part::Text(text) => text.as_str(),
                Part::Local(name, _) | Part::Function(name) => name.as_str(),
            })
            .collect()
    }

    /// Every local and function name it writes, in order, repeats included.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.parts.iter().filter_map(|part| match part {
            Part::Text(_) => None,
            Part::Local(name, _) | Part::Function(name) => Some(name.as_str()),
        })
    }

    #[must_use]
    fn trapping(mut self) -> Self {
        self.traps = true;
        self
    }
}

/// Names in scope, and what each holds. A generator that writes a name it did
/// not bind writes a program that does not check, and this one is not allowed
/// to do that.
///
/// `direct` keeps a function body to the instructions the native tier can
/// call without the VM: no strings, lists, closures or prelude calls, and no
/// call to a helper that is itself never direct (`weigh`, `size`, `hold`,
/// `unbox`, `rebox`).
#[derive(Clone)]
struct Scope {
    names: Vec<(String, Ty)>,
    direct: bool,
}

/// One piece per generator step: a statement of `main`, or a function
/// declared beside it. A `for` or an `if` arrives as one multi-line piece, and
/// that piece is the unit the shrinker may keep or drop.
///
/// Every name the generator binds is a recorded name in `code`, at its binding
/// and at every read. A binding of `main` is declared once in a program, and no
/// other generated binding shares its name.
#[derive(Clone, Debug)]
pub(crate) struct Piece {
    /// A function declared beside `main`, rather than a statement of it.
    pub item: bool,
    pub code: Code,
    /// The bindings of `main` a statement declares for the statements after it.
    pub binds: Vec<(String, Ty)>,
    /// Whether it prints or calls something that does, which is what a
    /// function holding it must declare with `uses io`.
    pub prints: bool,
    /// The value of a `let` declaring one name.
    pub value: Option<Code>,
}

impl Piece {
    /// A statement written by hand: it records no names, so it is never
    /// transformed.
    pub(crate) fn statement(text: impl Into<String>) -> Self {
        Self::written(false, text.into())
    }

    /// A function written by hand, likewise.
    pub(crate) fn item(text: impl Into<String>) -> Self {
        Self::written(true, text.into())
    }

    fn written(item: bool, text: String) -> Self {
        Self {
            item,
            code: Code::text(text).trapping(),
            binds: Vec::new(),
            prints: true,
            value: None,
        }
    }

    fn statement_of(code: Code, binds: Vec<(String, Ty)>, prints: bool) -> Self {
        Self {
            item: false,
            code,
            binds,
            prints,
            value: None,
        }
    }
}

/// How much of a native-enabled run ran as compiled code.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Admission {
    /// `main` entered compiled code at its first instruction and no chunk of
    /// it handed an instruction back to the VM.
    Complete,
    /// Compiled code ran some regions and the VM ran the rest.
    Regional,
    /// The VM ran the whole program.
    Vm,
}

/// `template` with each `{}` filled from `holes` in turn, as `format!` does.
pub(crate) fn fill(template: &str, holes: Vec<Code>) -> Code {
    fill_named(template, holes, &[])
}

/// `fill`, where each `{key}` is also filled from `named`.
pub(crate) fn fill_named(template: &str, holes: Vec<Code>, named: &[(&str, &Code)]) -> Code {
    let mut out = Code::default();
    let mut holes = holes.into_iter();
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push(Code::text(&rest[..at]));
        let tail = &rest[at..];
        if let Some(after) = tail.strip_prefix("{{") {
            out.push(Code::text("{"));
            rest = after;
        } else if let Some(after) = tail.strip_prefix("}}") {
            out.push(Code::text("}"));
            rest = after;
        } else {
            let end = tail.find('}').expect("a template hole closes");
            assert!(tail.starts_with('{'), "a template brace pairs");
            let key = &tail[1..end];
            if key.is_empty() {
                out.push(holes.next().expect("a hole for every `{}`"));
            } else {
                let (_, code) = named
                    .iter()
                    .find(|(name, _)| *name == key)
                    .unwrap_or_else(|| panic!("no value for `{{{key}}}`"));
                out.push((*code).clone());
            }
            rest = &tail[end + 1..];
        }
    }
    out.push(Code::text(rest));
    assert!(holes.next().is_none(), "every hole is filled");
    out
}

/// One of `forms` numbered forms, never one of `vm_only` in a body meant to
/// be direct, and always 0 at a leaf.
fn form(
    rng: &mut impl Choices,
    leaf: bool,
    forms: usize,
    vm_only: &[usize],
    scope: &Scope,
) -> usize {
    if leaf {
        return 0;
    }
    let allowed: Vec<usize> = (0..forms)
        .filter(|form| !(scope.direct && vm_only.contains(form)))
        .collect();
    allowed[rng.below(allowed.len())]
}

/// A pattern binding of `ty` and the scope of the arm that reads it.
fn bind(scope: &Scope, ty: Ty) -> (Code, Scope) {
    let name = format!("q{}", scope.names.len());
    let mut inner = scope.clone();
    inner.names.push((name.clone(), ty));
    (Code::local(&name, ty), inner)
}

fn small(rng: &mut impl Choices) -> Code {
    Code::text(rng.pick(&["0", "1", "2", "3"]))
}

/// `then`, after a projection of the local just bound when its type has a
/// scalar field: a binding read back at once is the shape the native tier
/// fuses into one struct projection.
fn read_back(rng: &mut impl Choices, ty: Ty, local: &str, then: Code) -> Code {
    let field = match ty {
        Ty::Duo => rng.pick(&["first", "second", "second"]),
        Ty::Pair => "weight",
        Ty::BoxInt => "item",
        _ => return then,
    };
    fill(
        "({}).{} + {}",
        vec![Code::local(local, ty), Code::text(field), then],
    )
    .trapping()
}

/// A field argument of an `Option` type: sometimes a bare `None`, which only
/// checks where the field gives it its type.
fn optional(rng: &mut impl Choices, ty: Ty, depth: usize, scope: &Scope) -> Code {
    if rng.below(3) == 0 {
        Code::text("None")
    } else {
        expr(rng, ty, depth, scope)
    }
}

/// An expression of exactly this type. Type-first, so the program compiles by
/// construction rather than by luck.
fn expr(rng: &mut impl Choices, ty: Ty, depth: usize, scope: &Scope) -> Code {
    // A name already in scope, sometimes, when one of the right type exists.
    // Reading a binding is the whole reason to have written it.
    let of_type: Vec<&String> = scope
        .names
        .iter()
        .filter(|(_, held)| *held == ty)
        .map(|(name, _)| name)
        .collect();
    if !of_type.is_empty() && rng.below(3) == 0 {
        return Code::local(of_type[rng.below(of_type.len())], ty);
    }
    // Leaves only, past the bound: the tree has to end somewhere, and a
    // generator with no floor writes programs nothing can hold.
    let leaf = depth == 0;
    match ty {
        Ty::Int => {
            match form(rng, leaf, 26, &[6, 8, 9, 10, 12, 15, 16, 21, 22, 24], scope) {
                0 => Code::text(rng.pick(&[
                    "0",
                    "1",
                    "2",
                    "7",
                    "-3",
                    "100",
                    "-9223372036854775808",
                    "9223372036854775807",
                ])),
                1 => fill(
                    "({} + {})",
                    vec![
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                    ],
                )
                .trapping(),
                2 => fill(
                    "({} - {})",
                    vec![
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                    ],
                )
                .trapping(),
                3 => fill(
                    "({} * {})",
                    vec![
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                    ],
                )
                .trapping(),
                // Division and remainder trap on zero, which is where two
                // backends most easily disagree.
                4 => fill(
                    "({} / {})",
                    vec![
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                    ],
                )
                .trapping(),
                5 => fill(
                    "({} % {})",
                    vec![
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                    ],
                )
                .trapping(),
                6 => fill("{}.len()", vec![expr(rng, Ty::Ints, depth - 1, scope)]),
                // A field, and a match over every variant: the two ways an Int
                // comes out of a declared type.
                9 => fill("{}.a", vec![expr(rng, Ty::Rec, depth - 1, scope)]),
                // A call to a function written in Wizzy, and one taking a
                // closure, which is the position `check::escape` decides
                // about. `apply` only calls its parameter, so the closure is
                // non-escaping and may capture.
                11 => fill("twice({})", vec![expr(rng, Ty::Int, depth - 1, scope)]).trapping(),
                12 => {
                    let n = Code::local("n", Ty::Int);
                    fill(
                        "apply({}, fn({}) {{ {} + {} }})",
                        vec![
                            expr(rng, Ty::Int, depth - 1, scope),
                            n.clone(),
                            n,
                            expr(rng, Ty::Int, depth - 1, scope),
                        ],
                    )
                    .trapping()
                }
                // The same call the other way round: `a.f(b)` *is* `f(a, b)`,
                // so both spellings have to reach the same code. Parenthesised,
                // because postfix binds tighter than a prefix `-`: `-1.twice()`
                // is `-(1.twice())`, which puts a negative literal's magnitude
                // out of range.
                13 => fill("({}).twice()", vec![expr(rng, Ty::Int, depth - 1, scope)]).trapping(),
                10 => {
                    let x = Code::local("x", Ty::Int);
                    fill(
                        "match {} {{ E.Zero => {}, E.One({}) => {}, E.Two({}, _) => {} }}",
                        vec![
                            expr(rng, Ty::Tag, depth - 1, scope),
                            expr(rng, Ty::Int, depth - 1, scope),
                            x.clone(),
                            x.clone(),
                            x.clone(),
                            x,
                        ],
                    )
                }
                7 => fill(
                    "if {} {{ {} }} else {{ {} }}",
                    vec![
                        expr(rng, Ty::Bool, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                    ],
                ),
                8 => fill(
                    "{}({}, {})",
                    vec![
                        Code::text(rng.pick(&["min", "max"])),
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                    ],
                ),
                // The recursive shapes, read back: recursive helpers, a field,
                // and a match over each shape whose arm reads the payload.
                14 => fill(
                    "depth_of({})",
                    vec![expr(rng, Ty::PairOpt, depth - 1, scope)],
                ),
                15 => fill("weigh({})", vec![expr(rng, Ty::Pair, depth - 1, scope)]).trapping(),
                16 => fill("size({})", vec![expr(rng, Ty::Node, depth - 1, scope)]).trapping(),
                17 => fill("({}).weight", vec![expr(rng, Ty::Pair, depth - 1, scope)]),
                18 => {
                    let subject = expr(rng, Ty::PairOpt, depth - 1, scope);
                    let (q, inner) = bind(scope, Ty::Pair);
                    fill(
                        "match ({}) {{ Some({}) => {}, None => {} }}",
                        vec![
                            subject,
                            q,
                            expr(rng, Ty::Int, depth - 1, &inner),
                            expr(rng, Ty::Int, depth - 1, scope),
                        ],
                    )
                }
                19 => {
                    let subject = expr(rng, Ty::Node, depth - 1, scope);
                    let leaf = expr(rng, Ty::Int, depth - 1, scope);
                    let (q, tip) = bind(scope, Ty::Int);
                    let tip = expr(rng, Ty::Int, depth - 1, &tip);
                    let (b, branch) = bind(scope, Ty::Node);
                    fill(
                        "match ({}) {{ Leaf => {}, Tip({}) => {}, Branch({}, _) => {} }}",
                        vec![
                            subject,
                            leaf,
                            q,
                            tip,
                            b,
                            expr(rng, Ty::Int, depth - 1, &branch),
                        ],
                    )
                }
                20 => {
                    let subject = expr(rng, Ty::IntOpt, depth - 1, scope);
                    let (q, inner) = bind(scope, Ty::Int);
                    fill(
                        "match ({}) {{ Some({}) => {}, None => {} }}",
                        vec![
                            subject,
                            q,
                            expr(rng, Ty::Int, depth - 1, &inner),
                            expr(rng, Ty::Int, depth - 1, scope),
                        ],
                    )
                }
                21 => fill("unbox({})", vec![expr(rng, Ty::BoxInt, depth - 1, scope)]),
                22 => fill("({}).item", vec![expr(rng, Ty::BoxInt, depth - 1, scope)]),
                // Variants three deep, built and taken apart in one place.
                23 => {
                    let payload = expr(rng, Ty::Int, depth - 1, scope);
                    let (q, inner) = bind(scope, Ty::Int);
                    fill(
                        "match Some(Some(Some({}))) {{ Some(Some(Some({}))) => {}, _ => {} }}",
                        vec![
                            payload,
                            q,
                            expr(rng, Ty::Int, depth - 1, &inner),
                            expr(rng, Ty::Int, depth - 1, scope),
                        ],
                    )
                }
                24 => {
                    let subject = expr(rng, Ty::Holder, depth - 1, scope);
                    let (q, inner) = bind(scope, Ty::Int);
                    let deep = expr(rng, Ty::Int, depth - 1, &inner);
                    fill(
                        "match ({}) {{ Holder(node: Branch(Tip({}), _), ..) => {}, Holder(count: Some({}), ..) => {}, _ => {} }}",
                        vec![
                            subject,
                            q.clone(),
                            deep,
                            q.clone(),
                            q,
                            expr(rng, Ty::Int, depth - 1, scope),
                        ],
                    )
                }
                _ => fill(
                    "({}).{}",
                    vec![
                        expr(rng, Ty::Duo, depth - 1, scope),
                        Code::text(rng.pick(&["first", "second", "second"])),
                    ],
                ),
            }
        }
        // A Float that would be infinite or NaN panics, as does division by zero.
        Ty::Float => {
            let choice = if leaf { 0 } else { rng.below(5) };
            match choice {
                0 => Code::text(rng.pick(&["0.0", "1.5", "-2.25", "0.1", "1e10", "-0.0"])),
                1 => fill(
                    "({} + {})",
                    vec![
                        expr(rng, Ty::Float, depth - 1, scope),
                        expr(rng, Ty::Float, depth - 1, scope),
                    ],
                )
                .trapping(),
                2 => fill(
                    "({} * {})",
                    vec![
                        expr(rng, Ty::Float, depth - 1, scope),
                        expr(rng, Ty::Float, depth - 1, scope),
                    ],
                )
                .trapping(),
                3 => fill(
                    "({} / {})",
                    vec![
                        expr(rng, Ty::Float, depth - 1, scope),
                        expr(rng, Ty::Float, depth - 1, scope),
                    ],
                )
                .trapping(),
                _ => fill("Float({})", vec![expr(rng, Ty::Int, depth - 1, scope)]),
            }
        }
        Ty::Bool => {
            let choice = form(rng, leaf, 15, &[2, 6, 7, 8, 11, 14], scope);
            match choice {
                0 => Code::text(rng.pick(&["true", "false"])),
                1 => fill(
                    "({} {} {})",
                    vec![
                        expr(rng, Ty::Int, depth - 1, scope),
                        Code::text(rng.pick(&["<", "<=", ">", ">=", "==", "!="])),
                        expr(rng, Ty::Int, depth - 1, scope),
                    ],
                ),
                2 => fill(
                    "({} {} {})",
                    vec![
                        expr(rng, Ty::Float, depth - 1, scope),
                        Code::text(rng.pick(&["<", "<=", ">", ">=", "==", "!="])),
                        expr(rng, Ty::Float, depth - 1, scope),
                    ],
                ),
                3 => fill("!{}", vec![expr(rng, Ty::Bool, depth - 1, scope)]),
                4 => fill(
                    "({} && {})",
                    vec![
                        expr(rng, Ty::Bool, depth - 1, scope),
                        expr(rng, Ty::Bool, depth - 1, scope),
                    ],
                ),
                5 => fill(
                    "({} || {})",
                    vec![
                        expr(rng, Ty::Bool, depth - 1, scope),
                        expr(rng, Ty::Bool, depth - 1, scope),
                    ],
                ),
                6 => fill(
                    "({} {} {})",
                    vec![
                        expr(rng, Ty::Rec, depth - 1, scope),
                        Code::text(rng.pick(&["==", "!="])),
                        expr(rng, Ty::Rec, depth - 1, scope),
                    ],
                ),
                7 => fill(
                    "({} {} {})",
                    vec![
                        expr(rng, Ty::Tag, depth - 1, scope),
                        Code::text(rng.pick(&["==", "!="])),
                        expr(rng, Ty::Tag, depth - 1, scope),
                    ],
                ),
                8 => fill(
                    "({} {} {})",
                    vec![
                        expr(rng, Ty::Ints, depth - 1, scope),
                        Code::text(rng.pick(&["==", "!="])),
                        expr(rng, Ty::Ints, depth - 1, scope),
                    ],
                ),
                // An `Option` field against `None`, and trees against trees.
                9..=11 => fill(
                    "({} {} None)",
                    vec![
                        expr(
                            rng,
                            [Ty::PairOpt, Ty::IntOpt, Ty::NodeOpt][choice - 9],
                            depth - 1,
                            scope,
                        ),
                        Code::text(rng.pick(&["==", "!="])),
                    ],
                ),
                _ => {
                    let ty = [Ty::Pair, Ty::Node, Ty::Holder][choice - 12];
                    fill(
                        "({} {} {})",
                        vec![
                            expr(rng, ty, depth - 1, scope),
                            Code::text(rng.pick(&["==", "!="])),
                            expr(rng, ty, depth - 1, scope),
                        ],
                    )
                }
            }
        }
        Ty::Str => {
            let choice = if leaf { 0 } else { rng.below(8) };
            match choice {
                0 => Code::text(format!("\"{}\"", rng.pick(&["a", "", "x y", "\\n", "{{"]))),
                1 => fill("\"<{{{}}}>\"", vec![expr(rng, Ty::Int, depth - 1, scope)]),
                2 => fill("\"<{{{}}}>\"", vec![expr(rng, Ty::Float, depth - 1, scope)]),
                // A hole holding something that takes its own lines everywhere
                // else. A string cannot hold a newline, so these are where the
                // formatter has to find another way to say it, and where it
                // once said something that did not parse.
                3 => fill(
                    "\"<{{match {} {{ 0 => {}, _ => {} }}}}>\"",
                    vec![
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                    ],
                ),
                4 => fill("label({})", vec![expr(rng, Ty::Rec, depth - 1, scope)]),
                // Rendering a declared value is what `render_debug` is for, and
                // the two backends share it, so what this catches is a
                // disagreement about the value that reaches it.
                5 => fill(
                    "\"<{{{}}}|{{{}}}>\"",
                    vec![
                        expr(rng, Ty::Rec, depth - 1, scope),
                        expr(rng, Ty::Tag, depth - 1, scope),
                    ],
                ),
                6 => fill(
                    "\"<{{if {} {{ {} }} else {{ {} }}}}>\"",
                    vec![
                        expr(rng, Ty::Bool, depth - 1, scope),
                        expr(rng, Ty::Str, depth - 1, scope),
                        expr(rng, Ty::Str, depth - 1, scope),
                    ],
                ),
                _ => {
                    let shape = SHAPE[rng.below(SHAPE.len())];
                    fill("\"<{{{}}}>\"", vec![expr(rng, shape, depth - 1, scope)])
                }
            }
        }
        Ty::Rec => {
            if leaf {
                return Code::text("P(a: 1, b: \"p\")");
            }
            fill(
                "P(a: {}, b: {})",
                vec![
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Str, depth - 1, scope),
                ],
            )
        }
        Ty::Tag => {
            let choice = if leaf { 0 } else { rng.below(3) };
            match choice {
                0 => Code::text("E.Zero"),
                1 => fill("E.One({})", vec![expr(rng, Ty::Int, depth - 1, scope)]),
                _ => fill(
                    "E.Two({}, {})",
                    vec![
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Str, depth - 1, scope),
                    ],
                ),
            }
        }
        Ty::Ints => {
            let choice = if leaf { 0 } else { rng.below(3) };
            match choice {
                0 => Code::text("[1, 2, 3]"),
                1 => fill(
                    "[{}, {}]",
                    vec![
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                    ],
                ),
                _ => {
                    let v = Code::local("v", Ty::Int);
                    fill(
                        "{}.map(fn({}) {{ {} }})",
                        vec![expr(rng, Ty::Ints, depth - 1, scope), v.clone(), v],
                    )
                }
            }
        }
        // A bare `None` has no type of its own, so a leaf `Option` is a
        // projection or a call that answers one, never `None` alone.
        Ty::Pair => match form(rng, leaf, 6, &[4, 5], scope) {
            0 => fill("tree({})", vec![small(rng)]),
            1 => fill("tree({})", vec![expr(rng, Ty::Int, depth - 1, scope)]),
            2 => fill(
                "Pair(left: {}, right: {}, weight: {})",
                vec![
                    optional(rng, Ty::PairOpt, depth - 1, scope),
                    optional(rng, Ty::PairOpt, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope),
                ],
            ),
            3 => {
                let subject = expr(rng, Ty::PairOpt, depth - 1, scope);
                let (q, inner) = bind(scope, Ty::Pair);
                fill(
                    "match ({}) {{ Some({}) => {}, None => tree({}) }}",
                    vec![
                        subject,
                        q,
                        expr(rng, Ty::Pair, depth - 1, &inner),
                        small(rng),
                    ],
                )
            }
            4 => fill("unbox({})", vec![expr(rng, Ty::BoxPair, depth - 1, scope)]),
            _ => fill("({}).item", vec![expr(rng, Ty::BoxPair, depth - 1, scope)]),
        },
        Ty::PairOpt => match form(rng, leaf, 6, &[], scope) {
            0 => Code::text(rng.pick(&[
                "tree(0).left",
                "tree(1).right",
                "tree(2).right",
                "boxed(tree(0))",
            ])),
            1 => fill("({}).left", vec![expr(rng, Ty::Pair, depth - 1, scope)]),
            2 => fill("({}).right", vec![expr(rng, Ty::Pair, depth - 1, scope)]),
            3 => fill("Some({})", vec![expr(rng, Ty::Pair, depth - 1, scope)]),
            4 => fill("boxed({})", vec![expr(rng, Ty::Pair, depth - 1, scope)]),
            _ => {
                let subject = expr(rng, Ty::PairOpt, depth - 1, scope);
                let (q, inner) = bind(scope, Ty::Pair);
                fill(
                    "match ({}) {{ Some({}) => {}, None => None }}",
                    vec![subject, q, expr(rng, Ty::PairOpt, depth - 1, &inner)],
                )
            }
        },
        Ty::Node => match form(rng, leaf, 6, &[3], scope) {
            0 => match rng.below(3) {
                0 => Code::text("Node.Leaf"),
                1 => fill("Node.Tip({})", vec![small(rng)]),
                _ => fill("node({})", vec![small(rng)]),
            },
            1 => fill("Node.Tip({})", vec![expr(rng, Ty::Int, depth - 1, scope)]),
            2 => fill(
                "Node.Branch({}, {})",
                vec![
                    expr(rng, Ty::Node, depth - 1, scope),
                    expr(rng, Ty::Node, depth - 1, scope),
                ],
            ),
            3 => fill("({}).node", vec![expr(rng, Ty::Holder, depth - 1, scope)]),
            4 => fill("node({})", vec![expr(rng, Ty::Int, depth - 1, scope)]),
            _ => {
                let subject = expr(rng, Ty::Node, depth - 1, scope);
                let (b, branch) = bind(scope, Ty::Node);
                let branch = expr(rng, Ty::Node, depth - 1, &branch);
                let (q, tip) = bind(scope, Ty::Int);
                fill(
                    "match ({}) {{ Branch({}, _) => {}, Tip({}) => Node.Tip({}), Leaf => {} }}",
                    vec![
                        subject,
                        b,
                        branch,
                        q,
                        expr(rng, Ty::Int, depth - 1, &tip),
                        expr(rng, Ty::Node, depth - 1, scope),
                    ],
                )
            }
        },
        Ty::NodeOpt => match form(rng, leaf, 3, &[], scope) {
            0 => Code::text(rng.pick(&["hold(0).spare", "hold(2).spare"])),
            1 => fill("Some({})", vec![expr(rng, Ty::Node, depth - 1, scope)]),
            _ => fill("({}).spare", vec![expr(rng, Ty::Holder, depth - 1, scope)]),
        },
        Ty::IntOpt => match form(rng, leaf, 4, &[3], scope) {
            0 => fill("number({})", vec![small(rng)]),
            1 => fill("Some({})", vec![expr(rng, Ty::Int, depth - 1, scope)]),
            2 => fill("number({})", vec![expr(rng, Ty::Int, depth - 1, scope)]),
            _ => fill("({}).count", vec![expr(rng, Ty::Holder, depth - 1, scope)]),
        },
        Ty::Holder => match form(rng, leaf, 3, &[], scope) {
            0 => fill("hold({})", vec![small(rng)]),
            1 => fill(
                "Holder(node: {}, spare: {}, count: {})",
                vec![
                    expr(rng, Ty::Node, depth - 1, scope),
                    optional(rng, Ty::NodeOpt, depth - 1, scope),
                    optional(rng, Ty::IntOpt, depth - 1, scope),
                ],
            ),
            _ => fill("hold({})", vec![expr(rng, Ty::Int, depth - 1, scope)]),
        },
        Ty::BoxInt => match form(rng, leaf, 3, &[], scope) {
            0 => fill("Box(item: {})", vec![small(rng)]),
            1 => fill("Box(item: {})", vec![expr(rng, Ty::Int, depth - 1, scope)]),
            _ => fill("rebox({})", vec![expr(rng, Ty::BoxInt, depth - 1, scope)]),
        },
        Ty::Duo => {
            if leaf {
                fill("Duo(first: {}, second: {})", vec![small(rng), small(rng)])
            } else {
                fill(
                    "Duo(first: {}, second: {})",
                    vec![
                        expr(rng, Ty::Int, depth - 1, scope),
                        expr(rng, Ty::Int, depth - 1, scope),
                    ],
                )
            }
        }
        Ty::BoxPair => match form(rng, leaf, 3, &[], scope) {
            0 => fill("Box(item: tree({}))", vec![small(rng)]),
            1 => fill("Box(item: {})", vec![expr(rng, Ty::Pair, depth - 1, scope)]),
            _ => fill("rebox({})", vec![expr(rng, Ty::BoxPair, depth - 1, scope)]),
        },
    }
}

/// The generator's simplest value of `ty`: no name, no trap, no output.
pub(crate) fn leaf(ty: Ty) -> Code {
    expr(
        &mut First,
        ty,
        0,
        &Scope {
            names: Vec::new(),
            direct: false,
        },
    )
}

/// A `print` of a generated expression of any type over these bindings of
/// `main`: the last statement of every program, and what a dead branch holds.
pub(crate) fn print_any(rng: &mut impl Choices, names: &[(String, Ty)]) -> Code {
    let ty = ANY[rng.below(ANY.len())];
    let scope = Scope {
        names: names.to_vec(),
        direct: false,
    };
    fill("    print(\"{{{}}}\")\n", vec![expr(rng, ty, 3, &scope)])
}

/// A program from pieces: the declarations every one of them shares, the
/// generated functions, and a `main` holding the statements.
pub(crate) fn assemble(pieces: &[Piece]) -> String {
    let mut out = String::from(PRELUDE);
    out.push('\n');
    out.push_str(SHAPES);
    for piece in pieces.iter().filter(|piece| piece.item) {
        out.push('\n');
        out.push_str(&piece.code.render());
    }
    out.push('\n');
    out.push_str(include_str!(
        "../fixtures/embedded/templates/differential/assemble-01.wzi"
    ));
    for piece in pieces.iter().filter(|piece| !piece.item) {
        out.push_str(&piece.code.render());
    }
    out.push_str("}\n");
    out
}

/// The pieces of one program, in order.
///
/// A list rather than a string because that is what the shrinker takes apart:
/// a failure that arrives as a whole program is a puzzle, and the same failure
/// with everything irrelevant deleted is a bug report.
pub(crate) fn program(rng: &mut impl Choices) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut scope = Scope {
        names: Vec::new(),
        direct: false,
    };
    let mut functions = 0;
    for _ in 0..(2 + rng.below(5)) {
        match rng.below(11) {
            // A binding, which later statements may read.
            0 | 1 => {
                let ty = ANY[rng.below(ANY.len())];
                let name = format!("v{}", scope.names.len());
                let value = expr(rng, ty, 2, &scope);
                let code = fill_named(
                    include_str!("../fixtures/embedded/templates/differential/program-01.wzi"),
                    vec![value.clone()],
                    &[("name", &Code::local(&name, ty))],
                );
                out.push(Piece {
                    value: Some(value),
                    ..Piece::statement_of(code, vec![(name.clone(), ty)], false)
                });
                scope.names.push((name, ty));
            }
            // A counted loop accumulating into a `var`, which is the shape
            // both backends compile most differently.
            2 => {
                let name = format!("v{}", scope.names.len());
                let bound = rng.below(4);
                let added = expr(rng, Ty::Int, 1, &scope);
                let code = fill_named(
                    include_str!("../fixtures/embedded/templates/differential/program-02.wzi"),
                    vec![added],
                    &[
                        ("name", &Code::local(&name, Ty::Int)),
                        ("bound", &Code::text(bound.to_string())),
                    ],
                )
                .trapping();
                out.push(Piece::statement_of(
                    code,
                    vec![(name.clone(), Ty::Int)],
                    false,
                ));
                scope.names.push((name, Ty::Int));
            }
            // An `inout` call: `f(&x)` moves `x` out of its place, runs, and
            // writes the result back, so nothing else in the call may touch it.
            // The place is a name nothing has bound yet, and the argument is
            // generated before it enters scope, so the exclusivity rule holds
            // by construction rather than by filtering afterwards.
            5 => {
                let name = format!("v{}", scope.names.len());
                let code = fill_named(
                    include_str!("../fixtures/embedded/templates/differential/program-03.wzi"),
                    vec![expr(rng, Ty::Int, 1, &scope), expr(rng, Ty::Int, 1, &scope)],
                    &[("name", &Code::local(&name, Ty::Int))],
                )
                .trapping();
                out.push(Piece::statement_of(
                    code,
                    vec![(name.clone(), Ty::Int)],
                    false,
                ));
                scope.names.push((name, Ty::Int));
            }
            // A copy, mutated, with both printed. Value semantics is the
            // language's central promise (a mutation is never visible through
            // another variable) and it is where an ownership-threading VM and
            // a tree-walker most easily part company: one may reuse a buffer in
            // place where the other copies.
            4 => {
                let original = format!("v{}", scope.names.len());
                let copy = format!("v{}", scope.names.len() + 1);
                let code = fill_named(
                    include_str!("../fixtures/embedded/templates/differential/program-04.wzi"),
                    vec![expr(rng, Ty::Rec, 2, &scope), expr(rng, Ty::Int, 1, &scope)],
                    &[
                        ("original", &Code::local(&original, Ty::Rec)),
                        ("copy", &Code::local(&copy, Ty::Rec)),
                    ],
                );
                out.push(Piece::statement_of(
                    code,
                    vec![(original.clone(), Ty::Rec), (copy.clone(), Ty::Rec)],
                    true,
                ));
                scope.names.push((original, Ty::Rec));
                scope.names.push((copy, Ty::Rec));
            }
            // An `if` statement, so a branch that is not taken is compiled
            // and not run.
            3 => {
                let code = fill(
                    "    if {} {{\n        print({})\n    }} else {{\n        print({})\n    }}\n",
                    vec![
                        expr(rng, Ty::Bool, 2, &scope),
                        expr(rng, Ty::Str, 2, &scope),
                        expr(rng, Ty::Str, 2, &scope),
                    ],
                );
                out.push(Piece::statement_of(code, Vec::new(), true));
            }
            // A loop that builds a shape and reads it back each iteration, so
            // projections land in registers the previous iteration used.
            8 => {
                let at = scope.names.len();
                let (name, index, local) = (format!("v{at}"), format!("i{at}"), format!("w{at}"));
                let ty = SHAPE[rng.below(SHAPE.len())];
                let mut body = scope.clone();
                body.names.push((index.clone(), Ty::Int));
                let built = expr(rng, ty, 2, &body);
                body.names.push((local.clone(), ty));
                let then = expr(rng, Ty::Int, 2, &body);
                let read = read_back(rng, ty, &local, then);
                let bound = rng.below(4);
                let code = fill_named(
                    include_str!("../fixtures/embedded/templates/differential/program-06.wzi"),
                    vec![built, read],
                    &[
                        ("name", &Code::local(&name, Ty::Int)),
                        ("index", &Code::local(&index, Ty::Int)),
                        ("local", &Code::local(&local, ty)),
                        ("bound", &Code::text(bound.to_string())),
                    ],
                )
                .trapping();
                out.push(Piece::statement_of(
                    code,
                    vec![(name.clone(), Ty::Int)],
                    false,
                ));
                scope.names.push((name, Ty::Int));
            }
            // Functions beside `main`, half of them kept to what native code
            // calls directly, and a call from `main`.
            9 | 10 => {
                let name = format!("f{functions}");
                functions += 1;
                let direct = rng.below(2) == 0;
                let shapes = if direct { DIRECT_SHAPE } else { SHAPE };
                let (item, argument) = if rng.below(2) == 0 {
                    let ty = shapes[rng.below(shapes.len())];
                    let mut body = Scope {
                        names: vec![("p".to_string(), Ty::Int)],
                        direct,
                    };
                    let built = expr(rng, ty, 2, &body);
                    body.names.push(("l".to_string(), ty));
                    let start = expr(rng, Ty::Int, 2, &body);
                    let start = read_back(rng, ty, "l", start);
                    body.names.push(("i".to_string(), Ty::Int));
                    let argument = expr(rng, Ty::Int, 2, &scope);
                    let added = expr(rng, Ty::Int, 2, &body);
                    let bound = rng.below(4);
                    let item = fill_named(
                        include_str!("../fixtures/embedded/templates/differential/program-07.wzi"),
                        vec![built, start, added],
                        &[
                            ("name", &Code::function(&name)),
                            ("param", &Code::local("p", Ty::Int)),
                            ("local", &Code::local("l", ty)),
                            ("total", &Code::local("t", Ty::Int)),
                            ("index", &Code::local("i", Ty::Int)),
                            ("bound", &Code::text(bound.to_string())),
                        ],
                    )
                    .trapping();
                    (item, argument)
                } else {
                    let ty = shapes[rng.below(shapes.len())];
                    let body = Scope {
                        names: vec![("p".to_string(), ty)],
                        direct,
                    };
                    let argument = expr(rng, ty, 2, &scope);
                    let item = fill_named(
                        include_str!("../fixtures/embedded/templates/differential/program-08.wzi"),
                        vec![expr(rng, Ty::Int, 3, &body)],
                        &[
                            ("name", &Code::function(&name)),
                            ("param", &Code::local("p", ty)),
                            ("ty", &Code::text(ty.name())),
                        ],
                    );
                    (item, argument)
                };
                let mut call = fill(
                    "    print(\"{{{}({})}}\")\n",
                    vec![Code::function(&name), argument],
                );
                call.traps |= item.traps;
                out.push(Piece {
                    item: true,
                    ..Piece::statement_of(item, Vec::new(), false)
                });
                out.push(Piece::statement_of(call, Vec::new(), true));
            }
            _ => out.push(Piece::statement_of(
                print_any(rng, &scope.names),
                Vec::new(),
                true,
            )),
        }
    }
    // Always print something, so a program that only binds still says so.
    out.push(Piece::statement_of(
        print_any(rng, &scope.names),
        Vec::new(),
        true,
    ));
    out
}

/// A program that parses and checks, or why it does not.
///
/// Fallible because the shrinker asks about programs the generator did not
/// write: deleting a statement can leave a name unbound, and a candidate that
/// no longer compiles is one the shrinker must reject rather than one the test
/// should die on.
fn front(source: String) -> Result<(Vec<project::ModuleData>, wizc::check::Checked), String> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap();
    for module in &modules {
        let found = module.syntax_diagnostics();
        if !found.is_empty() {
            return Err(format!("bad syntax: {found:?}"));
        }
    }
    let checked = project::check_modules(&modules, 0).unwrap();
    for tables in checked.module_tables() {
        // Errors only. A warning says the program is unfinished, not that
        // it does not check, and a generator that binds a name it then
        // chooses not to read has written an unfinished program, which
        // still runs and is still worth running on both backends.
        let refused: Vec<&wizc::diagnostics::Diagnostic> = tables
            .diagnostics
            .iter()
            .filter(|d| d.severity == wizc::diagnostics::Severity::Error)
            .collect();
        if !refused.is_empty() {
            return Err(format!("does not check: {refused:?}"));
        }
    }
    Ok((modules, checked))
}

fn walk_and_compile(checked: &wizc::check::Checked, units: &[ModuleUnit<'_>]) -> Ran {
    let args = vec!["main.wzi".to_string()];
    let mut walked = Vec::new();
    let walk_panic = interp::run_main(
        checked,
        units,
        args.clone(),
        interp::eval::TEST_SEED,
        &mut walked,
    )
    .err()
    .unwrap_or_default();
    let mut compiled = Vec::new();
    let vm_panic = vm::run_main(checked, units, args, interp::eval::TEST_SEED, &mut compiled)
        .err()
        .unwrap_or_default();
    (
        (String::from_utf8(walked).expect("utf-8"), walk_panic),
        (String::from_utf8(compiled).expect("utf-8"), vm_panic),
    )
}

#[cfg(not(target_family = "wasm"))]
fn native_runs(
    checked: &wizc::check::Checked,
    units: &[ModuleUnit<'_>],
) -> Result<(NativeRan, Admission), String> {
    let program = vm::compile(checked, units).map_err(|error| error.to_string())?;
    let native = wizc::native::NativeProgram::compile(&program)?;
    let twice = program
        .bodies()
        .iter()
        .position(|body| body.name == "twice")
        .map(|index| vm::code::BodyId(index as u32))
        .ok_or_else(|| "generated program has no `twice` body".to_string())?;
    if !native.supports(twice) {
        return Err("generated scalar helper has no complete native lowering".to_string());
    }
    let main = checked
        .main_fn()
        .ok_or_else(|| "generated program has no main".to_string())?;
    let entered = program
        .fn_body(main)
        .is_some_and(|body| native.supports_region(body, 0));

    let mut outcomes = Vec::new();
    for use_native in [false, true] {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let panic = {
            let mut driver = wizc::runtime::ProductionDriver::new(
                vec!["main.wzi".to_string()],
                interp::eval::TEST_SEED,
                &mut stdout,
                &mut stderr,
            );
            let result = if use_native {
                let mut machine = vm::Vm::new_native(&program, checked, &mut driver, &native)
                    .map_err(|error| error.to_string())?;
                wizc::native::reset_transitions();
                // A host panic under native execution is an answer the
                // shrinker can compare, not the end of the run.
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    machine.call_named_fn(main)
                }))
            } else {
                let mut machine = vm::Vm::new(&program, checked, &mut driver)
                    .map_err(|error| error.to_string())?;
                Ok(machine.call_named_fn(main))
            };
            match result {
                Ok(Ok(_)) => String::new(),
                Ok(Err(panic)) => interp::render_panic(&panic, units),
                Err(payload) => {
                    format!(
                        "host panic: {}",
                        panic_message(&*payload).unwrap_or_default()
                    )
                }
            }
        };
        outcomes.push((
            String::from_utf8(stdout).expect("guest stdout is UTF-8"),
            String::from_utf8(stderr).expect("guest stderr is UTF-8"),
            panic,
        ));
    }
    let transitions = wizc::native::transitions();
    let admission = if entered && transitions.vm_fallbacks == 0 {
        Admission::Complete
    } else if transitions.region_starts > 0 {
        Admission::Regional
    } else {
        Admission::Vm
    };
    let native = outcomes.pop().expect("native outcome");
    let bytecode = outcomes.pop().expect("bytecode outcome");
    Ok(((bytecode, native), admission))
}

/// Runs one program on both backends, or says why it never ran.
pub(crate) fn outcome(source: &str) -> Result<Ran, String> {
    let source = source.to_string();
    std::thread::spawn(move || {
        let (modules, checked) = front(source)?;
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(|m| m.unit()).collect();
        Ok(walk_and_compile(&checked, &units))
    })
    .join()
    .expect("the compiler thread finishes")
}

/// Runs one program on the VM and on the VM with native code.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn native_outcome(source: &str) -> Result<NativeRan, String> {
    let source = source.to_string();
    std::thread::spawn(move || {
        let (modules, checked) = front(source)?;
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(|m| m.unit()).collect();
        native_runs(&checked, &units).map(|(ran, _)| ran)
    })
    .join()
    .expect("the compiler thread finishes")
}

/// Runs one program, checked once, on the tree walker, the VM and the VM with
/// native code.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn every_outcome(source: &str) -> Result<(Ran, NativeRan, Admission), String> {
    let source = source.to_string();
    std::thread::spawn(move || {
        let (modules, checked) = front(source)?;
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(|m| m.unit()).collect();
        let ran = walk_and_compile(&checked, &units);
        let (native, admission) = native_runs(&checked, &units)?;
        Ok((ran, native, admission))
    })
    .join()
    .expect("the compiler thread finishes")
}

/// The same, for a program the generator wrote, where anything but a run is
/// a generator bug and the test says so rather than skipping it.
pub(crate) fn both(source: &str) -> Ran {
    outcome(source).unwrap_or_else(|why| panic!("the generator wrote a program that {why}"))
}

/// The panic itself, without the place it happened.
pub(crate) fn first_line(panic: &str) -> &str {
    panic.lines().next().unwrap_or("")
}

/// A panic payload's message, when it is text.
pub(crate) fn panic_message(payload: &(dyn Any + Send)) -> Option<String> {
    payload
        .downcast_ref::<&str>()
        .map(|message| message.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
}

/// `check` for every seed on `available_parallelism` threads, answered in
/// seed order; a failure is the one a sequential run would report.
pub(crate) fn per_seed<T: Send>(seeds: &[u64], check: impl Fn(u64) -> T + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    per_seed_on(workers, seeds, check)
}

/// The earliest failing seed is raised again last; no seed after a known
/// failure starts.
pub(crate) fn per_seed_on<T: Send>(
    workers: usize,
    seeds: &[u64],
    check: impl Fn(u64) -> T + Sync,
) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let first_failure = AtomicUsize::new(usize::MAX);
    let slots: Vec<Mutex<Option<std::thread::Result<T>>>> =
        seeds.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..workers.min(seeds.len()) {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&seed) = seeds.get(at) else {
                        break;
                    };
                    if at > first_failure.load(Ordering::Relaxed) {
                        break;
                    }
                    let result = catch_unwind(AssertUnwindSafe(|| check(seed)));
                    if result.is_err() {
                        first_failure.fetch_min(at, Ordering::Relaxed);
                    }
                    *slots[at].lock().expect("a seed slot") = Some(result);
                }
            });
        }
    });
    let mut answers = Vec::with_capacity(seeds.len());
    for slot in slots {
        let result = slot
            .into_inner()
            .expect("a seed slot")
            .expect("every seed before the first failure ran");
        match result {
            Ok(answer) => answers.push(answer),
            Err(payload) => match panic_message(&*payload) {
                Some(message) => panic!("{message}"),
                None => resume_unwind(payload),
            },
        }
    }
    answers
}

//! Programs nobody wrote: the generator, the facts it records about every piece, and the runner on each backend.
//! No form of `program` suspends, so a piece's effects are its output and its traps; `rich_program` adds tasks,
//! channels, resources, errors and supervision for the VM and native code.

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

#[cfg(not(target_family = "wasm"))]
#[path = "elaborate.rs"]
pub(crate) mod elaborate;
#[cfg(not(target_family = "wasm"))]
#[path = "world.rs"]
pub(crate) mod world;

pub(super) const PRELUDE: &str =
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

/// The shapes a direct body can hold without calling a helper that is never direct.
const DIRECT_SHAPE: &[Ty] = &[Ty::Pair, Ty::PairOpt, Ty::Node, Ty::IntOpt, Ty::Duo];

pub(super) const ANY: &[Ty] = &[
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
pub(super) const SEEDS: &[u64] = &[1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 233];

/// What one program did on each backend: `(output, panic)`.
pub(super) type Ran = ((String, String), (String, String));

#[cfg(not(target_family = "wasm"))]
pub(super) type NativeObserved = (String, String, String);

#[cfg(not(target_family = "wasm"))]
pub(super) type NativeRan = (NativeObserved, NativeObserved);

pub(super) trait Choices {
    fn below(&mut self, n: usize) -> usize;

    fn pick<'from>(&mut self, from: &[&'from str]) -> &'from str {
        from[self.below(from.len())]
    }
}

/// splitmix64, so a failure reproduces from its seed and nothing else.
pub(super) struct Rng(pub u64);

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
pub(super) enum Ty {
    Int,
    Float,
    Bool,
    Str,
    Ints,
    /// Every program's declared types: a struct of interesting fields, an enum with an empty variant and two payloads.
    Rec,
    Tag,
    /// The recursive shapes of `SHAPES`: the value shapes whose projections the native tier has mis-tagged.
    Pair,
    PairOpt,
    Node,
    NodeOpt,
    IntOpt,
    Holder,
    BoxInt,
    BoxPair,
    /// An all-scalar struct of two fields, which the native tier fuses when bound and projected at once.
    Duo,
}

impl Ty {
    pub(super) fn name(self) -> &'static str {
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

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Part {
    Text(String),
    /// A local binding the generator wrote, where it is bound or read.
    Local(String, Ty),
    /// A function the generator declared beside `main`, where it is declared or called.
    Function(String),
}

/// Generated text with its names kept apart, so a transformation renames a binding without parsing.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub(super) struct Code {
    pub parts: Vec<Part>,
    /// Whether running it may panic: `Int` overflow or division by zero, or a call to a body that may.
    pub traps: bool,
}

impl Code {
    pub(super) fn text(text: impl Into<String>) -> Self {
        Self {
            parts: vec![Part::Text(text.into())],
            traps: false,
        }
    }

    pub(super) fn local(name: &str, ty: Ty) -> Self {
        Self {
            parts: vec![Part::Local(name.to_string(), ty)],
            traps: false,
        }
    }

    pub(super) fn function(name: &str) -> Self {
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

    pub(super) fn render(&self) -> String {
        self.parts
            .iter()
            .map(|part| match part {
                Part::Text(text) => text.as_str(),
                Part::Local(name, _) | Part::Function(name) => name.as_str(),
            })
            .collect()
    }

    /// Every local and function name it writes, in order, repeats included.
    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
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

/// Names in scope, and what each holds, so a generated program binds every name it writes.
/// `direct` keeps a body to what the native tier calls without the VM: no strings, lists, closures, prelude calls
/// or never-direct helpers (`weigh`, `size`, `hold`, `unbox`, `rebox`).
#[derive(Clone)]
struct Scope {
    names: Vec<(String, Ty)>,
    direct: bool,
}

/// One generator step, a statement of `main` or a function beside it, and the unit the shrinker keeps or drops.
/// Every bound name is recorded in `code` at its binding and reads; a binding of `main` is declared once and unshared.
#[derive(Clone, Debug)]
pub(super) struct Piece {
    /// A function declared beside `main`, rather than a statement of it.
    pub item: bool,
    pub code: Code,
    /// The bindings of `main` a statement declares for the statements after it.
    pub binds: Vec<(String, Ty)>,
    /// Whether it prints or calls something that does, so a function holding it declares `uses io`.
    pub prints: bool,
    /// The value of a `let` declaring one name.
    pub value: Option<Code>,
}

impl Piece {
    /// A statement written by hand: it records no names, so it is never transformed.
    pub(super) fn statement(text: impl Into<String>) -> Self {
        Self::written(false, text.into())
    }

    /// A function written by hand, likewise.
    pub(super) fn item(text: impl Into<String>) -> Self {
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

pub(super) fn fill(template: &str, holes: Vec<Code>) -> Code {
    fill_named(template, holes, &[])
}

/// `fill`, where each `{key}` is also filled from `named`.
pub(super) fn fill_named(template: &str, holes: Vec<Code>, named: &[(&str, &Code)]) -> Code {
    let mut filled = Code::default();
    let mut holes = holes.into_iter();
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        filled.push(Code::text(&rest[..at]));
        let tail = &rest[at..];
        if let Some(after) = tail.strip_prefix("{{") {
            filled.push(Code::text("{"));
            rest = after;
        } else if let Some(after) = tail.strip_prefix("}}") {
            filled.push(Code::text("}"));
            rest = after;
        } else {
            let end = tail.find('}').expect("a template hole closes");
            assert!(tail.starts_with('{'), "a template brace pairs");
            let key = &tail[1..end];
            if key.is_empty() {
                filled.push(holes.next().expect("a hole for every `{}`"));
            } else {
                let (_, code) = named
                    .iter()
                    .find(|(name, _)| *name == key)
                    .unwrap_or_else(|| panic!("no value for `{{{key}}}`"));
                filled.push((*code).clone());
            }
            rest = &tail[end + 1..];
        }
    }
    filled.push(Code::text(rest));
    assert!(holes.next().is_none(), "every hole is filled");
    filled
}

/// One of `forms` numbered forms, never one of `vm_only` in a direct body, and always 0 at a leaf.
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

/// `then`, after a projection of the local just bound: the shape the native tier fuses into one struct projection.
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

/// A field argument of an `Option` type: sometimes a bare `None`, which only checks where the field types it.
fn optional(rng: &mut impl Choices, ty: Ty, depth: usize, scope: &Scope) -> Code {
    if rng.below(3) == 0 {
        Code::text("None")
    } else {
        expr(rng, ty, depth, scope)
    }
}

/// An expression of exactly this type, so the program compiles by construction.
fn expr(rng: &mut impl Choices, ty: Ty, depth: usize, scope: &Scope) -> Code {
    // A name already in scope, sometimes, when one of the right type exists.
    let of_type: Vec<&String> = scope
        .names
        .iter()
        .filter(|(_, held)| *held == ty)
        .map(|(name, _)| name)
        .collect();
    if !of_type.is_empty() && rng.below(3) == 0 {
        return Code::local(of_type[rng.below(of_type.len())], ty);
    }
    // Leaves only, past the bound, so generation ends.
    let leaf = depth == 0;
    match ty {
        Ty::Int => int_expr(rng, leaf, depth, scope),
        Ty::Float => float_expr(rng, leaf, depth, scope),
        Ty::Bool => bool_expr(rng, leaf, depth, scope),
        Ty::Str => str_expr(rng, leaf, depth, scope),
        Ty::Rec => rec_expr(rng, leaf, depth, scope),
        Ty::Tag => tag_expr(rng, leaf, depth, scope),
        Ty::Ints => ints_expr(rng, leaf, depth, scope),
        Ty::Pair => pair_expr(rng, leaf, depth, scope),
        Ty::PairOpt => pair_option_expr(rng, leaf, depth, scope),
        Ty::Node => node_expr(rng, leaf, depth, scope),
        Ty::NodeOpt => node_option_expr(rng, leaf, depth, scope),
        Ty::IntOpt => int_option_expr(rng, leaf, depth, scope),
        Ty::Holder => holder_expr(rng, leaf, depth, scope),
        Ty::BoxInt => box_int_expr(rng, leaf, depth, scope),
        Ty::Duo => duo_expr(rng, leaf, depth, scope),
        Ty::BoxPair => box_pair_expr(rng, leaf, depth, scope),
    }
}

fn wrapped(rng: &mut impl Choices, template: &str, ty: Ty, depth: usize, scope: &Scope) -> Code {
    fill(template, vec![expr(rng, ty, depth - 1, scope)])
}

fn binary(rng: &mut impl Choices, template: &str, ty: Ty, depth: usize, scope: &Scope) -> Code {
    fill(
        template,
        vec![
            expr(rng, ty, depth - 1, scope),
            expr(rng, ty, depth - 1, scope),
        ],
    )
}

fn comparison(
    rng: &mut impl Choices,
    ty: Ty,
    operators: &[&str],
    depth: usize,
    scope: &Scope,
) -> Code {
    fill(
        "({} {} {})",
        vec![
            expr(rng, ty, depth - 1, scope),
            Code::text(rng.pick(operators)),
            expr(rng, ty, depth - 1, scope),
        ],
    )
}

fn int_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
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
        1 => binary(rng, "({} + {})", Ty::Int, depth, scope).trapping(),
        2 => binary(rng, "({} - {})", Ty::Int, depth, scope).trapping(),
        3 => binary(rng, "({} * {})", Ty::Int, depth, scope).trapping(),
        // Division and remainder trap on zero, where two backends most easily disagree.
        4 => binary(rng, "({} / {})", Ty::Int, depth, scope).trapping(),
        5 => binary(rng, "({} % {})", Ty::Int, depth, scope).trapping(),
        6 => wrapped(rng, "{}.len()", Ty::Ints, depth, scope),
        // The two ways an Int comes out of a declared type: a field, and a match over every variant.
        9 => wrapped(rng, "{}.a", Ty::Rec, depth, scope),
        // A closure argument is the position `check::escape` decides; `apply` only calls it, so it may capture.
        11 => wrapped(rng, "twice({})", Ty::Int, depth, scope).trapping(),
        12 => apply_closure(rng, depth, scope),
        // Parenthesised: `-1.twice()` is `-(1.twice())`, which puts a negative literal's magnitude out of range.
        13 => wrapped(rng, "({}).twice()", Ty::Int, depth, scope).trapping(),
        10 => match_tag(rng, depth, scope),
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
        // The recursive shapes, read back.
        14 => wrapped(rng, "depth_of({})", Ty::PairOpt, depth, scope),
        15 => wrapped(rng, "weigh({})", Ty::Pair, depth, scope).trapping(),
        16 => wrapped(rng, "size({})", Ty::Node, depth, scope).trapping(),
        17 => wrapped(rng, "({}).weight", Ty::Pair, depth, scope),
        18 => match_option(rng, Ty::PairOpt, Ty::Pair, depth, scope),
        19 => match_node(rng, depth, scope),
        20 => match_option(rng, Ty::IntOpt, Ty::Int, depth, scope),
        21 => wrapped(rng, "unbox({})", Ty::BoxInt, depth, scope),
        22 => wrapped(rng, "({}).item", Ty::BoxInt, depth, scope),
        23 => match_nested_option(rng, depth, scope),
        24 => match_holder(rng, depth, scope),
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
fn float_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    let choice = if leaf { 0 } else { rng.below(5) };
    match choice {
        0 => Code::text(rng.pick(&["0.0", "1.5", "-2.25", "0.1", "1e10", "-0.0"])),
        1 => binary(rng, "({} + {})", Ty::Float, depth, scope).trapping(),
        2 => binary(rng, "({} * {})", Ty::Float, depth, scope).trapping(),
        3 => binary(rng, "({} / {})", Ty::Float, depth, scope).trapping(),
        _ => wrapped(rng, "Float({})", Ty::Int, depth, scope),
    }
}

fn bool_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    let choice = form(rng, leaf, 15, &[2, 6, 7, 8, 11, 14], scope);
    match choice {
        0 => Code::text(rng.pick(&["true", "false"])),
        1 => comparison(
            rng,
            Ty::Int,
            &["<", "<=", ">", ">=", "==", "!="],
            depth,
            scope,
        ),
        2 => comparison(
            rng,
            Ty::Float,
            &["<", "<=", ">", ">=", "==", "!="],
            depth,
            scope,
        ),
        3 => wrapped(rng, "!{}", Ty::Bool, depth, scope),
        4 => binary(rng, "({} && {})", Ty::Bool, depth, scope),
        5 => binary(rng, "({} || {})", Ty::Bool, depth, scope),
        6 => comparison(rng, Ty::Rec, &["==", "!="], depth, scope),
        7 => comparison(rng, Ty::Tag, &["==", "!="], depth, scope),
        8 => comparison(rng, Ty::Ints, &["==", "!="], depth, scope),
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
            comparison(rng, ty, &["==", "!="], depth, scope)
        }
    }
}

fn str_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    let choice = if leaf { 0 } else { rng.below(8) };
    match choice {
        0 => Code::text(format!("\"{}\"", rng.pick(&["a", "", "x y", "\\n", "{{"]))),
        1 => wrapped(rng, "\"<{{{}}}>\"", Ty::Int, depth, scope),
        2 => wrapped(rng, "\"<{{{}}}>\"", Ty::Float, depth, scope),
        // A string cannot hold a newline, so these holes are where the formatter has to find another layout.
        3 => fill(
            "\"<{{match {} {{ 0 => {}, _ => {} }}}}>\"",
            vec![
                expr(rng, Ty::Int, depth - 1, scope),
                expr(rng, Ty::Int, depth - 1, scope),
                expr(rng, Ty::Int, depth - 1, scope),
            ],
        ),
        4 => wrapped(rng, "label({})", Ty::Rec, depth, scope),
        // The backends share `render_debug`, so this catches a disagreement about the value that reaches it.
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
            wrapped(rng, "\"<{{{}}}>\"", shape, depth, scope)
        }
    }
}

fn rec_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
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

fn tag_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    let choice = if leaf { 0 } else { rng.below(3) };
    match choice {
        0 => Code::text("E.Zero"),
        1 => wrapped(rng, "E.One({})", Ty::Int, depth, scope),
        _ => fill(
            "E.Two({}, {})",
            vec![
                expr(rng, Ty::Int, depth - 1, scope),
                expr(rng, Ty::Str, depth - 1, scope),
            ],
        ),
    }
}

fn ints_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    let choice = if leaf { 0 } else { rng.below(3) };
    match choice {
        0 => Code::text("[1, 2, 3]"),
        1 => binary(rng, "[{}, {}]", Ty::Int, depth, scope),
        _ => {
            let v = Code::local("v", Ty::Int);
            fill(
                "{}.map(fn({}) {{ {} }})",
                vec![expr(rng, Ty::Ints, depth - 1, scope), v.clone(), v],
            )
        }
    }
}

// A bare `None` has no type of its own, so a leaf `Option` is a projection or a call that answers one.
fn pair_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    match form(rng, leaf, 6, &[4, 5], scope) {
        0 => fill("tree({})", vec![small(rng)]),
        1 => wrapped(rng, "tree({})", Ty::Int, depth, scope),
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
        4 => wrapped(rng, "unbox({})", Ty::BoxPair, depth, scope),
        _ => wrapped(rng, "({}).item", Ty::BoxPair, depth, scope),
    }
}

fn pair_option_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    match form(rng, leaf, 6, &[], scope) {
        0 => Code::text(rng.pick(&[
            "tree(0).left",
            "tree(1).right",
            "tree(2).right",
            "boxed(tree(0))",
        ])),
        1 => wrapped(rng, "({}).left", Ty::Pair, depth, scope),
        2 => wrapped(rng, "({}).right", Ty::Pair, depth, scope),
        3 => wrapped(rng, "Some({})", Ty::Pair, depth, scope),
        4 => wrapped(rng, "boxed({})", Ty::Pair, depth, scope),
        _ => {
            let subject = expr(rng, Ty::PairOpt, depth - 1, scope);
            let (q, inner) = bind(scope, Ty::Pair);
            fill(
                "match ({}) {{ Some({}) => {}, None => None }}",
                vec![subject, q, expr(rng, Ty::PairOpt, depth - 1, &inner)],
            )
        }
    }
}

fn node_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    match form(rng, leaf, 6, &[3], scope) {
        0 => match rng.below(3) {
            0 => Code::text("Node.Leaf"),
            1 => fill("Node.Tip({})", vec![small(rng)]),
            _ => fill("node({})", vec![small(rng)]),
        },
        1 => wrapped(rng, "Node.Tip({})", Ty::Int, depth, scope),
        2 => binary(rng, "Node.Branch({}, {})", Ty::Node, depth, scope),
        3 => wrapped(rng, "({}).node", Ty::Holder, depth, scope),
        4 => wrapped(rng, "node({})", Ty::Int, depth, scope),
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
    }
}

fn node_option_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    match form(rng, leaf, 3, &[], scope) {
        0 => Code::text(rng.pick(&["hold(0).spare", "hold(2).spare"])),
        1 => wrapped(rng, "Some({})", Ty::Node, depth, scope),
        _ => wrapped(rng, "({}).spare", Ty::Holder, depth, scope),
    }
}

fn int_option_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    match form(rng, leaf, 4, &[3], scope) {
        0 => fill("number({})", vec![small(rng)]),
        1 => wrapped(rng, "Some({})", Ty::Int, depth, scope),
        2 => wrapped(rng, "number({})", Ty::Int, depth, scope),
        _ => wrapped(rng, "({}).count", Ty::Holder, depth, scope),
    }
}

fn holder_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    match form(rng, leaf, 3, &[], scope) {
        0 => fill("hold({})", vec![small(rng)]),
        1 => fill(
            "Holder(node: {}, spare: {}, count: {})",
            vec![
                expr(rng, Ty::Node, depth - 1, scope),
                optional(rng, Ty::NodeOpt, depth - 1, scope),
                optional(rng, Ty::IntOpt, depth - 1, scope),
            ],
        ),
        _ => wrapped(rng, "hold({})", Ty::Int, depth, scope),
    }
}

fn box_int_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    match form(rng, leaf, 3, &[], scope) {
        0 => fill("Box(item: {})", vec![small(rng)]),
        1 => wrapped(rng, "Box(item: {})", Ty::Int, depth, scope),
        _ => wrapped(rng, "rebox({})", Ty::BoxInt, depth, scope),
    }
}

fn duo_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    if leaf {
        fill("Duo(first: {}, second: {})", vec![small(rng), small(rng)])
    } else {
        binary(rng, "Duo(first: {}, second: {})", Ty::Int, depth, scope)
    }
}

fn box_pair_expr(rng: &mut impl Choices, leaf: bool, depth: usize, scope: &Scope) -> Code {
    match form(rng, leaf, 3, &[], scope) {
        0 => fill("Box(item: tree({}))", vec![small(rng)]),
        1 => wrapped(rng, "Box(item: {})", Ty::Pair, depth, scope),
        _ => wrapped(rng, "rebox({})", Ty::BoxPair, depth, scope),
    }
}

fn apply_closure(rng: &mut impl Choices, depth: usize, scope: &Scope) -> Code {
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

fn match_tag(rng: &mut impl Choices, depth: usize, scope: &Scope) -> Code {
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

fn match_node(rng: &mut impl Choices, depth: usize, scope: &Scope) -> Code {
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

// Variants three deep, built and taken apart in one place.
fn match_nested_option(rng: &mut impl Choices, depth: usize, scope: &Scope) -> Code {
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

fn match_holder(rng: &mut impl Choices, depth: usize, scope: &Scope) -> Code {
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

fn match_option(
    rng: &mut impl Choices,
    subject: Ty,
    bound: Ty,
    depth: usize,
    scope: &Scope,
) -> Code {
    let subject = expr(rng, subject, depth - 1, scope);
    let (q, inner) = bind(scope, bound);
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

/// The generator's simplest value of `ty`: no name, no trap, no output.
pub(super) fn leaf(ty: Ty) -> Code {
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

/// A `print` of any type's expression over these bindings of `main`: every program's last statement and a dead branch.
pub(super) fn print_any(rng: &mut impl Choices, names: &[(String, Ty)]) -> Code {
    let ty = ANY[rng.below(ANY.len())];
    let scope = Scope {
        names: names.to_vec(),
        direct: false,
    };
    fill("    print(\"{{{}}}\")\n", vec![expr(rng, ty, 3, &scope)])
}

/// A program from pieces: the shared declarations, the generated functions, and a `main` of the statements.
pub(super) fn assemble(pieces: &[Piece]) -> String {
    let mut source = String::from(PRELUDE);
    source.push('\n');
    source.push_str(SHAPES);
    for piece in pieces.iter().filter(|piece| piece.item) {
        source.push('\n');
        source.push_str(&piece.code.render());
    }
    source.push('\n');
    source.push_str(include_str!(
        "../fixtures/embedded/templates/differential/assemble-01.wzi"
    ));
    for piece in pieces.iter().filter(|piece| !piece.item) {
        source.push_str(&piece.code.render());
    }
    source.push_str("}\n");
    source
}

/// The pieces of one program, in order, because pieces are what the shrinker takes apart.
pub(super) fn program(rng: &mut impl Choices) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut scope = Scope {
        names: Vec::new(),
        direct: false,
    };
    let mut functions = 0;
    for _ in 0..(2 + rng.below(5)) {
        match rng.below(11) {
            0 | 1 => bind_value(rng, &mut pieces, &mut scope),
            2 => counted_loop(rng, &mut pieces, &mut scope),
            5 => inout_call(rng, &mut pieces, &mut scope),
            4 => mutated_copy(rng, &mut pieces, &mut scope),
            3 => branch_statement(rng, &mut pieces, &mut scope),
            8 => rebuilt_shape_loop(rng, &mut pieces, &mut scope),
            9 | 10 => function_and_call(rng, &mut pieces, &mut scope, &mut functions),
            _ => pieces.push(Piece::statement_of(
                print_any(rng, &scope.names),
                Vec::new(),
                true,
            )),
        }
    }
    // Always print something, so a program that only binds still says so.
    pieces.push(Piece::statement_of(
        print_any(rng, &scope.names),
        Vec::new(),
        true,
    ));
    pieces
}

fn bind_value(rng: &mut impl Choices, pieces: &mut Vec<Piece>, scope: &mut Scope) {
    let ty = ANY[rng.below(ANY.len())];
    let name = format!("v{}", scope.names.len());
    let value = expr(rng, ty, 2, scope);
    let code = fill_named(
        include_str!("../fixtures/embedded/templates/differential/program-01.wzi"),
        vec![value.clone()],
        &[("name", &Code::local(&name, ty))],
    );
    pieces.push(Piece {
        value: Some(value),
        ..Piece::statement_of(code, vec![(name.clone(), ty)], false)
    });
    scope.names.push((name, ty));
}

// A counted loop accumulating into a `var`, the shape both backends compile most differently.
fn counted_loop(rng: &mut impl Choices, pieces: &mut Vec<Piece>, scope: &mut Scope) {
    let name = format!("v{}", scope.names.len());
    let bound = rng.below(4);
    let added = expr(rng, Ty::Int, 1, scope);
    let code = fill_named(
        include_str!("../fixtures/embedded/templates/differential/program-02.wzi"),
        vec![added],
        &[
            ("name", &Code::local(&name, Ty::Int)),
            ("bound", &Code::text(bound.to_string())),
        ],
    )
    .trapping();
    pieces.push(Piece::statement_of(
        code,
        vec![(name.clone(), Ty::Int)],
        false,
    ));
    scope.names.push((name, Ty::Int));
}

// An `inout` call on an unbound place, its argument generated first, so exclusivity holds by construction.
fn inout_call(rng: &mut impl Choices, pieces: &mut Vec<Piece>, scope: &mut Scope) {
    let name = format!("v{}", scope.names.len());
    let code = fill_named(
        include_str!("../fixtures/embedded/templates/differential/program-03.wzi"),
        vec![expr(rng, Ty::Int, 1, scope), expr(rng, Ty::Int, 1, scope)],
        &[("name", &Code::local(&name, Ty::Int))],
    )
    .trapping();
    pieces.push(Piece::statement_of(
        code,
        vec![(name.clone(), Ty::Int)],
        false,
    ));
    scope.names.push((name, Ty::Int));
}

// A copy, mutated, with both printed: an ownership-threading VM may reuse a buffer the tree walker copies.
fn mutated_copy(rng: &mut impl Choices, pieces: &mut Vec<Piece>, scope: &mut Scope) {
    let original = format!("v{}", scope.names.len());
    let copy = format!("v{}", scope.names.len() + 1);
    let code = fill_named(
        include_str!("../fixtures/embedded/templates/differential/program-04.wzi"),
        vec![expr(rng, Ty::Rec, 2, scope), expr(rng, Ty::Int, 1, scope)],
        &[
            ("original", &Code::local(&original, Ty::Rec)),
            ("copy", &Code::local(&copy, Ty::Rec)),
        ],
    );
    pieces.push(Piece::statement_of(
        code,
        vec![(original.clone(), Ty::Rec), (copy.clone(), Ty::Rec)],
        true,
    ));
    scope.names.push((original, Ty::Rec));
    scope.names.push((copy, Ty::Rec));
}

// An `if` statement, so a branch not taken is compiled and not run.
fn branch_statement(rng: &mut impl Choices, pieces: &mut Vec<Piece>, scope: &mut Scope) {
    let code = fill(
        "    if {} {{\n        print({})\n    }} else {{\n        print({})\n    }}\n",
        vec![
            expr(rng, Ty::Bool, 2, scope),
            expr(rng, Ty::Str, 2, scope),
            expr(rng, Ty::Str, 2, scope),
        ],
    );
    pieces.push(Piece::statement_of(code, Vec::new(), true));
}

// A loop rebuilding a shape each iteration, so projections land in registers the previous iteration used.
fn rebuilt_shape_loop(rng: &mut impl Choices, pieces: &mut Vec<Piece>, scope: &mut Scope) {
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
    pieces.push(Piece::statement_of(
        code,
        vec![(name.clone(), Ty::Int)],
        false,
    ));
    scope.names.push((name, Ty::Int));
}

// Functions beside `main`, half kept to what native code calls directly, and a call from `main`.
fn function_and_call(
    rng: &mut impl Choices,
    pieces: &mut Vec<Piece>,
    scope: &mut Scope,
    functions: &mut usize,
) {
    let name = format!("f{functions}");
    *functions += 1;
    let direct = rng.below(2) == 0;
    let shapes = if direct { DIRECT_SHAPE } else { SHAPE };
    let (item, argument) = if rng.below(2) == 0 {
        looping_function(rng, &name, shapes, direct, scope)
    } else {
        plain_function(rng, &name, shapes, direct, scope)
    };
    let mut call = fill(
        "    print(\"{{{}({})}}\")\n",
        vec![Code::function(&name), argument],
    );
    call.traps |= item.traps;
    pieces.push(Piece {
        item: true,
        ..Piece::statement_of(item, Vec::new(), false)
    });
    pieces.push(Piece::statement_of(call, Vec::new(), true));
}

fn looping_function(
    rng: &mut impl Choices,
    name: &str,
    shapes: &[Ty],
    direct: bool,
    scope: &Scope,
) -> (Code, Code) {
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
    let argument = expr(rng, Ty::Int, 2, scope);
    let added = expr(rng, Ty::Int, 2, &body);
    let bound = rng.below(4);
    let item = fill_named(
        include_str!("../fixtures/embedded/templates/differential/program-07.wzi"),
        vec![built, start, added],
        &[
            ("name", &Code::function(name)),
            ("param", &Code::local("p", Ty::Int)),
            ("local", &Code::local("l", ty)),
            ("total", &Code::local("t", Ty::Int)),
            ("index", &Code::local("i", Ty::Int)),
            ("bound", &Code::text(bound.to_string())),
        ],
    )
    .trapping();
    (item, argument)
}

fn plain_function(
    rng: &mut impl Choices,
    name: &str,
    shapes: &[Ty],
    direct: bool,
    scope: &Scope,
) -> (Code, Code) {
    let ty = shapes[rng.below(shapes.len())];
    let body = Scope {
        names: vec![("p".to_string(), ty)],
        direct,
    };
    let argument = expr(rng, ty, 2, scope);
    let item = fill_named(
        include_str!("../fixtures/embedded/templates/differential/program-08.wzi"),
        vec![expr(rng, Ty::Int, 3, &body)],
        &[
            ("name", &Code::function(name)),
            ("param", &Code::local("p", ty)),
            ("ty", &Code::text(ty.name())),
        ],
    );
    (item, argument)
}

/// The declarations every rich program shares: a resource and its `close`, a task body, a producer and a `Result`.
const RICH: &str = include_str!("../fixtures/embedded/templates/differential/rich-01.wzi");

/// `program` with the forms the tree walker does not run: tasks joined in a scope, a channel filled by a task, a
/// resource closed by hand, one a failing `try` abandons, and a supervised body. For the VM and native code.
pub(super) fn rich_program(rng: &mut impl Choices) -> Vec<Piece> {
    let mut pieces = vec![Piece::item(RICH)];
    let mut scope = Scope {
        names: Vec::new(),
        direct: false,
    };
    let mut functions = 0;
    for _ in 0..(2 + rng.below(6)) {
        match rng.below(16) {
            0 => bind_value(rng, &mut pieces, &mut scope),
            1 => counted_loop(rng, &mut pieces, &mut scope),
            2 => inout_call(rng, &mut pieces, &mut scope),
            3 => mutated_copy(rng, &mut pieces, &mut scope),
            4 => branch_statement(rng, &mut pieces, &mut scope),
            5 => rebuilt_shape_loop(rng, &mut pieces, &mut scope),
            6 => function_and_call(rng, &mut pieces, &mut scope, &mut functions),
            7 | 8 => joined_tasks(rng, &mut pieces, &mut scope),
            9 => channel_round(rng, &mut pieces, &mut scope),
            10 | 11 => held_resource(rng, &mut pieces, &mut scope),
            12 | 13 => fallible_call(rng, &mut pieces, &mut scope, &mut functions),
            14 => supervised(rng, &mut pieces, &scope),
            _ => pieces.push(Piece::statement_of(
                print_any(rng, &scope.names),
                Vec::new(),
                true,
            )),
        }
    }
    pieces.push(Piece::statement_of(
        print_any(rng, &scope.names),
        Vec::new(),
        true,
    ));
    pieces
}

/// A rich statement binding one `Int` of `main` from `template`, its holes filled with `Int` expressions and its
/// other names made from this statement's number.
fn rich_statement(
    rng: &mut impl Choices,
    pieces: &mut Vec<Piece>,
    scope: &mut Scope,
    template: &str,
    holes: usize,
    names: &[&str],
) {
    let at = scope.names.len();
    let name = format!("v{at}");
    let values = (0..holes).map(|_| expr(rng, Ty::Int, 2, scope)).collect();
    let locals: Vec<(&str, Code)> = names
        .iter()
        .map(|key| (*key, Code::text(format!("{key}{at}"))))
        .collect();
    let mut named: Vec<(&str, &Code)> = locals.iter().map(|(key, code)| (*key, code)).collect();
    let bound = Code::local(&name, Ty::Int);
    named.push(("name", &bound));
    let code = fill_named(template, values, &named).trapping();
    pieces.push(Piece::statement_of(
        code,
        vec![(name.clone(), Ty::Int)],
        true,
    ));
    scope.names.push((name, Ty::Int));
}

fn joined_tasks(rng: &mut impl Choices, pieces: &mut Vec<Piece>, scope: &mut Scope) {
    rich_statement(
        rng,
        pieces,
        scope,
        include_str!("../fixtures/embedded/templates/differential/rich-02.wzi"),
        2,
        &["first", "second"],
    );
}

fn channel_round(rng: &mut impl Choices, pieces: &mut Vec<Piece>, scope: &mut Scope) {
    rich_statement(
        rng,
        pieces,
        scope,
        include_str!("../fixtures/embedded/templates/differential/rich-03.wzi"),
        1,
        &["channel", "task"],
    );
}

fn held_resource(rng: &mut impl Choices, pieces: &mut Vec<Piece>, scope: &mut Scope) {
    rich_statement(
        rng,
        pieces,
        scope,
        include_str!("../fixtures/embedded/templates/differential/rich-04.wzi"),
        2,
        &["token"],
    );
}

// A function whose failing `try` abandons the resource it holds, and a match of its `Result` in `main`.
fn fallible_call(
    rng: &mut impl Choices,
    pieces: &mut Vec<Piece>,
    scope: &mut Scope,
    functions: &mut usize,
) {
    let function = Code::function(&format!("g{functions}"));
    *functions += 1;
    let item = fill_named(
        include_str!("../fixtures/embedded/templates/differential/rich-05.wzi"),
        Vec::new(),
        &[("function", &function)],
    )
    .trapping();
    pieces.push(Piece {
        item: true,
        ..Piece::statement_of(item, Vec::new(), true)
    });
    let template = include_str!("../fixtures/embedded/templates/differential/rich-06.wzi")
        .replace("{function}", &function.render());
    rich_statement(rng, pieces, scope, &template, 1, &["ok", "reason"]);
}

fn supervised(rng: &mut impl Choices, pieces: &mut Vec<Piece>, scope: &Scope) {
    let at = scope.names.len();
    let (ok, fault) = (
        Code::text(format!("ok{at}")),
        Code::text(format!("fault{at}")),
    );
    let code = fill_named(
        include_str!("../fixtures/embedded/templates/differential/rich-07.wzi"),
        vec![expr(rng, Ty::Int, 2, scope)],
        &[("ok", &ok), ("fault", &fault)],
    )
    .trapping();
    pieces.push(Piece::statement_of(code, Vec::new(), true));
}

/// A generator run's choices played back: each draw takes the next recorded value below its bound, and 0 once
/// they run out, so every edit of the sequence still names a well-typed program (Hypothesis, ECOOP 2020).
pub(super) struct Replayed<'choices> {
    pub choices: &'choices [usize],
    pub at: usize,
}

impl Choices for Replayed<'_> {
    fn below(&mut self, n: usize) -> usize {
        let choice = self.choices.get(self.at).copied().unwrap_or(0) % n;
        self.at += 1;
        choice
    }
}

/// Draws from `inner`, kept so the run can be played back and shrunk.
pub(super) struct Recorded<C> {
    pub inner: C,
    pub choices: Vec<usize>,
}

impl<C: Choices> Choices for Recorded<C> {
    fn below(&mut self, n: usize) -> usize {
        let choice = self.inner.below(n);
        self.choices.push(choice);
        choice
    }
}

/// A program that parses and checks, or why not: the shrinker must reject a candidate that no longer compiles.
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
        // Errors only: a program with a warning is unfinished, and it still runs on both backends.
        let refused: Vec<&wizc::diagnostics::Diagnostic> = tables
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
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
) -> Result<NativeRan, String> {
    let program = vm::compile(checked, units).map_err(|error| error.to_string())?;
    let launch = wizexec::authority::Launch::unflagged_for(&program);
    let bytecode = observed(|driver| {
        let outcome = vm::run_compiled_main(
            &program,
            &launch,
            driver,
            wizexec::execution::ExecutionProfile::default(),
        );
        Ok(outcome.failure.or(outcome.entry_error))
    })?;
    let mono = vm::compile_mono(checked, units).map_err(|error| error.to_string())?;
    let record = wizexec::authority::record::LaunchRecord {
        launch: wizexec::authority::Launch::unflagged_for(&mono),
        profile: wizexec::execution::ExecutionProfile::default(),
    };
    let loaded = wizgen::load(&mono, &record)?;
    let native = observed(|driver| {
        let outcome = loaded.run(driver);
        Ok(outcome.failure.or(outcome.entry_error))
    })?;
    Ok((bytecode, native))
}

/// What `run` printed under the production driver, and its failure: a host panic is an answer the shrinker can
/// compare.
#[cfg(not(target_family = "wasm"))]
fn observed(
    run: impl FnOnce(&mut dyn wizexec::runtime::RuntimeDriver) -> Result<Option<String>, String>,
) -> Result<NativeObserved, String> {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let panic = {
        let mut driver = wizexec::runtime::ProductionDriver::new(
            vec!["main.wzi".to_string()],
            interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        match catch_unwind(AssertUnwindSafe(|| run(&mut driver))) {
            Ok(failure) => failure?.unwrap_or_default(),
            Err(payload) => format!(
                "host panic: {}",
                panic_message(&*payload).unwrap_or_default()
            ),
        }
    };
    Ok((
        String::from_utf8(stdout).expect("guest stdout is UTF-8"),
        String::from_utf8(stderr).expect("guest stderr is UTF-8"),
        panic,
    ))
}

/// A program checked and compiled once, which each party runs.
#[cfg(not(target_family = "wasm"))]
pub(super) struct Front<'program> {
    pub modules: &'program [project::ModuleData],
    pub checked: &'program wizc::check::Checked,
    pub units: &'program [ModuleUnit<'program>],
    pub program: &'program wizir::code::Program,
}

/// What a party made of `main`: stdout, stderr with any failure, and the exit code, as the corpus observes a run.
pub(super) type Seen = (Vec<u8>, String, u8);

/// A party's run, `None` when the program lies outside what that party runs.
#[cfg(not(target_family = "wasm"))]
type Party = fn(&Front<'_>) -> Result<Option<Seen>, String>;

/// The parties a generated program must agree on; another one is one more line.
#[cfg(not(target_family = "wasm"))]
pub(super) const PARTIES: &[(&str, Party)] = &[
    ("the VM", |front| Ok(Some(seen_on(front)))),
    ("native code", |front| seen_loaded(front, true).map(Some)),
    ("unoptimized native code", |front| {
        seen_loaded(front, false).map(Some)
    }),
    ("the reference oracle", |front| Ok(oracle_seen(front))),
];

/// `main` as its executable's code, loaded in process, under the simulated host the VM party runs on.
#[cfg(not(target_family = "wasm"))]
fn seen_loaded(front: &Front<'_>, optimized: bool) -> Result<Seen, String> {
    let mono = vm::compile_mono(front.checked, front.units).map_err(|error| error.to_string())?;
    let record = wizexec::authority::record::LaunchRecord {
        launch: wizexec::authority::Launch::unflagged_for(&mono),
        profile: wizexec::execution::ExecutionProfile::default(),
    };
    let loaded = if optimized {
        wizgen::load(&mono, &record)
    } else {
        wizgen::load_unoptimized(&mono, &record)
    }?;
    Ok(seen(&entry_arguments(), |driver| loaded.run(driver)))
}

#[cfg(not(target_family = "wasm"))]
fn seen_on(front: &Front<'_>) -> Seen {
    let launch = wizexec::authority::Launch::unflagged_for(front.program);
    seen(&entry_arguments(), |driver| {
        vm::run_main_with_profile(
            front.checked,
            front.units,
            &launch,
            driver,
            wizexec::execution::ExecutionProfile::default(),
        )
    })
}

#[cfg(not(target_family = "wasm"))]
fn entry_arguments() -> Vec<String> {
    vec!["main.wzi".to_string()]
}

/// A run under a FIFO simulated host, as the corpus observes one.
#[cfg(not(target_family = "wasm"))]
fn seen(
    arguments: &[String],
    run: impl FnOnce(&mut dyn wizexec::runtime::RuntimeDriver) -> wizexec::interp::RunOutcome,
) -> Seen {
    let profile = wizexec::execution::ExecutionProfile::default();
    let mut driver =
        wizexec::runtime::SimulationDriver::with_profile(interp::eval::TEST_SEED, profile);
    driver.strategy = wizexec::runtime::ScheduleStrategy::Fifo;
    driver.args = arguments.to_vec();
    let outcome = catch_unwind(AssertUnwindSafe(|| run(&mut driver)));
    let mut stderr = driver.stderr.clone();
    let exit = if let Ok(outcome) = outcome {
        if let Some(message) = outcome.failure.or(outcome.entry_error) {
            stderr.push_str(&message);
            stderr.push('\n');
        }
        outcome.code
    } else {
        stderr.push_str("host panic\n");
        101
    };
    (driver.stdout.clone(), stderr, exit)
}

/// The program elaborated into Core and run on the oracle (ADR-0224), where its elaboration covers it; a stuck
/// or unfinished machine is an answer of its own, so it shows as a disagreement and shrinks.
#[cfg(not(target_family = "wasm"))]
fn oracle_seen(front: &Front<'_>) -> Option<Seen> {
    let launch = wizexec::authority::Launch::unflagged_for(front.program);
    match elaborate::elaborate(front.checked, front.modules, launch.root()) {
        Ok(mut elaborated) => {
            oracle_run(&mut elaborated, front.modules, &launch, &entry_arguments())
        }
        Err(elaborate::Refusal::Outside(_)) => None,
        Err(elaborate::Refusal::Stuck(why)) => {
            Some(failed(format!("the oracle's elaboration is stuck: {why}")))
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn failed(why: String) -> Seen {
    (Vec::new(), why, u8::MAX)
}

#[cfg(not(target_family = "wasm"))]
fn oracle_run(
    elaborated: &mut elaborate::Elaborated<'_>,
    modules: &[project::ModuleData],
    launch: &wizexec::authority::Launch,
    arguments: &[String],
) -> Option<Seen> {
    let profile = wizexec::execution::ExecutionProfile::default();
    let input = wizcore::Input {
        limit: profile.max_call_depth(),
        schedule: wizcore::Schedule::Fifo,
    };
    let mut simulated =
        wizexec::runtime::SimulationDriver::with_profile(interp::eval::TEST_SEED, profile);
    simulated.args = arguments.to_vec();
    let mut world = world::World::new(simulated, modules, launch);
    let budget = wizcore::Budget {
        steps: 5_000_000,
        watch: 0,
    };
    match elaborated.run(&input, &mut world, budget) {
        Ok(run) => Some((run.stdout, run.stderr, run.exit)),
        Err(wizcore::Stop::Outside(_)) => None,
        Err(wizcore::Stop::Budget { steps }) => Some(failed(format!(
            "the oracle did not finish within {steps} steps"
        ))),
        Err(wizcore::Stop::Diverged { decision, .. }) => Some(failed(format!(
            "the oracle's FIFO schedule diverged at decision {decision}"
        ))),
        Err(wizcore::Stop::Stuck(stuck)) => Some(failed(format!(
            "the oracle is stuck: {:?} at {}: {}",
            stuck.monitor, stuck.rule, stuck.redex
        ))),
    }
}

/// The engines that schedule tasks, for a program run many times with different arguments.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, Debug)]
pub(super) enum Engine {
    Vm,
    Native,
    Oracle,
}

/// A program compiled once for every engine.
#[cfg(not(target_family = "wasm"))]
pub(super) struct Launched<'program> {
    modules: &'program [project::ModuleData],
    program: &'program wizir::code::Program,
    launch: wizexec::authority::Launch,
    loaded: wizgen::Loaded<'program>,
    elaborated: elaborate::Elaborated<'program>,
}

#[cfg(not(target_family = "wasm"))]
impl Launched<'_> {
    pub(super) fn seen(&mut self, engine: Engine, arguments: &[String]) -> Option<Seen> {
        match engine {
            Engine::Vm => Some(seen(arguments, |driver| {
                vm::run_compiled_main(
                    self.program,
                    &self.launch,
                    driver,
                    wizexec::execution::ExecutionProfile::default(),
                )
            })),
            Engine::Native => Some(seen(arguments, |driver| self.loaded.run(driver))),
            Engine::Oracle => {
                oracle_run(&mut self.elaborated, self.modules, &self.launch, arguments)
            }
        }
    }
}

/// Compiles `source` for every engine and hands it to `run`, or says why it never ran.
#[cfg(not(target_family = "wasm"))]
pub(super) fn launched(
    source: String,
    run: &mut dyn FnMut(&mut Launched<'_>),
) -> Result<(), String> {
    let (modules, checked) = front(source)?;
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).map_err(|error| error.to_string())?;
    let mono = vm::compile_mono(&checked, &units).map_err(|error| error.to_string())?;
    let record = wizexec::authority::record::LaunchRecord {
        launch: wizexec::authority::Launch::unflagged_for(&mono),
        profile: wizexec::execution::ExecutionProfile::default(),
    };
    let launch = wizexec::authority::Launch::unflagged_for(&program);
    let elaborated = elaborate::elaborate(&checked, &modules, launch.root()).map_err(
        |refusal| match refusal {
            elaborate::Refusal::Outside(why) => format!("lies outside the oracle: {why}"),
            elaborate::Refusal::Stuck(why) => format!("the oracle cannot elaborate: {why}"),
        },
    )?;
    run(&mut Launched {
        modules: &modules,
        program: &program,
        loaded: wizgen::load(&mono, &record)?,
        launch,
        elaborated,
    });
    Ok(())
}

/// What every party made of one program, in `PARTIES` order, or why it never ran.
#[cfg(not(target_family = "wasm"))]
pub(super) fn parties_outcome(source: &str) -> Result<Vec<Option<Seen>>, String> {
    let source = source.to_string();
    // The oracle's values recurse as deep as the data a program builds.
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let (modules, checked) = front(source)?;
            let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
            let program = vm::compile(&checked, &units).map_err(|error| error.to_string())?;
            let front = Front {
                modules: &modules,
                checked: &checked,
                units: &units,
                program: &program,
            };
            PARTIES.iter().map(|(_, party)| party(&front)).collect()
        })
        .expect("the compiler thread starts")
        .join()
        .expect("the compiler thread finishes")
}

/// `pieces` with a probe after each statement of `main` that prints every binding made so far: the program's
/// state at each region exit, compared across engines as JIT-Picking compares its probes (Bernhard et al., CCS 2022).
pub(super) fn probed(pieces: &[Piece]) -> Vec<Piece> {
    let mut bound: Vec<String> = Vec::new();
    let mut probed = Vec::new();
    for piece in pieces {
        probed.push(piece.clone());
        if piece.item {
            continue;
        }
        bound.extend(piece.binds.iter().map(|(name, _)| name.clone()));
        if !bound.is_empty() {
            let holes: Vec<String> = bound.iter().map(|name| format!("{{{name}}}")).collect();
            probed.push(Piece::statement(format!(
                "    print(\"probe {}\")\n",
                holes.join(" ")
            )));
        }
    }
    probed
}

/// One program's run on both backends, or why it never ran.
pub(super) fn outcome(source: &str) -> Result<Ran, String> {
    let source = source.to_string();
    std::thread::spawn(move || {
        let (modules, checked) = front(source)?;
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
        Ok(walk_and_compile(&checked, &units))
    })
    .join()
    .expect("the compiler thread finishes")
}

/// One program's run on the VM and as its executable's code loaded in process.
#[cfg(not(target_family = "wasm"))]
pub(super) fn native_outcome(source: &str) -> Result<NativeRan, String> {
    let source = source.to_string();
    std::thread::spawn(move || {
        let (modules, checked) = front(source)?;
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
        native_runs(&checked, &units)
    })
    .join()
    .expect("the compiler thread finishes")
}

/// One program, checked once, run on the tree walker, the VM and as its executable's code.
#[cfg(not(target_family = "wasm"))]
pub(super) fn every_outcome(source: &str) -> Result<(Ran, NativeRan), String> {
    let source = source.to_string();
    std::thread::spawn(move || {
        let (modules, checked) = front(source)?;
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
        let ran = walk_and_compile(&checked, &units);
        let native = native_runs(&checked, &units)?;
        Ok((ran, native))
    })
    .join()
    .expect("the compiler thread finishes")
}

/// `outcome` for a program the generator wrote, where anything but a run is a generator bug.
pub(super) fn both(source: &str) -> Ran {
    outcome(source).unwrap_or_else(|why| panic!("the generator wrote a program that {why}"))
}

/// The panic itself, without the place it happened.
pub(super) fn first_line(panic: &str) -> &str {
    panic.lines().next().unwrap_or("")
}

/// A panic payload's message, when it is text.
fn panic_message(payload: &(dyn Any + Send)) -> Option<String> {
    payload
        .downcast_ref::<&str>()
        .map(std::string::ToString::to_string)
        .or_else(|| payload.downcast_ref::<String>().cloned())
}

/// `check` for every seed on every available thread, in seed order; a failure is the one a sequential run reports,
/// and no seed after a known failure starts.
pub(super) fn per_seed<T: Send>(seeds: &[u64], check: impl Fn(u64) -> T + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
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

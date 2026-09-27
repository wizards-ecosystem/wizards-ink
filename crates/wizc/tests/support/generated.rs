pub trait Choices {
    fn below(&mut self, n: usize) -> usize;

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Ty {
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
    fn name(self) -> &'static str {
        match self {
            Ty::Pair => "Pair",
            Ty::PairOpt => "Pair?",
            Ty::Node => "Node",
            Ty::NodeOpt => "Node?",
            Ty::IntOpt => "Int?",
            Ty::Holder => "Holder",
            Ty::BoxInt => "Box<Int>",
            Ty::BoxPair => "Box<Pair>",
            Ty::Duo => "Duo",
            _ => unreachable!("only shapes are written as parameter types"),
        }
    }
}

/// The declarations every program starts with.
pub const PRELUDE: &str = include_str!("../fixtures/embedded/programs/differential/below-01.wzi");

const SHAPES: &str = include_str!("../fixtures/embedded/templates/differential/program-05.wzi");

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
fn bind(scope: &Scope, ty: Ty) -> (String, Scope) {
    let name = format!("q{}", scope.names.len());
    let mut inner = scope.clone();
    inner.names.push((name.clone(), ty));
    (name, inner)
}

fn small(rng: &mut impl Choices) -> &'static str {
    rng.pick(&["0", "1", "2", "3"])
}

/// `then`, after a projection of the local just bound when its type has a
/// scalar field: a binding read back at once is the shape the native tier
/// fuses into one struct projection.
fn read_back(rng: &mut impl Choices, ty: Ty, local: &str, then: String) -> String {
    let field = match ty {
        Ty::Duo => rng.pick(&["first", "second", "second"]),
        Ty::Pair => "weight",
        Ty::BoxInt => "item",
        _ => return then,
    };
    format!("({local}).{field} + {then}")
}

/// A field argument of an `Option` type: sometimes a bare `None`, which only
/// checks where the field gives it its type.
fn optional(rng: &mut impl Choices, ty: Ty, depth: usize, scope: &Scope) -> String {
    if rng.below(3) == 0 {
        "None".to_string()
    } else {
        expr(rng, ty, depth, scope)
    }
}

/// An expression of exactly this type. Type-first, so the program compiles by
/// construction rather than by luck.
fn expr(rng: &mut impl Choices, ty: Ty, depth: usize, scope: &Scope) -> String {
    // A name already in scope, sometimes, when one of the right type exists.
    // Reading a binding is the whole reason to have written it.
    let of_type: Vec<&String> = scope
        .names
        .iter()
        .filter(|(_, held)| *held == ty)
        .map(|(name, _)| name)
        .collect();
    if !of_type.is_empty() && rng.below(3) == 0 {
        return of_type[rng.below(of_type.len())].clone();
    }
    // Leaves only, past the bound: the tree has to end somewhere, and a
    // generator with no floor writes programs nothing can hold.
    let leaf = depth == 0;
    match ty {
        Ty::Int => {
            match form(rng, leaf, 26, &[6, 8, 9, 10, 12, 15, 16, 21, 22, 24], scope) {
                0 => rng
                    .pick(&[
                        "0",
                        "1",
                        "2",
                        "7",
                        "-3",
                        "100",
                        "-9223372036854775808",
                        "9223372036854775807",
                    ])
                    .to_string(),
                1 => format!(
                    "({} + {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                2 => format!(
                    "({} - {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                3 => format!(
                    "({} * {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                // Division and remainder trap on zero, which is where two
                // backends most easily disagree.
                4 => format!(
                    "({} / {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                5 => format!(
                    "({} % {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                6 => format!("{}.len()", expr(rng, Ty::Ints, depth - 1, scope)),
                // A field, and a match over every variant: the two ways an Int
                // comes out of a declared type.
                9 => format!("{}.a", expr(rng, Ty::Rec, depth - 1, scope)),
                // A call to a function written in Wizzy, and one taking a
                // closure, which is the position `check::escape` decides
                // about. `apply` only calls its parameter, so the closure is
                // non-escaping and may capture.
                11 => format!("twice({})", expr(rng, Ty::Int, depth - 1, scope)),
                12 => format!(
                    "apply({}, fn(n) {{ n + {} }})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                // The same call the other way round: `a.f(b)` *is* `f(a, b)`,
                // so both spellings have to reach the same code. Parenthesised,
                // because postfix binds tighter than a prefix `-`: `-1.twice()`
                // is `-(1.twice())`, which puts a negative literal's magnitude
                // out of range.
                13 => format!("({}).twice()", expr(rng, Ty::Int, depth - 1, scope)),
                10 => format!(
                    "match {} {{ E.Zero => {}, E.One(x) => x, E.Two(x, _) => x }}",
                    expr(rng, Ty::Tag, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                7 => format!(
                    "if {} {{ {} }} else {{ {} }}",
                    expr(rng, Ty::Bool, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                8 => format!(
                    "{}({}, {})",
                    rng.pick(&["min", "max"]),
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                // The recursive shapes, read back: recursive helpers, a field,
                // and a match over each shape whose arm reads the payload.
                14 => format!("depth_of({})", expr(rng, Ty::PairOpt, depth - 1, scope)),
                15 => format!("weigh({})", expr(rng, Ty::Pair, depth - 1, scope)),
                16 => format!("size({})", expr(rng, Ty::Node, depth - 1, scope)),
                17 => format!("({}).weight", expr(rng, Ty::Pair, depth - 1, scope)),
                18 => {
                    let subject = expr(rng, Ty::PairOpt, depth - 1, scope);
                    let (q, inner) = bind(scope, Ty::Pair);
                    format!(
                        "match ({subject}) {{ Some({q}) => {}, None => {} }}",
                        expr(rng, Ty::Int, depth - 1, &inner),
                        expr(rng, Ty::Int, depth - 1, scope)
                    )
                }
                19 => {
                    let subject = expr(rng, Ty::Node, depth - 1, scope);
                    let leaf = expr(rng, Ty::Int, depth - 1, scope);
                    let (q, tip) = bind(scope, Ty::Int);
                    let tip = expr(rng, Ty::Int, depth - 1, &tip);
                    let (b, branch) = bind(scope, Ty::Node);
                    format!(
                        "match ({subject}) {{ Leaf => {leaf}, Tip({q}) => {tip}, Branch({b}, _) => {} }}",
                        expr(rng, Ty::Int, depth - 1, &branch)
                    )
                }
                20 => {
                    let subject = expr(rng, Ty::IntOpt, depth - 1, scope);
                    let (q, inner) = bind(scope, Ty::Int);
                    format!(
                        "match ({subject}) {{ Some({q}) => {}, None => {} }}",
                        expr(rng, Ty::Int, depth - 1, &inner),
                        expr(rng, Ty::Int, depth - 1, scope)
                    )
                }
                21 => format!("unbox({})", expr(rng, Ty::BoxInt, depth - 1, scope)),
                22 => format!("({}).item", expr(rng, Ty::BoxInt, depth - 1, scope)),
                // Variants three deep, built and taken apart in one place.
                23 => {
                    let payload = expr(rng, Ty::Int, depth - 1, scope);
                    let (q, inner) = bind(scope, Ty::Int);
                    format!(
                        "match Some(Some(Some({payload}))) {{ Some(Some(Some({q}))) => {}, _ => {} }}",
                        expr(rng, Ty::Int, depth - 1, &inner),
                        expr(rng, Ty::Int, depth - 1, scope)
                    )
                }
                24 => {
                    let subject = expr(rng, Ty::Holder, depth - 1, scope);
                    let (q, inner) = bind(scope, Ty::Int);
                    let deep = expr(rng, Ty::Int, depth - 1, &inner);
                    format!(
                        "match ({subject}) {{ Holder(node: Branch(Tip({q}), _), ..) => {deep}, Holder(count: Some({q}), ..) => {q}, _ => {} }}",
                        expr(rng, Ty::Int, depth - 1, scope)
                    )
                }
                _ => format!(
                    "({}).{}",
                    expr(rng, Ty::Duo, depth - 1, scope),
                    rng.pick(&["first", "second", "second"])
                ),
            }
        }
        Ty::Float => {
            let choice = if leaf { 0 } else { rng.below(5) };
            match choice {
                0 => rng
                    .pick(&["0.0", "1.5", "-2.25", "0.1", "1e10", "-0.0"])
                    .to_string(),
                1 => format!(
                    "({} + {})",
                    expr(rng, Ty::Float, depth - 1, scope),
                    expr(rng, Ty::Float, depth - 1, scope)
                ),
                2 => format!(
                    "({} * {})",
                    expr(rng, Ty::Float, depth - 1, scope),
                    expr(rng, Ty::Float, depth - 1, scope)
                ),
                3 => format!(
                    "({} / {})",
                    expr(rng, Ty::Float, depth - 1, scope),
                    expr(rng, Ty::Float, depth - 1, scope)
                ),
                _ => format!("Float({})", expr(rng, Ty::Int, depth - 1, scope)),
            }
        }
        Ty::Bool => {
            let choice = form(rng, leaf, 15, &[2, 6, 7, 8, 11, 14], scope);
            match choice {
                0 => rng.pick(&["true", "false"]).to_string(),
                1 => format!(
                    "({} {} {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    rng.pick(&["<", "<=", ">", ">=", "==", "!="]),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                2 => format!(
                    "({} {} {})",
                    expr(rng, Ty::Float, depth - 1, scope),
                    rng.pick(&["<", "<=", ">", ">=", "==", "!="]),
                    expr(rng, Ty::Float, depth - 1, scope)
                ),
                3 => format!("!{}", expr(rng, Ty::Bool, depth - 1, scope)),
                4 => format!(
                    "({} && {})",
                    expr(rng, Ty::Bool, depth - 1, scope),
                    expr(rng, Ty::Bool, depth - 1, scope)
                ),
                5 => format!(
                    "({} || {})",
                    expr(rng, Ty::Bool, depth - 1, scope),
                    expr(rng, Ty::Bool, depth - 1, scope)
                ),
                6 => format!(
                    "({} {} {})",
                    expr(rng, Ty::Rec, depth - 1, scope),
                    rng.pick(&["==", "!="]),
                    expr(rng, Ty::Rec, depth - 1, scope)
                ),
                7 => format!(
                    "({} {} {})",
                    expr(rng, Ty::Tag, depth - 1, scope),
                    rng.pick(&["==", "!="]),
                    expr(rng, Ty::Tag, depth - 1, scope)
                ),
                8 => format!(
                    "({} {} {})",
                    expr(rng, Ty::Ints, depth - 1, scope),
                    rng.pick(&["==", "!="]),
                    expr(rng, Ty::Ints, depth - 1, scope)
                ),
                // An `Option` field against `None`, and trees against trees.
                9..=11 => format!(
                    "({} {} None)",
                    expr(
                        rng,
                        [Ty::PairOpt, Ty::IntOpt, Ty::NodeOpt][choice - 9],
                        depth - 1,
                        scope
                    ),
                    rng.pick(&["==", "!="])
                ),
                _ => {
                    let ty = [Ty::Pair, Ty::Node, Ty::Holder][choice - 12];
                    format!(
                        "({} {} {})",
                        expr(rng, ty, depth - 1, scope),
                        rng.pick(&["==", "!="]),
                        expr(rng, ty, depth - 1, scope)
                    )
                }
            }
        }
        Ty::Str => {
            let choice = if leaf { 0 } else { rng.below(8) };
            match choice {
                0 => format!("\"{}\"", rng.pick(&["a", "", "x y", "\\n", "{{"])),
                1 => format!("\"<{{{}}}>\"", expr(rng, Ty::Int, depth - 1, scope)),
                2 => format!("\"<{{{}}}>\"", expr(rng, Ty::Float, depth - 1, scope)),
                // A hole holding something that takes its own lines everywhere
                // else. A string cannot hold a newline, so these are where the
                // formatter has to find another way to say it, and where it
                // once said something that did not parse.
                3 => format!(
                    "\"<{{match {} {{ 0 => {}, _ => {} }}}}>\"",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                4 => format!("label({})", expr(rng, Ty::Rec, depth - 1, scope)),
                // Rendering a declared value is what `render_debug` is for, and
                // the two backends share it, so what this catches is a
                // disagreement about the value that reaches it.
                5 => format!(
                    "\"<{{{}}}|{{{}}}>\"",
                    expr(rng, Ty::Rec, depth - 1, scope),
                    expr(rng, Ty::Tag, depth - 1, scope)
                ),
                6 => format!(
                    "\"<{{if {} {{ {} }} else {{ {} }}}}>\"",
                    expr(rng, Ty::Bool, depth - 1, scope),
                    expr(rng, Ty::Str, depth - 1, scope),
                    expr(rng, Ty::Str, depth - 1, scope)
                ),
                _ => {
                    let shape = SHAPE[rng.below(SHAPE.len())];
                    format!("\"<{{{}}}>\"", expr(rng, shape, depth - 1, scope))
                }
            }
        }
        Ty::Rec => {
            if leaf {
                return "P(a: 1, b: \"p\")".to_string();
            }
            format!(
                "P(a: {}, b: {})",
                expr(rng, Ty::Int, depth - 1, scope),
                expr(rng, Ty::Str, depth - 1, scope)
            )
        }
        Ty::Tag => {
            let choice = if leaf { 0 } else { rng.below(3) };
            match choice {
                0 => "E.Zero".to_string(),
                1 => format!("E.One({})", expr(rng, Ty::Int, depth - 1, scope)),
                _ => format!(
                    "E.Two({}, {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Str, depth - 1, scope)
                ),
            }
        }
        Ty::Ints => {
            let choice = if leaf { 0 } else { rng.below(3) };
            match choice {
                0 => "[1, 2, 3]".to_string(),
                1 => format!(
                    "[{}, {}]",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                _ => format!(
                    "{}.map(fn(v) {{ v }})",
                    expr(rng, Ty::Ints, depth - 1, scope)
                ),
            }
        }
        // A bare `None` has no type of its own, so a leaf `Option` is a
        // projection or a call that answers one, never `None` alone.
        Ty::Pair => match form(rng, leaf, 6, &[4, 5], scope) {
            0 => format!("tree({})", small(rng)),
            1 => format!("tree({})", expr(rng, Ty::Int, depth - 1, scope)),
            2 => format!(
                "Pair(left: {}, right: {}, weight: {})",
                optional(rng, Ty::PairOpt, depth - 1, scope),
                optional(rng, Ty::PairOpt, depth - 1, scope),
                expr(rng, Ty::Int, depth - 1, scope)
            ),
            3 => {
                let subject = expr(rng, Ty::PairOpt, depth - 1, scope);
                let (q, inner) = bind(scope, Ty::Pair);
                format!(
                    "match ({subject}) {{ Some({q}) => {}, None => tree({}) }}",
                    expr(rng, Ty::Pair, depth - 1, &inner),
                    small(rng)
                )
            }
            4 => format!("unbox({})", expr(rng, Ty::BoxPair, depth - 1, scope)),
            _ => format!("({}).item", expr(rng, Ty::BoxPair, depth - 1, scope)),
        },
        Ty::PairOpt => match form(rng, leaf, 6, &[], scope) {
            0 => rng
                .pick(&[
                    "tree(0).left",
                    "tree(1).right",
                    "tree(2).right",
                    "boxed(tree(0))",
                ])
                .to_string(),
            1 => format!("({}).left", expr(rng, Ty::Pair, depth - 1, scope)),
            2 => format!("({}).right", expr(rng, Ty::Pair, depth - 1, scope)),
            3 => format!("Some({})", expr(rng, Ty::Pair, depth - 1, scope)),
            4 => format!("boxed({})", expr(rng, Ty::Pair, depth - 1, scope)),
            _ => {
                let subject = expr(rng, Ty::PairOpt, depth - 1, scope);
                let (q, inner) = bind(scope, Ty::Pair);
                format!(
                    "match ({subject}) {{ Some({q}) => {}, None => None }}",
                    expr(rng, Ty::PairOpt, depth - 1, &inner)
                )
            }
        },
        Ty::Node => match form(rng, leaf, 6, &[3], scope) {
            0 => match rng.below(3) {
                0 => "Node.Leaf".to_string(),
                1 => format!("Node.Tip({})", small(rng)),
                _ => format!("node({})", small(rng)),
            },
            1 => format!("Node.Tip({})", expr(rng, Ty::Int, depth - 1, scope)),
            2 => format!(
                "Node.Branch({}, {})",
                expr(rng, Ty::Node, depth - 1, scope),
                expr(rng, Ty::Node, depth - 1, scope)
            ),
            3 => format!("({}).node", expr(rng, Ty::Holder, depth - 1, scope)),
            4 => format!("node({})", expr(rng, Ty::Int, depth - 1, scope)),
            _ => {
                let subject = expr(rng, Ty::Node, depth - 1, scope);
                let (b, branch) = bind(scope, Ty::Node);
                let branch = expr(rng, Ty::Node, depth - 1, &branch);
                let (q, tip) = bind(scope, Ty::Int);
                format!(
                    "match ({subject}) {{ Branch({b}, _) => {branch}, Tip({q}) => Node.Tip({}), Leaf => {} }}",
                    expr(rng, Ty::Int, depth - 1, &tip),
                    expr(rng, Ty::Node, depth - 1, scope)
                )
            }
        },
        Ty::NodeOpt => match form(rng, leaf, 3, &[], scope) {
            0 => rng.pick(&["hold(0).spare", "hold(2).spare"]).to_string(),
            1 => format!("Some({})", expr(rng, Ty::Node, depth - 1, scope)),
            _ => format!("({}).spare", expr(rng, Ty::Holder, depth - 1, scope)),
        },
        Ty::IntOpt => match form(rng, leaf, 4, &[3], scope) {
            0 => format!("number({})", small(rng)),
            1 => format!("Some({})", expr(rng, Ty::Int, depth - 1, scope)),
            2 => format!("number({})", expr(rng, Ty::Int, depth - 1, scope)),
            _ => format!("({}).count", expr(rng, Ty::Holder, depth - 1, scope)),
        },
        Ty::Holder => match form(rng, leaf, 3, &[], scope) {
            0 => format!("hold({})", small(rng)),
            1 => format!(
                "Holder(node: {}, spare: {}, count: {})",
                expr(rng, Ty::Node, depth - 1, scope),
                optional(rng, Ty::NodeOpt, depth - 1, scope),
                optional(rng, Ty::IntOpt, depth - 1, scope)
            ),
            _ => format!("hold({})", expr(rng, Ty::Int, depth - 1, scope)),
        },
        Ty::BoxInt => match form(rng, leaf, 3, &[], scope) {
            0 => format!("Box(item: {})", small(rng)),
            1 => format!("Box(item: {})", expr(rng, Ty::Int, depth - 1, scope)),
            _ => format!("rebox({})", expr(rng, Ty::BoxInt, depth - 1, scope)),
        },
        Ty::Duo => {
            if leaf {
                format!("Duo(first: {}, second: {})", small(rng), small(rng))
            } else {
                format!(
                    "Duo(first: {}, second: {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                )
            }
        }
        Ty::BoxPair => match form(rng, leaf, 3, &[], scope) {
            0 => format!("Box(item: tree({}))", small(rng)),
            1 => format!("Box(item: {})", expr(rng, Ty::Pair, depth - 1, scope)),
            _ => format!("rebox({})", expr(rng, Ty::BoxPair, depth - 1, scope)),
        },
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
#[derive(Clone)]
pub enum Piece {
    Item(String),
    Statement(String),
}

/// A program from pieces: the declarations every one of them shares, the
/// generated functions, and a `main` holding the statements.
pub fn assemble(pieces: &[Piece]) -> String {
    let mut out = String::from(PRELUDE);
    out.push('\n');
    out.push_str(SHAPES);
    for piece in pieces {
        if let Piece::Item(item) = piece {
            out.push('\n');
            out.push_str(item);
        }
    }
    out.push('\n');
    out.push_str(include_str!(
        "../fixtures/embedded/templates/differential/assemble-01.wzi"
    ));
    for piece in pieces {
        if let Piece::Statement(statement) = piece {
            out.push_str(statement);
        }
    }
    out.push_str("}\n");
    out
}

/// The pieces of one program, in order.
///
/// A list rather than a string because that is what the shrinker takes apart:
/// a failure that arrives as a whole program is a puzzle, and the same failure
/// with everything irrelevant deleted is a bug report.
pub fn program(rng: &mut impl Choices) -> Vec<Piece> {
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
                out.push(Piece::Statement(format!(
                    include_str!("../fixtures/embedded/templates/differential/program-01.wzi"),
                    expr(rng, ty, 2, &scope),
                    name = name
                )));
                scope.names.push((name, ty));
            }
            // A counted loop accumulating into a `var`, which is the shape
            // both backends compile most differently.
            2 => {
                let name = format!("v{}", scope.names.len());
                let bound = rng.below(4);
                out.push(Piece::Statement(format!(
                    include_str!("../fixtures/embedded/templates/differential/program-02.wzi"),
                    expr(rng, Ty::Int, 1, &scope),
                    name = name,
                    bound = bound
                )));
                scope.names.push((name, Ty::Int));
            }
            // An `inout` call: `f(&x)` moves `x` out of its place, runs, and
            // writes the result back, so nothing else in the call may touch it.
            // The place is a name nothing has bound yet, and the argument is
            // generated before it enters scope, so the exclusivity rule holds
            // by construction rather than by filtering afterwards.
            5 => {
                let name = format!("v{}", scope.names.len());
                out.push(Piece::Statement(format!(
                    include_str!("../fixtures/embedded/templates/differential/program-03.wzi"),
                    expr(rng, Ty::Int, 1, &scope),
                    expr(rng, Ty::Int, 1, &scope),
                    name = name
                )));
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
                out.push(Piece::Statement(format!(
                    include_str!("../fixtures/embedded/templates/differential/program-04.wzi"),
                    expr(rng, Ty::Rec, 2, &scope),
                    expr(rng, Ty::Int, 1, &scope),
                    original = original,
                    copy = copy
                )));
                scope.names.push((original, Ty::Rec));
                scope.names.push((copy, Ty::Rec));
            }
            // An `if` statement, so a branch that is not taken is compiled
            // and not run.
            3 => {
                out.push(Piece::Statement(format!(
                    "    if {} {{\n        print({})\n    }} else {{\n        print({})\n    }}\n",
                    expr(rng, Ty::Bool, 2, &scope),
                    expr(rng, Ty::Str, 2, &scope),
                    expr(rng, Ty::Str, 2, &scope)
                )));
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
                out.push(Piece::Statement(format!(
                    include_str!("../fixtures/embedded/templates/differential/program-06.wzi"),
                    built,
                    read,
                    name = name,
                    index = index,
                    local = local,
                    bound = rng.below(4)
                )));
                scope.names.push((name, Ty::Int));
            }
            // Functions beside `main`, half of them kept to what native code
            // calls directly, and a call from `main`.
            9 | 10 => {
                let name = format!("f{functions}");
                functions += 1;
                let direct = rng.below(2) == 0;
                let shapes = if direct { DIRECT_SHAPE } else { SHAPE };
                let item = if rng.below(2) == 0 {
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
                    let item = format!(
                        include_str!("../fixtures/embedded/templates/differential/program-07.wzi"),
                        built,
                        start,
                        expr(rng, Ty::Int, 2, &body),
                        name = name,
                        param = "p",
                        local = "l",
                        total = "t",
                        index = "i",
                        bound = rng.below(4)
                    );
                    (item, argument)
                } else {
                    let ty = shapes[rng.below(shapes.len())];
                    let body = Scope {
                        names: vec![("p".to_string(), ty)],
                        direct,
                    };
                    let argument = expr(rng, ty, 2, &scope);
                    let item = format!(
                        include_str!("../fixtures/embedded/templates/differential/program-08.wzi"),
                        expr(rng, Ty::Int, 3, &body),
                        name = name,
                        param = "p",
                        ty = ty.name()
                    );
                    (item, argument)
                };
                out.push(Piece::Item(item.0));
                out.push(Piece::Statement(format!(
                    "    print(\"{{{name}({})}}\")\n",
                    item.1
                )));
            }
            _ => {
                let ty = ANY[rng.below(ANY.len())];
                out.push(Piece::Statement(format!(
                    "    print(\"{{{}}}\")\n",
                    expr(rng, ty, 3, &scope)
                )));
            }
        }
    }
    // Always print something, so a program that only binds still says so.
    let ty = ANY[rng.below(ANY.len())];
    out.push(Piece::Statement(format!(
        "    print(\"{{{}}}\")\n",
        expr(rng, ty, 3, &scope)
    )));
    out
}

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

const ANY: &[Ty] = &[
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

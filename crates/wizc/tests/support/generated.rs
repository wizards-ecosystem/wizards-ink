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
}

/// The declarations every program starts with.
pub const PRELUDE: &str = include_str!("../fixtures/embedded/programs/differential/below-01.wzi");

/// An expression of exactly this type. Type-first, so the program compiles by
/// construction rather than by luck.
fn expr(rng: &mut impl Choices, ty: Ty, depth: usize, scope: &Scope) -> String {
    // A name already in scope, sometimes, when one of the right type exists.
    // Reading a binding is the whole reason to have written it.
    let of_type: Vec<&String> = scope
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
            let choice = if leaf { 0 } else { rng.below(14) };
            match choice {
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
                _ => format!(
                    "{}({}, {})",
                    rng.pick(&["min", "max"]),
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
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
            let choice = if leaf { 0 } else { rng.below(9) };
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
                _ => format!(
                    "({} {} {})",
                    expr(rng, Ty::Ints, depth - 1, scope),
                    rng.pick(&["==", "!="]),
                    expr(rng, Ty::Ints, depth - 1, scope)
                ),
            }
        }
        Ty::Str => {
            let choice = if leaf { 0 } else { rng.below(7) };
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
                _ => format!(
                    "\"<{{if {} {{ {} }} else {{ {} }}}}>\"",
                    expr(rng, Ty::Bool, depth - 1, scope),
                    expr(rng, Ty::Str, depth - 1, scope),
                    expr(rng, Ty::Str, depth - 1, scope)
                ),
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
    }
}

/// Names in scope, and what each holds. A generator that writes a name it did
/// not bind writes a program that does not check, and this one is not allowed
/// to do that.
type Scope = Vec<(String, Ty)>;

/// One statement per `push`, which is how the generator already writes them:
/// a `for` or an `if` arrives as one multi-line piece, and that piece is the
/// unit the shrinker may keep or drop.
struct Statements(Vec<String>);

impl Statements {
    fn push(&mut self, statement: &str) {
        self.0.push(statement.to_string());
    }
}

/// A program from statements: the declarations every one of them shares, and a
/// `main` holding these.
pub fn assemble(statements: &[String]) -> String {
    let mut out = String::from(PRELUDE);
    out.push_str(include_str!(
        "../fixtures/embedded/templates/differential/assemble-01.wzi"
    ));
    for statement in statements {
        out.push_str(statement);
    }
    out.push_str("}\n");
    out
}

/// The body of `main`, one statement per element.
///
/// A list rather than a string because that is what the shrinker takes apart:
/// a failure that arrives as a whole program is a puzzle, and the same failure
/// with everything irrelevant deleted is a bug report.
pub fn program(rng: &mut impl Choices) -> Vec<String> {
    let mut out = Statements(Vec::new());
    let mut scope: Scope = Vec::new();
    for _ in 0..(2 + rng.below(5)) {
        match rng.below(8) {
            // A binding, which later statements may read.
            0 | 1 => {
                let ty = ANY[rng.below(ANY.len())];
                let name = format!("v{}", scope.len());
                out.push(&format!(
                    include_str!("../fixtures/embedded/templates/differential/program-01.wzi"),
                    expr(rng, ty, 2, &scope),
                    name = name
                ));
                scope.push((name, ty));
            }
            // A counted loop accumulating into a `var`, which is the shape
            // both backends compile most differently.
            2 => {
                let name = format!("v{}", scope.len());
                let bound = rng.below(4);
                out.push(&format!(
                    include_str!("../fixtures/embedded/templates/differential/program-02.wzi"),
                    expr(rng, Ty::Int, 1, &scope),
                    name = name,
                    bound = bound
                ));
                scope.push((name, Ty::Int));
            }
            // An `inout` call: `f(&x)` moves `x` out of its place, runs, and
            // writes the result back, so nothing else in the call may touch it.
            // The place is a name nothing has bound yet, and the argument is
            // generated before it enters scope, so the exclusivity rule holds
            // by construction rather than by filtering afterwards.
            5 => {
                let name = format!("v{}", scope.len());
                out.push(&format!(
                    include_str!("../fixtures/embedded/templates/differential/program-03.wzi"),
                    expr(rng, Ty::Int, 1, &scope),
                    expr(rng, Ty::Int, 1, &scope),
                    name = name
                ));
                scope.push((name, Ty::Int));
            }
            // A copy, mutated, with both printed. Value semantics is the
            // language's central promise (a mutation is never visible through
            // another variable) and it is where an ownership-threading VM and
            // a tree-walker most easily part company: one may reuse a buffer in
            // place where the other copies.
            4 => {
                let original = format!("v{}", scope.len());
                let copy = format!("v{}", scope.len() + 1);
                out.push(&format!(
                    include_str!("../fixtures/embedded/templates/differential/program-04.wzi"),
                    expr(rng, Ty::Rec, 2, &scope),
                    expr(rng, Ty::Int, 1, &scope),
                    original = original,
                    copy = copy
                ));
                scope.push((original, Ty::Rec));
                scope.push((copy, Ty::Rec));
            }
            // An `if` statement, so a branch that is not taken is compiled
            // and not run.
            3 => {
                out.push(&format!(
                    "    if {} {{\n        print({})\n    }} else {{\n        print({})\n    }}\n",
                    expr(rng, Ty::Bool, 2, &scope),
                    expr(rng, Ty::Str, 2, &scope),
                    expr(rng, Ty::Str, 2, &scope)
                ));
            }
            _ => {
                let ty = ANY[rng.below(ANY.len())];
                out.push(&format!(
                    "    print(\"{{{}}}\")\n",
                    expr(rng, ty, 3, &scope)
                ));
            }
        }
    }
    // Always print something, so a program that only binds still says so.
    let ty = ANY[rng.below(ANY.len())];
    out.push(&format!(
        "    print(\"{{{}}}\")\n",
        expr(rng, ty, 3, &scope)
    ));
    out.0
}

const ANY: &[Ty] = &[
    Ty::Int,
    Ty::Float,
    Ty::Bool,
    Ty::Str,
    Ty::Ints,
    Ty::Rec,
    Ty::Tag,
];

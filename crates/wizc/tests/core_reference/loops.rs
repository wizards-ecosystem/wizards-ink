//! The bounded loop forms of `[R-CONTROL]`: a `for` over an integer range,
//! whose start and end are evaluated once, before the first pass, and a
//! pretest `while`. A pass ends its bindings; `continue` starts the next pass
//! and `break` ends the loop.

use super::calls::{Expr, Stmt};

#[derive(Clone, Debug)]
pub(crate) enum Loop {
    /// `for index in start..end { body }`.
    For {
        index: String,
        start: Expr,
        end: Expr,
        body: Vec<Stmt>,
    },
    /// `while test { body }`.
    While { test: Expr, body: Vec<Stmt> },
}

/// A loop between passes, on the machine's work stack: what runs when a pass
/// ends or continues. `locals` is how many locals the frame held when the loop
/// began, which ending a pass restores; `first` holds until a pass has run.
#[derive(Clone, Debug)]
pub(crate) enum Pass {
    /// The next value of a `for` range, before its end.
    Next {
        index: String,
        next: i64,
        end: i64,
        body: Vec<Stmt>,
        locals: usize,
        first: bool,
    },
    /// A `while` loop's test, evaluated before every pass.
    Test {
        test: Expr,
        body: Vec<Stmt>,
        locals: usize,
        first: bool,
    },
    /// A `while` loop whose test has a value: run a pass or end.
    Decide {
        test: Expr,
        body: Vec<Stmt>,
        locals: usize,
        first: bool,
    },
}

impl Pass {
    pub(crate) fn locals(&self) -> usize {
        match self {
            Self::Next { locals, .. } | Self::Test { locals, .. } | Self::Decide { locals, .. } => {
                *locals
            }
        }
    }
}

/// What a loop statement does first.
pub(crate) enum Begin {
    /// Evaluate `start`, then `end`, then begin with `start`.
    Range {
        start: Expr,
        end: Expr,
        index: String,
        body: Vec<Stmt>,
    },
    Pass(Pass),
}

/// What one loop transition does next.
pub(crate) enum Step {
    /// Evaluate the test, then decide.
    Test(Expr, Pass),
    /// Bind the index to this value, if there is one, run the body, then
    /// `again`.
    Run {
        bind: Option<(String, i64)>,
        body: Vec<Stmt>,
        locals: usize,
        again: Pass,
    },
    /// The loop has ended; `empty` when no pass ran.
    Done { empty: bool },
}

pub(crate) fn begin(form: &Loop, locals: usize) -> Begin {
    match form {
        Loop::For {
            index,
            start,
            end,
            body,
        } => Begin::Range {
            start: start.clone(),
            end: end.clone(),
            index: index.clone(),
            body: body.clone(),
        },
        Loop::While { test, body } => Begin::Pass(Pass::Test {
            test: test.clone(),
            body: body.clone(),
            locals,
            first: true,
        }),
    }
}

/// The range of a `for` whose start and end are values.
pub(crate) fn range(index: String, start: i64, end: i64, body: Vec<Stmt>, locals: usize) -> Pass {
    Pass::Next {
        index,
        next: start,
        end,
        body,
        locals,
        first: true,
    }
}

/// One transition of a loop between passes. `decided` is the value of a
/// `while` test, present exactly when `pass` is `Decide`.
pub(crate) fn step(pass: Pass, decided: Option<bool>) -> Step {
    match pass {
        Pass::Next {
            index,
            next,
            end,
            body,
            locals,
            first,
        } => {
            if next >= end {
                return Step::Done { empty: first };
            }
            Step::Run {
                bind: Some((index.clone(), next)),
                body: body.clone(),
                locals,
                again: Pass::Next {
                    index,
                    next: next + 1,
                    end,
                    body,
                    locals,
                    first: false,
                },
            }
        }
        Pass::Test {
            test,
            body,
            locals,
            first,
        } => Step::Test(
            test.clone(),
            Pass::Decide {
                test,
                body,
                locals,
                first,
            },
        ),
        Pass::Decide {
            test,
            body,
            locals,
            first,
        } => {
            if !decided.expect("a decided test") {
                return Step::Done { empty: first };
            }
            Step::Run {
                bind: None,
                body: body.clone(),
                locals,
                again: Pass::Test {
                    test,
                    body,
                    locals,
                    first: false,
                },
            }
        }
    }
}

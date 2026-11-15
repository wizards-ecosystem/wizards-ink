//! The five rewrites, each meaning-preserving by construction on the pieces of
//! a generated program, and each refusing a target whose conditions fail.

use std::collections::BTreeSet;

use crate::generated::{Choices, Code, Part, Piece, Ty, assemble, fill, leaf, print_any};

#[derive(Clone, Debug)]
pub(crate) enum Target {
    Rename {
        from: String,
        to: String,
    },
    Reorder {
        first: usize,
        second: usize,
    },
    Inline {
        name: String,
    },
    Extract {
        run: Vec<usize>,
    },
    /// `reads` are the bindings of `main` the branch's body reads.
    DeadBranch {
        at: usize,
        body: Code,
        reads: Vec<String>,
    },
}

impl Target {
    pub(crate) fn apply(&self, pieces: &[Piece]) -> Option<Vec<Piece>> {
        match self {
            Self::Rename { from, to } => rename(pieces, from, to),
            Self::Reorder { first, second } => reorder(pieces, *first, *second),
            Self::Inline { name } => inline(pieces, name),
            Self::Extract { run } => extract(pieces, run),
            Self::DeadBranch { at, body, reads } => dead_branch(pieces, *at, body, reads),
        }
    }

    /// The same rewrite of the pieces a shrinker kept, which were at `kept` in the program it was chosen for.
    pub(super) fn after_shrinking(&self, kept: &[usize]) -> Option<Self> {
        let position = |at: usize| kept.iter().position(|&original| original == at);
        Some(match self {
            Self::Rename { .. } | Self::Inline { .. } => self.clone(),
            Self::Reorder { first, second } => Self::Reorder {
                first: position(*first)?,
                second: position(*second)?,
            },
            Self::Extract { run } => {
                let run: Vec<usize> = run.iter().filter_map(|&at| position(at)).collect();
                if run.is_empty() {
                    return None;
                }
                Self::Extract { run }
            }
            Self::DeadBranch { at, body, reads } => Self::DeadBranch {
                at: kept.iter().filter(|&&original| original < *at).count(),
                body: body.clone(),
                reads: reads.clone(),
            },
        })
    }
}

/// A name the program does not contain anywhere and `taken` does not hold, so it can neither capture a read nor be captured.
fn fresh(pieces: &[Piece], stem: &str, taken: &[String]) -> String {
    let program = assemble(pieces);
    #[expect(
        clippy::maybe_infinite_iter,
        reason = "a finite program leaves some number free"
    )]
    (0..)
        .map(|number| format!("{stem}{number}"))
        .find(|name| !program.contains(name.as_str()) && !taken.contains(name))
        .expect("a name the program does not contain")
}

fn statements(pieces: &[Piece]) -> Vec<usize> {
    (0..pieces.len()).filter(|&at| !pieces[at].item).collect()
}

fn bound_before(pieces: &[Piece], at: usize) -> Vec<(String, Ty)> {
    pieces[..at]
        .iter()
        .filter(|piece| !piece.item)
        .flat_map(|piece| piece.binds.iter().cloned())
        .collect()
}

pub(super) fn choose_rename(pieces: &[Piece], rng: &mut impl Choices) -> Option<Target> {
    let mut names: Vec<&str> = Vec::new();
    for name in pieces.iter().flat_map(|piece| piece.code.names()) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return None;
    }
    let from = names[rng.below(names.len())].to_string();
    Some(Target::Rename {
        from,
        to: fresh(pieces, "renamed", &[]),
    })
}

/// `to` is a name the program does not contain, so each binding keeps exactly its own reads.
pub(super) fn rename(pieces: &[Piece], from: &str, to: &str) -> Option<Vec<Piece>> {
    let named = pieces
        .iter()
        .any(|piece| piece.code.names().any(|name| name == from));
    if !named || assemble(pieces).contains(to) {
        return None;
    }
    Some(
        pieces
            .iter()
            .map(|piece| {
                let mut piece = piece.clone();
                rename_in(&mut piece.code, from, to);
                if let Some(value) = &mut piece.value {
                    rename_in(value, from, to);
                }
                for (name, _) in &mut piece.binds {
                    if name == from {
                        *name = to.to_string();
                    }
                }
                piece
            })
            .collect(),
    )
}

fn rename_in(code: &mut Code, from: &str, to: &str) {
    for part in &mut code.parts {
        if let Part::Local(name, _) | Part::Function(name) = part
            && name == from
        {
            *name = to.to_string();
        }
    }
}

fn effectful(piece: &Piece) -> bool {
    piece.prints || piece.code.traps
}

fn reads_any(piece: &Piece, binds: &[(String, Ty)]) -> bool {
    piece
        .code
        .names()
        .any(|read| binds.iter().any(|(name, _)| name == read))
}

/// Two functions always; two statements when the second reads nothing the first declares and at most one prints or may trap, since no statement writes another's binding.
fn independent(first: &Piece, second: &Piece) -> bool {
    match (first.item, second.item) {
        (true, true) => true,
        (false, false) => {
            !(reads_any(second, &first.binds) || effectful(first) && effectful(second))
        }
        _ => false,
    }
}

fn next_of_kind(pieces: &[Piece], at: usize) -> Option<usize> {
    (at + 1..pieces.len()).find(|&next| pieces[next].item == pieces[at].item)
}

pub(super) fn choose_reorder(pieces: &[Piece], rng: &mut impl Choices) -> Option<Target> {
    let pairs: Vec<(usize, usize)> = (0..pieces.len())
        .filter_map(|first| Some((first, next_of_kind(pieces, first)?)))
        .filter(|&(first, second)| independent(&pieces[first], &pieces[second]))
        .collect();
    if pairs.is_empty() {
        return None;
    }
    let (first, second) = pairs[rng.below(pairs.len())];
    Some(Target::Reorder { first, second })
}

pub(super) fn reorder(pieces: &[Piece], first: usize, second: usize) -> Option<Vec<Piece>> {
    if first >= pieces.len()
        || next_of_kind(pieces, first) != Some(second)
        || !independent(&pieces[first], &pieces[second])
    {
        return None;
    }
    let mut rewritten = pieces.to_vec();
    rewritten.swap(first, second);
    Some(rewritten)
}

fn reads(pieces: &[Piece], name: &str, at: usize) -> usize {
    pieces
        .iter()
        .enumerate()
        .filter(|(other, _)| *other != at)
        .map(|(_, piece)| piece.code.names().filter(|read| *read == name).count())
        .sum()
}

/// Sound because the value cannot trap, print or suspend, one read exists, and no statement writes a binding another declares or shares a name with one of `main`.
fn inlinable(pieces: &[Piece], at: usize) -> Option<&str> {
    let piece = &pieces[at];
    let value = piece.value.as_ref()?;
    let [(name, _)] = piece.binds.as_slice() else {
        return None;
    };
    (!value.traps && reads(pieces, name, at) == 1).then_some(name.as_str())
}

pub(super) fn choose_inline(pieces: &[Piece], rng: &mut impl Choices) -> Option<Target> {
    let names: Vec<&str> = (0..pieces.len())
        .filter_map(|at| inlinable(pieces, at))
        .collect();
    if names.is_empty() {
        return None;
    }
    Some(Target::Inline {
        name: names[rng.below(names.len())].to_string(),
    })
}

pub(super) fn inline(pieces: &[Piece], name: &str) -> Option<Vec<Piece>> {
    let at = (0..pieces.len()).find(|&at| inlinable(pieces, at) == Some(name))?;
    let value = pieces[at].value.clone()?;
    let mut rewritten = pieces.to_vec();
    rewritten.remove(at);
    for piece in &mut rewritten {
        piece.code = substitute(&piece.code, name, &value);
        if let Some(own) = &piece.value {
            piece.value = Some(substitute(own, name, &value));
        }
    }
    Some(rewritten)
}

/// In parentheses, which is an expression wherever a name is one.
fn substitute(code: &Code, name: &str, value: &Code) -> Code {
    let mut substituted = Code {
        parts: Vec::new(),
        traps: code.traps,
    };
    for part in &code.parts {
        match part {
            Part::Local(read, _) if read == name => {
                substituted.push(Code::text("("));
                substituted.push(value.clone());
                substituted.push(Code::text(")"));
            }
            part => substituted.push(Code {
                parts: vec![part.clone()],
                traps: false,
            }),
        }
    }
    substituted
}

pub(super) fn choose_extract(pieces: &[Piece], rng: &mut impl Choices) -> Option<Target> {
    let statements = statements(pieces);
    if statements.is_empty() {
        return None;
    }
    let start = rng.below(statements.len());
    let length = 1 + rng.below((statements.len() - start).min(3));
    Some(Target::Extract {
        run: statements[start..start + length].to_vec(),
    })
}

fn list(codes: Vec<Code>) -> Code {
    let mut joined = Code::default();
    for (index, code) in codes.into_iter().enumerate() {
        if index > 0 {
            joined.push(Code::text(", "));
        }
        joined.push(code);
    }
    joined
}

/// Read bindings become by-value parameters; a declared binding a later statement reads writes back through `inout` into a `var` the caller declares first; `uses io` exactly when the run prints.
pub(super) fn extract(pieces: &[Piece], run: &[usize]) -> Option<Vec<Piece>> {
    let statements = statements(pieces);
    let start = statements.iter().position(|at| Some(at) == run.first())?;
    if statements.get(start..start + run.len())? != run {
        return None;
    }
    let (first, last) = (run[0], run[run.len() - 1]);
    let moved: Vec<&Piece> = run.iter().map(|&at| &pieces[at]).collect();
    let read: BTreeSet<&str> = moved.iter().flat_map(|piece| piece.code.names()).collect();
    let parameters: Vec<(String, Ty)> = bound_before(pieces, first)
        .into_iter()
        .filter(|(name, _)| read.contains(name.as_str()))
        .collect();
    let later: BTreeSet<&str> = pieces[last + 1..]
        .iter()
        .filter(|piece| !piece.item)
        .flat_map(|piece| piece.code.names())
        .collect();
    let returned: Vec<(String, Ty)> = moved
        .iter()
        .flat_map(|piece| piece.binds.iter().cloned())
        .filter(|(name, _)| later.contains(name.as_str()))
        .collect();
    let function = fresh(pieces, "extracted", &[]);
    let mut taken = vec![function.clone()];
    let mut outs = Vec::new();
    for _ in &returned {
        let out_name = fresh(pieces, "out", &taken);
        taken.push(out_name.clone());
        outs.push(out_name);
    }
    let prints = moved.iter().any(|piece| piece.prints);

    let mut declared = Vec::new();
    for (name, ty) in &parameters {
        declared.push(fill(
            "{}: {}",
            vec![Code::local(name, *ty), Code::text(ty.name())],
        ));
    }
    for (out_name, (_, ty)) in outs.iter().zip(&returned) {
        declared.push(fill(
            "{}: inout {}",
            vec![Code::local(out_name, *ty), Code::text(ty.name())],
        ));
    }
    let mut body = fill("fn {}({})", vec![Code::function(&function), list(declared)]);
    body.push(Code::text(if prints { " uses io {\n" } else { " {\n" }));
    for piece in &moved {
        body.push(piece.code.clone());
    }
    for (out_name, (name, ty)) in outs.iter().zip(&returned) {
        body.push(fill(
            "    {} = {}\n",
            vec![Code::local(out_name, *ty), Code::local(name, *ty)],
        ));
    }
    body.push(Code::text("}\n"));

    let mut call = Code::default();
    for (name, ty) in &returned {
        call.push(fill(
            "    var {} = {}",
            vec![Code::local(name, *ty), leaf(*ty)],
        ));
        call.push(Code::text("\n"));
    }
    let mut arguments: Vec<Code> = parameters
        .iter()
        .map(|(name, ty)| Code::local(name, *ty))
        .collect();
    arguments.extend(
        returned
            .iter()
            .map(|(name, ty)| fill("&{}", vec![Code::local(name, *ty)])),
    );
    call.push(fill(
        "    {}({})\n",
        vec![Code::function(&function), list(arguments)],
    ));
    call.traps |= body.traps;

    let mut rewritten: Vec<Piece> = pieces[..first].to_vec();
    rewritten.push(Piece {
        item: true,
        code: body,
        binds: Vec::new(),
        prints,
        value: None,
    });
    rewritten.push(Piece {
        item: false,
        code: call,
        binds: returned,
        prints,
        value: None,
    });
    rewritten.extend(
        pieces
            .iter()
            .enumerate()
            .skip(first)
            .filter(|(at, _)| !run.contains(at))
            .map(|(_, piece)| piece.clone()),
    );
    Some(rewritten)
}

#[expect(clippy::unnecessary_wraps, reason = "every chooser takes this shape")]
pub(super) fn choose_dead_branch(pieces: &[Piece], rng: &mut impl Choices) -> Option<Target> {
    let statements = statements(pieces);
    let at = statements
        .get(rng.below(statements.len() + 1))
        .copied()
        .unwrap_or(pieces.len());
    let names = bound_before(pieces, at);
    let body = print_any(rng, &names);
    let reads = names
        .iter()
        .filter(|(name, _)| body.names().any(|read| read == name))
        .map(|(name, _)| name.clone())
        .collect();
    Some(Target::DeadBranch { at, body, reads })
}

/// A branch no run takes, whose body checks because every binding of `main` it reads is declared before it.
pub(super) fn dead_branch(
    pieces: &[Piece],
    at: usize,
    body: &Code,
    reads: &[String],
) -> Option<Vec<Piece>> {
    if at > pieces.len() {
        return None;
    }
    let names = bound_before(pieces, at);
    if !reads
        .iter()
        .all(|read| names.iter().any(|(name, _)| name == read))
    {
        return None;
    }
    let mut code = Code::text("    if false {\n    ");
    code.push(body.clone());
    code.push(Code::text("    }\n"));
    let mut rewritten = pieces.to_vec();
    rewritten.insert(
        at,
        Piece {
            item: false,
            code,
            binds: Vec::new(),
            prints: true,
            value: None,
        },
    );
    Some(rewritten)
}

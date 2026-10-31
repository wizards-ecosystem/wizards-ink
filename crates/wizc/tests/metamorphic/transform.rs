//! The five rewrites, each meaning-preserving by construction on the pieces of
//! a generated program, and each refusing a target whose conditions fail.

use std::collections::BTreeSet;

use crate::generated::{Choices, Code, Part, Piece, Ty, assemble, fill, leaf, print_any};

/// One rewrite of one program, with positions into its pieces.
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

    /// The same rewrite of the pieces a shrinker kept, which were at `kept` in
    /// the program it was chosen for.
    pub(crate) fn after_shrinking(&self, kept: &[usize]) -> Option<Self> {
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

/// `stem` and the first number that makes a name the program does not
/// contain anywhere and `taken` does not hold, so it can neither capture a
/// read nor be captured.
fn fresh(pieces: &[Piece], stem: &str, taken: &[String]) -> String {
    let program = assemble(pieces);
    (0..)
        .map(|n| format!("{stem}{n}"))
        .find(|name| !program.contains(name.as_str()) && !taken.contains(name))
        .expect("a name the program does not contain")
}

fn statements(pieces: &[Piece]) -> Vec<usize> {
    (0..pieces.len()).filter(|&at| !pieces[at].item).collect()
}

/// The bindings of `main` the statements before `at` declare.
fn bound_before(pieces: &[Piece], at: usize) -> Vec<(String, Ty)> {
    pieces[..at]
        .iter()
        .filter(|piece| !piece.item)
        .flat_map(|piece| piece.binds.iter().cloned())
        .collect()
}

pub(crate) fn choose_rename(pieces: &[Piece], rng: &mut impl Choices) -> Option<Target> {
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

/// Every recorded occurrence of `from` becomes `to`, which the program does
/// not contain: each binding keeps exactly its own reads, so the program is
/// the same up to the names it chose.
pub(crate) fn rename(pieces: &[Piece], from: &str, to: &str) -> Option<Vec<Piece>> {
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

/// Whether `first`, which comes before `second`, may trade places with it:
/// two functions always, since declaration order means nothing; two
/// statements when the second reads nothing the first declares and at most
/// one of them prints or may trap. No statement writes a binding another
/// declares, so that is every dependency between them.
fn independent(first: &Piece, second: &Piece) -> bool {
    match (first.item, second.item) {
        (true, true) => true,
        (false, false) => {
            !reads_any(second, &first.binds) && !(effectful(first) && effectful(second))
        }
        _ => false,
    }
}

/// The next piece of the same kind after `at`: the one it trades places with.
fn next_of_kind(pieces: &[Piece], at: usize) -> Option<usize> {
    (at + 1..pieces.len()).find(|&next| pieces[next].item == pieces[at].item)
}

pub(crate) fn choose_reorder(pieces: &[Piece], rng: &mut impl Choices) -> Option<Target> {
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

pub(crate) fn reorder(pieces: &[Piece], first: usize, second: usize) -> Option<Vec<Piece>> {
    if first >= pieces.len()
        || next_of_kind(pieces, first) != Some(second)
        || !independent(&pieces[first], &pieces[second])
    {
        return None;
    }
    let mut out = pieces.to_vec();
    out.swap(first, second);
    Some(out)
}

/// How many times the pieces other than the one at `at` read `name`.
fn reads(pieces: &[Piece], name: &str, at: usize) -> usize {
    pieces
        .iter()
        .enumerate()
        .filter(|(other, _)| *other != at)
        .map(|(_, piece)| piece.code.names().filter(|read| *read == name).count())
        .sum()
}

/// The binding a `let` at `at` declares, when inlining it preserves meaning:
/// its value cannot trap, print or suspend, so running it once where it is
/// bound or any number of times where it is read is unobservable; exactly
/// one read of it exists; and the bindings its value reads are the same
/// bindings at that read, since no statement writes a binding another
/// declares and no generated binding shares a name with one of `main`.
fn inlinable(pieces: &[Piece], at: usize) -> Option<&str> {
    let piece = &pieces[at];
    let value = piece.value.as_ref()?;
    let [(name, _)] = piece.binds.as_slice() else {
        return None;
    };
    (!value.traps && reads(pieces, name, at) == 1).then_some(name.as_str())
}

pub(crate) fn choose_inline(pieces: &[Piece], rng: &mut impl Choices) -> Option<Target> {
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

pub(crate) fn inline(pieces: &[Piece], name: &str) -> Option<Vec<Piece>> {
    let at = (0..pieces.len()).find(|&at| inlinable(pieces, at) == Some(name))?;
    let value = pieces[at].value.clone()?;
    let mut out = pieces.to_vec();
    out.remove(at);
    for piece in &mut out {
        piece.code = substitute(&piece.code, name, &value);
        if let Some(own) = &piece.value {
            piece.value = Some(substitute(own, name, &value));
        }
    }
    Some(out)
}

/// `code` with every read of `name` replaced by `value` in parentheses, which
/// is an expression wherever a name is one.
fn substitute(code: &Code, name: &str, value: &Code) -> Code {
    let mut out = Code {
        parts: Vec::new(),
        traps: code.traps,
    };
    for part in &code.parts {
        match part {
            Part::Local(read, _) if read == name => {
                out.push(Code::text("("));
                out.push(value.clone());
                out.push(Code::text(")"));
            }
            part => out.push(Code {
                parts: vec![part.clone()],
                traps: false,
            }),
        }
    }
    out
}

pub(crate) fn choose_extract(pieces: &[Piece], rng: &mut impl Choices) -> Option<Target> {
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

/// Codes separated by commas.
fn list(codes: Vec<Code>) -> Code {
    let mut out = Code::default();
    for (at, code) in codes.into_iter().enumerate() {
        if at > 0 {
            out.push(Code::text(", "));
        }
        out.push(code);
    }
    out
}

/// A run of consecutive statements moved into a new function and replaced by
/// a call. The bindings of `main` the run reads become parameters of the same
/// names, passed by value; each binding the run declares that a later
/// statement reads is written back through an `inout` parameter into a `var`
/// the caller declares first, with a value nothing reads. The function says
/// `uses io` exactly when the run prints, as the checker requires.
pub(crate) fn extract(pieces: &[Piece], run: &[usize]) -> Option<Vec<Piece>> {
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
        let out = fresh(pieces, "out", &taken);
        taken.push(out.clone());
        outs.push(out);
    }
    let prints = moved.iter().any(|piece| piece.prints);

    let mut declared = Vec::new();
    for (name, ty) in &parameters {
        declared.push(fill(
            "{}: {}",
            vec![Code::local(name, *ty), Code::text(ty.name())],
        ));
    }
    for (out, (_, ty)) in outs.iter().zip(&returned) {
        declared.push(fill(
            "{}: inout {}",
            vec![Code::local(out, *ty), Code::text(ty.name())],
        ));
    }
    let mut body = fill("fn {}({})", vec![Code::function(&function), list(declared)]);
    body.push(Code::text(if prints { " uses io {\n" } else { " {\n" }));
    for piece in &moved {
        body.push(piece.code.clone());
    }
    for (out, (name, ty)) in outs.iter().zip(&returned) {
        body.push(fill(
            "    {} = {}\n",
            vec![Code::local(out, *ty), Code::local(name, *ty)],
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

    let mut out: Vec<Piece> = pieces[..first].to_vec();
    out.push(Piece {
        item: true,
        code: body,
        binds: Vec::new(),
        prints,
        value: None,
    });
    out.push(Piece {
        item: false,
        code: call,
        binds: returned,
        prints,
        value: None,
    });
    out.extend(
        pieces
            .iter()
            .enumerate()
            .skip(first)
            .filter(|(at, _)| !run.contains(at))
            .map(|(_, piece)| piece.clone()),
    );
    Some(out)
}

pub(crate) fn choose_dead_branch(pieces: &[Piece], rng: &mut impl Choices) -> Option<Target> {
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

/// `if false` holding `body`, before the piece at `at`: a branch no run takes,
/// whose body checks because every binding of `main` it reads is declared
/// before it.
pub(crate) fn dead_branch(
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
    let mut out = pieces.to_vec();
    out.insert(
        at,
        Piece {
            item: false,
            code,
            binds: Vec::new(),
            prints: true,
            value: None,
        },
    );
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generated::{ANY, Rng, SEEDS, program};

    /// The programs the backend differential runs.
    fn corpus() -> Vec<Vec<Piece>> {
        let mut out = Vec::new();
        for &seed in SEEDS {
            let mut rng = Rng(seed);
            for _ in 0..60 {
                out.push(program(&mut rng));
            }
        }
        out
    }

    fn texts(code: &Code) -> impl Iterator<Item = &str> {
        code.parts.iter().filter_map(|part| match part {
            Part::Text(text) => Some(text.as_str()),
            _ => None,
        })
    }

    #[test]
    fn a_name_the_generator_binds_is_written_only_where_it_is_recorded() {
        for pieces in corpus() {
            let mut declared = Vec::new();
            for (at, piece) in pieces.iter().enumerate() {
                for (name, _) in &piece.binds {
                    assert!(!declared.contains(name), "{name} declared twice");
                    assert!(
                        pieces[..at]
                            .iter()
                            .all(|earlier| earlier.code.names().all(|read| read != name)),
                        "{name} written before its declaration"
                    );
                    declared.push(name.clone());
                }
            }
            // A one-letter name is also a letter of other words, so only longer
            // names can be looked for in the text around them.
            let names: BTreeSet<&str> = pieces
                .iter()
                .flat_map(|piece| piece.code.names())
                .filter(|name| name.len() > 1)
                .collect();
            for piece in &pieces {
                for text in texts(&piece.code) {
                    for name in &names {
                        assert!(!text.contains(name), "{name} unrecorded in {text:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_leaf_names_nothing_and_cannot_trap() {
        for ty in ANY {
            let code = leaf(*ty);
            assert_eq!(code.names().count(), 0, "{ty:?}");
            assert!(!code.traps, "{ty:?}");
        }
    }

    #[test]
    fn renaming_changes_exactly_the_recorded_occurrences_to_a_fresh_name() {
        let mut renamed = 0;
        for (case, pieces) in corpus().into_iter().enumerate() {
            let original = assemble(&pieces);
            let mut rng = Rng(case as u64);
            let Some(Target::Rename { from, to }) = choose_rename(&pieces, &mut rng) else {
                continue;
            };
            assert!(!original.contains(to.as_str()));
            let after = rename(&pieces, &from, &to).expect("a chosen rename applies");
            let text = assemble(&after);
            assert_eq!(text.replace(to.as_str(), &from), original);
            assert!(
                after
                    .iter()
                    .all(|piece| piece.code.names().all(|name| name != from))
            );
            let before: usize = pieces
                .iter()
                .map(|piece| piece.code.names().filter(|name| *name == from).count())
                .sum();
            let now: usize = after
                .iter()
                .map(|piece| piece.code.names().filter(|name| *name == to).count())
                .sum();
            assert_eq!(before, now);
            // A name the program already contains is never the new one.
            assert!(rename(&pieces, &from, "tree").is_none());
            assert!(rename(&pieces, &from, &from).is_none());
            renamed += 1;
        }
        assert!(renamed > 700, "only {renamed} programs renamed");
    }

    #[test]
    fn renaming_refuses_a_name_no_piece_records() {
        for pieces in corpus() {
            assert!(assemble(&pieces).contains("fn twice("));
            assert!(rename(&pieces, "twice", &fresh(&pieces, "renamed", &[])).is_none());
        }
    }

    #[test]
    fn reordering_trades_only_independent_neighbours() {
        let (mut traded, mut reading, mut both_effectful) = (0, 0, 0);
        for pieces in corpus() {
            for first in 0..pieces.len() {
                let Some(second) = next_of_kind(&pieces, first) else {
                    continue;
                };
                let (a, b) = (&pieces[first], &pieces[second]);
                let reads = !a.item && reads_any(b, &a.binds);
                let effects = !a.item && effectful(a) && effectful(b);
                match reorder(&pieces, first, second) {
                    Some(after) => {
                        assert!(!reads && !effects);
                        assert_eq!(after[first].code, b.code);
                        assert_eq!(after[second].code, a.code);
                        for at in (0..pieces.len()).filter(|at| *at != first && *at != second) {
                            assert_eq!(after[at].code, pieces[at].code);
                        }
                        traded += 1;
                    }
                    None => {
                        assert!(reads || effects);
                        reading += usize::from(reads);
                        both_effectful += usize::from(effects);
                    }
                }
            }
            // Only the next piece of the same kind is a neighbour.
            if let Some(second) =
                next_of_kind(&pieces, 0).and_then(|next| next_of_kind(&pieces, next))
            {
                assert!(reorder(&pieces, 0, second).is_none());
            }
        }
        assert!(
            traded > 400 && reading > 200 && both_effectful > 1000,
            "{traded} {reading} {both_effectful}"
        );
    }

    #[test]
    fn inlining_takes_only_a_let_whose_value_is_pure_and_read_once() {
        let (mut inlined, mut trapping, mut not_once) = (0, 0, 0);
        for pieces in corpus() {
            for at in 0..pieces.len() {
                let (Some(value), [(name, _)]) = (&pieces[at].value, pieces[at].binds.as_slice())
                else {
                    continue;
                };
                let count = reads(&pieces, name, at);
                match inline(&pieces, name) {
                    Some(after) => {
                        assert!(!value.traps && count == 1);
                        assert_eq!(after.len(), pieces.len() - 1);
                        assert!(
                            after
                                .iter()
                                .all(|piece| piece.code.names().all(|read| read != name))
                        );
                        let text = assemble(&after);
                        let wrapped = format!("({})", value.render());
                        assert!(text.contains(&wrapped), "{wrapped} missing");
                        assert_eq!(
                            text.len(),
                            assemble(&pieces).len() - pieces[at].code.render().len() - name.len()
                                + wrapped.len()
                        );
                        inlined += 1;
                    }
                    None => {
                        assert!(value.traps || count != 1);
                        trapping += usize::from(value.traps);
                        not_once += usize::from(count != 1);
                    }
                }
            }
        }
        assert!(
            inlined > 25 && trapping > 40 && not_once > 200,
            "{inlined} {trapping} {not_once}"
        );
    }

    #[test]
    fn extracting_passes_what_the_run_reads_and_writes_back_what_it_declares() {
        let (mut extracted, mut written_back, mut gapped) = (0, 0, 0);
        for (case, pieces) in corpus().into_iter().enumerate() {
            let mut rng = Rng(case as u64);
            let Some(Target::Extract { run }) = choose_extract(&pieces, &mut rng) else {
                continue;
            };
            let after = extract(&pieces, &run).expect("a chosen run applies");
            let function = after
                .iter()
                .find(|piece| {
                    piece.item && piece.code.names().any(|name| name.starts_with("extracted"))
                })
                .expect("the new function");
            let text = function.code.render();
            for &at in &run {
                assert!(
                    text.contains(&pieces[at].code.render()),
                    "the run moves verbatim"
                );
            }
            let prints = run.iter().any(|&at| pieces[at].prints);
            assert_eq!(text.lines().next().unwrap().ends_with(" uses io {"), prints);
            let read: BTreeSet<&str> = run.iter().flat_map(|&at| pieces[at].code.names()).collect();
            for (name, ty) in bound_before(&pieces, run[0]) {
                let parameter = format!("{name}: {}", ty.name());
                assert_eq!(
                    text.lines().next().unwrap().contains(&parameter),
                    read.contains(name.as_str()),
                    "{parameter}"
                );
            }
            let later: BTreeSet<&str> = pieces[run[run.len() - 1] + 1..]
                .iter()
                .filter(|piece| !piece.item)
                .flat_map(|piece| piece.code.names())
                .collect();
            let returned: Vec<(String, Ty)> = run
                .iter()
                .flat_map(|&at| pieces[at].binds.iter().cloned())
                .filter(|(name, _)| later.contains(name.as_str()))
                .collect();
            let call = after
                .iter()
                .find(|piece| {
                    !piece.item && piece.code.names().any(|name| name.starts_with("extracted"))
                })
                .expect("the call");
            assert_eq!(call.binds, returned);
            assert_eq!(
                text.lines()
                    .filter(|line| line.starts_with("    out"))
                    .count(),
                returned.len()
            );
            let passed = call.code.render();
            for (name, _) in &returned {
                assert!(
                    passed.contains(&format!("&{name},")) || passed.contains(&format!("&{name})")),
                    "{name} is passed to be written back"
                );
            }
            written_back += returned.len();
            assert_eq!(after.len(), pieces.len() - run.len() + 2);
            if let [first, _, third, ..] = statements(&pieces).as_slice() {
                assert!(
                    extract(&pieces, &[*first, *third]).is_none(),
                    "a run with a gap"
                );
                gapped += 1;
            }
            extracted += 1;
        }
        assert_eq!(extracted, 720);
        assert!(
            written_back > 70 && gapped > 500,
            "{written_back} bindings written back, {gapped} runs with a gap"
        );
    }

    #[test]
    fn extracting_refuses_a_run_that_starts_at_a_function() {
        let mut functions = 0;
        for pieces in corpus() {
            for at in (0..pieces.len()).filter(|&at| pieces[at].item) {
                assert!(extract(&pieces, &[at]).is_none());
                functions += 1;
            }
        }
        assert!(functions > 100, "only {functions} functions");
    }

    #[test]
    fn a_dead_branch_is_false_and_reads_only_what_is_declared_before_it() {
        let mut refused = 0;
        for (case, pieces) in corpus().into_iter().enumerate() {
            let mut rng = Rng(case as u64);
            let Some(Target::DeadBranch { at, body, reads }) =
                choose_dead_branch(&pieces, &mut rng)
            else {
                panic!("a dead branch fits every program");
            };
            let after = dead_branch(&pieces, at, &body, &reads).expect("a chosen branch applies");
            assert!(after[at].code.render().starts_with("    if false {\n"));
            let mut rest = after.clone();
            rest.remove(at);
            assert!(
                rest.iter()
                    .zip(&pieces)
                    .all(|(kept, piece)| kept.code == piece.code)
            );
            // Before the binding it reads, the same branch does not apply.
            if let Some(read) = reads.first() {
                let declared = (0..pieces.len())
                    .find(|&at| pieces[at].binds.iter().any(|(name, _)| name == read))
                    .unwrap();
                assert!(dead_branch(&pieces, declared, &body, &reads).is_none());
                refused += 1;
            }
        }
        assert!(refused > 90, "only {refused} branches read a binding");
    }

    #[test]
    fn a_dead_branch_goes_at_the_end_and_not_past_it() {
        let body = print_any(&mut Rng(0), &[]);
        for pieces in corpus() {
            assert!(dead_branch(&pieces, pieces.len(), &body, &[]).is_some());
            assert!(dead_branch(&pieces, pieces.len() + 1, &body, &[]).is_none());
        }
    }

    #[test]
    fn a_target_follows_the_pieces_a_shrinker_keeps() {
        let kept = [0, 3, 4, 5, 9];
        assert!(matches!(
            Target::Reorder {
                first: 3,
                second: 5
            }
            .after_shrinking(&kept),
            Some(Target::Reorder {
                first: 1,
                second: 3
            })
        ));
        assert!(
            Target::Reorder {
                first: 3,
                second: 6
            }
            .after_shrinking(&kept)
            .is_none()
        );
        assert!(matches!(
            Target::Extract { run: vec![4, 6, 9] }.after_shrinking(&kept),
            Some(Target::Extract { run }) if run == [2, 4]
        ));
        assert!(
            Target::Extract { run: vec![6, 7] }
                .after_shrinking(&kept)
                .is_none()
        );
        assert!(matches!(
            Target::DeadBranch {
                at: 5,
                body: Code::default(),
                reads: Vec::new()
            }
            .after_shrinking(&kept),
            Some(Target::DeadBranch { at: 3, .. })
        ));
    }
}

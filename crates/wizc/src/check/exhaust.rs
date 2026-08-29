//! Match usefulness (Maranget's algorithm): exhaustiveness with witnesses,
//! and unreachable-arm detection. Guarded arms never count toward coverage.

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use crate::ast::{self, PatId, PatKind};
use crate::check::PatRes;
use crate::check::types::{EnumId, ModuleId, Ty};
use crate::check::world::World;
use crate::diagnostics::Diagnostic;
use crate::span::Span;

#[derive(Clone, Debug)]
enum DPat {
    Wild,
    Ctor(DCtor, Vec<DPat>),
    Or(Vec<DPat>),
}

#[derive(Clone, PartialEq, Debug)]
enum DCtor {
    Variant(u32),
    Bool(bool),
    /// Inclusive on both ends; i128 so `i64::MAX + 1` arithmetic is safe.
    Range(i128, i128),
    Str(String),
    Product,
}

pub struct MatchInput<'a> {
    pub scrutinee: &'a Ty,
    pub arms: &'a [ast::MatchArm],
    pub span: Span,
}

pub fn check_match(
    world: &World,
    module: ModuleId,
    ast: &ast::Module,
    pat_res: &HashMap<PatId, PatRes>,
    input: MatchInput<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let MatchInput {
        scrutinee,
        arms,
        span,
    } = input;
    let cx = Cx {
        world,
        module,
        ast,
        pat_res,
    };

    // A pattern nobody could read is a mark, and both of the answers below
    // are about patterns: treating it as a wildcard makes every later arm
    // unreachable, treating it as nothing makes the match non-exhaustive, and
    // neither is a fact about this program
    // ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
    if arms.iter().any(|arm| marked(ast, arm.pat)) {
        return;
    }

    let mut matrix: Vec<Vec<DPat>> = Vec::new();
    for arm in arms {
        let pat = cx.normalize(arm.pat);
        let arm_span = ast.pat(arm.pat).span;
        if cx
            .useful(
                &matrix,
                std::slice::from_ref(&pat),
                std::slice::from_ref(scrutinee),
            )
            .is_none()
        {
            diagnostics.push(Diagnostic::error(
                "unreachable-arm",
                arm_span,
                "this arm can never match — everything it covers is already handled above",
            ));
        }
        if arm.guard.is_none() {
            matrix.push(vec![pat]);
        }
    }

    if let Some(witness) = cx.useful(&matrix, &[DPat::Wild], std::slice::from_ref(scrutinee)) {
        let missing = witness.first().cloned().unwrap_or_else(|| "_".to_string());
        diagnostics.push(Diagnostic::error(
            "non-exhaustive",
            span,
            format!("this match is missing cases — for example: {missing}"),
        ));
    }
}

struct Cx<'a> {
    world: &'a World,
    module: ModuleId,
    ast: &'a ast::Module,
    pat_res: &'a HashMap<PatId, PatRes>,
}

#[derive(Clone)]
enum SeqItems<'a, T> {
    Empty,
    Borrowed(&'a [T]),
    Owned(Rc<[T]>),
}

impl<T> SeqItems<'_, T> {
    fn as_slice(&self) -> &[T] {
        match self {
            Self::Empty => &[],
            Self::Borrowed(items) => items,
            Self::Owned(items) => items,
        }
    }
}

#[derive(Clone)]
struct Seq<'a, T> {
    items: SeqItems<'a, T>,
    index: usize,
    rest: Option<Rc<Seq<'a, T>>>,
}

impl<'a, T: Clone> Seq<'a, T> {
    fn empty() -> Self {
        Self {
            items: SeqItems::Empty,
            index: 0,
            rest: None,
        }
    }

    fn borrowed(items: &'a [T]) -> Self {
        if items.is_empty() {
            Self::empty()
        } else {
            Self {
                items: SeqItems::Borrowed(items),
                index: 0,
                rest: None,
            }
        }
    }

    fn prepend(items: Vec<T>, rest: Self) -> Self {
        if items.is_empty() {
            rest
        } else {
            Self {
                items: SeqItems::Owned(items.into()),
                index: 0,
                rest: (!rest.is_empty()).then(|| Rc::new(rest)),
            }
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self.items, SeqItems::Empty)
    }

    fn first(&self) -> Option<&T> {
        self.items.as_slice().get(self.index)
    }

    fn tail(&self) -> Self {
        if self.is_empty() {
            return Self::empty();
        }
        if self.index + 1 == self.items.as_slice().len() {
            self.rest.as_deref().cloned().unwrap_or_else(Self::empty)
        } else {
            Self {
                items: self.items.clone(),
                index: self.index + 1,
                rest: self.rest.clone(),
            }
        }
    }
}

type Matrix<'a> = Rc<Vec<Seq<'a, DPat>>>;

struct UsefulQuery<'a> {
    rows: Matrix<'a>,
    v: Seq<'a, DPat>,
    tys: Seq<'a, Ty>,
}

enum UsefulTask<'a> {
    Eval(UsefulQuery<'a>),
    Prefix(String),
    Wrap {
        ty: Ty,
        ctor: DCtor,
        arity: usize,
    },
    TryOr {
        rows: Matrix<'a>,
        v: Seq<'a, DPat>,
        tys: Seq<'a, Ty>,
        next: usize,
    },
    TryFinite {
        rows: Matrix<'a>,
        tail_v: Seq<'a, DPat>,
        tail_tys: Seq<'a, Ty>,
        ty: Ty,
        ctors: Vec<DCtor>,
        next: usize,
    },
    TryRanges {
        rows: Matrix<'a>,
        tail_v: Seq<'a, DPat>,
        tail_tys: Seq<'a, Ty>,
        atoms: Vec<(i128, i128)>,
        next: usize,
    },
}

impl<'a> Cx<'a> {
    fn normalize(&self, pat: PatId) -> DPat {
        match &self.ast.pat(pat).kind {
            PatKind::Missing | PatKind::Wildcard(_) => DPat::Wild,
            PatKind::LitInt(n) => DPat::Ctor(DCtor::Range(*n as i128, *n as i128), Vec::new()),
            PatKind::LitBool(b) => DPat::Ctor(DCtor::Bool(*b), Vec::new()),
            PatKind::LitStr(s) => DPat::Ctor(DCtor::Str(s.clone()), Vec::new()),
            PatKind::Range { lo, hi, inclusive } => {
                let hi = if *inclusive {
                    *hi as i128
                } else {
                    *hi as i128 - 1
                };
                DPat::Ctor(DCtor::Range(*lo as i128, hi), Vec::new())
            }
            PatKind::Tuple(elems) => DPat::Ctor(
                DCtor::Product,
                elems.iter().map(|&p| self.normalize(p)).collect(),
            ),
            PatKind::Or(alts) => DPat::Or(alts.iter().map(|&p| self.normalize(p)).collect()),
            PatKind::Path { args, .. } => match self.pat_res.get(&pat) {
                Some(PatRes::Binding(_)) | None => DPat::Wild,
                Some(PatRes::Variant { enm, variant }) => {
                    let arity = self.world.enum_info(*enm).variants[*variant as usize]
                        .1
                        .len();
                    let mut fields = vec![DPat::Wild; arity];
                    if let Some(pat_args) = args {
                        for (i, arg) in pat_args.args.iter().enumerate().take(arity) {
                            fields[i] = self.normalize(arg.pat);
                        }
                    }
                    DPat::Ctor(DCtor::Variant(*variant), fields)
                }
                Some(PatRes::Struct { id, fields }) => {
                    let arity = self.world.struct_info(*id).fields.len();
                    let mut out = vec![DPat::Wild; arity];
                    for (idx, sub) in fields {
                        out[*idx as usize] = self.normalize(*sub);
                    }
                    DPat::Ctor(DCtor::Product, out)
                }
            },
        }
    }

    /// Is `v` useful against `matrix`? Returns a witness (one rendered pattern
    /// per column) of a value that `v` matches and the matrix misses.
    fn useful(&self, matrix: &[Vec<DPat>], v: &[DPat], tys: &[Ty]) -> Option<Vec<String>> {
        let rows = Rc::new(matrix.iter().map(|row| Seq::borrowed(row)).collect());
        let query = UsefulQuery {
            rows,
            v: Seq::borrowed(v),
            tys: Seq::borrowed(tys),
        };
        let mut tasks = vec![UsefulTask::Eval(query)];
        let mut result: Option<VecDeque<String>> = None;

        while let Some(task) = tasks.pop() {
            match task {
                UsefulTask::Eval(query) => {
                    result = None;
                    if query.v.is_empty() {
                        if query.rows.is_empty() {
                            result = Some(VecDeque::new());
                        }
                        continue;
                    }

                    // Only expand when there is something to expand. The rows
                    // below retain their unconsumed columns instead of copying
                    // them at every level.
                    let rows = expand_heads(query.rows);
                    let ty = query.tys.first().expect("a type for every pattern column");

                    match query.v.first().expect("a non-empty pattern row") {
                        DPat::Or(_) => {
                            tasks.push(UsefulTask::TryOr {
                                rows,
                                v: query.v,
                                tys: query.tys,
                                next: 0,
                            });
                        }
                        DPat::Ctor(ctor, args) => {
                            // A range the rows cover only between them is still
                            // covered. Split it at the matrix boundaries before
                            // specializing, just as the wildcard path does.
                            if let DCtor::Range(lo, hi) = ctor {
                                let ranges = head_ranges(&rows);
                                tasks.push(UsefulTask::TryRanges {
                                    rows,
                                    tail_v: query.v.tail(),
                                    tail_tys: query.tys.tail(),
                                    atoms: atoms(&ranges, (*lo, *hi)),
                                    next: 0,
                                });
                                continue;
                            }

                            let sub = self.sub_tys(ty, ctor);
                            let spec = specialize_matrix(&rows, ctor, sub.len());
                            // A malformed shape can carry the wrong number of
                            // subpatterns. Keep the columns in step while the
                            // type diagnostic owns that error.
                            let mut fields = args.clone();
                            fields.resize(sub.len(), DPat::Wild);
                            tasks.push(UsefulTask::Wrap {
                                ty: ty.clone(),
                                ctor: ctor.clone(),
                                arity: sub.len(),
                            });
                            tasks.push(UsefulTask::Eval(UsefulQuery {
                                rows: spec,
                                v: Seq::prepend(fields, query.v.tail()),
                                tys: Seq::prepend(sub, query.tys.tail()),
                            }));
                        }
                        DPat::Wild => match self.domain(ty) {
                            Domain::Finite(ctors) => {
                                let missing = ctors.iter().find(|ctor| {
                                    !rows.iter().any(|row| {
                                        head_covers(row.first().expect("a matrix head"), ctor)
                                    })
                                });
                                if let Some(missing) = missing {
                                    tasks.push(UsefulTask::Prefix(self.render_ctor(
                                        ty,
                                        missing,
                                        &[],
                                    )));
                                    tasks.push(UsefulTask::Eval(UsefulQuery {
                                        rows: default_matrix(&rows),
                                        v: query.v.tail(),
                                        tys: query.tys.tail(),
                                    }));
                                } else {
                                    tasks.push(UsefulTask::TryFinite {
                                        rows,
                                        tail_v: query.v.tail(),
                                        tail_tys: query.tys.tail(),
                                        ty: ty.clone(),
                                        ctors,
                                        next: 0,
                                    });
                                }
                            }
                            Domain::Int => {
                                let ranges = head_ranges(&rows);
                                let full = (i64::MIN as i128, i64::MAX as i128);
                                if let Some(gap) = first_gap(&ranges, full) {
                                    tasks.push(UsefulTask::Prefix(render_int(gap)));
                                    tasks.push(UsefulTask::Eval(UsefulQuery {
                                        rows: default_matrix(&rows),
                                        v: query.v.tail(),
                                        tys: query.tys.tail(),
                                    }));
                                } else {
                                    tasks.push(UsefulTask::TryRanges {
                                        rows,
                                        tail_v: query.v.tail(),
                                        tail_tys: query.tys.tail(),
                                        atoms: atoms(&ranges, full),
                                        next: 0,
                                    });
                                }
                            }
                            Domain::Single => {
                                let ctor = DCtor::Product;
                                let sub = self.sub_tys(ty, &ctor);
                                let spec = specialize_matrix(&rows, &ctor, sub.len());
                                tasks.push(UsefulTask::Wrap {
                                    ty: ty.clone(),
                                    ctor,
                                    arity: sub.len(),
                                });
                                tasks.push(UsefulTask::Eval(UsefulQuery {
                                    rows: spec,
                                    v: Seq::prepend(vec![DPat::Wild; sub.len()], query.v.tail()),
                                    tys: Seq::prepend(sub, query.tys.tail()),
                                }));
                            }
                            Domain::Opaque => {
                                tasks.push(UsefulTask::Prefix("_".to_string()));
                                tasks.push(UsefulTask::Eval(UsefulQuery {
                                    rows: default_matrix(&rows),
                                    v: query.v.tail(),
                                    tys: query.tys.tail(),
                                }));
                            }
                        },
                    }
                }
                UsefulTask::Prefix(head) => {
                    if let Some(witness) = result.as_mut() {
                        witness.push_front(head);
                    }
                }
                UsefulTask::Wrap { ty, ctor, arity } => {
                    if let Some(witness) = result.as_mut() {
                        let count = arity.min(witness.len());
                        let fields: Vec<String> = witness.drain(..count).collect();
                        witness.push_front(self.render_ctor(&ty, &ctor, &fields));
                    }
                }
                UsefulTask::TryOr { rows, v, tys, next } => {
                    let DPat::Or(alts) = v.first().expect("an or-pattern") else {
                        unreachable!("an or-pattern continuation")
                    };
                    if result.is_some() || next == alts.len() {
                        continue;
                    }
                    let alt = alts[next].clone();
                    tasks.push(UsefulTask::TryOr {
                        rows: rows.clone(),
                        v: v.clone(),
                        tys: tys.clone(),
                        next: next + 1,
                    });
                    tasks.push(UsefulTask::Eval(UsefulQuery {
                        rows,
                        v: Seq::prepend(vec![alt], v.tail()),
                        tys,
                    }));
                }
                UsefulTask::TryFinite {
                    rows,
                    tail_v,
                    tail_tys,
                    ty,
                    ctors,
                    next,
                } => {
                    if result.is_some() || next == ctors.len() {
                        continue;
                    }
                    let ctor = ctors[next].clone();
                    let sub = self.sub_tys(&ty, &ctor);
                    let spec = specialize_matrix(&rows, &ctor, sub.len());
                    tasks.push(UsefulTask::TryFinite {
                        rows: rows.clone(),
                        tail_v: tail_v.clone(),
                        tail_tys: tail_tys.clone(),
                        ty: ty.clone(),
                        ctors,
                        next: next + 1,
                    });
                    tasks.push(UsefulTask::Wrap {
                        ty: ty.clone(),
                        ctor,
                        arity: sub.len(),
                    });
                    tasks.push(UsefulTask::Eval(UsefulQuery {
                        rows: spec,
                        v: Seq::prepend(vec![DPat::Wild; sub.len()], tail_v),
                        tys: Seq::prepend(sub, tail_tys),
                    }));
                }
                UsefulTask::TryRanges {
                    rows,
                    tail_v,
                    tail_tys,
                    atoms,
                    next,
                } => {
                    if result.is_some() || next == atoms.len() {
                        continue;
                    }
                    let atom = atoms[next];
                    let ctor = DCtor::Range(atom.0, atom.1);
                    let spec = specialize_matrix(&rows, &ctor, 0);
                    tasks.push(UsefulTask::TryRanges {
                        rows: rows.clone(),
                        tail_v: tail_v.clone(),
                        tail_tys: tail_tys.clone(),
                        atoms,
                        next: next + 1,
                    });
                    tasks.push(UsefulTask::Prefix(render_int(atom.0)));
                    tasks.push(UsefulTask::Eval(UsefulQuery {
                        rows: spec,
                        v: tail_v,
                        tys: tail_tys,
                    }));
                }
            }
        }

        result.map(|witness| witness.into_iter().collect())
    }

    fn domain(&self, ty: &Ty) -> Domain {
        match ty {
            Ty::Bool => Domain::Finite(vec![DCtor::Bool(false), DCtor::Bool(true)]),
            Ty::Enum(id, _)
                if self.world.enum_info(*id).is_opaque
                    && self.world.enum_info(*id).module != self.module =>
            {
                Domain::Opaque
            }
            Ty::Enum(id, _) => Domain::Finite(
                (0..self.world.enum_info(*id).variants.len() as u32)
                    .map(DCtor::Variant)
                    .collect(),
            ),
            Ty::Int => Domain::Int,
            Ty::Struct(id, _)
                if self.world.struct_info(*id).is_opaque
                    && self.world.struct_info(*id).module != self.module =>
            {
                Domain::Opaque
            }
            Ty::Tuple(_) | Ty::Struct(..) => Domain::Single,
            _ => Domain::Opaque,
        }
    }

    fn sub_tys(&self, ty: &Ty, ctor: &DCtor) -> Vec<Ty> {
        match (ty, ctor) {
            (Ty::Enum(id, args), DCtor::Variant(idx)) => self.world.enum_info(*id).variants
                [*idx as usize]
                .1
                .iter()
                .map(|t| t.instantiate(args))
                .collect(),
            (Ty::Tuple(elems), DCtor::Product) => elems.clone(),
            (Ty::Struct(id, args), DCtor::Product) => self
                .world
                .struct_info(*id)
                .fields
                .iter()
                .map(|(_, t)| t.instantiate(args))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn render_ctor(&self, ty: &Ty, ctor: &DCtor, fields: &[String]) -> String {
        match ctor {
            DCtor::Bool(b) => b.to_string(),
            DCtor::Str(s) => format!("{s:?}"),
            DCtor::Range(a, _) => render_int(*a),
            DCtor::Variant(idx) => {
                let enm = match ty {
                    Ty::Enum(id, _) => *id,
                    _ => EnumId(0),
                };
                let name = &self.world.enum_info(enm).variants[*idx as usize].0;
                if fields.is_empty() {
                    name.clone()
                } else {
                    format!("{name}({})", fields.join(", "))
                }
            }
            DCtor::Product => match ty {
                Ty::Struct(id, _) => {
                    let name = &self.world.struct_info(*id).name;
                    if fields.iter().all(|f| f == "_") {
                        format!("{name}(..)")
                    } else {
                        format!("{name}({})", fields.join(", "))
                    }
                }
                _ => format!("({})", fields.join(", ")),
            },
        }
    }
}

enum Domain {
    Finite(Vec<DCtor>),
    Int,
    Single,
    Opaque,
}

/// Expands or-pattern heads so every row starts with `Wild` or `Ctor`.
fn expand_heads<'a>(matrix: Matrix<'a>) -> Matrix<'a> {
    if !matrix
        .iter()
        .any(|row| matches!(row.first(), Some(DPat::Or(_))))
    {
        return matrix;
    }

    let mut out = Vec::with_capacity(matrix.len());
    for row in matrix.iter() {
        let head = row.first().expect("a matrix head");
        let DPat::Or(_) = head else {
            out.push(row.clone());
            continue;
        };

        let tail = row.tail();
        let mut pending = vec![head];
        while let Some(pat) = pending.pop() {
            match pat {
                DPat::Or(alts) => pending.extend(alts.iter().rev()),
                _ => out.push(Seq::prepend(vec![pat.clone()], tail.clone())),
            }
        }
    }
    Rc::new(out)
}

fn head_covers(head: &DPat, ctor: &DCtor) -> bool {
    match head {
        DPat::Ctor(c, _) => c == ctor,
        _ => false,
    }
}

fn specialize_matrix<'a>(rows: &[Seq<'a, DPat>], ctor: &DCtor, arity: usize) -> Matrix<'a> {
    let mut out = Vec::new();
    for row in rows {
        match row.first().expect("a matrix head") {
            DPat::Wild => {
                out.push(Seq::prepend(vec![DPat::Wild; arity], row.tail()));
            }
            DPat::Ctor(c, args) => {
                let covers = match (c, ctor) {
                    (DCtor::Range(a1, b1), DCtor::Range(a2, b2)) => a1 <= a2 && b2 <= b1,
                    _ => c == ctor,
                };
                if covers {
                    // A pattern the parser could not finish can carry fewer
                    // subpatterns than the type has fields. Every row has to
                    // stay the width the algorithm expects, and a missing one
                    // matches anything.
                    let mut fields = args.clone();
                    fields.resize(arity, DPat::Wild);
                    out.push(Seq::prepend(fields, row.tail()));
                }
            }
            DPat::Or(_) => unreachable!("heads are expanded"),
        }
    }
    Rc::new(out)
}

fn default_matrix<'a>(rows: &[Seq<'a, DPat>]) -> Matrix<'a> {
    Rc::new(
        rows.iter()
            .filter(|row| matches!(row.first(), Some(DPat::Wild)))
            .map(Seq::tail)
            .collect(),
    )
}

/// The smallest value in `full` not covered by any range.
fn first_gap(ranges: &[(i128, i128)], full: (i128, i128)) -> Option<i128> {
    let mut sorted: Vec<(i128, i128)> = ranges
        .iter()
        .copied()
        .filter(|(a, b)| a <= b && *b >= full.0 && *a <= full.1)
        .collect();
    sorted.sort();
    let mut next = full.0;
    for (a, b) in sorted {
        if a > next {
            return Some(next);
        }
        next = next.max(b + 1);
        if next > full.1 {
            return None;
        }
    }
    if next <= full.1 { Some(next) } else { None }
}

/// The ranges the matrix tests in its first column.
fn head_ranges(rows: &[Seq<'_, DPat>]) -> Vec<(i128, i128)> {
    rows.iter()
        .filter_map(|row| match row.first().expect("a matrix head") {
            DPat::Ctor(DCtor::Range(a, b), _) => Some((*a, *b)),
            _ => None,
        })
        .collect()
}

/// Splits `full` into maximal intervals that no range boundary crosses.
fn atoms(ranges: &[(i128, i128)], full: (i128, i128)) -> Vec<(i128, i128)> {
    let mut bounds = vec![full.0, full.1 + 1];
    for (a, b) in ranges {
        if *a >= full.0 && *a <= full.1 {
            bounds.push(*a);
        }
        if *b >= full.0 - 1 && *b <= full.1 {
            bounds.push(*b + 1);
        }
    }
    bounds.sort_unstable();
    bounds.dedup();
    bounds
        .windows(2)
        .map(|w| (w[0], w[1] - 1))
        .filter(|(a, b)| a <= b)
        .collect()
}

fn render_int(n: i128) -> String {
    n.to_string()
}

/// Whether a pattern, or any pattern inside it, failed to elaborate.
fn marked(ast: &ast::Module, pat: PatId) -> bool {
    match &ast.pat(pat).kind {
        PatKind::Missing => true,
        PatKind::Tuple(elems) | PatKind::Or(elems) => elems.iter().any(|inner| marked(ast, *inner)),
        PatKind::Path { args, .. } => args
            .as_ref()
            .is_some_and(|args| args.args.iter().any(|arg| marked(ast, arg.pat))),
        _ => false,
    }
}

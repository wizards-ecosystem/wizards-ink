//! Match usefulness (Maranget's algorithm): exhaustiveness with witnesses,
//! and unreachable-arm detection. Guarded arms never count toward coverage.

use std::collections::HashMap;

use crate::ast::{self, PatId, PatKind};
use crate::check::PatRes;
use crate::check::types::{EnumId, Ty};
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

pub fn check_match(
    world: &World,
    ast: &ast::Module,
    pat_res: &HashMap<PatId, PatRes>,
    scrut_ty: &Ty,
    arms: &[ast::MatchArm],
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let cx = Cx {
        world,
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
                std::slice::from_ref(scrut_ty),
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

    if let Some(witness) = cx.useful(&matrix, &[DPat::Wild], std::slice::from_ref(scrut_ty)) {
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
    ast: &'a ast::Module,
    pat_res: &'a HashMap<PatId, PatRes>,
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
        if v.is_empty() {
            return if matrix.is_empty() {
                Some(Vec::new())
            } else {
                None
            };
        }
        // Only when there is something to expand. This copied the whole matrix
        // at every level of every call — and the call is made once per arm over
        // a matrix that grows with the arms, so the copying was the arms
        // squared times the width. A 12-column match of 4095 arms took 24
        // seconds, and an editor re-checks on every keystroke.
        let expanded;
        let rows: &[Vec<DPat>] = if matrix
            .iter()
            .any(|row| matches!(row.first(), Some(DPat::Or(_))))
        {
            expanded = expand_heads(matrix);
            &expanded
        } else {
            matrix
        };
        let ty = &tys[0];

        match &v[0] {
            DPat::Or(alts) => {
                for alt in alts {
                    let mut v2 = vec![alt.clone()];
                    v2.extend_from_slice(&v[1..]);
                    if let Some(w) = self.useful(rows, &v2, tys) {
                        return Some(w);
                    }
                }
                None
            }
            DPat::Ctor(ctor, args) => {
                // A range the rows cover only between them is still covered.
                // `specialize_matrix` keeps a range row when it *contains* the
                // one being tested, so `0..=4` and `5..=9` together did not
                // cover `0..=9` and a third arm spelling it looked useful. The
                // tested range is split at the rows' own boundaries first, the
                // way the wildcard path already does it.
                if let DCtor::Range(lo, hi) = ctor {
                    let ranges = head_ranges(rows);
                    for atom in atoms(&ranges, (*lo, *hi)) {
                        let piece = DCtor::Range(atom.0, atom.1);
                        let spec = specialize_matrix(rows, &piece, 0);
                        if let Some(w) = self.useful(&spec, &v[1..], &tys[1..]) {
                            let mut out = vec![render_int(atom.0)];
                            out.extend(w);
                            return Some(out);
                        }
                    }
                    return None;
                }
                let sub = self.sub_tys(ty, ctor);
                let spec = specialize_matrix(rows, ctor, sub.len());
                // A pattern whose shape does not fit its type — `(1)` against
                // an `Int`, a three-tuple against a pair — carries the wrong
                // number of subpatterns. The type checker reports that; here
                // the columns just have to stay in step, or the recursion runs
                // off the end of them.
                let mut v2 = args.clone();
                v2.resize(sub.len(), DPat::Wild);
                v2.extend_from_slice(&v[1..]);
                let mut tys2 = sub.clone();
                tys2.extend_from_slice(&tys[1..]);
                let w = self.useful(&spec, &v2, &tys2)?;
                Some(self.wrap_witness(ty, ctor, &w, sub.len()))
            }
            DPat::Wild => match self.domain(ty) {
                Domain::Finite(ctors) => {
                    let mut missing: Vec<&DCtor> = Vec::new();
                    for ctor in &ctors {
                        if !rows.iter().any(|row| head_covers(&row[0], ctor)) {
                            missing.push(ctor);
                        }
                    }
                    if missing.is_empty() {
                        for ctor in &ctors {
                            let sub = self.sub_tys(ty, ctor);
                            let spec = specialize_matrix(rows, ctor, sub.len());
                            let mut v2 = vec![DPat::Wild; sub.len()];
                            v2.extend_from_slice(&v[1..]);
                            let mut tys2 = sub.clone();
                            tys2.extend_from_slice(&tys[1..]);
                            if let Some(w) = self.useful(&spec, &v2, &tys2) {
                                return Some(self.wrap_witness(ty, ctor, &w, sub.len()));
                            }
                        }
                        None
                    } else {
                        let default = default_matrix(rows);
                        let w = self.useful(&default, &v[1..], &tys[1..])?;
                        let mut out = vec![self.render_ctor(ty, missing[0], &[])];
                        out.extend(w);
                        Some(out)
                    }
                }
                Domain::Int => {
                    let ranges = head_ranges(rows);
                    let full = (i64::MIN as i128, i64::MAX as i128);
                    if let Some(gap) = first_gap(&ranges, full) {
                        let default = default_matrix(rows);
                        let w = self.useful(&default, &v[1..], &tys[1..])?;
                        let mut out = vec![render_int(gap)];
                        out.extend(w);
                        return Some(out);
                    }
                    for atom in atoms(&ranges, full) {
                        let ctor = DCtor::Range(atom.0, atom.1);
                        let spec = specialize_matrix(rows, &ctor, 0);
                        let v2 = v[1..].to_vec();
                        if let Some(w) = self.useful(&spec, &v2, &tys[1..]) {
                            let mut out = vec![render_int(atom.0)];
                            out.extend(w);
                            return Some(out);
                        }
                    }
                    None
                }
                Domain::Single => {
                    let sub = self.sub_tys(ty, &DCtor::Product);
                    let spec = specialize_matrix(rows, &DCtor::Product, sub.len());
                    let mut v2 = vec![DPat::Wild; sub.len()];
                    v2.extend_from_slice(&v[1..]);
                    let mut tys2 = sub.clone();
                    tys2.extend_from_slice(&tys[1..]);
                    let w = self.useful(&spec, &v2, &tys2)?;
                    Some(self.wrap_witness(ty, &DCtor::Product, &w, sub.len()))
                }
                Domain::Opaque => {
                    let default = default_matrix(rows);
                    let w = self.useful(&default, &v[1..], &tys[1..])?;
                    let mut out = vec!["_".to_string()];
                    out.extend(w);
                    Some(out)
                }
            },
        }
    }

    fn domain(&self, ty: &Ty) -> Domain {
        match ty {
            Ty::Bool => Domain::Finite(vec![DCtor::Bool(false), DCtor::Bool(true)]),
            Ty::Enum(id, _) => Domain::Finite(
                (0..self.world.enum_info(*id).variants.len() as u32)
                    .map(DCtor::Variant)
                    .collect(),
            ),
            Ty::Int => Domain::Int,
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

    fn wrap_witness(&self, ty: &Ty, ctor: &DCtor, w: &[String], arity: usize) -> Vec<String> {
        let (own, rest) = w.split_at(arity.min(w.len()));
        let mut out = vec![self.render_ctor(ty, ctor, own)];
        out.extend(rest.iter().cloned());
        out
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
fn expand_heads(matrix: &[Vec<DPat>]) -> Vec<Vec<DPat>> {
    let mut out = Vec::with_capacity(matrix.len());
    for row in matrix {
        match &row[0] {
            DPat::Or(alts) => {
                for alt in alts {
                    let mut new_row = vec![alt.clone()];
                    new_row.extend_from_slice(&row[1..]);
                    out.extend(expand_heads(&[new_row]));
                }
            }
            _ => out.push(row.clone()),
        }
    }
    out
}

fn head_covers(head: &DPat, ctor: &DCtor) -> bool {
    match head {
        DPat::Ctor(c, _) => c == ctor,
        _ => false,
    }
}

fn specialize_matrix(rows: &[Vec<DPat>], ctor: &DCtor, arity: usize) -> Vec<Vec<DPat>> {
    let mut out = Vec::new();
    for row in rows {
        match &row[0] {
            DPat::Wild => {
                let mut new_row = vec![DPat::Wild; arity];
                new_row.extend_from_slice(&row[1..]);
                out.push(new_row);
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
                    let mut new_row = args.clone();
                    new_row.resize(arity, DPat::Wild);
                    new_row.extend_from_slice(&row[1..]);
                    out.push(new_row);
                }
            }
            DPat::Or(_) => unreachable!("heads are expanded"),
        }
    }
    out
}

fn default_matrix(rows: &[Vec<DPat>]) -> Vec<Vec<DPat>> {
    rows.iter()
        .filter(|row| matches!(row[0], DPat::Wild))
        .map(|row| row[1..].to_vec())
        .collect()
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
fn head_ranges(rows: &[Vec<DPat>]) -> Vec<(i128, i128)> {
    rows.iter()
        .filter_map(|row| match &row[0] {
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

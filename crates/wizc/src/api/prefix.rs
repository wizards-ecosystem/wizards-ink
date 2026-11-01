//! Whether a truncated buffer can still extend to a well-typed program
//! ([G-031](../../../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)).

use crate::ast::{self, ExprId};
use crate::compiler_control::materialize::{
    Budget, OwnedText, admit_aggregate_owner, admit_collection_growth, copy_owned_text,
    push_prepaid, reserve_vec, retire_owned_text, retire_text, text_eq, u64_len,
};
use crate::compiler_control::{ACCOUNTING_VERSION, CompilerError, CompilerRequest};
use crate::db::AnalysisRole;
use crate::diagnostics::{Diagnostic, retire_diagnostic};
use crate::project::ModuleData;
use crate::span::Span;
use crate::syntax::token::{Token, TokenKind};

use super::{
    At, FileDiagnostic, Fit, HOLE, ProgramView, RetireWithRequest, Session, TransitionProfile,
    copy_temporary_text, projection,
};

const OUTSIDE_FRAGMENT: &str = "the position is not inside a function or test body";
const INCOMPLETE_HEADER: &str = "the item header before the position does not parse";
const UNRESOLVED_IMPORTS: &str = "the module's imports do not resolve";
const DROPPED_IMPORT: &str = "an import after the position would leave the import graph";
const HOLE_IN_PREFIX: &str = "the prefix contains a typed hole, which no witness may contain";
const UNBALANCED: &str = "the prefix's delimiters do not nest";
const NO_SKELETON: &str = "closing the prefix's open constructs leaves other diagnostics";
const OTHER_SOURCES: &str = "another source has diagnostics once the prefix is truncated";
const NO_FILL: &str = "no literal or exact fit fills an open position";
const WITNESS_FAILED: &str = "the structural completion does not check cleanly";
const LEXICAL: &str =
    "a lexical rule rejects this text, and appending a suffix cannot change how it lexes";

/// Lexical diagnostics whose text is wrong wherever it stands outside a string.
const UNREPAIRABLE: &[&str] = &[
    "no-semicolons",
    "no-increment",
    "no-decrement",
    "no-block-comments",
    "no-path-colons",
    "invalid-character",
    "hidden-character",
];

const ARM: &str = "_ => ";

type Decision = (
    PrefixVerdict,
    Option<String>,
    Option<PrefixArgument>,
    Option<&'static str>,
);

/// Each slot's text, `None` for a match arm the match does not need, and the
/// `let _ =` uses each block owes its prefix bindings.
type Plan = (Vec<Option<String>>, Vec<(usize, String)>);

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PrefixVerdict {
    Possible,
    Impossible,
    Unknown,
}

#[derive(Debug, serde::Serialize)]
pub struct PrefixSource {
    pub file: String,
    pub revision: u64,
}

/// The fixed inputs an answer holds for: the prefix is the file's bytes before
/// `offset` at `revision`; every source listed stays exactly as published.
#[derive(Debug, serde::Serialize)]
pub struct PrefixScope {
    pub entry: String,
    pub file: String,
    pub offset: u32,
    pub revision: u64,
    pub sources: Vec<PrefixSource>,
}

/// A diagnostic inside the prefix that no appended suffix can remove.
#[derive(Debug, serde::Serialize)]
pub struct PrefixArgument {
    pub reason: &'static str,
    pub diagnostic: FileDiagnostic,
}

#[derive(Debug, serde::Serialize)]
pub struct PrefixTypability {
    pub verdict: PrefixVerdict,
    /// For `possible`: the suffix that, appended to the prefix, checks with no
    /// diagnostics and no hole.
    pub witness: Option<String>,
    /// For `impossible`.
    pub argument: Option<PrefixArgument>,
    /// For `unknown`: the limit the query met.
    pub reason: Option<&'static str>,
    pub scope: PrefixScope,
    pub profile: TransitionProfile,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    Paren,
    Bracket,
    Block { at: u32 },
    Arms { at: u32 },
    Text,
    Interpolation,
}

struct Shape {
    frames: Vec<Open>,
    capacity: u64,
    operand: bool,
    comment: bool,
}

/// Where the skeleton writes a `???`: the dangling operand, a block's tail, or a
/// catch-all match arm.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Operand,
    Tail(usize),
    Arm(usize),
}

/// A completed plan: each slot's text, `None` for a match arm the match does
/// not need, and the `let _ =` uses each block owes its prefix bindings.
struct Filled<'values> {
    values: &'values [Option<String>],
    uses: &'values [(usize, String)],
}

struct Writer<'meter> {
    meter: &'meter dyn Budget,
    offset: u32,
    text: OwnedText,
    written: usize,
    slots: Vec<u32>,
    capacity: u64,
    filled: Option<Filled<'meter>>,
}

impl Writer<'_> {
    fn push(&mut self, value: &str) -> Result<(), CompilerError> {
        self.text.append(self.meter, value)?;
        self.written = self
            .written
            .checked_add(value.len())
            .ok_or_else(|| self.meter.overflow_error())
            .map_err(|error| self.meter.stop_error(error))?;
        Ok(())
    }

    fn arm_needed(&self) -> bool {
        match &self.filled {
            Some(filled) => filled
                .values
                .get(self.slots.len())
                .is_some_and(Option::is_some),
            None => true,
        }
    }

    fn skip(&mut self) -> Result<(), CompilerError> {
        let meter = self.meter;
        let required = self
            .slots
            .len()
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?;
        admit_collection_growth(meter, self.capacity, required)?;
        reserve_vec(meter, &mut self.slots, &mut self.capacity, required)?;
        meter.admit_retirement(1)?;
        self.slots.push(self.offset);
        Ok(())
    }

    fn slot(&mut self) -> Result<(), CompilerError> {
        let meter = self.meter;
        let start = u32::try_from(self.written)
            .ok()
            .and_then(|written| self.offset.checked_add(written))
            .ok_or_else(|| meter.overflow_error())?;
        let index = self.slots.len();
        let required = index.checked_add(1).ok_or_else(|| meter.overflow_error())?;
        admit_collection_growth(meter, self.capacity, required)?;
        reserve_vec(meter, &mut self.slots, &mut self.capacity, required)?;
        meter.admit_retirement(1)?;
        self.slots.push(start);
        match self.filled.as_ref().map(|filled| filled.values.get(index)) {
            Some(Some(Some(value))) => {
                let value = value.as_str();
                self.text.append(meter, value)?;
                self.written = self
                    .written
                    .checked_add(value.len())
                    .ok_or_else(|| meter.overflow_error())?;
                Ok(())
            }
            Some(_) => Err(meter.stop_error(CompilerError::Invalidated)),
            None => self.push(HOLE),
        }
    }

    fn uses(&mut self, frame: usize) -> Result<(), CompilerError> {
        let Some(filled) = self.filled.as_ref() else {
            return Ok(());
        };
        let uses = filled.uses;
        for (owner, name) in uses {
            self.meter.work(1)?;
            if *owner == frame {
                self.push("let _ = ")?;
                self.push(name)?;
                self.push("\n")?;
            }
        }
        Ok(())
    }
}

/// A prefix binding the completion must still use.
struct Unused {
    name: String,
    ty: String,
    from: u32,
    over: Span,
}

impl Session {
    /// Answers whether the bytes of `file` before `offset` extend to a
    /// well-typed program, holding every other input of `expected_revision`.
    pub fn prefix_typability_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        expected_revision: u64,
    ) -> Result<Option<PrefixTypability>, CompilerError> {
        request.poll()?;
        let Some(revision) = self.revision_with_request(request, file)? else {
            return Ok(None);
        };
        if revision != expected_revision {
            return Err(request.fail(CompilerError::Invalidated));
        }
        let index = self
            .index_of_with_request(request, file)?
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        let source = &self.modules[index].source;
        let at = offset as usize;
        if at > source.len() || !source.is_char_boundary(at) {
            request.poll()?;
            return Ok(None);
        }
        let (verdict, witness, argument, reason) = self.decide(request, index, offset)?;
        let scope = self.prefix_scope(request, index, offset, revision)?;
        let meter = request.control();
        admit_aggregate_owner(meter)?;
        let profile = TransitionProfile {
            accounting_version: ACCOUNTING_VERSION,
            limits: meter.limits(),
        };
        admit_aggregate_owner(meter)?;
        meter.poll()?;
        Ok(Some(PrefixTypability {
            verdict,
            witness,
            argument,
            reason,
            scope,
            profile,
        }))
    }

    /// The same question at an editor's zero-based line and UTF-16 column.
    pub fn prefix_typability_utf16_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        at: At,
        expected_revision: u64,
    ) -> Result<Option<PrefixTypability>, CompilerError> {
        let Some(positions) = self.view().positions_with_request(request, file)? else {
            return Ok(None);
        };
        let offset = positions.utf16_offset(at.line, at.column);
        positions.retire_with_request(request)?;
        match offset? {
            Some(offset) => {
                self.prefix_typability_with_request(request, file, offset, expected_revision)
            }
            None => Ok(None),
        }
    }

    fn decide(
        &self,
        request: &CompilerRequest,
        index: usize,
        offset: u32,
    ) -> Result<Decision, CompilerError> {
        let unknown = |reason| Ok((PrefixVerdict::Unknown, None, None, Some(reason)));
        if let Some(reason) = self.outside_fragment(request, index, offset)? {
            return unknown(reason);
        }
        let module = &self.modules[index];
        let prefix = &module.source[..offset as usize];
        let lexed = crate::syntax::lex_with_request(request, prefix)?;
        let decided = (|| {
            if let Some(argument) = self.lexical_argument(request, index, &lexed)? {
                return Ok((PrefixVerdict::Impossible, None, Some(argument), None));
            }
            for token in &lexed.tokens {
                request.work(1)?;
                if token.kind == TokenKind::Hole {
                    return unknown(HOLE_IN_PREFIX);
                }
            }
            let Some(shape) = prefix_shape(request.control(), &lexed.tokens)? else {
                return unknown(UNBALANCED);
            };
            let found = self.search(request, index, offset, &shape);
            let retired = crate::compiler_control::materialize::retire_collection(
                request.control(),
                shape.frames.iter(),
                shape.capacity != 0,
                |meter, _| meter.work(1),
            );
            let found = found?;
            retired?;
            Ok(match found {
                Ok(witness) => (PrefixVerdict::Possible, Some(witness), None, None),
                Err(reason) => (PrefixVerdict::Unknown, None, None, Some(reason)),
            })
        })();
        lexed.retire_with_request(request)?;
        decided
    }

    fn prefix_scope(
        &self,
        request: &CompilerRequest,
        index: usize,
        offset: u32,
        revision: u64,
    ) -> Result<PrefixScope, CompilerError> {
        let meter = request.control();
        let mut sources = Vec::new();
        let mut capacity = 0;
        for (module, revision) in self.modules.iter().zip(&self.revisions) {
            meter.work(1)?;
            if module.is_standard() {
                continue;
            }
            admit_aggregate_owner(meter)?;
            let row = PrefixSource {
                file: copy_owned_text(meter, &module.path)?,
                revision: *revision,
            };
            meter.admit_retirement(1)?;
            push_prepaid(meter, &mut sources, &mut capacity, row)?;
        }
        admit_aggregate_owner(meter)?;
        Ok(PrefixScope {
            entry: copy_owned_text(meter, &self.modules[self.entry].path)?,
            file: copy_owned_text(meter, &self.modules[index].path)?,
            offset,
            revision,
            sources,
        })
    }

    fn outside_fragment(
        &self,
        request: &CompilerRequest,
        index: usize,
        offset: u32,
    ) -> Result<Option<&'static str>, CompilerError> {
        let meter = request.control();
        let Some((item, body)) =
            projection::context::body_spans_at(meter, self.view(), index, offset)?
        else {
            return Ok(Some(OUTSIDE_FRAGMENT));
        };
        let module = &self.modules[index];
        let mut imports_after = false;
        let mut import_spans = Vec::new();
        let mut import_capacity = 0;
        for item in &module.ast().items {
            meter.work(1)?;
            if let ast::Item::Import(import) = item {
                imports_after |= import.span.end > offset;
                let required = import_spans
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| meter.overflow_error())?;
                admit_collection_growth(meter, import_capacity, required)?;
                reserve_vec(meter, &mut import_spans, &mut import_capacity, required)?;
                meter.admit_retirement(1)?;
                import_spans.push(import.span);
            }
        }
        let overlaps = |span: Span, other: Span| span.start < other.end && other.start < span.end;
        let mut header = false;
        let mut imports = false;
        crate::syntax::visit_with_budget(meter, &module.lexed, &module.parsed, |diagnostic| {
            meter.work(1)?;
            if diagnostic.severity == crate::diagnostics::Severity::Error {
                header |= overlaps(diagnostic.span, Span::new(item.start, body.start + 1));
                for span in &import_spans {
                    meter.work(1)?;
                    imports |= overlaps(diagnostic.span, *span);
                }
            }
            Ok(())
        })?;
        for diagnostic in &self.checked.module_tables[index].diagnostics {
            meter.work(1)?;
            if diagnostic.severity == crate::diagnostics::Severity::Error {
                for span in &import_spans {
                    meter.work(1)?;
                    imports |= overlaps(diagnostic.span, *span);
                }
            }
        }
        crate::compiler_control::materialize::retire_collection(
            meter,
            import_spans.iter(),
            import_capacity != 0,
            |meter, _| meter.work(1),
        )?;
        meter.poll()?;
        Ok(if header {
            Some(INCOMPLETE_HEADER)
        } else if imports {
            Some(UNRESOLVED_IMPORTS)
        } else if imports_after {
            Some(DROPPED_IMPORT)
        } else {
            None
        })
    }

    /// A lexical diagnostic outside every string, ended by a later newline of
    /// the prefix: lexing is left to right, so no suffix reaches it.
    fn lexical_argument(
        &self,
        request: &CompilerRequest,
        index: usize,
        lexed: &crate::syntax::lexer::Lexed,
    ) -> Result<Option<PrefixArgument>, CompilerError> {
        let meter = request.control();
        let mut last_newline = None;
        let mut depth = 0usize;
        for token in &lexed.tokens {
            meter.work(1)?;
            match token.kind {
                TokenKind::StringOpen | TokenKind::HoleOpen => depth += 1,
                TokenKind::StringClose | TokenKind::HoleClose => depth = depth.saturating_sub(1),
                TokenKind::Newline if depth == 0 => last_newline = Some(token.span.start),
                _ => {}
            }
        }
        let Some(last_newline) = last_newline else {
            return Ok(None);
        };
        for diagnostic in &lexed.diagnostics {
            meter.work(1)?;
            if diagnostic.span.end > last_newline
                || !UNREPAIRABLE.contains(&diagnostic.code)
                || string_depth_at(meter, &lexed.tokens, diagnostic.span.start)? != 0
            {
                continue;
            }
            let location = projection::Projection::run(self, request, |projection| {
                projection.locate(index, diagnostic.span)
            })?;
            let diagnostic = crate::compiler_control::diagnostics::copy(meter, diagnostic)?;
            return Ok(Some(PrefixArgument {
                reason: LEXICAL,
                diagnostic: FileDiagnostic {
                    file: location.file,
                    start: location.start,
                    end: location.end,
                    diagnostic,
                },
            }));
        }
        meter.poll()?;
        Ok(None)
    }

    /// Completes the prefix structurally and keeps the completion only when
    /// the batch check accepts it cleanly. The published program's types plan
    /// the first completion; a closed skeleton with holes plans another only
    /// when no plan is predicted or the predicted completion is rejected.
    fn search(
        &self,
        request: &CompilerRequest,
        index: usize,
        offset: u32,
        shape: &Shape,
    ) -> Result<Result<String, &'static str>, CompilerError> {
        let meter = request.control();
        let module = &self.modules[index];
        let prefix = &module.source[..offset as usize];
        let role = self.speculation_role_with_request(request, index, offset, "prefix")?;
        let accepts = |completion: &str| {
            self.with_candidate(
                request,
                &role,
                self.entry,
                |candidate, module| {
                    candidate_source(request, candidate == index, module, prefix, completion)
                },
                |view| program_is_clean(request, view),
            )
        };
        let rejected = match self.predict(request, index, offset, shape)? {
            Some(plan) => {
                let completion = complete(meter, shape, offset, plan)?;
                match accepts(&completion) {
                    Ok(true) => return Ok(Ok(completion)),
                    Ok(false) => Some(completion),
                    Err(error) => {
                        retire_owned_text(meter, completion)?;
                        return Err(error);
                    }
                }
            }
            None => None,
        };
        let found = (|| {
            let plan = match self.skeleton_plan(request, &role, index, offset, shape)? {
                Ok(plan) => plan,
                Err(reason) => return Ok(Err(reason)),
            };
            let completion = complete(meter, shape, offset, plan)?;
            let repeated = match &rejected {
                Some(rejected) => text_eq(meter, rejected, &completion)?,
                None => false,
            };
            let clean = if repeated {
                Ok(false)
            } else {
                accepts(&completion)
            };
            match clean {
                Ok(true) => Ok(Ok(completion)),
                Ok(false) => {
                    retire_owned_text(meter, completion)?;
                    Ok(Err(WITNESS_FAILED))
                }
                Err(error) => {
                    retire_owned_text(meter, completion)?;
                    Err(error)
                }
            }
        })();
        if let Some(rejected) = rejected {
            retire_owned_text(meter, rejected)?;
        }
        found
    }

    /// The plan a clean published program predicts. Each slot takes the type
    /// the published program gives the code standing in that slot's place,
    /// which is what the skeleton's hole there expects wherever the prefix
    /// types alike in both. `None` when a slot has no counterpart or literal.
    fn predict(
        &self,
        request: &CompilerRequest,
        index: usize,
        offset: u32,
        shape: &Shape,
    ) -> Result<Option<Plan>, CompilerError> {
        let meter = request.control();
        let mut flagged = false;
        for (module, tables) in self.modules.iter().zip(&self.checked.module_tables) {
            meter.work(1)?;
            flagged |= !tables.diagnostics.is_empty() || !tables.holes.is_empty();
            crate::syntax::visit_with_budget(meter, &module.lexed, &module.parsed, |_| {
                flagged = true;
                Ok(())
            })?;
        }
        if flagged {
            meter.poll()?;
            return Ok(None);
        }
        let Some((_, body)) =
            projection::context::body_spans_at(meter, self.view(), index, offset)?
        else {
            return Ok(None);
        };
        let ast = self.modules[index].ast();
        let tables = &self.checked.module_tables[index];
        let mut fills = Vec::new();
        let mut fill_capacity = 0;
        let mut probes = Vec::new();
        let mut probe_capacity = 0;
        let mut unused = Vec::new();
        let mut unused_capacity = 0;
        let mut operand = None;
        let predicted = projection::Projection::run(self, request, |projection| {
            let type_of = |expr: ExprId| -> Result<Option<String>, CompilerError> {
                meter.lookup(4)?;
                match tables.expr_tys.get(&expr) {
                    Some(ty) => projection.show(ty).map(Some),
                    None => Ok(None),
                }
            };
            for slot in slots(shape) {
                meter.work(1)?;
                let (fill, probe) = match slot {
                    Slot::Operand => {
                        let Some(expr) = operand_at(meter, ast, offset)? else {
                            return Ok(None);
                        };
                        let Some(ty) = type_of(expr)? else {
                            return Ok(None);
                        };
                        let literal = literal_for(slot, &ty);
                        operand = Some(ty);
                        let Some(literal) = literal else {
                            return Ok(None);
                        };
                        (Some(copy_owned_text(meter, literal)?), offset)
                    }
                    Slot::Tail(frame) => {
                        let Some(Open::Block { at }) = shape.frames.get(frame).copied() else {
                            return Err(meter.stop_error(CompilerError::Invalidated));
                        };
                        let Some((block, statements)) = block_at(meter, ast, at)? else {
                            return Ok(None);
                        };
                        let progress = progress_point(meter, shape, frame, offset)?;
                        let supplied = match last_expression(meter, ast, statements, progress)? {
                            Some(expr) => match type_of(expr)? {
                                Some(ty) => {
                                    let valued = ty != "()";
                                    retire_owned_text(meter, ty)?;
                                    valued
                                }
                                None => false,
                            },
                            None => false,
                        };
                        let literal = if supplied {
                            Some("")
                        } else {
                            let Some(ty) = type_of(block)? else {
                                return Ok(None);
                            };
                            let literal = literal_for(slot, &ty);
                            retire_owned_text(meter, ty)?;
                            literal
                        };
                        let Some(literal) = literal else {
                            return Ok(None);
                        };
                        let end = ast.expr(block).span.end.saturating_sub(1);
                        (Some(copy_owned_text(meter, literal)?), end)
                    }
                    Slot::Arm(frame) => {
                        let Some(Open::Arms { at }) = shape.frames.get(frame).copied() else {
                            return Err(meter.stop_error(CompilerError::Invalidated));
                        };
                        let Some((matched, arms)) = match_at(meter, ast, at)? else {
                            return Ok(None);
                        };
                        let mut needed = false;
                        for arm in arms {
                            meter.work(1)?;
                            needed |= ast.pat(arm.pat).span.start >= offset;
                        }
                        let fill = if needed {
                            let Some(ty) = type_of(matched)? else {
                                return Ok(None);
                            };
                            let literal = literal_for(slot, &ty);
                            retire_owned_text(meter, ty)?;
                            let Some(literal) = literal else {
                                return Ok(None);
                            };
                            Some(copy_owned_text(meter, literal)?)
                        } else {
                            None
                        };
                        (fill, at)
                    }
                };
                meter.admit_retirement(1)?;
                push_prepaid(meter, &mut fills, &mut fill_capacity, fill)?;
                meter.admit_retirement(1)?;
                push_prepaid(meter, &mut probes, &mut probe_capacity, probe)?;
            }
            let used = referenced_before(meter, ast, tables, body.start, offset)?;
            let collected = (|| -> Result<(), CompilerError> {
                for binding in &tables.bindings {
                    meter.work(1)?;
                    if binding.parameter
                        || binding.name.starts_with('_')
                        || binding.decl.start < body.start
                        || binding.decl.end > offset
                        || contains_span(meter, &used, binding.decl)?
                        || is_linear(meter, ast, tables, binding.decl)?
                    {
                        continue;
                    }
                    let found = Unused {
                        name: copy_owned_text(meter, &binding.name)?,
                        ty: projection.show(&binding.ty)?,
                        from: binding.visible_from,
                        over: binding.over,
                    };
                    meter.admit_retirement(1)?;
                    push_prepaid(meter, &mut unused, &mut unused_capacity, found)?;
                }
                Ok(())
            })();
            retire_offsets(meter, used)?;
            collected?;
            place_uses(
                meter,
                shape,
                &probes,
                operand.as_deref(),
                &unused,
                &mut fills,
            )
        });
        let retired = retire_offsets(meter, probes)
            .and_then(|()| retire_unused(meter, unused))
            .and_then(|()| match operand {
                Some(operand) => retire_owned_text(meter, operand),
                None => meter.poll(),
            });
        match predicted {
            Ok(Some(uses)) => {
                retired?;
                Ok(Some((fills, uses)))
            }
            Ok(None) => {
                retired?;
                retire_texts(meter, fills)?;
                Ok(None)
            }
            Err(error) => {
                if retired.is_ok() {
                    retire_texts(meter, fills)?;
                }
                Err(error)
            }
        }
    }

    /// Checks the prefix closed with `???` at every slot and plans the fills
    /// from what the checker reports there.
    fn skeleton_plan(
        &self,
        request: &CompilerRequest,
        role: &AnalysisRole,
        index: usize,
        offset: u32,
        shape: &Shape,
    ) -> Result<Result<Plan, &'static str>, CompilerError> {
        let meter = request.control();
        let module = &self.modules[index];
        let file = module.path.as_str();
        let prefix = &module.source[..offset as usize];
        let (skeleton, holes) = render(meter, shape, offset, None)?;
        let plan = self.with_candidate(
            request,
            role,
            self.entry,
            |candidate, module| {
                candidate_source(request, candidate == index, module, prefix, &skeleton)
            },
            |view| plan_fills(request, view, index, file, offset, shape, &holes),
        );
        retire_owned_text(meter, skeleton)?;
        retire_offsets(meter, holes)?;
        plan
    }
}

fn slots(shape: &Shape) -> impl Iterator<Item = Slot> + '_ {
    shape.operand.then_some(Slot::Operand).into_iter().chain(
        shape
            .frames
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(frame, open)| match open {
                Open::Block { .. } => Some(Slot::Tail(frame)),
                Open::Arms { .. } => Some(Slot::Arm(frame)),
                _ => None,
            }),
    )
}

/// The constructs the prefix leaves open, innermost last, or `None` when its
/// closers do not match its openers.
fn prefix_shape(budget: &dyn Budget, tokens: &[Token]) -> Result<Option<Shape>, CompilerError> {
    let mut shape = Shape {
        frames: Vec::new(),
        capacity: 0,
        operand: false,
        comment: false,
    };
    let mut pending_match = None;
    let mut last = None;
    let mut last_significant = None;
    for token in tokens {
        budget.work(1)?;
        let opened = match token.kind {
            TokenKind::LParen => Some(Open::Paren),
            TokenKind::LBracket => Some(Open::Bracket),
            TokenKind::LBrace if pending_match == Some(shape.frames.len()) => {
                pending_match = None;
                Some(Open::Arms {
                    at: token.span.start,
                })
            }
            TokenKind::LBrace => Some(Open::Block {
                at: token.span.start,
            }),
            TokenKind::StringOpen => Some(Open::Text),
            TokenKind::HoleOpen => Some(Open::Interpolation),
            _ => None,
        };
        if let Some(opened) = opened {
            let required = shape
                .frames
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            admit_collection_growth(budget, shape.capacity, required)?;
            reserve_vec(budget, &mut shape.frames, &mut shape.capacity, required)?;
            budget.admit_retirement(1)?;
            shape.frames.push(opened);
        }
        let closes = match token.kind {
            TokenKind::RParen => Some(matches!(shape.frames.last(), Some(Open::Paren))),
            TokenKind::RBracket => Some(matches!(shape.frames.last(), Some(Open::Bracket))),
            TokenKind::RBrace => Some(matches!(
                shape.frames.last(),
                Some(Open::Block { .. } | Open::Arms { .. })
            )),
            TokenKind::StringClose => Some(matches!(shape.frames.last(), Some(Open::Text))),
            TokenKind::HoleClose => Some(matches!(shape.frames.last(), Some(Open::Interpolation))),
            _ => None,
        };
        match closes {
            Some(true) => {
                budget.work(1)?;
                shape.frames.pop();
            }
            Some(false) => {
                retire_shape(budget, &shape)?;
                return Ok(None);
            }
            None => {}
        }
        if token.kind == TokenKind::Match {
            pending_match = Some(shape.frames.len());
        }
        if !matches!(
            token.kind,
            TokenKind::Eof | TokenKind::StringRejected | TokenKind::HoleRejected
        ) {
            last = Some(token.kind);
            if !matches!(
                token.kind,
                TokenKind::Whitespace
                    | TokenKind::Newline
                    | TokenKind::Comment
                    | TokenKind::DocComment
            ) {
                last_significant = Some(token.kind);
            }
        }
    }
    shape.operand = last_significant.is_some_and(expects_operand);
    shape.comment = matches!(last, Some(TokenKind::Comment | TokenKind::DocComment));
    budget.poll()?;
    Ok(Some(shape))
}

fn string_depth_at(
    budget: &dyn Budget,
    tokens: &[Token],
    offset: u32,
) -> Result<usize, CompilerError> {
    let mut depth = 0usize;
    for token in tokens {
        budget.work(1)?;
        if token.span.start >= offset {
            break;
        }
        match token.kind {
            TokenKind::StringOpen | TokenKind::HoleOpen => depth += 1,
            TokenKind::StringClose | TokenKind::HoleClose => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(depth)
}

fn candidate_source(
    request: &CompilerRequest,
    selected: bool,
    module: &ModuleData,
    prefix: &str,
    suffix: &str,
) -> Result<Option<(String, String, String)>, CompilerError> {
    if !selected {
        return Ok(None);
    }
    let meter = request.control();
    let mut source = OwnedText::default();
    source.append(meter, prefix)?;
    source.append(meter, suffix)?;
    Ok(Some((
        copy_temporary_text(meter, &module.name)?,
        copy_temporary_text(meter, &module.path)?,
        source.into_inner(),
    )))
}

fn program_is_clean(
    request: &CompilerRequest,
    view: ProgramView<'_>,
) -> Result<bool, CompilerError> {
    let meter = request.control();
    let mut clean = true;
    visit_program_diagnostics(meter, view, |_, _| {
        clean = false;
        Ok(())
    })?;
    for tables in &view.checked.module_tables {
        meter.work(1)?;
        clean &= tables.holes.is_empty();
    }
    Ok(clean)
}

/// Renders a plan's completion and releases the plan.
fn complete(
    budget: &dyn Budget,
    shape: &Shape,
    offset: u32,
    (fills, uses): Plan,
) -> Result<String, CompilerError> {
    let filled = Filled {
        values: &fills,
        uses: &uses,
    };
    let rendered = render(budget, shape, offset, Some(filled));
    let retired = retire_texts(budget, fills).and_then(|()| retire_uses(budget, uses));
    let (completion, holes) = rendered?;
    retired?;
    retire_offsets(budget, holes)?;
    Ok(completion)
}

/// The widest published expression that starts exactly at `offset`: the code
/// standing where the dangling operand goes.
fn operand_at(
    budget: &dyn Budget,
    ast: &ast::Module,
    offset: u32,
) -> Result<Option<ExprId>, CompilerError> {
    let mut best: Option<(ExprId, u32)> = None;
    for (item, expr) in ast.exprs.iter().enumerate() {
        budget.work(1)?;
        let span = expr.span;
        if span.start == offset && span.end > offset && best.is_none_or(|(_, end)| span.end > end) {
            best = Some((expr_id(budget, item)?, span.end));
        }
    }
    budget.poll()?;
    Ok(best.map(|(id, _)| id))
}

/// What fills a slot whose hole expects `expected` without ranking fits:
/// nothing where a block's tail needs no value, or a literal of a built-in
/// type. An unconstrained hole renders as `_`, and a part an earlier error
/// marked as `{error}`; the batch check of the completion, not this choice,
/// decides whether a fill is right.
fn literal_for(slot: Slot, expected: &str) -> Option<&'static str> {
    let unconstrained = expected == "_" || expected.contains("{error}");
    match expected {
        _ if matches!(slot, Slot::Tail(_)) && (unconstrained || expected == "()") => Some(""),
        "Never" if matches!(slot, Slot::Tail(_)) => Some(""),
        _ if unconstrained && matches!(slot, Slot::Operand) => Some("0"),
        _ if unconstrained => Some("()"),
        "()" | "Never" => Some("()"),
        "Int" => Some("0"),
        "Float" => Some("0.0"),
        "Bool" => Some("false"),
        "String" => Some("\"\""),
        _ if expected.starts_with("List<") => Some("[]"),
        _ if expected.starts_with("Option<") => Some("None"),
        _ => None,
    }
}

/// The published block whose `{` is at `at`.
fn block_at<'ast>(
    budget: &dyn Budget,
    ast: &'ast ast::Module,
    at: u32,
) -> Result<Option<(ExprId, &'ast ast::Block)>, CompilerError> {
    for (item, expr) in ast.exprs.iter().enumerate() {
        budget.work(1)?;
        if let ast::ExprKind::Block(block) = &expr.kind
            && expr.span.start == at
        {
            return Ok(Some((expr_id(budget, item)?, block)));
        }
    }
    budget.poll()?;
    Ok(None)
}

/// Where the prefix leaves block `frame`: the next open block or match inside
/// it, or the end of the prefix.
fn progress_point(
    budget: &dyn Budget,
    shape: &Shape,
    frame: usize,
    offset: u32,
) -> Result<u32, CompilerError> {
    for open in shape.frames.iter().skip(frame + 1) {
        budget.work(1)?;
        if let Open::Block { at } | Open::Arms { at } = open {
            return Ok(*at);
        }
    }
    Ok(offset)
}

/// The expression the last statement of `block` begun before `progress` is,
/// if it is one: the value a completion leaves at the block's end.
fn last_expression(
    budget: &dyn Budget,
    ast: &ast::Module,
    block: &ast::Block,
    progress: u32,
) -> Result<Option<ExprId>, CompilerError> {
    let mut last = None;
    for statement in &block.stmts {
        budget.work(1)?;
        if statement.span.start < progress {
            last = Some(match statement.kind {
                ast::StmtKind::Expr(expr) => Some(expr),
                _ => None,
            });
        }
    }
    if let Some(tail) = block.tail
        && ast.expr(tail).span.start < progress
    {
        last = Some(Some(tail));
    }
    Ok(last.flatten())
}

/// The published `match` whose arms open at `at`.
fn match_at<'ast>(
    budget: &dyn Budget,
    ast: &'ast ast::Module,
    at: u32,
) -> Result<Option<(ExprId, &'ast [ast::MatchArm])>, CompilerError> {
    let mut best: Option<(ExprId, &[ast::MatchArm], u32)> = None;
    for (item, expr) in ast.exprs.iter().enumerate() {
        budget.work(1)?;
        let span = expr.span;
        if let ast::ExprKind::Match {
            arms,
            source: ast::MatchSource::Match,
            ..
        } = &expr.kind
            && span.start < at
            && at < span.end
            && best.is_none_or(|(_, _, width)| span.end - span.start < width)
        {
            best = Some((expr_id(budget, item)?, arms, span.end - span.start));
        }
    }
    budget.poll()?;
    Ok(best.map(|(id, arms, _)| (id, arms)))
}

/// The declarations of the bindings the published body names before `offset`,
/// each name resolved as the innermost visible binding of that name.
fn referenced_before(
    budget: &dyn Budget,
    ast: &ast::Module,
    tables: &crate::check::ModuleTables,
    start: u32,
    offset: u32,
) -> Result<Vec<Span>, CompilerError> {
    let mut used = Vec::new();
    let mut capacity = 0;
    let found = (|| {
        for (item, expr) in ast.exprs.iter().enumerate() {
            budget.work(1)?;
            let ast::ExprKind::Name(name) = &expr.kind else {
                continue;
            };
            if expr.span.start < start || expr.span.end > offset {
                continue;
            }
            budget.lookup(4)?;
            if !matches!(
                tables.name_res.get(&expr_id(budget, item)?),
                Some(crate::check::NameRes::Local(_) | crate::check::NameRes::Capture(_))
            ) {
                continue;
            }
            let at = expr.span.start;
            let mut best: Option<(Span, (u32, u32))> = None;
            for binding in &tables.bindings {
                budget.work(1)?;
                if !text_eq(budget, &binding.name, name)?
                    || binding.visible_from > at
                    || binding.over.start > at
                    || at > binding.over.end
                {
                    continue;
                }
                let key = (binding.over.len(), u32::MAX - binding.decl.start);
                if best.is_none_or(|(_, best_key)| key < best_key) {
                    best = Some((binding.decl, key));
                }
            }
            if let Some((decl, _)) = best {
                budget.admit_retirement(1)?;
                push_prepaid(budget, &mut used, &mut capacity, decl)?;
            }
        }
        Ok(())
    })();
    match found {
        Ok(()) => Ok(used),
        Err(error) => {
            if budget.poll().is_ok() {
                retire_offsets(budget, used)?;
            }
            Err(error)
        }
    }
}

fn contains_span(budget: &dyn Budget, spans: &[Span], span: Span) -> Result<bool, CompilerError> {
    for candidate in spans {
        budget.work(1)?;
        if *candidate == span {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the binding written at `decl` holds a value without `Copy`, which
/// the checker never reports unused.
fn is_linear(
    budget: &dyn Budget,
    ast: &ast::Module,
    tables: &crate::check::ModuleTables,
    decl: Span,
) -> Result<bool, CompilerError> {
    for pattern in tables.linear_pats.keys() {
        budget.work(1)?;
        if ast.pat(*pattern).span == decl {
            return Ok(true);
        }
    }
    Ok(false)
}

fn retire_offsets<T>(budget: &dyn Budget, values: Vec<T>) -> Result<(), CompilerError> {
    let allocated = values.capacity() != 0;
    crate::compiler_control::materialize::retire_collection(
        budget,
        values.iter(),
        allocated,
        |budget, _| budget.work(1),
    )
}

/// Gives each binding the completion must use a place: `let _ = name` at the
/// innermost block tail the binding is visible at, or else the dangling
/// operand when the binding has the operand's type. `probes` holds, per slot,
/// the position where visibility is asked. `None` when a binding has no place.
fn place_uses(
    budget: &dyn Budget,
    shape: &Shape,
    probes: &[u32],
    operand: Option<&str>,
    unused: &[Unused],
    fills: &mut [Option<String>],
) -> Result<Option<Vec<(usize, String)>>, CompilerError> {
    let mut uses = Vec::new();
    let mut capacity = 0;
    let mut operand_taken = false;
    let placed = (|| {
        for binding in unused {
            budget.work(1)?;
            let visible =
                |at: u32| binding.from <= at && binding.over.start <= at && at <= binding.over.end;
            let mut tail = None;
            for (slot, at) in slots(shape).zip(probes) {
                budget.work(1)?;
                if let Slot::Tail(frame) = slot
                    && visible(*at)
                {
                    tail = Some(frame);
                    break;
                }
            }
            if let Some(frame) = tail {
                let name = copy_owned_text(budget, &binding.name)?;
                budget.admit_retirement(1)?;
                push_prepaid(budget, &mut uses, &mut capacity, (frame, name))?;
                continue;
            }
            let typed = match operand {
                Some(operand) => text_eq(budget, operand, &binding.ty)?,
                None => false,
            };
            if !shape.operand
                || operand_taken
                || !typed
                || !probes.first().is_some_and(|at| visible(*at))
            {
                return Ok(false);
            }
            let Some(fill) = fills.first_mut() else {
                return Err(budget.stop_error(CompilerError::Invalidated));
            };
            let name = copy_owned_text(budget, &binding.name)?;
            if let Some(previous) = fill.replace(name) {
                retire_owned_text(budget, previous)?;
            }
            operand_taken = true;
        }
        Ok(true)
    })();
    match placed {
        Ok(true) => Ok(Some(uses)),
        Ok(false) => {
            retire_uses(budget, uses)?;
            Ok(None)
        }
        Err(error) => {
            if budget.poll().is_ok() {
                retire_uses(budget, uses)?;
            }
            Err(error)
        }
    }
}

fn retire_unused(budget: &dyn Budget, values: Vec<Unused>) -> Result<(), CompilerError> {
    let allocated = values.capacity() != 0;
    crate::compiler_control::materialize::retire_collection(
        budget,
        values.iter(),
        allocated,
        |budget, value| {
            retire_text(budget, &value.name).and_then(|()| retire_text(budget, &value.ty))
        },
    )
}

fn retire_texts(budget: &dyn Budget, values: Vec<Option<String>>) -> Result<(), CompilerError> {
    let allocated = values.capacity() != 0;
    crate::compiler_control::materialize::retire_collection(
        budget,
        values.iter(),
        allocated,
        |budget, value| match value {
            Some(value) => retire_text(budget, value),
            None => budget.poll(),
        },
    )
}

/// The suffix that closes every open construct, with `???` at each slot, or
/// with the fills and binding uses of a completed plan, and the offset of each
/// slot's text in the candidate module.
fn render(
    budget: &dyn Budget,
    shape: &Shape,
    offset: u32,
    filled: Option<Filled<'_>>,
) -> Result<(String, Vec<u32>), CompilerError> {
    let mut writer = Writer {
        meter: budget,
        offset,
        text: OwnedText::default(),
        written: 0,
        slots: Vec::new(),
        capacity: 0,
        filled,
    };
    if shape.comment {
        writer.push("\n")?;
    }
    if shape.operand {
        writer.push(" ")?;
        writer.slot()?;
    }
    for (frame, open) in shape.frames.iter().enumerate().rev() {
        budget.work(1)?;
        match open {
            Open::Paren => writer.push(")")?,
            Open::Bracket => writer.push("]")?,
            Open::Text => writer.push("\"")?,
            Open::Interpolation => writer.push("}")?,
            Open::Block { .. } => {
                writer.push("\n")?;
                writer.uses(frame)?;
                writer.slot()?;
                writer.push("\n}")?;
            }
            Open::Arms { .. } => {
                if writer.arm_needed() {
                    writer.push("\n")?;
                    writer.push(ARM)?;
                    writer.slot()?;
                } else {
                    writer.skip()?;
                }
                writer.push("\n}")?;
            }
        }
    }
    budget.poll()?;
    Ok((writer.text.into_inner(), writer.slots))
}

/// Reads the skeleton's checked holes and diagnostics: the fills, and where
/// the completion uses each prefix binding the checker reports unused.
fn plan_fills(
    request: &CompilerRequest,
    view: ProgramView<'_>,
    index: usize,
    file: &str,
    offset: u32,
    shape: &Shape,
    holes: &[u32],
) -> Result<Result<Plan, &'static str>, CompilerError> {
    let meter = request.control();
    let mut fills = Vec::new();
    let mut fill_capacity = 0;
    let mut unused = Vec::new();
    let mut unused_capacity = 0;
    let planned = (|| {
        let filled = projection::Projection::run_view(view, request, |projection| {
            for (slot, start) in slots(shape).zip(holes) {
                meter.work(1)?;
                let Some(expected) = projection.written_hole_type(file, start + 1)? else {
                    return Ok(Err(NO_SKELETON));
                };
                meter.work(u64_len(meter, expected.len())?)?;
                let literal = literal_for(slot, &expected);
                retire_owned_text(meter, expected)?;
                let fill = match literal {
                    Some(literal) => Some(copy_owned_text(meter, literal)?),
                    None => {
                        let Some((hole, ty)) = projection.written_hole(file, start + 1)? else {
                            return Ok(Err(NO_SKELETON));
                        };
                        projection::retire_ty(meter, &ty)?;
                        let fill = exact_fit(meter, &hole.fits);
                        hole.retire_with_request(request)?;
                        fill?
                    }
                };
                let Some(fill) = fill else {
                    return Ok(Err(NO_FILL));
                };
                meter.admit_retirement(1)?;
                push_prepaid(meter, &mut fills, &mut fill_capacity, Some(fill))?;
            }
            Ok(Ok(()))
        })?;
        if let Err(reason) = filled {
            return Ok(Err(reason));
        }
        let mut clean = true;
        let mut elsewhere = false;
        let candidate = view.modules[index].source.as_str();
        visit_program_diagnostics(meter, view, |module, diagnostic| {
            meter.work(1)?;
            if module != index {
                elsewhere = true;
                return Ok(());
            }
            let span = diagnostic.span;
            if diagnostic.code == "hole" && holes.contains(&span.start) {
                return Ok(());
            }
            if diagnostic.code == "unused-binding" && span.end <= offset {
                meter.admit_retirement(1)?;
                return push_prepaid(meter, &mut unused, &mut unused_capacity, span);
            }
            for (number, (slot, start)) in slots(shape).zip(holes).enumerate() {
                meter.work(1)?;
                let tail = matches!(slot, Slot::Tail(_))
                    && diagnostic.code == "unused-result"
                    && only_whitespace(meter, candidate, span.end, *start)?;
                let arm = matches!(slot, Slot::Arm(_))
                    && span.start.checked_add(ARM.len() as u32) == Some(*start);
                if tail || arm {
                    let fill = &mut fills[number];
                    if let Some(text) = fill {
                        retire_text(meter, text)?;
                    }
                    *fill = tail.then(String::new);
                    return Ok(());
                }
            }
            clean = false;
            Ok(())
        })?;
        if elsewhere {
            return Ok(Err(OTHER_SOURCES));
        }
        if !clean {
            return Ok(Err(NO_SKELETON));
        }
        let placed = projection::Projection::run_view(view, request, |projection| {
            let operand = match slots(shape).zip(holes).next() {
                Some((Slot::Operand, start)) => projection.written_hole_type(file, start + 1)?,
                _ => None,
            };
            let bindings = unused_bindings(meter, projection, view, index, &unused);
            let placed = match &bindings {
                Ok(bindings) => place_uses(
                    meter,
                    shape,
                    holes,
                    operand.as_deref(),
                    bindings,
                    &mut fills,
                ),
                Err(_) => Ok(None),
            };
            let retired = match operand {
                Some(operand) => retire_owned_text(meter, operand),
                None => meter.poll(),
            };
            let bindings = bindings?;
            retired?;
            retire_unused(meter, bindings)?;
            placed
        })?;
        Ok(placed.ok_or(WITNESS_FAILED))
    })();
    let retired = retire_offsets(meter, unused);
    match planned {
        Ok(Ok(uses)) => {
            retired?;
            Ok(Ok((fills, uses)))
        }
        Ok(Err(reason)) => {
            retired?;
            retire_texts(meter, fills)?;
            Ok(Err(reason))
        }
        Err(error) => {
            if retired.is_ok() {
                retire_texts(meter, fills)?;
            }
            Err(error)
        }
    }
}

fn retire_shape(budget: &dyn Budget, shape: &Shape) -> Result<(), CompilerError> {
    crate::compiler_control::materialize::retire_collection(
        budget,
        shape.frames.iter(),
        shape.capacity != 0,
        |budget, _| budget.work(1),
    )
}

fn expects_operand(kind: TokenKind) -> bool {
    use TokenKind::*;
    matches!(
        kind,
        Plus | Minus
            | Star
            | Slash
            | Percent
            | Eq
            | EqEq
            | BangEq
            | Lt
            | LtEq
            | Gt
            | GtEq
            | Bang
            | AmpAmp
            | PipePipe
            | PlusEq
            | MinusEq
            | StarEq
            | SlashEq
            | PercentEq
            | QuestionQuestion
            | FatArrow
            | Comma
            | LParen
            | LBracket
            | Return
            | In
            | If
            | While
            | Try
            | Assert
            | HoleOpen
            | DotDot
            | DotDotEq
    )
}

fn visit_program_diagnostics(
    budget: &dyn Budget,
    view: ProgramView<'_>,
    mut visit: impl FnMut(usize, &Diagnostic) -> Result<(), CompilerError>,
) -> Result<(), CompilerError> {
    if view.modules.len() > view.checked.module_tables.len() {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    for (index, module) in view.modules.iter().enumerate() {
        budget.work(1)?;
        let syntax = module.syntax_diagnostics_with_budget(budget)?;
        let visited = syntax
            .iter()
            .try_for_each(|diagnostic| visit(index, diagnostic));
        let allocated = syntax.capacity() != 0;
        crate::compiler_control::materialize::retire_collection(
            budget,
            syntax.iter(),
            allocated,
            retire_diagnostic,
        )?;
        visited?;
        for diagnostic in &view.checked.module_tables[index].diagnostics {
            visit(index, diagnostic)?;
        }
    }
    budget.poll()
}

fn retire_uses(budget: &dyn Budget, values: Vec<(usize, String)>) -> Result<(), CompilerError> {
    let allocated = values.capacity() != 0;
    crate::compiler_control::materialize::retire_collection(
        budget,
        values.iter(),
        allocated,
        |budget, (_, name)| retire_text(budget, name),
    )
}

fn expr_id(budget: &dyn Budget, item: usize) -> Result<ExprId, CompilerError> {
    u32::try_from(item)
        .map(ExprId)
        .map_err(|_| budget.overflow_error())
}

/// The first exact fit that needs no hole of its own.
fn exact_fit(budget: &dyn Budget, fits: &[Fit]) -> Result<Option<String>, CompilerError> {
    for fit in fits {
        budget.work(1)?;
        if fit.kind == "exact" && !fit.text.contains(HOLE) {
            return copy_owned_text(budget, &fit.text).map(Some);
        }
    }
    Ok(None)
}

fn only_whitespace(
    budget: &dyn Budget,
    text: &str,
    start: u32,
    end: u32,
) -> Result<bool, CompilerError> {
    let Some(between) = text.get(start as usize..end as usize) else {
        return Ok(false);
    };
    budget.work(u64_len(budget, between.len())?)?;
    Ok(between.chars().all(char::is_whitespace))
}

/// The skeleton's bindings declared at `spans`, with their types.
fn unused_bindings(
    budget: &dyn Budget,
    projection: &projection::Projection<'_, '_>,
    view: ProgramView<'_>,
    index: usize,
    spans: &[Span],
) -> Result<Vec<Unused>, CompilerError> {
    let mut found = Vec::new();
    let mut capacity = 0;
    let collected = (|| {
        for span in spans {
            budget.work(1)?;
            for binding in &view.checked.module_tables[index].bindings {
                budget.work(1)?;
                if binding.decl != *span {
                    continue;
                }
                let unused = Unused {
                    name: copy_owned_text(budget, &binding.name)?,
                    ty: projection.show(&binding.ty)?,
                    from: binding.visible_from,
                    over: binding.over,
                };
                budget.admit_retirement(1)?;
                push_prepaid(budget, &mut found, &mut capacity, unused)?;
                break;
            }
        }
        Ok(())
    })();
    match collected {
        Ok(()) => Ok(found),
        Err(error) => {
            if budget.poll().is_ok() {
                retire_unused(budget, found)?;
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests;

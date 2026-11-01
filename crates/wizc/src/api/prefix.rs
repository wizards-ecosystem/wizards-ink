//! Whether a truncated buffer can still extend to a well-typed program
//! ([G-031](../../../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)).

mod plan;

use crate::ast;
use crate::compiler_control::materialize::{
    Budget, OwnedText, admit_aggregate_owner, admit_collection_growth, copy_owned_text,
    push_prepaid, reserve_vec, retire_collection, retire_owned_text, retire_text, text_eq,
};
use crate::compiler_control::{ACCOUNTING_VERSION, CompilerError, CompilerRequest};
use crate::diagnostics::{Diagnostic, retire_diagnostic};
use crate::project::ModuleData;
use crate::span::Span;
use crate::syntax::token::{Token, TokenKind};

use super::load::CandidateModule;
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

/// Each slot's text, `None` for an arm the match does not need, and the `let _ =` uses each
/// block owes its prefix bindings.
type Plan = (Vec<Option<String>>, Uses);

type Uses = Vec<(usize, String)>;

struct Decision {
    verdict: PrefixVerdict,
    witness: Option<String>,
    argument: Option<PrefixArgument>,
    reason: Option<&'static str>,
}

impl Decision {
    fn unknown(reason: &'static str) -> Self {
        Self {
            verdict: PrefixVerdict::Unknown,
            witness: None,
            argument: None,
            reason: Some(reason),
        }
    }
}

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

/// The inputs an answer holds for: the file's bytes before `offset` at `revision`, and every
/// source listed exactly as published.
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
    /// For `possible`: the suffix that makes the prefix check with no diagnostics and no hole.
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

/// Where the skeleton writes a `???`: the dangling operand, a block's tail, or a catch-all arm.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Operand,
    Tail(usize),
    Arm(usize),
}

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

impl Session {
    /// Whether the bytes of `file` before `offset` extend to a well-typed program, holding every
    /// other input of `expected_revision`.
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
        let Decision {
            verdict,
            witness,
            argument,
            reason,
        } = self.decide(request, index, offset)?;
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
        if let Some(reason) = self.outside_fragment(request, index, offset)? {
            return Ok(Decision::unknown(reason));
        }
        let module = &self.modules[index];
        let prefix = &module.source[..offset as usize];
        let lexed = crate::syntax::lex_with_request(request, prefix)?;
        let decided = (|| {
            if let Some(argument) = self.lexical_argument(request, index, &lexed)? {
                return Ok(Decision {
                    verdict: PrefixVerdict::Impossible,
                    witness: None,
                    argument: Some(argument),
                    reason: None,
                });
            }
            for token in &lexed.tokens {
                request.work(1)?;
                if token.kind == TokenKind::Hole {
                    return Ok(Decision::unknown(HOLE_IN_PREFIX));
                }
            }
            let Some(shape) = prefix_shape(request.control(), &lexed.tokens)? else {
                return Ok(Decision::unknown(UNBALANCED));
            };
            let found = self.search(request, index, offset, &shape);
            let retired = retire_collection(
                request.control(),
                shape.frames.iter(),
                shape.capacity != 0,
                |budget, _| budget.work(1),
            );
            let found = found?;
            retired?;
            Ok(match found {
                Ok(witness) => Decision {
                    verdict: PrefixVerdict::Possible,
                    witness: Some(witness),
                    argument: None,
                    reason: None,
                },
                Err(reason) => Decision::unknown(reason),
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
        retire_collection(
            meter,
            import_spans.iter(),
            import_capacity != 0,
            |budget, _| budget.work(1),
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

    /// A lexical diagnostic outside every string, ended by a later newline of the prefix: lexing
    /// is left to right, so no suffix reaches it.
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

    /// A structural completion the batch check accepts cleanly: the published program plans the
    /// first, and a closed skeleton another only when that plan is absent or rejected.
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

/// The constructs the prefix leaves open, innermost last; `None` when closers and openers differ.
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
) -> Result<Option<CandidateModule>, CompilerError> {
    if !selected {
        return Ok(None);
    }
    let meter = request.control();
    let mut source = OwnedText::default();
    source.append(meter, prefix)?;
    source.append(meter, suffix)?;
    Ok(Some(CandidateModule {
        name: copy_temporary_text(meter, &module.name)?,
        path: copy_temporary_text(meter, &module.path)?,
        source: source.into_inner(),
    }))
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
    retire_scalars(budget, holes)?;
    Ok(completion)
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
    matches!(
        kind,
        TokenKind::Plus
            | TokenKind::Minus
            | TokenKind::Star
            | TokenKind::Slash
            | TokenKind::Percent
            | TokenKind::Eq
            | TokenKind::EqEq
            | TokenKind::BangEq
            | TokenKind::Lt
            | TokenKind::LtEq
            | TokenKind::Gt
            | TokenKind::GtEq
            | TokenKind::Bang
            | TokenKind::AmpAmp
            | TokenKind::PipePipe
            | TokenKind::PlusEq
            | TokenKind::MinusEq
            | TokenKind::StarEq
            | TokenKind::SlashEq
            | TokenKind::PercentEq
            | TokenKind::QuestionQuestion
            | TokenKind::FatArrow
            | TokenKind::Comma
            | TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::Return
            | TokenKind::In
            | TokenKind::If
            | TokenKind::While
            | TokenKind::Try
            | TokenKind::Assert
            | TokenKind::HoleOpen
            | TokenKind::DotDot
            | TokenKind::DotDotEq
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

/// The suffix that closes every open construct, with `???` or a plan's fills and uses, and the
/// offset of each slot's text in the candidate module.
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

fn retire_uses(budget: &dyn Budget, values: Uses) -> Result<(), CompilerError> {
    let allocated = values.capacity() != 0;
    crate::compiler_control::materialize::retire_collection(
        budget,
        values.iter(),
        allocated,
        |budget, (_, name)| retire_text(budget, name),
    )
}

fn retire_scalars<T>(budget: &dyn Budget, values: Vec<T>) -> Result<(), CompilerError> {
    let allocated = values.capacity() != 0;
    retire_collection(budget, values.iter(), allocated, |budget, _| budget.work(1))
}

#[cfg(test)]
mod tests;

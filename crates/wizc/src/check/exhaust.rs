//! Match usefulness (Maranget's algorithm): exhaustiveness with witnesses,
//! and unreachable-arm detection. Guarded arms never count toward coverage.

use std::collections::HashMap;

use crate::ast::{self, PatId};
use crate::check::PatRes;
use crate::check::transaction::{TransferredVec, retire};
use crate::check::types::{EnumId, ModuleId, Ty};
use crate::check::world::World;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{self, Budget};
use crate::diagnostics::{Diagnostic, Severity};
use crate::numeric::{Exact, IntKind};
use crate::span::Span;

mod patterns;

type PatternId = usize;
type PatternSeqId = Option<usize>;
type TypeSeqId = Option<usize>;
type WitnessId = Option<usize>;
type UsefulResult = Option<WitnessId>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DCtor<'a> {
    Variant(u32),
    Bool(bool),
    /// Inclusive on both ends, in exact values so every domain fits.
    Range(Exact, Exact),
    Str(&'a str),
    Product,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Segment {
    start: usize,
    len: usize,
}

impl Segment {
    fn end(self, budget: &dyn Budget) -> Result<usize, CompilerError> {
        self.start
            .checked_add(self.len)
            .ok_or_else(|| budget.overflow_error())
    }
}

#[derive(Clone, Copy, Debug)]
enum DPat<'a> {
    Wild,
    Ctor(DCtor<'a>, Segment),
    Or(Segment),
}

#[derive(Clone, Copy)]
struct PatternSeq {
    head: PatternId,
    tail: PatternSeqId,
}

#[derive(Clone, Copy)]
enum TypeRef<'a> {
    Input(&'a Ty),
    Stored(usize),
}

#[derive(Clone, Copy)]
struct TypeSeq<'a> {
    head: TypeRef<'a>,
    tail: TypeSeqId,
}

#[derive(Clone, Copy)]
struct Witness {
    text: usize,
    tail: WitnessId,
}

struct Arena<T> {
    values: Vec<T>,
    capacity: u64,
}

impl<T> Arena<T> {
    fn new() -> Self {
        Self {
            values: Vec::new(),
            capacity: 0,
        }
    }

    fn prepare_slot(&mut self, budget: &dyn Budget) -> Result<usize, CompilerError> {
        budget.work(1)?;
        let index = self.values.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        materialize::reserve_vec(budget, &mut self.values, &mut self.capacity, required)?;
        Ok(index)
    }

    fn push_shallow(
        &mut self,
        budget: &dyn Budget,
        make: impl FnOnce() -> T,
    ) -> Result<usize, CompilerError> {
        let index = self.prepare_slot(budget)?;
        budget.nodes(1)?;
        let value = retire::admit(budget, 1, make)?;
        debug_assert_eq!(self.values.len(), index);
        self.values.push(value);
        Ok(index)
    }

    fn push_owned(
        &mut self,
        budget: &dyn Budget,
        make: impl FnOnce() -> Result<T, CompilerError>,
    ) -> Result<usize, CompilerError> {
        let index = self.prepare_slot(budget)?;
        let value = make()?;
        debug_assert_eq!(self.values.len(), index);
        self.values.push(value);
        Ok(index)
    }

    fn pop_transferred(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<Option<retire::Transferred<T>>, CompilerError>
    where
        T: retire::Retirement,
    {
        budget.work(1)?;
        if self.values.is_empty() {
            budget.poll()?;
            return Ok(None);
        }
        let producer = retire::prepare_transfer_with(budget, 1)?;
        Ok(Some(producer.create(|| {
            self.values.pop().expect("a prepared arena value")
        })?))
    }

    fn clear_shallow(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let count = u64::try_from(self.values.len()).map_err(|_| budget.overflow_error())?;
        budget.work(count)?;
        budget.poll()?;
        self.values.clear();
        Ok(())
    }

    fn truncate_shallow(
        &mut self,
        budget: &dyn Budget,
        length: usize,
    ) -> Result<(), CompilerError> {
        let count = self
            .values
            .len()
            .checked_sub(length)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.work(u64::try_from(count).map_err(|_| budget.overflow_error())?)?;
        budget.poll()?;
        self.values.truncate(length);
        Ok(())
    }

    fn segment_from(&self, budget: &dyn Budget, start: usize) -> Result<Segment, CompilerError> {
        let len = self
            .values
            .len()
            .checked_sub(start)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        Ok(Segment { start, len })
    }
}

pub struct MatchInput<'a> {
    pub scrutinee: &'a Ty,
    pub arms: &'a [ast::MatchArm],
    pub span: Span,
    pub source: ast::MatchSource,
}

struct Cx<'a> {
    world: &'a World,
    module: ModuleId,
    ast: &'a ast::Module,
    pat_res: &'a HashMap<PatId, PatRes>,
}

#[derive(Clone, Copy)]
enum Render<'a> {
    Static(&'static str),
    Int(Exact),
    Ctor { ty: TypeRef<'a>, ctor: DCtor<'a> },
}

#[derive(Clone, Copy)]
enum FiniteDomain {
    Bool,
    Enum(usize),
}

impl FiniteDomain {
    fn len(self) -> usize {
        match self {
            Self::Bool => 2,
            Self::Enum(count) => count,
        }
    }

    fn ctor<'a>(self, index: usize, budget: &dyn Budget) -> Result<DCtor<'a>, CompilerError> {
        match self {
            Self::Bool => Ok(DCtor::Bool(index != 0)),
            Self::Enum(_) => Ok(DCtor::Variant(
                u32::try_from(index).map_err(|_| budget.overflow_error())?,
            )),
        }
    }
}

#[derive(Clone, Copy)]
enum Domain {
    Finite(FiniteDomain),
    Int(IntKind),
    Single,
    Opaque,
}

#[derive(Clone, Copy)]
enum UsefulTask<'a> {
    Eval {
        rows: Segment,
        patterns: PatternSeqId,
        types: TypeSeqId,
    },
    Prefix(Render<'a>),
    Missing {
        ty: TypeRef<'a>,
        ctor: DCtor<'a>,
        arity: usize,
    },
    Wrap {
        ty: TypeRef<'a>,
        ctor: DCtor<'a>,
        arity: usize,
    },
    TryOr {
        rows: Segment,
        patterns: PatternSeqId,
        types: TypeSeqId,
        alternatives: Segment,
        next: usize,
    },
    TryFinite {
        rows: Segment,
        tail_patterns: PatternSeqId,
        tail_types: TypeSeqId,
        ty: TypeRef<'a>,
        domain: FiniteDomain,
        next: usize,
    },
    TryRanges {
        rows: Segment,
        tail_patterns: PatternSeqId,
        tail_types: TypeSeqId,
        atoms: Segment,
        next: usize,
    },
}

impl retire::Retirement for UsefulTask<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

struct Workspace<'a> {
    patterns: Arena<DPat<'a>>,
    pattern_edges: Arena<PatternId>,
    coverage: Arena<PatternId>,
    pattern_pending: Arena<PatternId>,
    mark_pending: Arena<PatId>,
    normalize_pending: Arena<patterns::Normalize<'a>>,
    normalize_values: Arena<PatternId>,
    normalize_fields: Arena<(u32, PatId)>,
    matrix_rows: Arena<PatternSeqId>,
    pattern_sequences: Arena<PatternSeq>,
    types: Arena<Ty>,
    pending_types: Arena<Ty>,
    type_sequences: Arena<TypeSeq<'a>>,
    useful_pending: Arena<UsefulTask<'a>>,
    range_values: Arena<(Exact, Exact)>,
    bound_values: Arena<Exact>,
    texts: Arena<String>,
    witnesses: Arena<Witness>,
    wild: Option<PatternId>,
}

const WORKSPACE_ARENAS: u64 = 18;
const WORKSPACE_SHELL_RETIREMENT: u64 = 1 + 2 * WORKSPACE_ARENAS;

impl<'a> Workspace<'a> {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(1 + WORKSPACE_ARENAS)?;
        retire::admit(budget, WORKSPACE_SHELL_RETIREMENT, || Self {
            patterns: Arena::new(),
            pattern_edges: Arena::new(),
            coverage: Arena::new(),
            pattern_pending: Arena::new(),
            mark_pending: Arena::new(),
            normalize_pending: Arena::new(),
            normalize_values: Arena::new(),
            normalize_fields: Arena::new(),
            matrix_rows: Arena::new(),
            pattern_sequences: Arena::new(),
            types: Arena::new(),
            pending_types: Arena::new(),
            type_sequences: Arena::new(),
            useful_pending: Arena::new(),
            range_values: Arena::new(),
            bound_values: Arena::new(),
            texts: Arena::new(),
            witnesses: Arena::new(),
            wild: None,
        })
    }

    fn wild(&mut self, budget: &dyn Budget) -> Result<PatternId, CompilerError> {
        if let Some(wild) = self.wild {
            budget.work(1)?;
            budget.poll()?;
            return Ok(wild);
        }
        let wild = self.patterns.push_shallow(budget, || DPat::Wild)?;
        self.wild = Some(wild);
        Ok(wild)
    }

    fn coverage_segment(&self, budget: &dyn Budget) -> Result<Segment, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        Ok(Segment {
            start: 0,
            len: self.coverage.values.len(),
        })
    }

    fn pattern(&self, id: PatternId) -> &DPat<'a> {
        &self.patterns.values[id]
    }

    fn pattern_edge(&self, segment: Segment, index: usize) -> PatternId {
        self.pattern_edges.values[segment.start + index]
    }

    fn pattern_seq(&self, id: PatternSeqId) -> Option<&PatternSeq> {
        id.map(|id| &self.pattern_sequences.values[id])
    }

    fn prepend_pattern(
        &mut self,
        budget: &dyn Budget,
        head: PatternId,
        tail: PatternSeqId,
    ) -> Result<PatternSeqId, CompilerError> {
        self.pattern_sequences
            .push_shallow(budget, || PatternSeq { head, tail })
            .map(Some)
    }

    fn prepend_pattern_segment(
        &mut self,
        budget: &dyn Budget,
        segment: Segment,
        mut tail: PatternSeqId,
        width: usize,
    ) -> Result<PatternSeqId, CompilerError> {
        let wild = self.wild(budget)?;
        for index in (0..width).rev() {
            budget.work(1)?;
            let head = if index < segment.len {
                self.pattern_edge(segment, index)
            } else {
                wild
            };
            tail = self.prepend_pattern(budget, head, tail)?;
        }
        budget.poll()?;
        Ok(tail)
    }

    fn prepend_wild_patterns(
        &mut self,
        budget: &dyn Budget,
        count: usize,
        mut tail: PatternSeqId,
    ) -> Result<PatternSeqId, CompilerError> {
        let wild = self.wild(budget)?;
        for _ in 0..count {
            budget.work(1)?;
            tail = self.prepend_pattern(budget, wild, tail)?;
        }
        budget.poll()?;
        Ok(tail)
    }

    fn ty(&self, ty: TypeRef<'a>) -> &Ty {
        match ty {
            TypeRef::Input(ty) => ty,
            TypeRef::Stored(id) => &self.types.values[id],
        }
    }

    fn type_seq(&self, id: TypeSeqId) -> Option<&TypeSeq<'a>> {
        id.map(|id| &self.type_sequences.values[id])
    }

    fn prepend_type(
        &mut self,
        budget: &dyn Budget,
        head: TypeRef<'a>,
        tail: TypeSeqId,
    ) -> Result<TypeSeqId, CompilerError> {
        self.type_sequences
            .push_shallow(budget, || TypeSeq { head, tail })
            .map(Some)
    }

    fn prepend_stored_types(
        &mut self,
        budget: &dyn Budget,
        segment: Segment,
        mut tail: TypeSeqId,
    ) -> Result<TypeSeqId, CompilerError> {
        for index in (0..segment.len).rev() {
            budget.work(1)?;
            tail = self.prepend_type(budget, TypeRef::Stored(segment.start + index), tail)?;
        }
        budget.poll()?;
        Ok(tail)
    }

    fn push_task(
        &mut self,
        budget: &dyn Budget,
        make: impl FnOnce() -> UsefulTask<'a>,
    ) -> Result<(), CompilerError> {
        self.useful_pending.push_shallow(budget, make)?;
        Ok(())
    }

    fn push_matrix_row(
        &mut self,
        budget: &dyn Budget,
        row: PatternSeqId,
    ) -> Result<(), CompilerError> {
        self.matrix_rows.push_shallow(budget, || row)?;
        Ok(())
    }

    fn push_range(
        &mut self,
        budget: &dyn Budget,
        range: (Exact, Exact),
    ) -> Result<(), CompilerError> {
        self.range_values.push_shallow(budget, || range)?;
        Ok(())
    }

    fn push_text(
        &mut self,
        cx: &Cx<'a>,
        budget: &dyn Budget,
        render: Render<'a>,
        fields: WitnessId,
        field_count: usize,
    ) -> Result<usize, CompilerError> {
        let index = self.texts.prepare_slot(budget)?;
        budget.nodes(1)?;
        let mut text = retire::admit(budget, 1, String::new)?;
        if let Err(error) = self.render_into(cx, budget, &mut text, render, fields, field_count) {
            return retire::finish(budget, text, Err(error));
        }
        if let Err(error) = budget.poll() {
            return retire::finish(budget, text, Err(error));
        }
        debug_assert_eq!(self.texts.values.len(), index);
        self.texts.values.push(text);
        Ok(index)
    }

    fn render_into(
        &self,
        cx: &Cx<'a>,
        budget: &dyn Budget,
        output: &mut String,
        render: Render<'a>,
        fields: WitnessId,
        field_count: usize,
    ) -> Result<(), CompilerError> {
        let mut capacity = 0;
        match render {
            Render::Static(text) => materialize::append_text(budget, output, &mut capacity, text),
            Render::Int(value) => {
                materialize::append_format(budget, output, &mut capacity, format_args!("{value}"))
            }
            Render::Ctor { ty, ctor } => match ctor {
                DCtor::Bool(value) => materialize::append_text(
                    budget,
                    output,
                    &mut capacity,
                    if value { "true" } else { "false" },
                ),
                DCtor::Str(value) => materialize::append_format(
                    budget,
                    output,
                    &mut capacity,
                    format_args!("{value:?}"),
                ),
                DCtor::Range(value, _) => materialize::append_format(
                    budget,
                    output,
                    &mut capacity,
                    format_args!("{value}"),
                ),
                DCtor::Variant(index) => {
                    let enm = match self.ty(ty) {
                        Ty::Enum(id, _) => *id,
                        _ => EnumId(0),
                    };
                    let info = cx.world.enum_info(enm);
                    let name = &info.variants[index as usize].0;
                    let labels = info.variant_labels(index);
                    materialize::append_text(budget, output, &mut capacity, name)?;
                    if field_count != 0 {
                        if !labels.is_empty()
                            && self.fields_are_wild(budget, fields, field_count)?
                        {
                            return materialize::append_text(budget, output, &mut capacity, "(..)");
                        }
                        materialize::append_text(budget, output, &mut capacity, "(")?;
                        self.append_fields(
                            budget,
                            output,
                            &mut capacity,
                            (fields, field_count),
                            labels,
                        )?;
                        materialize::append_text(budget, output, &mut capacity, ")")?;
                    }
                    Ok(())
                }
                DCtor::Product => {
                    if let Ty::Struct(id, _) = self.ty(ty) {
                        let name = &cx.world.struct_info(*id).name;
                        materialize::append_text(budget, output, &mut capacity, name)?;
                        if self.fields_are_wild(budget, fields, field_count)? {
                            materialize::append_text(budget, output, &mut capacity, "(..)")?;
                            return Ok(());
                        }
                    }
                    materialize::append_text(budget, output, &mut capacity, "(")?;
                    self.append_fields(budget, output, &mut capacity, (fields, field_count), &[])?;
                    materialize::append_text(budget, output, &mut capacity, ")")
                }
            },
        }
    }

    fn append_fields(
        &self,
        budget: &dyn Budget,
        output: &mut String,
        capacity: &mut u64,
        (mut fields, field_count): (WitnessId, usize),
        labels: &[String],
    ) -> Result<(), CompilerError> {
        for index in 0..field_count {
            budget.work(1)?;
            let field = fields
                .map(|id| self.witnesses.values[id])
                .expect("a witness field for every constructor field");
            if index != 0 {
                materialize::append_text(budget, output, capacity, ", ")?;
            }
            if let Some(label) = labels.get(index) {
                materialize::append_text(budget, output, capacity, label)?;
                materialize::append_text(budget, output, capacity, ": ")?;
            }
            materialize::append_text(budget, output, capacity, &self.texts.values[field.text])?;
            fields = field.tail;
        }
        budget.poll()
    }

    fn fields_are_wild(
        &self,
        budget: &dyn Budget,
        mut fields: WitnessId,
        field_count: usize,
    ) -> Result<bool, CompilerError> {
        for _ in 0..field_count {
            budget.work(1)?;
            let field = fields
                .map(|id| self.witnesses.values[id])
                .expect("a witness field for every constructor field");
            if !materialize::text_eq(budget, &self.texts.values[field.text], "_")? {
                budget.poll()?;
                return Ok(false);
            }
            fields = field.tail;
        }
        budget.poll()?;
        Ok(true)
    }

    fn prefix_witness(
        &mut self,
        cx: &Cx<'a>,
        budget: &dyn Budget,
        render: Render<'a>,
        tail: WitnessId,
    ) -> Result<WitnessId, CompilerError> {
        let text = self.push_text(cx, budget, render, None, 0)?;
        self.witnesses
            .push_shallow(budget, || Witness { text, tail })
            .map(Some)
    }

    fn wrap_witness(
        &mut self,
        cx: &Cx<'a>,
        budget: &dyn Budget,
        ty: TypeRef<'a>,
        ctor: DCtor<'a>,
        arity: usize,
        fields: WitnessId,
    ) -> Result<WitnessId, CompilerError> {
        let mut tail = fields;
        let mut count = 0;
        while count < arity {
            let Some(field) = tail.map(|id| self.witnesses.values[id]) else {
                break;
            };
            budget.work(1)?;
            tail = field.tail;
            count += 1;
        }
        budget.poll()?;
        let text = self.push_text(cx, budget, Render::Ctor { ty, ctor }, fields, count)?;
        self.witnesses
            .push_shallow(budget, || Witness { text, tail })
            .map(Some)
    }

    fn witness_text(&self, witness: usize) -> &str {
        &self.texts.values[self.witnesses.values[witness].text]
    }

    fn reset_query(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        debug_assert!(self.useful_pending.values.is_empty());
        debug_assert!(self.pattern_pending.values.is_empty());
        debug_assert!(self.pending_types.values.is_empty());
        self.matrix_rows.clear_shallow(budget)?;
        self.pattern_sequences.clear_shallow(budget)?;
        self.type_sequences.clear_shallow(budget)?;
        self.clear_types(budget)?;
        self.range_values.clear_shallow(budget)?;
        self.bound_values.clear_shallow(budget)?;
        self.texts.clear_shallow(budget)?;
        self.witnesses.clear_shallow(budget)?;
        budget.poll()
    }

    fn clear_types(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let mut work = 0;
        for ty in &self.types.values {
            work = retire::add(budget, work, ty.retirement_work_in(budget)?)?;
        }
        budget.work(work)?;
        budget.poll()?;
        self.types.values.clear();
        Ok(())
    }
}

impl retire::Retirement for Workspace<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(WORKSPACE_SHELL_RETIREMENT)?;
        let shallow = self
            .patterns
            .values
            .len()
            .checked_add(self.pattern_edges.values.len())
            .and_then(|count| count.checked_add(self.coverage.values.len()))
            .and_then(|count| count.checked_add(self.pattern_pending.values.len()))
            .and_then(|count| count.checked_add(self.mark_pending.values.len()))
            .and_then(|count| count.checked_add(self.normalize_pending.values.len()))
            .and_then(|count| count.checked_add(self.normalize_values.values.len()))
            .and_then(|count| count.checked_add(self.normalize_fields.values.len()))
            .and_then(|count| count.checked_add(self.matrix_rows.values.len()))
            .and_then(|count| count.checked_add(self.pattern_sequences.values.len()))
            .and_then(|count| count.checked_add(self.type_sequences.values.len()))
            .and_then(|count| count.checked_add(self.useful_pending.values.len()))
            .and_then(|count| count.checked_add(self.range_values.values.len()))
            .and_then(|count| count.checked_add(self.bound_values.values.len()))
            .and_then(|count| count.checked_add(self.texts.values.len()))
            .and_then(|count| count.checked_add(self.witnesses.values.len()))
            .ok_or_else(|| budget.overflow_error())?;
        let shallow = u64::try_from(shallow).map_err(|_| budget.overflow_error())?;
        budget.work(shallow)?;
        let mut work = retire::add(budget, WORKSPACE_SHELL_RETIREMENT, shallow)?;
        for ty in self.types.values.iter().chain(&self.pending_types.values) {
            work = retire::add(budget, work, ty.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

pub(in crate::check) fn check_match<'a>(
    world: &'a World,
    module: ModuleId,
    ast: &'a ast::Module,
    pat_res: &'a HashMap<PatId, PatRes>,
    input: MatchInput<'a>,
    budget: &dyn Budget,
) -> Result<retire::Transferred<Vec<Diagnostic>>, CompilerError> {
    let mut diagnostics = TransferredVec::new(budget)?;
    let mut workspace = match Workspace::new(budget) {
        Ok(workspace) => workspace,
        Err(error) => return Err(reject_diagnostics(budget, diagnostics, error)),
    };
    let cx = Cx {
        world,
        module,
        ast,
        pat_res,
    };
    let result = check_match_in(&cx, input, budget, &mut workspace, &mut diagnostics);
    match retire::finish(budget, workspace, result) {
        Ok(()) => Ok(diagnostics.finish()),
        Err(error) => Err(reject_diagnostics(budget, diagnostics, error)),
    }
}

fn reject_diagnostics(
    budget: &dyn Budget,
    diagnostics: TransferredVec<Diagnostic>,
    error: CompilerError,
) -> CompilerError {
    diagnostics.finish().reject_in(budget, error)
}

fn check_match_in<'a>(
    cx: &Cx<'a>,
    input: MatchInput<'a>,
    budget: &dyn Budget,
    workspace: &mut Workspace<'a>,
    diagnostics: &mut TransferredVec<Diagnostic>,
) -> Result<(), CompilerError> {
    let MatchInput {
        scrutinee,
        arms,
        span,
        source,
    } = input;

    for arm in arms {
        budget.work(1)?;
        budget.poll()?;
        if cx.marked(workspace, arm.pat, budget)? {
            return Ok(());
        }
    }

    for (index, arm) in arms.iter().enumerate() {
        budget.work(1)?;
        budget.poll()?;
        let pat = cx.normalize(workspace, arm.pat, budget)?;
        let arm_span = cx.ast.pat(arm.pat).span;
        let roots = workspace.coverage_segment(budget)?;
        let useful = cx.useful(workspace, roots, pat, TypeRef::Input(scrutinee), budget)?;
        let written = matches!(source, ast::MatchSource::Match) || index == 0;
        if useful.is_none() && written {
            let diagnostic = retire::diagnostic(
                budget,
                Severity::Error,
                "unreachable-arm",
                arm_span,
                format_args!(
                    "this arm can never match: everything it covers is already handled above"
                ),
            )?;
            diagnostics.push(budget, diagnostic)?;
        } else if useful.is_none() {
            let pattern = cx.ast.pat(arms[0].pat).span;
            let diagnostic = if matches!(source, ast::MatchSource::WhileLet) {
                retire::diagnostic(
                    budget,
                    Severity::Error,
                    "irrefutable-let-pattern",
                    pattern,
                    format_args!(
                        "this pattern matches every value, so `while let` never stops on it: \
                         bind it with a plain `let` inside `loop`"
                    ),
                )?
            } else {
                retire::diagnostic(
                    budget,
                    Severity::Error,
                    "irrefutable-let-pattern",
                    pattern,
                    format_args!(
                        "this pattern matches every value, so `if let` tests nothing: \
                         bind it with a plain `let`"
                    ),
                )?
            };
            diagnostics.push(budget, diagnostic)?;
        }
        workspace.reset_query(budget)?;
        if arm.guard.is_none() {
            workspace.coverage.push_shallow(budget, || pat)?;
        }
    }

    let wild = workspace.wild(budget)?;
    let roots = workspace.coverage_segment(budget)?;
    let witness = cx.useful(workspace, roots, wild, TypeRef::Input(scrutinee), budget)?;
    if let Some(Some(witness)) = witness {
        let missing = workspace.witness_text(witness);
        let diagnostic = retire::diagnostic(
            budget,
            Severity::Error,
            "non-exhaustive",
            span,
            format_args!("this match is missing cases, for example: {missing}"),
        )?;
        diagnostics.push(budget, diagnostic)?;
    }
    workspace.reset_query(budget)
}

impl<'a> Cx<'a> {
    fn useful(
        &self,
        workspace: &mut Workspace<'a>,
        roots: Segment,
        pattern: PatternId,
        ty: TypeRef<'a>,
        budget: &dyn Budget,
    ) -> Result<UsefulResult, CompilerError> {
        debug_assert!(workspace.useful_pending.values.is_empty());
        let matrix_start = workspace.matrix_rows.values.len();
        for index in 0..roots.len {
            budget.work(1)?;
            let root = workspace.coverage.values[roots.start + index];
            let row = workspace.prepend_pattern(budget, root, None)?;
            workspace.push_matrix_row(budget, row)?;
        }
        let rows = workspace.matrix_rows.segment_from(budget, matrix_start)?;
        let patterns = workspace.prepend_pattern(budget, pattern, None)?;
        let types = workspace.prepend_type(budget, ty, None)?;
        workspace.push_task(budget, || UsefulTask::Eval {
            rows,
            patterns,
            types,
        })?;
        let mut result = None;

        while let Some(task) = workspace.useful_pending.pop_transferred(budget)? {
            budget.work(1)?;
            budget.poll()?;
            let step = self.run_task(workspace, task.as_ref(), &mut result, budget);
            task.finish_in(budget, step)?;
        }
        budget.poll()?;
        Ok(result)
    }

    fn run_task(
        &self,
        workspace: &mut Workspace<'a>,
        task: &UsefulTask<'a>,
        result: &mut UsefulResult,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        match task {
            UsefulTask::Eval {
                rows,
                patterns,
                types,
            } => {
                *result = None;
                let Some(pattern_head) = workspace.pattern_seq(*patterns).copied() else {
                    if rows.len == 0 {
                        budget.work(1)?;
                        budget.poll()?;
                        *result = Some(None);
                    }
                    return Ok(());
                };
                let type_head = workspace
                    .type_seq(*types)
                    .copied()
                    .expect("a type for every pattern column");
                let rows = self.expand_heads(workspace, *rows, budget)?;
                match *workspace.pattern(pattern_head.head) {
                    DPat::Or(alternatives) => workspace.push_task(budget, || UsefulTask::TryOr {
                        rows,
                        patterns: *patterns,
                        types: *types,
                        alternatives,
                        next: 0,
                    }),
                    DPat::Ctor(ctor, args) => {
                        if let DCtor::Range(lo, hi) = ctor {
                            let ranges = self.head_ranges(workspace, rows, budget)?;
                            let atoms = self.atoms(workspace, ranges, (lo, hi), budget)?;
                            return workspace.push_task(budget, || UsefulTask::TryRanges {
                                rows,
                                tail_patterns: pattern_head.tail,
                                tail_types: type_head.tail,
                                atoms,
                                next: 0,
                            });
                        }
                        let sub = self.sub_types(workspace, type_head.head, ctor, budget)?;
                        let spec =
                            self.specialize_matrix(workspace, rows, ctor, sub.len, budget)?;
                        let patterns = workspace.prepend_pattern_segment(
                            budget,
                            args,
                            pattern_head.tail,
                            sub.len,
                        )?;
                        let types = workspace.prepend_stored_types(budget, sub, type_head.tail)?;
                        workspace.push_task(budget, || UsefulTask::Wrap {
                            ty: type_head.head,
                            ctor,
                            arity: sub.len,
                        })?;
                        workspace.push_task(budget, || UsefulTask::Eval {
                            rows: spec,
                            patterns,
                            types,
                        })
                    }
                    DPat::Wild => self.run_wild(workspace, rows, pattern_head, type_head, budget),
                }
            }
            UsefulTask::Prefix(render) => {
                if let Some(tail) = *result {
                    *result = Some(workspace.prefix_witness(self, budget, *render, tail)?);
                }
                Ok(())
            }
            UsefulTask::Missing { ty, ctor, arity } => {
                if let Some(tail) = *result {
                    let mut fields = tail;
                    for _ in 0..*arity {
                        budget.work(1)?;
                        fields =
                            workspace.prefix_witness(self, budget, Render::Static("_"), fields)?;
                    }
                    *result =
                        Some(workspace.wrap_witness(self, budget, *ty, *ctor, *arity, fields)?);
                }
                Ok(())
            }
            UsefulTask::Wrap { ty, ctor, arity } => {
                if let Some(fields) = *result {
                    *result =
                        Some(workspace.wrap_witness(self, budget, *ty, *ctor, *arity, fields)?);
                }
                Ok(())
            }
            UsefulTask::TryOr {
                rows,
                patterns,
                types,
                alternatives,
                next,
            } => {
                if result.is_some() || *next == alternatives.len {
                    return Ok(());
                }
                let alternative = workspace.pattern_edge(*alternatives, *next);
                workspace.push_task(budget, || UsefulTask::TryOr {
                    rows: *rows,
                    patterns: *patterns,
                    types: *types,
                    alternatives: *alternatives,
                    next: next + 1,
                })?;
                let tail = workspace
                    .pattern_seq(*patterns)
                    .expect("an or-pattern head")
                    .tail;
                let patterns = workspace.prepend_pattern(budget, alternative, tail)?;
                workspace.push_task(budget, || UsefulTask::Eval {
                    rows: *rows,
                    patterns,
                    types: *types,
                })
            }
            UsefulTask::TryFinite {
                rows,
                tail_patterns,
                tail_types,
                ty,
                domain,
                next,
            } => {
                if result.is_some() || *next == domain.len() {
                    return Ok(());
                }
                let ctor = domain.ctor(*next, budget)?;
                let sub = self.sub_types(workspace, *ty, ctor, budget)?;
                let spec = self.specialize_matrix(workspace, *rows, ctor, sub.len, budget)?;
                workspace.push_task(budget, || UsefulTask::TryFinite {
                    rows: *rows,
                    tail_patterns: *tail_patterns,
                    tail_types: *tail_types,
                    ty: *ty,
                    domain: *domain,
                    next: next + 1,
                })?;
                workspace.push_task(budget, || UsefulTask::Wrap {
                    ty: *ty,
                    ctor,
                    arity: sub.len,
                })?;
                let patterns = workspace.prepend_wild_patterns(budget, sub.len, *tail_patterns)?;
                let types = workspace.prepend_stored_types(budget, sub, *tail_types)?;
                workspace.push_task(budget, || UsefulTask::Eval {
                    rows: spec,
                    patterns,
                    types,
                })
            }
            UsefulTask::TryRanges {
                rows,
                tail_patterns,
                tail_types,
                atoms,
                next,
            } => {
                if result.is_some() || *next == atoms.len {
                    return Ok(());
                }
                let atom = workspace.range_values.values[atoms.start + next];
                let ctor = DCtor::Range(atom.0, atom.1);
                let spec = self.specialize_matrix(workspace, *rows, ctor, 0, budget)?;
                workspace.push_task(budget, || UsefulTask::TryRanges {
                    rows: *rows,
                    tail_patterns: *tail_patterns,
                    tail_types: *tail_types,
                    atoms: *atoms,
                    next: next + 1,
                })?;
                workspace.push_task(budget, || UsefulTask::Prefix(Render::Int(atom.0)))?;
                workspace.push_task(budget, || UsefulTask::Eval {
                    rows: spec,
                    patterns: *tail_patterns,
                    types: *tail_types,
                })
            }
        }
    }

    fn run_wild(
        &self,
        workspace: &mut Workspace<'a>,
        rows: Segment,
        pattern: PatternSeq,
        ty: TypeSeq<'a>,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        match self.domain(workspace.ty(ty.head), budget)? {
            Domain::Finite(domain) => {
                let mut missing = None;
                for index in 0..domain.len() {
                    budget.work(1)?;
                    let ctor = domain.ctor(index, budget)?;
                    let mut covered = false;
                    for row_index in 0..rows.len {
                        budget.work(1)?;
                        let row = workspace.matrix_rows.values[rows.start + row_index];
                        let head = workspace.pattern_seq(row).expect("a matrix head").head;
                        if head_covers(workspace.pattern(head), ctor, budget)? {
                            covered = true;
                            break;
                        }
                    }
                    budget.poll()?;
                    if !covered {
                        missing = Some(ctor);
                        break;
                    }
                }
                if let Some(missing) = missing {
                    let default = self.default_matrix(workspace, rows, budget)?;
                    let arity = self.ctor_arity(workspace.ty(ty.head), missing, budget)?;
                    workspace.push_task(budget, || UsefulTask::Missing {
                        ty: ty.head,
                        ctor: missing,
                        arity,
                    })?;
                    workspace.push_task(budget, || UsefulTask::Eval {
                        rows: default,
                        patterns: pattern.tail,
                        types: ty.tail,
                    })
                } else {
                    workspace.push_task(budget, || UsefulTask::TryFinite {
                        rows,
                        tail_patterns: pattern.tail,
                        tail_types: ty.tail,
                        ty: ty.head,
                        domain,
                        next: 0,
                    })
                }
            }
            Domain::Int(kind) => {
                let ranges = self.head_ranges(workspace, rows, budget)?;
                let full = (kind.min().exact(), kind.max().exact());
                if let Some(gap) = self.first_gap(workspace, ranges, full, budget)? {
                    let default = self.default_matrix(workspace, rows, budget)?;
                    workspace.push_task(budget, || UsefulTask::Prefix(Render::Int(gap)))?;
                    workspace.push_task(budget, || UsefulTask::Eval {
                        rows: default,
                        patterns: pattern.tail,
                        types: ty.tail,
                    })
                } else {
                    let atoms = self.atoms(workspace, ranges, full, budget)?;
                    workspace.push_task(budget, || UsefulTask::TryRanges {
                        rows,
                        tail_patterns: pattern.tail,
                        tail_types: ty.tail,
                        atoms,
                        next: 0,
                    })
                }
            }
            Domain::Single => {
                let ctor = DCtor::Product;
                let sub = self.sub_types(workspace, ty.head, ctor, budget)?;
                let spec = self.specialize_matrix(workspace, rows, ctor, sub.len, budget)?;
                let patterns = workspace.prepend_wild_patterns(budget, sub.len, pattern.tail)?;
                let types = workspace.prepend_stored_types(budget, sub, ty.tail)?;
                workspace.push_task(budget, || UsefulTask::Wrap {
                    ty: ty.head,
                    ctor,
                    arity: sub.len,
                })?;
                workspace.push_task(budget, || UsefulTask::Eval {
                    rows: spec,
                    patterns,
                    types,
                })
            }
            Domain::Opaque => {
                let default = self.default_matrix(workspace, rows, budget)?;
                workspace.push_task(budget, || UsefulTask::Prefix(Render::Static("_")))?;
                workspace.push_task(budget, || UsefulTask::Eval {
                    rows: default,
                    patterns: pattern.tail,
                    types: ty.tail,
                })
            }
        }
    }

    fn domain(&self, ty: &Ty, budget: &dyn Budget) -> Result<Domain, CompilerError> {
        budget.work(1)?;
        let domain = match ty {
            Ty::Bool => Domain::Finite(FiniteDomain::Bool),
            Ty::Enum(id, _)
                if self.world.enum_info(*id).is_opaque
                    && self.world.enum_info(*id).module != self.module =>
            {
                Domain::Opaque
            }
            Ty::Enum(id, _) => {
                Domain::Finite(FiniteDomain::Enum(self.world.enum_info(*id).variants.len()))
            }
            Ty::Int => Domain::Int(IntKind::I64),
            Ty::Fixed(kind) => Domain::Int(*kind),
            Ty::Struct(id, _)
                if self.world.struct_info(*id).is_opaque
                    && self.world.struct_info(*id).module != self.module =>
            {
                Domain::Opaque
            }
            Ty::Tuple(_) | Ty::Struct(..) => Domain::Single,
            _ => Domain::Opaque,
        };
        budget.poll()?;
        Ok(domain)
    }

    fn ctor_arity(
        &self,
        ty: &Ty,
        ctor: DCtor<'a>,
        budget: &dyn Budget,
    ) -> Result<usize, CompilerError> {
        budget.work(1)?;
        let arity = match (ty, ctor) {
            (Ty::Enum(id, _), DCtor::Variant(index)) => {
                self.world.enum_info(*id).variants[index as usize].1.len()
            }
            (Ty::Tuple(elements), DCtor::Product) => elements.len(),
            (Ty::Struct(id, _), DCtor::Product) => self.world.struct_info(*id).fields.len(),
            _ => 0,
        };
        budget.poll()?;
        Ok(arity)
    }

    fn sub_types(
        &self,
        workspace: &mut Workspace<'a>,
        ty: TypeRef<'a>,
        ctor: DCtor<'a>,
        budget: &dyn Budget,
    ) -> Result<Segment, CompilerError> {
        debug_assert!(workspace.pending_types.values.is_empty());
        match ty {
            TypeRef::Input(source) => {
                self.materialize_sub_types(source, ctor, &mut workspace.pending_types, budget)?;
            }
            TypeRef::Stored(id) => {
                let source = &workspace.types.values[id];
                self.materialize_sub_types(source, ctor, &mut workspace.pending_types, budget)?;
            }
        }
        budget.poll()?;
        let start = workspace.types.values.len();
        let count = workspace.pending_types.values.len();
        if count != 0 {
            let required = start
                .checked_add(count)
                .ok_or_else(|| budget.overflow_error())?;
            materialize::reserve_vec(
                budget,
                &mut workspace.types.values,
                &mut workspace.types.capacity,
                required,
            )?;
            budget.work(u64::try_from(count).map_err(|_| budget.overflow_error())?)?;
            budget.poll()?;
            workspace
                .types
                .values
                .append(&mut workspace.pending_types.values);
        }
        Ok(Segment { start, len: count })
    }

    fn materialize_sub_types(
        &self,
        source: &Ty,
        ctor: DCtor<'a>,
        output: &mut Arena<Ty>,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        match (source, ctor) {
            (Ty::Enum(id, args), DCtor::Variant(index)) => {
                let fields = &self.world.enum_info(*id).variants[index as usize].1;
                for field in fields {
                    budget.work(1)?;
                    output.push_owned(budget, || field.instantiate_in(args, budget))?;
                }
            }
            (Ty::Tuple(elements), DCtor::Product) => {
                for element in elements {
                    budget.work(1)?;
                    output.push_owned(budget, || element.copy_in(budget))?;
                }
            }
            (Ty::Struct(id, args), DCtor::Product) => {
                for (_, field) in &self.world.struct_info(*id).fields {
                    budget.work(1)?;
                    output.push_owned(budget, || field.instantiate_in(args, budget))?;
                }
            }
            _ => {}
        }
        budget.poll()
    }

    fn expand_heads(
        &self,
        workspace: &mut Workspace<'a>,
        rows: Segment,
        budget: &dyn Budget,
    ) -> Result<Segment, CompilerError> {
        let mut has_or = false;
        for index in 0..rows.len {
            budget.work(1)?;
            let row = workspace.matrix_rows.values[rows.start + index];
            let head = workspace.pattern_seq(row).expect("a matrix head").head;
            if matches!(workspace.pattern(head), DPat::Or(_)) {
                has_or = true;
                break;
            }
        }
        budget.poll()?;
        if !has_or {
            return Ok(rows);
        }
        let start = workspace.matrix_rows.values.len();
        for index in 0..rows.len {
            budget.work(1)?;
            let row = workspace.matrix_rows.values[rows.start + index];
            let sequence = *workspace.pattern_seq(row).expect("a matrix head");
            if !matches!(workspace.pattern(sequence.head), DPat::Or(_)) {
                workspace.push_matrix_row(budget, row)?;
                continue;
            }
            workspace
                .pattern_pending
                .push_shallow(budget, || sequence.head)?;
            while let Some(pattern) = workspace.pattern_pending.pop_transferred(budget)? {
                let step = match *workspace.pattern(*pattern.as_ref()) {
                    DPat::Or(alternatives) => {
                        for alternative in (0..alternatives.len).rev() {
                            let id = workspace.pattern_edge(alternatives, alternative);
                            workspace.pattern_pending.push_shallow(budget, || id)?;
                        }
                        Ok(())
                    }
                    _ => {
                        let row =
                            workspace.prepend_pattern(budget, *pattern.as_ref(), sequence.tail)?;
                        workspace.push_matrix_row(budget, row)
                    }
                };
                pattern.finish_in(budget, step)?;
            }
        }
        workspace.matrix_rows.segment_from(budget, start)
    }

    fn specialize_matrix(
        &self,
        workspace: &mut Workspace<'a>,
        rows: Segment,
        ctor: DCtor<'a>,
        arity: usize,
        budget: &dyn Budget,
    ) -> Result<Segment, CompilerError> {
        let start = workspace.matrix_rows.values.len();
        for index in 0..rows.len {
            budget.work(1)?;
            let row = workspace.matrix_rows.values[rows.start + index];
            let sequence = *workspace.pattern_seq(row).expect("a matrix head");
            match *workspace.pattern(sequence.head) {
                DPat::Wild => {
                    let row = workspace.prepend_wild_patterns(budget, arity, sequence.tail)?;
                    workspace.push_matrix_row(budget, row)?;
                }
                DPat::Ctor(found, fields) if ctor_covers(found, ctor, budget)? => {
                    let row =
                        workspace.prepend_pattern_segment(budget, fields, sequence.tail, arity)?;
                    workspace.push_matrix_row(budget, row)?;
                }
                DPat::Ctor(..) => {}
                DPat::Or(_) => return Err(budget.stop_error(CompilerError::Invalidated)),
            }
        }
        workspace.matrix_rows.segment_from(budget, start)
    }

    fn default_matrix(
        &self,
        workspace: &mut Workspace<'a>,
        rows: Segment,
        budget: &dyn Budget,
    ) -> Result<Segment, CompilerError> {
        let start = workspace.matrix_rows.values.len();
        for index in 0..rows.len {
            budget.work(1)?;
            let row = workspace.matrix_rows.values[rows.start + index];
            let sequence = *workspace.pattern_seq(row).expect("a matrix head");
            if matches!(workspace.pattern(sequence.head), DPat::Wild) {
                workspace.push_matrix_row(budget, sequence.tail)?;
            }
        }
        workspace.matrix_rows.segment_from(budget, start)
    }

    fn head_ranges(
        &self,
        workspace: &mut Workspace<'a>,
        rows: Segment,
        budget: &dyn Budget,
    ) -> Result<Segment, CompilerError> {
        let start = workspace.range_values.values.len();
        for index in 0..rows.len {
            budget.work(1)?;
            let row = workspace.matrix_rows.values[rows.start + index];
            let head = workspace.pattern_seq(row).expect("a matrix head").head;
            if let DPat::Ctor(DCtor::Range(lo, hi), _) = *workspace.pattern(head) {
                workspace.push_range(budget, (lo, hi))?;
            }
        }
        workspace.range_values.segment_from(budget, start)
    }

    fn first_gap(
        &self,
        workspace: &mut Workspace<'a>,
        ranges: Segment,
        full: (Exact, Exact),
        budget: &dyn Budget,
    ) -> Result<Option<Exact>, CompilerError> {
        let start = workspace.range_values.values.len();
        for index in 0..ranges.len {
            budget.work(1)?;
            let range = workspace.range_values.values[ranges.start + index];
            if range.0 <= range.1 && range.1 >= full.0 && range.0 <= full.1 {
                workspace.push_range(budget, range)?;
            }
        }
        let sorted = workspace.range_values.segment_from(budget, start)?;
        budget.sort(
            u64::try_from(sorted.len).map_err(|_| budget.overflow_error())?,
            32,
        )?;
        budget.poll()?;
        let end = sorted.end(budget)?;
        workspace.range_values.values[sorted.start..end].sort_unstable();
        let mut next = full.0;
        for index in 0..sorted.len {
            budget.work(1)?;
            let (lo, hi) = workspace.range_values.values[sorted.start + index];
            if lo > next {
                budget.poll()?;
                return Ok(Some(next));
            }
            match hi.succ() {
                Some(after) => next = next.max(after),
                None => {
                    budget.poll()?;
                    return Ok(None);
                }
            }
            if next > full.1 {
                budget.poll()?;
                return Ok(None);
            }
        }
        budget.poll()?;
        Ok((next <= full.1).then_some(next))
    }

    fn atoms(
        &self,
        workspace: &mut Workspace<'a>,
        ranges: Segment,
        full: (Exact, Exact),
        budget: &dyn Budget,
    ) -> Result<Segment, CompilerError> {
        let bounds_start = workspace.bound_values.values.len();
        workspace.bound_values.push_shallow(budget, || full.0)?;
        for index in 0..ranges.len {
            budget.work(1)?;
            let (lo, hi) = workspace.range_values.values[ranges.start + index];
            if lo >= full.0 && lo <= full.1 {
                workspace.bound_values.push_shallow(budget, || lo)?;
            }
            if hi >= full.0 && hi < full.1 {
                let after = hi
                    .succ()
                    .expect("a bound below the domain maximum has a successor");
                workspace.bound_values.push_shallow(budget, || after)?;
            }
        }
        let bounds = workspace.bound_values.segment_from(budget, bounds_start)?;
        budget.sort(
            u64::try_from(bounds.len).map_err(|_| budget.overflow_error())?,
            16,
        )?;
        budget.poll()?;
        let end = bounds.end(budget)?;
        workspace.bound_values.values[bounds.start..end].sort_unstable();
        let atoms_start = workspace.range_values.values.len();
        let mut previous: Option<Exact> = None;
        for index in 0..bounds.len {
            budget.work(1)?;
            let bound = workspace.bound_values.values[bounds.start + index];
            if previous == Some(bound) {
                continue;
            }
            if let Some(previous) = previous
                && previous < bound
            {
                let last = bound
                    .pred()
                    .expect("a bound above another has a predecessor");
                workspace.push_range(budget, (previous, last))?;
            }
            previous = Some(bound);
        }
        if let Some(previous) = previous {
            workspace.push_range(budget, (previous, full.1))?;
        }
        workspace.range_values.segment_from(budget, atoms_start)
    }
}

fn head_covers(
    head: &DPat<'_>,
    ctor: DCtor<'_>,
    budget: &dyn Budget,
) -> Result<bool, CompilerError> {
    match head {
        DPat::Ctor(found, _) => ctor_eq(*found, ctor, budget),
        _ => {
            budget.work(1)?;
            budget.poll()?;
            Ok(false)
        }
    }
}

fn ctor_covers(
    found: DCtor<'_>,
    wanted: DCtor<'_>,
    budget: &dyn Budget,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    let covers = match (found, wanted) {
        (DCtor::Range(lo, hi), DCtor::Range(wanted_lo, wanted_hi)) => {
            lo <= wanted_lo && wanted_hi <= hi
        }
        _ => ctor_eq(found, wanted, budget)?,
    };
    budget.poll()?;
    Ok(covers)
}

fn ctor_eq(left: DCtor<'_>, right: DCtor<'_>, budget: &dyn Budget) -> Result<bool, CompilerError> {
    budget.work(1)?;
    let equal = match (left, right) {
        (DCtor::Str(left), DCtor::Str(right)) => materialize::text_eq(budget, left, right)?,
        (DCtor::Variant(left), DCtor::Variant(right)) => left == right,
        (DCtor::Bool(left), DCtor::Bool(right)) => left == right,
        (DCtor::Range(left_lo, left_hi), DCtor::Range(right_lo, right_hi)) => {
            left_lo == right_lo && left_hi == right_hi
        }
        (DCtor::Product, DCtor::Product) => true,
        _ => false,
    };
    budget.poll()?;
    Ok(equal)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;
    use crate::compiler_control::{
        CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage,
    };

    fn empty_bool_match(
        budget: &dyn Budget,
    ) -> Result<retire::Transferred<Vec<Diagnostic>>, CompilerError> {
        let world = World::new();
        let ast = ast::Module::default();
        let resolutions = HashMap::new();
        check_match(
            &world,
            ModuleId(0),
            &ast,
            &resolutions,
            MatchInput {
                scrutinee: &Ty::Bool,
                arms: &[],
                span: Span::new(3, 7),
                source: ast::MatchSource::Match,
            },
            budget,
        )
    }

    fn run_and_retire(budget: &dyn Budget) -> Result<(), CompilerError> {
        empty_bool_match(budget)?.retire_in(budget)
    }

    fn push_pattern(ast: &mut ast::Module, kind: ast::PatKind) -> PatId {
        let id = PatId(ast.pats.len() as u32);
        ast.pats.push(ast::Pat {
            kind,
            span: Span::new(id.0, id.0 + 1),
        });
        id
    }

    fn run_fixture(
        budget: &dyn Budget,
        ast: &ast::Module,
        arms: &[ast::MatchArm],
        ty: &Ty,
    ) -> Result<(), CompilerError> {
        let world = World::new();
        let resolutions = HashMap::new();
        check_match(
            &world,
            ModuleId(0),
            ast,
            &resolutions,
            MatchInput {
                scrutinee: ty,
                arms,
                span: Span::new(20, 40),
                source: ast::MatchSource::Match,
            },
            budget,
        )?
        .retire_in(budget)
    }

    fn run_range_fixture(budget: &dyn Budget) -> Result<(), CompilerError> {
        let mut ast = ast::Module::default();
        let range = push_pattern(
            &mut ast,
            ast::PatKind::Range {
                lo: crate::numeric::Exact::from_i64(-5),
                hi: crate::numeric::Exact::from_i64(5),
                inclusive: true,
            },
        );
        let arms = [ast::MatchArm {
            pat: range,
            guard: None,
            body: ast::ExprId(0),
        }];
        run_fixture(budget, &ast, &arms, &Ty::Int)
    }

    fn run_or_fixture(budget: &dyn Budget) -> Result<(), CompilerError> {
        let mut ast = ast::Module::default();
        let yes = push_pattern(&mut ast, ast::PatKind::LitBool(true));
        let no = push_pattern(&mut ast, ast::PatKind::LitBool(false));
        let both = push_pattern(&mut ast, ast::PatKind::Or(vec![yes, no]));
        let arms = [ast::MatchArm {
            pat: both,
            guard: None,
            body: ast::ExprId(0),
        }];
        run_fixture(budget, &ast, &arms, &Ty::Bool)
    }

    fn run_string_fixture(budget: &dyn Budget) -> Result<(), CompilerError> {
        let mut ast = ast::Module::default();
        let first = push_pattern(&mut ast, ast::PatKind::LitStr("ink".to_owned()));
        let second = push_pattern(&mut ast, ast::PatKind::LitStr("ink".to_owned()));
        let arms = [first, second].map(|pat| ast::MatchArm {
            pat,
            guard: None,
            body: ast::ExprId(0),
        });
        run_fixture(budget, &ast, &arms, &Ty::Str)
    }

    fn option_fixture(
        budget: &dyn Budget,
        nested: bool,
    ) -> Result<retire::Transferred<Vec<Diagnostic>>, CompilerError> {
        let world = World::new();
        let mut ast = ast::Module::default();
        let mut resolutions = HashMap::new();
        let none = push_pattern(
            &mut ast,
            ast::PatKind::Path {
                segments: Vec::new(),
                args: None,
            },
        );
        resolutions.insert(
            none,
            PatRes::Variant {
                enm: world.option,
                variant: 1,
                fields: Vec::new(),
            },
        );
        let option = Ty::Enum(world.option, vec![Ty::Bool]);
        let (pat, ty) = if nested {
            let wild = push_pattern(&mut ast, ast::PatKind::Wildcard(Vec::new()));
            let tuple = push_pattern(&mut ast, ast::PatKind::Tuple(vec![none, wild]));
            (tuple, Ty::Tuple(vec![option, Ty::Bool]))
        } else {
            (none, option)
        };
        let arms = [ast::MatchArm {
            pat,
            guard: None,
            body: ast::ExprId(0),
        }];
        check_match(
            &world,
            ModuleId(0),
            &ast,
            &resolutions,
            MatchInput {
                scrutinee: &ty,
                arms: &arms,
                span: Span::new(20, 40),
                source: ast::MatchSource::Match,
            },
            budget,
        )
    }

    fn run_nested_option_fixture(budget: &dyn Budget) -> Result<(), CompilerError> {
        option_fixture(budget, true)?.retire_in(budget)
    }

    #[test]
    fn controlled_match_diagnostic_is_transferred_and_normally_retired() {
        let budget = CompilerControl::new(CompilerProfile::default());
        let diagnostics = empty_bool_match(&budget).unwrap();
        let values = diagnostics.as_ref();
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].code, "non-exhaustive");
        assert_eq!(values[0].span, Span::new(3, 7));
        assert_eq!(
            values[0].message,
            "this match is missing cases, for example: false"
        );
        let constructed = budget.usage();
        diagnostics.retire_in(&budget).unwrap();
        assert!(budget.usage().work > constructed.work);
    }

    #[test]
    fn exact_match_work_and_storage_are_both_required() {
        let measured = CompilerControl::new(CompilerProfile::default());
        run_and_retire(&measured).unwrap();
        let exact = measured.usage();
        assert!(exact.work > 0);
        assert!(exact.storage > 0);

        let control = |work, storage| {
            CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            )
        };
        let budget = control(exact.work, exact.storage);
        run_and_retire(&budget).unwrap();
        assert_eq!(budget.usage(), exact);

        let one_work_under = control(exact.work - 1, exact.storage);
        assert!(matches!(
            run_and_retire(&one_work_under),
            Err(CompilerError::BudgetExceeded { .. })
        ));

        let one_storage_under = control(exact.work, exact.storage - 1);
        assert!(matches!(
            run_and_retire(&one_storage_under),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }

    #[test]
    fn range_or_and_string_paths_have_distinct_exact_bills() {
        for (name, run) in [
            (
                "range",
                run_range_fixture as fn(&dyn Budget) -> Result<(), CompilerError>,
            ),
            ("or", run_or_fixture),
            ("string", run_string_fixture),
        ] {
            let measured = CompilerControl::new(CompilerProfile::default());
            run(&measured).unwrap();
            let exact = measured.usage();

            let control = |work, storage| {
                CompilerControl::new(
                    CompilerLimits {
                        work,
                        storage,
                        ..CompilerLimits::V1
                    }
                    .validate()
                    .unwrap(),
                )
            };
            let exact_control = control(exact.work, exact.storage);
            run(&exact_control).unwrap();
            assert_eq!(exact_control.usage(), exact, "{name} exact bill");

            let one_work_under = control(exact.work - 1, exact.storage);
            assert!(
                matches!(
                    run(&one_work_under),
                    Err(CompilerError::BudgetExceeded { .. })
                ),
                "{name} accepted one-under work"
            );

            let one_storage_under = control(exact.work, exact.storage - 1);
            assert!(
                matches!(
                    run(&one_storage_under),
                    Err(CompilerError::BudgetExceeded { .. })
                ),
                "{name} accepted one-under storage"
            );
        }
    }

    #[test]
    fn missing_payload_variants_render_valid_flat_and_nested_witnesses() {
        for (nested, expected) in [
            (false, "this match is missing cases, for example: Some(_)"),
            (
                true,
                "this match is missing cases, for example: (Some(_), false)",
            ),
        ] {
            let budget = CompilerControl::new(CompilerProfile::default());
            let diagnostics = option_fixture(&budget, nested).unwrap();
            assert_eq!(diagnostics.as_ref().len(), 1);
            assert_eq!(diagnostics.as_ref()[0].message, expected);
            diagnostics.retire_in(&budget).unwrap();
        }
    }

    #[test]
    fn initial_cancellation_refuses_match_ownership_without_a_partial_bill() {
        let budget = CompilerControl::new(CompilerProfile::default());
        assert!(budget.cancel_handle().cancel());
        assert!(matches!(
            empty_bool_match(&budget),
            Err(CompilerError::Cancelled)
        ));
        assert_eq!(budget.usage(), CompilerUsage::default());
    }

    #[derive(Clone, Copy)]
    enum PollStop {
        Error,
        Cancel,
        Panic,
    }

    struct StopAtPoll {
        control: CompilerControl,
        polls: Cell<usize>,
        stop_at: Option<usize>,
        stop: PollStop,
    }

    impl StopAtPoll {
        fn counting() -> Self {
            Self {
                control: CompilerControl::new(CompilerProfile::default()),
                polls: Cell::new(0),
                stop_at: None,
                stop: PollStop::Error,
            }
        }

        fn stopping(stop_at: usize, stop: PollStop) -> Self {
            Self {
                control: CompilerControl::new(CompilerProfile::default()),
                polls: Cell::new(0),
                stop_at: Some(stop_at),
                stop,
            }
        }
    }

    impl Budget for StopAtPoll {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)
        }

        fn poll(&self) -> Result<(), CompilerError> {
            let poll = self.polls.get() + 1;
            self.polls.set(poll);
            if self.stop_at == Some(poll) {
                match self.stop {
                    PollStop::Error => {
                        return Err(self.control.stop_error(CompilerError::Invalidated));
                    }
                    PollStop::Cancel => {
                        self.control.cancel_handle().cancel();
                    }
                    PollStop::Panic => panic!("injected exhaustiveness poll panic"),
                }
            }
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    #[test]
    fn every_owner_poll_handles_error_cancellation_and_panic_through_retirement() {
        for (name, run) in [
            (
                "empty-bool",
                run_and_retire as fn(&dyn Budget) -> Result<(), CompilerError>,
            ),
            ("range-atoms", run_range_fixture),
            ("or-expansion", run_or_fixture),
            ("string-equality", run_string_fixture),
            ("stored-types", run_nested_option_fixture),
        ] {
            let counting = StopAtPoll::counting();
            run(&counting).unwrap();
            let polls = counting.polls.get();
            assert!(polls > 20, "{name} did not reach its owner boundaries");

            for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
                for poll in 1..=polls {
                    let budget = StopAtPoll::stopping(poll, stop);
                    let result = catch_unwind(AssertUnwindSafe(|| run(&budget)));
                    match (stop, result) {
                        (PollStop::Error, Ok(Err(CompilerError::Invalidated))) => {}
                        (PollStop::Cancel, Ok(Err(CompilerError::Cancelled))) => {}
                        (PollStop::Panic, Err(_)) => {}
                        _ => panic!("unexpected {name} owner-boundary outcome at poll {poll}"),
                    }
                }
            }
        }
    }

    #[test]
    fn legal_nested_patterns_preserve_witnesses() {
        std::thread::spawn(|| {
            let depth = 220;
            let tuple = |leaf: &str| format!("{}{leaf}{}", "(".repeat(depth), ",)".repeat(depth));
            let source = format!(
                "fn choose(value: {}) {{\n    match value {{\n        {} => {{}}\n    }}\n}}\n",
                tuple("Bool"),
                tuple("true"),
            );
            let session = crate::api::Session::from_modules(
                vec![crate::project::analyze_source("main", "main.wzi", source).unwrap()],
                0,
            )
            .unwrap();
            let diagnostics = session.diagnostics().unwrap();
            let messages: Vec<_> = diagnostics
                .iter()
                .map(|entry| (entry.diagnostic.code, entry.diagnostic.message.as_str()))
                .collect();
            let witness = format!("{}false{}", "(".repeat(depth), ")".repeat(depth));
            assert_eq!(
                messages,
                [(
                    "non-exhaustive",
                    format!("this match is missing cases, for example: {witness}").as_str()
                )],
            );
        })
        .join()
        .expect("legal nested match checking fits the ordinary stack");
    }
}

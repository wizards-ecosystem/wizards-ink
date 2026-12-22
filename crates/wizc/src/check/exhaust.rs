//! Match usefulness (Maranget's algorithm): exhaustiveness with witnesses,
//! and unreachable-arm detection. Guarded arms never count toward coverage.

mod patterns;
mod useful;

use std::collections::HashMap;

use crate::ast;
use crate::check::PatRes;
use crate::check::arena::{Arena, Segment};
use crate::check::transaction::{TransferredVec, retire};
use crate::check::types::Ty;
use crate::check::world::World;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{self};
use crate::diagnostics::{Diagnostic, Severity};
use wizir::ids::ModuleId;
use wizir::ids::PatId;
use wizir::numeric::{Exact, IntKind};
use wizir::span::Span;

use useful::{UsefulSearch, UsefulTask};

const WORKSPACE_ARENAS: u64 = 18;
const WORKSPACE_SHELL_RETIREMENT: u64 = 1 + 2 * WORKSPACE_ARENAS;

type PatternId = usize;
type PatternSeqId = usize;
type TypeSeqId = usize;
type WitnessId = usize;

#[derive(Clone, Copy)]
enum Usefulness {
    Useless,
    Useful(Option<WitnessId>),
}

impl Usefulness {
    fn is_useful(self) -> bool {
        matches!(self, Self::Useful(_))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Constructor<'text> {
    Variant(u32),
    Bool(bool),
    /// Inclusive on both ends, in exact values so every domain fits.
    Range(Exact, Exact),
    Str(&'text str),
    Product,
}

#[derive(Clone, Copy, Debug)]
enum Pattern<'ctor> {
    Wild,
    Ctor(Constructor<'ctor>, Segment),
    Or(Segment),
}

#[derive(Clone, Copy)]
struct PatternSeq {
    head: PatternId,
    tail: Option<PatternSeqId>,
}

#[derive(Clone, Copy)]
enum ColumnType<'ty> {
    Input(&'ty Ty),
    Stored(usize),
}

#[derive(Clone, Copy)]
struct TypeSeq<'head> {
    head: ColumnType<'head>,
    tail: Option<TypeSeqId>,
}

#[derive(Clone, Copy)]
struct Witness {
    text: usize,
    tail: Option<WitnessId>,
}

#[derive(Debug)]
pub struct MatchInput<'scrutinee> {
    pub scrutinee: &'scrutinee Ty,
    pub arms: &'scrutinee [ast::MatchArm],
    pub span: Span,
    pub source: ast::MatchSource,
}

struct Context<'world> {
    world: &'world World,
    module: ModuleId,
    ast: &'world ast::Module,
    pat_resolutions: &'world HashMap<PatId, PatRes>,
}

impl<'world> Context<'world> {
    fn useful(
        &self,
        budget: &dyn Budget,
        workspace: &mut Workspace<'world>,
        roots: Segment,
        pattern: PatternId,
        ty: ColumnType<'world>,
    ) -> Result<Usefulness, CompilerError> {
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
        let mut usefulness = Usefulness::Useless;
        let mut search = UsefulSearch {
            context: self,
            workspace,
            budget,
        };
        while let Some(task) = search.workspace.useful_pending.pop_transferred(budget)? {
            budget.work(1)?;
            budget.poll()?;
            let step = search.run_task(task.as_ref(), &mut usefulness);
            task.finish_in(budget, step)?;
        }
        budget.poll()?;
        Ok(usefulness)
    }

    fn field_types(
        &self,
        budget: &dyn Budget,
        workspace: &mut Workspace<'world>,
        ty: ColumnType<'world>,
        ctor: Constructor<'world>,
    ) -> Result<Segment, CompilerError> {
        debug_assert!(workspace.pending_types.values.is_empty());
        match ty {
            ColumnType::Input(source) => {
                self.materialize_field_types(budget, source, ctor, &mut workspace.pending_types)?;
            }
            ColumnType::Stored(id) => {
                let source = &workspace.types.values[id];
                self.materialize_field_types(budget, source, ctor, &mut workspace.pending_types)?;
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

    fn run_wild(
        &self,
        budget: &dyn Budget,
        workspace: &mut Workspace<'world>,
        rows: Segment,
        pattern: PatternSeq,
        ty: TypeSeq<'world>,
    ) -> Result<(), CompilerError> {
        match self.domain(budget, workspace.ty(ty.head))? {
            Domain::Finite(domain) => {
                self.run_wild_finite(budget, workspace, rows, pattern, ty, domain)
            }
            Domain::Int(kind) => {
                let ranges = workspace.head_ranges(budget, rows)?;
                let full = (kind.min().exact(), kind.max().exact());
                if let Some(gap) = workspace.first_gap(budget, ranges, full)? {
                    workspace.run_uncovered(budget, rows, pattern, ty, Render::Int(gap))
                } else {
                    let atoms = workspace.atoms(budget, ranges, full)?;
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
                let ctor = Constructor::Product;
                if !heads_cover(budget, workspace, rows, ctor)? {
                    return self.run_missing(budget, workspace, rows, pattern, ty, ctor);
                }
                let field_types = self.field_types(budget, workspace, ty.head, ctor)?;
                let specialized =
                    workspace.specialize_matrix(budget, rows, ctor, field_types.len)?;
                let patterns =
                    workspace.prepend_wild_patterns(budget, field_types.len, pattern.tail)?;
                let types = workspace.prepend_stored_types(budget, field_types, ty.tail)?;
                workspace.push_task(budget, || UsefulTask::Wrap {
                    ty: ty.head,
                    ctor,
                    arity: field_types.len,
                })?;
                workspace.push_task(budget, || UsefulTask::Eval {
                    rows: specialized,
                    patterns,
                    types,
                })
            }
            Domain::Opaque => {
                workspace.run_uncovered(budget, rows, pattern, ty, Render::Static("_"))
            }
        }
    }

    fn run_wild_finite(
        &self,
        budget: &dyn Budget,
        workspace: &mut Workspace<'world>,
        rows: Segment,
        pattern: PatternSeq,
        ty: TypeSeq<'world>,
        domain: FiniteDomain,
    ) -> Result<(), CompilerError> {
        for index in 0..domain.len() {
            budget.work(1)?;
            let ctor = domain.ctor(budget, index)?;
            if !heads_cover(budget, workspace, rows, ctor)? {
                return self.run_missing(budget, workspace, rows, pattern, ty, ctor);
            }
        }
        workspace.push_task(budget, || UsefulTask::TryFinite {
            rows,
            tail_patterns: pattern.tail,
            tail_types: ty.tail,
            ty: ty.head,
            domain,
            next: 0,
        })
    }

    /// No row looks inside `missing`, so what it holds is not looked at either: a type refused for
    /// containing itself would never end.
    fn run_missing(
        &self,
        budget: &dyn Budget,
        workspace: &mut Workspace<'world>,
        rows: Segment,
        pattern: PatternSeq,
        ty: TypeSeq<'world>,
        missing: Constructor<'world>,
    ) -> Result<(), CompilerError> {
        let default = workspace.default_matrix(budget, rows)?;
        let arity = self.ctor_arity(budget, workspace.ty(ty.head), missing)?;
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
    }

    fn domain(&self, budget: &dyn Budget, ty: &Ty) -> Result<Domain, CompilerError> {
        budget.work(1)?;
        let domain = match ty {
            Ty::Bool => Domain::Finite(FiniteDomain::Bool),
            Ty::Enum(id, _) => {
                let info = self.world.enum_info(*id);
                if info.variants.is_empty() || (info.opaque && info.module != self.module) {
                    Domain::Opaque
                } else {
                    Domain::Finite(FiniteDomain::Enum(info.variants.len()))
                }
            }
            Ty::Int => Domain::Int(IntKind::I64),
            Ty::Fixed(kind) => Domain::Int(*kind),
            Ty::Struct(id, _)
                if self.world.struct_info(*id).opaque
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

    fn materialize_field_types(
        &self,
        budget: &dyn Budget,
        source: &Ty,
        ctor: Constructor<'world>,
        types: &mut Arena<Ty>,
    ) -> Result<(), CompilerError> {
        match (source, ctor) {
            (Ty::Enum(id, args), Constructor::Variant(index)) => {
                let fields = &self.world.enum_info(*id).variants[index as usize].1;
                for field in fields {
                    budget.work(1)?;
                    types.push_owned(budget, || field.instantiate_in(args, budget))?;
                }
            }
            (Ty::Tuple(elements), Constructor::Product) => {
                for element in elements {
                    budget.work(1)?;
                    types.push_owned(budget, || element.copy_in(budget))?;
                }
            }
            (Ty::Struct(id, args), Constructor::Product) => {
                for (_, field) in &self.world.struct_info(*id).fields {
                    budget.work(1)?;
                    types.push_owned(budget, || field.instantiate_in(args, budget))?;
                }
            }
            _ => {}
        }
        budget.poll()
    }

    fn ctor_arity(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
        ctor: Constructor<'world>,
    ) -> Result<usize, CompilerError> {
        budget.work(1)?;
        let arity = match (ty, ctor) {
            (Ty::Enum(id, _), Constructor::Variant(index)) => {
                self.world.enum_info(*id).variants[index as usize].1.len()
            }
            (Ty::Tuple(elements), Constructor::Product) => elements.len(),
            (Ty::Struct(id, _), Constructor::Product) => self.world.struct_info(*id).fields.len(),
            _ => 0,
        };
        budget.poll()?;
        Ok(arity)
    }
}

#[derive(Clone, Copy)]
enum Render<'ty> {
    Static(&'static str),
    Int(Exact),
    Ctor {
        ty: ColumnType<'ty>,
        ctor: Constructor<'ty>,
    },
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

    fn ctor<'ctor>(
        self,
        budget: &dyn Budget,
        index: usize,
    ) -> Result<Constructor<'ctor>, CompilerError> {
        match self {
            Self::Bool => Ok(Constructor::Bool(index != 0)),
            Self::Enum(_) => Ok(Constructor::Variant(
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

struct Workspace<'patterns> {
    patterns: Arena<Pattern<'patterns>>,
    pattern_edges: Arena<PatternId>,
    coverage: Arena<PatternId>,
    pattern_pending: Arena<PatternId>,
    mark_pending: Arena<PatId>,
    normalize_pending: Arena<patterns::Normalize<'patterns>>,
    normalize_values: Arena<PatternId>,
    normalize_fields: Arena<(u32, PatId)>,
    matrix_rows: Arena<Option<PatternSeqId>>,
    pattern_sequences: Arena<PatternSeq>,
    types: Arena<Ty>,
    pending_types: Arena<Ty>,
    type_sequences: Arena<TypeSeq<'patterns>>,
    useful_pending: Arena<UsefulTask<'patterns>>,
    range_values: Arena<(Exact, Exact)>,
    bound_values: Arena<Exact>,
    texts: Arena<String>,
    witnesses: Arena<Witness>,
    wild: Option<PatternId>,
    undecided: bool,
}

impl<'patterns> Workspace<'patterns> {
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
            undecided: false,
        })
    }

    fn wild(&mut self, budget: &dyn Budget) -> Result<PatternId, CompilerError> {
        if let Some(wild) = self.wild {
            budget.work(1)?;
            budget.poll()?;
            return Ok(wild);
        }
        let wild = self.patterns.push_shallow(budget, || Pattern::Wild)?;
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

    fn pattern(&self, id: PatternId) -> &Pattern<'patterns> {
        &self.patterns.values[id]
    }

    fn pattern_edge(&self, segment: Segment, index: usize) -> PatternId {
        self.pattern_edges.values[segment.start + index]
    }

    fn pattern_seq(&self, id: Option<PatternSeqId>) -> Option<&PatternSeq> {
        id.map(|id| &self.pattern_sequences.values[id])
    }

    fn prepend_pattern(
        &mut self,
        budget: &dyn Budget,
        head: PatternId,
        tail: Option<PatternSeqId>,
    ) -> Result<Option<PatternSeqId>, CompilerError> {
        self.pattern_sequences
            .push_shallow(budget, || PatternSeq { head, tail })
            .map(Some)
    }

    fn prepend_pattern_segment(
        &mut self,
        budget: &dyn Budget,
        segment: Segment,
        mut tail: Option<PatternSeqId>,
        width: usize,
    ) -> Result<Option<PatternSeqId>, CompilerError> {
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
        mut tail: Option<PatternSeqId>,
    ) -> Result<Option<PatternSeqId>, CompilerError> {
        let wild = self.wild(budget)?;
        for _ in 0..count {
            budget.work(1)?;
            tail = self.prepend_pattern(budget, wild, tail)?;
        }
        budget.poll()?;
        Ok(tail)
    }

    fn ty(&self, ty: ColumnType<'patterns>) -> &Ty {
        match ty {
            ColumnType::Input(ty) => ty,
            ColumnType::Stored(id) => &self.types.values[id],
        }
    }

    fn type_seq(&self, id: Option<TypeSeqId>) -> Option<&TypeSeq<'patterns>> {
        id.map(|id| &self.type_sequences.values[id])
    }

    fn prepend_type(
        &mut self,
        budget: &dyn Budget,
        head: ColumnType<'patterns>,
        tail: Option<TypeSeqId>,
    ) -> Result<Option<TypeSeqId>, CompilerError> {
        self.type_sequences
            .push_shallow(budget, || TypeSeq { head, tail })
            .map(Some)
    }

    fn prepend_stored_types(
        &mut self,
        budget: &dyn Budget,
        segment: Segment,
        mut tail: Option<TypeSeqId>,
    ) -> Result<Option<TypeSeqId>, CompilerError> {
        for index in (0..segment.len).rev() {
            budget.work(1)?;
            tail = self.prepend_type(budget, ColumnType::Stored(segment.start + index), tail)?;
        }
        budget.poll()?;
        Ok(tail)
    }

    fn push_task(
        &mut self,
        budget: &dyn Budget,
        make: impl FnOnce() -> UsefulTask<'patterns>,
    ) -> Result<(), CompilerError> {
        self.useful_pending.push_shallow(budget, make)?;
        Ok(())
    }

    fn push_matrix_row(
        &mut self,
        budget: &dyn Budget,
        row: Option<PatternSeqId>,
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
        context: &Context<'patterns>,
        budget: &dyn Budget,
        render: Render<'patterns>,
        fields: Option<WitnessId>,
        field_count: usize,
    ) -> Result<usize, CompilerError> {
        let index = self.texts.prepare_slot(budget)?;
        budget.nodes(1)?;
        let mut text = retire::admit(budget, 1, String::new)?;
        if let Err(error) =
            self.render_into(context, budget, &mut text, render, fields, field_count)
        {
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
        context: &Context<'patterns>,
        budget: &dyn Budget,
        rendered: &mut String,
        render: Render<'patterns>,
        fields: Option<WitnessId>,
        field_count: usize,
    ) -> Result<(), CompilerError> {
        let mut capacity = 0;
        match render {
            Render::Static(text) => materialize::append_text(budget, rendered, &mut capacity, text),
            Render::Int(value) => {
                materialize::append_format(budget, rendered, &mut capacity, format_args!("{value}"))
            }
            Render::Ctor { ty, ctor } => match ctor {
                Constructor::Bool(value) => materialize::append_text(
                    budget,
                    rendered,
                    &mut capacity,
                    if value { "true" } else { "false" },
                ),
                Constructor::Str(value) => materialize::append_format(
                    budget,
                    rendered,
                    &mut capacity,
                    format_args!("{value:?}"),
                ),
                Constructor::Range(value, _) => materialize::append_format(
                    budget,
                    rendered,
                    &mut capacity,
                    format_args!("{value}"),
                ),
                Constructor::Variant(index) => {
                    let Ty::Enum(enumeration, _) = self.ty(ty) else {
                        unreachable!("a variant constructor over an enum type");
                    };
                    let info = context.world.enum_info(*enumeration);
                    let name = &info.variants[index as usize].0;
                    let labels = info.variant_labels(index);
                    materialize::append_text(budget, rendered, &mut capacity, name)?;
                    if field_count != 0 {
                        if !labels.is_empty()
                            && self.fields_are_wild(budget, fields, field_count)?
                        {
                            return materialize::append_text(
                                budget,
                                rendered,
                                &mut capacity,
                                "(..)",
                            );
                        }
                        materialize::append_text(budget, rendered, &mut capacity, "(")?;
                        self.append_fields(
                            budget,
                            rendered,
                            &mut capacity,
                            (fields, field_count),
                            |index| labels.get(index).map(String::as_str),
                        )?;
                        materialize::append_text(budget, rendered, &mut capacity, ")")?;
                    }
                    Ok(())
                }
                Constructor::Product => {
                    let names = match self.ty(ty) {
                        Ty::Struct(id, _) => {
                            let info = context.world.struct_info(*id);
                            materialize::append_text(budget, rendered, &mut capacity, &info.name)?;
                            if self.fields_are_wild(budget, fields, field_count)? {
                                materialize::append_text(budget, rendered, &mut capacity, "(..)")?;
                                return Ok(());
                            }
                            info.fields.as_slice()
                        }
                        _ => &[],
                    };
                    materialize::append_text(budget, rendered, &mut capacity, "(")?;
                    self.append_fields(
                        budget,
                        rendered,
                        &mut capacity,
                        (fields, field_count),
                        |index| names.get(index).map(|(name, _)| name.as_str()),
                    )?;
                    materialize::append_text(budget, rendered, &mut capacity, ")")
                }
            },
        }
    }

    fn append_fields(
        &self,
        budget: &dyn Budget,
        rendered: &mut String,
        capacity: &mut u64,
        (mut fields, field_count): (Option<WitnessId>, usize),
        label: impl Fn(usize) -> Option<&'patterns str>,
    ) -> Result<(), CompilerError> {
        for index in 0..field_count {
            budget.work(1)?;
            let field = fields
                .map(|id| self.witnesses.values[id])
                .expect("a witness field for every constructor field");
            if index != 0 {
                materialize::append_text(budget, rendered, capacity, ", ")?;
            }
            if let Some(label) = label(index) {
                materialize::append_text(budget, rendered, capacity, label)?;
                materialize::append_text(budget, rendered, capacity, ": ")?;
            }
            materialize::append_text(budget, rendered, capacity, &self.texts.values[field.text])?;
            fields = field.tail;
        }
        budget.poll()
    }

    fn fields_are_wild(
        &self,
        budget: &dyn Budget,
        mut fields: Option<WitnessId>,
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
        context: &Context<'patterns>,
        budget: &dyn Budget,
        render: Render<'patterns>,
        tail: Option<WitnessId>,
    ) -> Result<Option<WitnessId>, CompilerError> {
        let text = self.push_text(context, budget, render, None, 0)?;
        self.witnesses
            .push_shallow(budget, || Witness { text, tail })
            .map(Some)
    }

    fn wrap_witness(
        &mut self,
        context: &Context<'patterns>,
        budget: &dyn Budget,
        ty: ColumnType<'patterns>,
        ctor: Constructor<'patterns>,
        arity: usize,
        fields: Option<WitnessId>,
    ) -> Result<Option<WitnessId>, CompilerError> {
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
        let text = self.push_text(context, budget, Render::Ctor { ty, ctor }, fields, count)?;
        self.witnesses
            .push_shallow(budget, || Witness { text, tail })
            .map(Some)
    }

    fn witness_text(&self, witness: WitnessId) -> &str {
        &self.texts.values[self.witnesses.values[witness].text]
    }

    fn expand_heads(
        &mut self,
        budget: &dyn Budget,
        rows: Segment,
    ) -> Result<Segment, CompilerError> {
        let mut has_or = false;
        for index in 0..rows.len {
            budget.work(1)?;
            let row = self.matrix_rows.values[rows.start + index];
            let head = self.pattern_seq(row).expect("a matrix head").head;
            if matches!(self.pattern(head), Pattern::Or(_)) {
                has_or = true;
                break;
            }
        }
        budget.poll()?;
        if !has_or {
            return Ok(rows);
        }
        let start = self.matrix_rows.values.len();
        for index in 0..rows.len {
            budget.work(1)?;
            let row = self.matrix_rows.values[rows.start + index];
            let sequence = *self.pattern_seq(row).expect("a matrix head");
            if !matches!(self.pattern(sequence.head), Pattern::Or(_)) {
                self.push_matrix_row(budget, row)?;
                continue;
            }
            self.pattern_pending
                .push_shallow(budget, || sequence.head)?;
            while let Some(pattern) = self.pattern_pending.pop_transferred(budget)? {
                let step = if let Pattern::Or(alternatives) = *self.pattern(*pattern.as_ref()) {
                    for alternative in (0..alternatives.len).rev() {
                        let id = self.pattern_edge(alternatives, alternative);
                        self.pattern_pending.push_shallow(budget, || id)?;
                    }
                    Ok(())
                } else {
                    let row = self.prepend_pattern(budget, *pattern.as_ref(), sequence.tail)?;
                    self.push_matrix_row(budget, row)
                };
                pattern.finish_in(budget, step)?;
            }
        }
        self.matrix_rows.segment_from(budget, start)
    }

    fn head_ranges(
        &mut self,
        budget: &dyn Budget,
        rows: Segment,
    ) -> Result<Segment, CompilerError> {
        let start = self.range_values.values.len();
        for index in 0..rows.len {
            budget.work(1)?;
            let row = self.matrix_rows.values[rows.start + index];
            let head = self.pattern_seq(row).expect("a matrix head").head;
            if let Pattern::Ctor(Constructor::Range(lo, hi), _) = *self.pattern(head) {
                self.push_range(budget, (lo, hi))?;
            }
        }
        self.range_values.segment_from(budget, start)
    }

    fn atoms(
        &mut self,
        budget: &dyn Budget,
        ranges: Segment,
        full: (Exact, Exact),
    ) -> Result<Segment, CompilerError> {
        let bounds_start = self.bound_values.values.len();
        self.bound_values.push_shallow(budget, || full.0)?;
        for index in 0..ranges.len {
            budget.work(1)?;
            let (lo, hi) = self.range_values.values[ranges.start + index];
            if lo >= full.0 && lo <= full.1 {
                self.bound_values.push_shallow(budget, || lo)?;
            }
            if hi >= full.0 && hi < full.1 {
                let after = hi
                    .succ()
                    .expect("a bound below the domain maximum has a successor");
                self.bound_values.push_shallow(budget, || after)?;
            }
        }
        let bounds = self.bound_values.segment_from(budget, bounds_start)?;
        budget.sort(
            u64::try_from(bounds.len).map_err(|_| budget.overflow_error())?,
            16,
        )?;
        budget.poll()?;
        let end = bounds.end(budget)?;
        self.bound_values.values[bounds.start..end].sort_unstable();
        let atoms_start = self.range_values.values.len();
        let mut previous: Option<Exact> = None;
        for index in 0..bounds.len {
            budget.work(1)?;
            let bound = self.bound_values.values[bounds.start + index];
            if previous == Some(bound) {
                continue;
            }
            if let Some(previous) = previous {
                let last = bound
                    .pred()
                    .expect("a bound above another has a predecessor");
                self.push_range(budget, (previous, last))?;
            }
            previous = Some(bound);
        }
        if let Some(previous) = previous {
            self.push_range(budget, (previous, full.1))?;
        }
        self.range_values.segment_from(budget, atoms_start)
    }

    fn specialize_matrix(
        &mut self,
        budget: &dyn Budget,
        rows: Segment,
        ctor: Constructor<'patterns>,
        arity: usize,
    ) -> Result<Segment, CompilerError> {
        let start = self.matrix_rows.values.len();
        for index in 0..rows.len {
            budget.work(1)?;
            let row = self.matrix_rows.values[rows.start + index];
            let sequence = *self.pattern_seq(row).expect("a matrix head");
            match *self.pattern(sequence.head) {
                Pattern::Wild => {
                    let row = self.prepend_wild_patterns(budget, arity, sequence.tail)?;
                    self.push_matrix_row(budget, row)?;
                }
                Pattern::Ctor(found, fields) if ctor_covers(budget, found, ctor)? => {
                    let row = self.prepend_pattern_segment(budget, fields, sequence.tail, arity)?;
                    self.push_matrix_row(budget, row)?;
                }
                Pattern::Ctor(..) => {}
                Pattern::Or(_) => return Err(budget.stop_error(CompilerError::Invalidated)),
            }
        }
        self.matrix_rows.segment_from(budget, start)
    }

    fn run_uncovered(
        &mut self,
        budget: &dyn Budget,
        rows: Segment,
        pattern: PatternSeq,
        ty: TypeSeq<'patterns>,
        witness: Render<'patterns>,
    ) -> Result<(), CompilerError> {
        let default = self.default_matrix(budget, rows)?;
        self.push_task(budget, || UsefulTask::Prefix(witness))?;
        self.push_task(budget, || UsefulTask::Eval {
            rows: default,
            patterns: pattern.tail,
            types: ty.tail,
        })
    }

    fn default_matrix(
        &mut self,
        budget: &dyn Budget,
        rows: Segment,
    ) -> Result<Segment, CompilerError> {
        let start = self.matrix_rows.values.len();
        for index in 0..rows.len {
            budget.work(1)?;
            let row = self.matrix_rows.values[rows.start + index];
            let sequence = *self.pattern_seq(row).expect("a matrix head");
            if matches!(self.pattern(sequence.head), Pattern::Wild) {
                self.push_matrix_row(budget, sequence.tail)?;
            }
        }
        self.matrix_rows.segment_from(budget, start)
    }

    fn first_gap(
        &mut self,
        budget: &dyn Budget,
        ranges: Segment,
        full: (Exact, Exact),
    ) -> Result<Option<Exact>, CompilerError> {
        let start = self.range_values.values.len();
        for index in 0..ranges.len {
            budget.work(1)?;
            let range = self.range_values.values[ranges.start + index];
            if range.0 <= range.1 && range.1 >= full.0 && range.0 <= full.1 {
                self.push_range(budget, range)?;
            }
        }
        let sorted = self.range_values.segment_from(budget, start)?;
        budget.sort(
            u64::try_from(sorted.len).map_err(|_| budget.overflow_error())?,
            32,
        )?;
        budget.poll()?;
        let end = sorted.end(budget)?;
        self.range_values.values[sorted.start..end].sort_unstable();
        let mut next = full.0;
        for index in 0..sorted.len {
            budget.work(1)?;
            let (lo, hi) = self.range_values.values[sorted.start + index];
            if lo > next {
                budget.poll()?;
                return Ok(Some(next));
            }
            let Some(after) = hi.succ() else {
                budget.poll()?;
                return Ok(None);
            };
            next = next.max(after);
            if next > full.1 {
                budget.poll()?;
                return Ok(None);
            }
        }
        budget.poll()?;
        Ok((next <= full.1).then_some(next))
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

pub(super) fn check_match<'world>(
    budget: &dyn Budget,
    world: &'world World,
    module: ModuleId,
    ast: &'world ast::Module,
    pat_resolutions: &'world HashMap<PatId, PatRes>,
    input: &MatchInput<'world>,
) -> Result<retire::Transferred<Vec<Diagnostic>>, CompilerError> {
    let mut diagnostics = TransferredVec::new(budget)?;
    let mut workspace = match Workspace::new(budget) {
        Ok(workspace) => workspace,
        Err(error) => return Err(reject_diagnostics(budget, diagnostics, error)),
    };
    let context = Context {
        world,
        module,
        ast,
        pat_resolutions,
    };
    let result = check_match_in(budget, &context, input, &mut workspace, &mut diagnostics);
    match retire::finish(budget, workspace, result) {
        Ok(()) => Ok(diagnostics.finish()),
        Err(error) => Err(reject_diagnostics(budget, diagnostics, error)),
    }
}

fn heads_cover(
    budget: &dyn Budget,
    workspace: &Workspace<'_>,
    rows: Segment,
    ctor: Constructor<'_>,
) -> Result<bool, CompilerError> {
    for index in 0..rows.len {
        budget.work(1)?;
        let row = workspace.matrix_rows.values[rows.start + index];
        let head = workspace.pattern_seq(row).expect("a matrix head").head;
        if head_covers(budget, workspace.pattern(head), ctor)? {
            return Ok(true);
        }
    }
    budget.poll()?;
    Ok(false)
}

fn head_covers(
    budget: &dyn Budget,
    head: &Pattern<'_>,
    ctor: Constructor<'_>,
) -> Result<bool, CompilerError> {
    if let Pattern::Ctor(found, _) = head {
        ctor_eq(budget, *found, ctor)
    } else {
        budget.work(1)?;
        budget.poll()?;
        Ok(false)
    }
}

fn ctor_covers(
    budget: &dyn Budget,
    found: Constructor<'_>,
    wanted: Constructor<'_>,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    let covers = match (found, wanted) {
        (Constructor::Range(lo, hi), Constructor::Range(wanted_lo, wanted_hi)) => {
            lo <= wanted_lo && wanted_hi <= hi
        }
        _ => ctor_eq(budget, found, wanted)?,
    };
    budget.poll()?;
    Ok(covers)
}

fn reject_diagnostics(
    budget: &dyn Budget,
    diagnostics: TransferredVec<Diagnostic>,
    error: CompilerError,
) -> CompilerError {
    diagnostics.finish().reject_in(budget, error)
}

fn check_match_in<'context>(
    budget: &dyn Budget,
    context: &Context<'context>,
    input: &MatchInput<'context>,
    workspace: &mut Workspace<'context>,
    diagnostics: &mut TransferredVec<Diagnostic>,
) -> Result<(), CompilerError> {
    let &MatchInput {
        scrutinee,
        arms,
        span,
        source,
    } = input;

    for arm in arms {
        budget.work(1)?;
        budget.poll()?;
        if context.marked(budget, workspace, arm.pat)? {
            return Ok(());
        }
    }

    for (index, arm) in arms.iter().enumerate() {
        budget.work(1)?;
        budget.poll()?;
        let normalized = context.normalize(budget, workspace, arm.pat)?;
        let arm_span = context.ast.pat(arm.pat).span;
        let roots = workspace.coverage_segment(budget)?;
        let useful = context.useful(
            budget,
            workspace,
            roots,
            normalized,
            ColumnType::Input(scrutinee),
        )?;
        if workspace.undecided {
            return workspace.reset_query(budget);
        }
        let written = matches!(source, ast::MatchSource::Match) || index == 0;
        if !useful.is_useful() && written {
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
        } else if !useful.is_useful() {
            let pattern_span = context.ast.pat(arms[0].pat).span;
            let diagnostic = if matches!(source, ast::MatchSource::WhileLet) {
                retire::diagnostic(
                    budget,
                    Severity::Error,
                    "irrefutable-let-pattern",
                    pattern_span,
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
                    pattern_span,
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
            workspace.coverage.push_shallow(budget, || normalized)?;
        }
    }

    let wild = workspace.wild(budget)?;
    let roots = workspace.coverage_segment(budget)?;
    let uncovered = context.useful(budget, workspace, roots, wild, ColumnType::Input(scrutinee))?;
    if let Usefulness::Useful(Some(witness)) = uncovered {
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

fn ctor_eq(
    budget: &dyn Budget,
    left: Constructor<'_>,
    right: Constructor<'_>,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    let equal = match (left, right) {
        (Constructor::Str(left), Constructor::Str(right)) => {
            materialize::text_eq(budget, left, right)?
        }
        (Constructor::Variant(left), Constructor::Variant(right)) => left == right,
        (Constructor::Bool(left), Constructor::Bool(right)) => left == right,
        (Constructor::Range(left_lo, left_hi), Constructor::Range(right_lo, right_hi)) => {
            left_lo == right_lo && left_hi == right_hi
        }
        (Constructor::Product, Constructor::Product) => true,
        _ => false,
    };
    budget.poll()?;
    Ok(equal)
}

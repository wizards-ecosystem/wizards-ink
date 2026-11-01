use crate::ast::{self, ExprId};
use crate::check::ModuleTables;
use crate::compiler_control::materialize::{
    Budget, copy_owned_text, push_prepaid, retire_collection, retire_owned_text, retire_text,
    text_eq, u64_len,
};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerRequest};
use crate::db::AnalysisRole;
use crate::span::Span;

use super::{
    ARM, Fit, HOLE, Open, Plan, ProgramView, RetireWithRequest, Session, Shape, Slot, Uses,
    WITNESS_FAILED, candidate_source, projection, render, retire_offsets, retire_texts,
    retire_uses, slots, visit_program_diagnostics,
};

const NO_SKELETON: &str = "closing the prefix's open constructs leaves other diagnostics";

const OTHER_SOURCES: &str = "another source has diagnostics once the prefix is truncated";

const NO_FILL: &str = "no literal or exact fit fills an open position";

struct SkeletonCheck<'check, 'view> {
    request: &'check CompilerRequest,
    view: ProgramView<'view>,
    index: usize,
    file: &'check str,
    offset: u32,
    shape: &'check Shape,
    holes: &'check [u32],
}

struct Published<'plan, 'session, 'request> {
    projection: &'plan projection::Projection<'session, 'request>,
    ast: &'plan ast::Module,
    tables: &'plan ModuleTables,
    shape: &'plan Shape,
    offset: u32,
}

impl Published<'_, '_, '_> {
    fn slot_plan(
        &self,
        slot: Slot,
        operand: &mut Option<String>,
    ) -> Result<Option<(Option<String>, u32)>, CompilerError> {
        match slot {
            Slot::Operand => self.operand_plan(slot, operand),
            Slot::Tail(frame) => self.tail_plan(slot, frame),
            Slot::Arm(frame) => self.arm_plan(slot, frame),
        }
    }

    fn operand_plan(
        &self,
        slot: Slot,
        operand: &mut Option<String>,
    ) -> Result<Option<(Option<String>, u32)>, CompilerError> {
        let meter = self.projection.meter();
        let Some(expr) = operand_at(meter, self.ast, self.offset)? else {
            return Ok(None);
        };
        let Some(ty) = self.type_of(expr)? else {
            return Ok(None);
        };
        let literal = literal_for(slot, &ty);
        *operand = Some(ty);
        let Some(literal) = literal else {
            return Ok(None);
        };
        Ok(Some((Some(copy_owned_text(meter, literal)?), self.offset)))
    }

    fn tail_plan(
        &self,
        slot: Slot,
        frame: usize,
    ) -> Result<Option<(Option<String>, u32)>, CompilerError> {
        let meter = self.projection.meter();
        let Some(Open::Block { at }) = self.shape.frames.get(frame).copied() else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let Some((block, statements)) = block_at(meter, self.ast, at)? else {
            return Ok(None);
        };
        let progress = progress_point(meter, self.shape, frame, self.offset)?;
        let supplied = match last_expression(meter, self.ast, statements, progress)? {
            Some(expr) => match self.type_of(expr)? {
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
            ""
        } else {
            let Some(literal) = self.literal_of(slot, block)? else {
                return Ok(None);
            };
            literal
        };
        let end = self.ast.expr(block).span.end.saturating_sub(1);
        Ok(Some((Some(copy_owned_text(meter, literal)?), end)))
    }

    fn arm_plan(
        &self,
        slot: Slot,
        frame: usize,
    ) -> Result<Option<(Option<String>, u32)>, CompilerError> {
        let meter = self.projection.meter();
        let Some(Open::Arms { at }) = self.shape.frames.get(frame).copied() else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let Some((matched, arms)) = match_at(meter, self.ast, at)? else {
            return Ok(None);
        };
        let mut needed = false;
        for arm in arms {
            meter.work(1)?;
            needed |= self.ast.pat(arm.pat).span.start >= self.offset;
        }
        if !needed {
            return Ok(Some((None, at)));
        }
        let Some(literal) = self.literal_of(slot, matched)? else {
            return Ok(None);
        };
        Ok(Some((Some(copy_owned_text(meter, literal)?), at)))
    }

    fn type_of(&self, expr: ExprId) -> Result<Option<String>, CompilerError> {
        self.projection.meter().lookup(4)?;
        match self.tables.expr_tys.get(&expr) {
            Some(ty) => self.projection.show(ty).map(Some),
            None => Ok(None),
        }
    }

    fn literal_of(&self, slot: Slot, expr: ExprId) -> Result<Option<&'static str>, CompilerError> {
        let Some(ty) = self.type_of(expr)? else {
            return Ok(None);
        };
        let literal = literal_for(slot, &ty);
        retire_owned_text(self.projection.meter(), ty)?;
        Ok(literal)
    }

    fn collect_unused(
        &self,
        body_start: u32,
        unused: &mut Vec<Unused>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.projection.meter();
        let used = referenced_before(meter, self.ast, self.tables, body_start, self.offset)?;
        let collected = (|| -> Result<(), CompilerError> {
            for binding in &self.tables.bindings {
                meter.work(1)?;
                if binding.parameter
                    || binding.name.starts_with('_')
                    || binding.declaration.start < body_start
                    || binding.declaration.end > self.offset
                    || contains_span(meter, &used, binding.declaration)?
                    || is_linear(meter, self.ast, self.tables, binding.declaration)?
                {
                    continue;
                }
                let found = Unused {
                    name: copy_owned_text(meter, &binding.name)?,
                    ty: self.projection.show(&binding.ty)?,
                    from: binding.visible_from,
                    over: binding.over,
                };
                meter.admit_retirement(1)?;
                push_prepaid(meter, unused, capacity, found)?;
            }
            Ok(())
        })();
        retire_offsets(meter, used)?;
        collected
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
    /// The plan a clean published program predicts: each slot takes the type of the code in its
    /// place, which the skeleton's hole expects wherever the prefix types alike in both.
    pub(super) fn predict(
        &self,
        request: &CompilerRequest,
        index: usize,
        offset: u32,
        shape: &Shape,
    ) -> Result<Option<Plan>, CompilerError> {
        let meter = request.control();
        if self.published_program_flagged(meter)? {
            meter.poll()?;
            return Ok(None);
        }
        let Some((_, body)) =
            projection::context::body_spans_at(meter, self.view(), index, offset)?
        else {
            return Ok(None);
        };
        let mut fills = Vec::new();
        let mut fill_capacity = 0;
        let mut probes = Vec::new();
        let mut probe_capacity = 0;
        let mut unused = Vec::new();
        let mut unused_capacity = 0;
        let mut operand = None;
        let predicted = projection::Projection::run(self, request, |projection| {
            let published = Published {
                projection,
                ast: self.modules[index].ast(),
                tables: &self.checked.module_tables[index],
                shape,
                offset,
            };
            for slot in slots(shape) {
                meter.work(1)?;
                let Some((fill, probe)) = published.slot_plan(slot, &mut operand)? else {
                    return Ok(None);
                };
                meter.admit_retirement(1)?;
                push_prepaid(meter, &mut fills, &mut fill_capacity, fill)?;
                meter.admit_retirement(1)?;
                push_prepaid(meter, &mut probes, &mut probe_capacity, probe)?;
            }
            published.collect_unused(body.start, &mut unused, &mut unused_capacity)?;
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
        settle_plan(meter, fills, retired, predicted.map(|uses| uses.ok_or(()))).map(Result::ok)
    }

    /// The fills planned from what the checker reports for the prefix closed with `???` at each slot.
    pub(super) fn skeleton_plan(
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
            |view| {
                plan_fills(&SkeletonCheck {
                    request,
                    view,
                    index,
                    file,
                    offset,
                    shape,
                    holes: &holes,
                })
            },
        );
        retire_owned_text(meter, skeleton)?;
        retire_offsets(meter, holes)?;
        plan
    }

    fn published_program_flagged(&self, meter: &CompilerControl) -> Result<bool, CompilerError> {
        let mut flagged = false;
        for (module, tables) in self.modules.iter().zip(&self.checked.module_tables) {
            meter.work(1)?;
            flagged |= !tables.diagnostics.is_empty() || !tables.holes.is_empty();
            crate::syntax::visit_with_budget(meter, &module.lexed, &module.parsed, |_| {
                flagged = true;
                Ok(())
            })?;
        }
        Ok(flagged)
    }
}

/// The widest published expression starting at `offset`: the code where the dangling operand goes.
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

/// What fills a slot expecting `expected` without ranking fits: nothing for a valueless tail, or a
/// built-in literal. The batch check of the completion decides whether a fill is right.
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

/// Where the prefix leaves block `frame`: the next open block or match inside it, or its end.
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

/// The last statement begun before `progress`, if an expression: the value left at the block's end.
fn last_expression(
    budget: &dyn Budget,
    ast: &ast::Module,
    block: &ast::Block,
    progress: u32,
) -> Result<Option<ExprId>, CompilerError> {
    let mut last = None;
    for statement in &block.statements {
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

/// The declarations of the bindings the published body names before `offset`, innermost visible.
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
                tables.name_resolutions.get(&expr_id(budget, item)?),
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
                let key = (binding.over.len(), u32::MAX - binding.declaration.start);
                if best.is_none_or(|(_, best_key)| key < best_key) {
                    best = Some((binding.declaration, key));
                }
            }
            if let Some((declaration, _)) = best {
                budget.admit_retirement(1)?;
                push_prepaid(budget, &mut used, &mut capacity, declaration)?;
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

/// Whether the binding at `declaration` holds a value without `Copy`, which the checker never reports unused.
fn is_linear(
    budget: &dyn Budget,
    ast: &ast::Module,
    tables: &crate::check::ModuleTables,
    declaration: Span,
) -> Result<bool, CompilerError> {
    // Every key is charged: stopping early would tie the bill to hash order.
    let mut linear = false;
    for pattern in tables.linear_pats.keys() {
        budget.work(1)?;
        linear |= ast.pat(*pattern).span == declaration;
    }
    Ok(linear)
}

/// Places each binding the completion must use: `let _ = name` at the innermost block tail where
/// it is visible per `probes`, or the dangling operand of its type. `None` when one has no place.
fn place_uses(
    budget: &dyn Budget,
    shape: &Shape,
    probes: &[u32],
    operand: Option<&str>,
    unused: &[Unused],
    fills: &mut [Option<String>],
) -> Result<Option<Uses>, CompilerError> {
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
    retire_collection(budget, values.iter(), allocated, |budget, value| {
        retire_text(budget, &value.name).and_then(|()| retire_text(budget, &value.ty))
    })
}

fn settle_plan<R>(
    budget: &dyn Budget,
    fills: Vec<Option<String>>,
    retired: Result<(), CompilerError>,
    planned: Result<Result<Uses, R>, CompilerError>,
) -> Result<Result<Plan, R>, CompilerError> {
    match planned {
        Ok(Ok(uses)) => {
            retired?;
            Ok(Ok((fills, uses)))
        }
        Ok(Err(reason)) => {
            retired?;
            retire_texts(budget, fills)?;
            Ok(Err(reason))
        }
        Err(error) => {
            if retired.is_ok() {
                retire_texts(budget, fills)?;
            }
            Err(error)
        }
    }
}

/// The fills from the skeleton's checked holes, and where each binding reported unused gets used.
fn plan_fills(check: &SkeletonCheck<'_, '_>) -> Result<Result<Plan, &'static str>, CompilerError> {
    let meter = check.request.control();
    let mut fills = Vec::new();
    let mut fill_capacity = 0;
    let mut unused = Vec::new();
    let mut unused_capacity = 0;
    let planned = (|| {
        if let Err(reason) = fill_slots(check, &mut fills, &mut fill_capacity)? {
            return Ok(Err(reason));
        }
        if let Err(reason) =
            read_skeleton_diagnostics(check, &mut fills, &mut unused, &mut unused_capacity)?
        {
            return Ok(Err(reason));
        }
        place_unused(check, &unused, &mut fills)
    })();
    let retired = retire_offsets(meter, unused);
    settle_plan(meter, fills, retired, planned)
}

fn expr_id(budget: &dyn Budget, item: usize) -> Result<ExprId, CompilerError> {
    u32::try_from(item)
        .map(ExprId)
        .map_err(|_| budget.overflow_error())
}

fn fill_slots(
    check: &SkeletonCheck<'_, '_>,
    fills: &mut Vec<Option<String>>,
    capacity: &mut u64,
) -> Result<Result<(), &'static str>, CompilerError> {
    let SkeletonCheck {
        request,
        view,
        file,
        shape,
        holes,
        ..
    } = *check;
    let meter = request.control();
    projection::Projection::run_view(view, request, |projection| {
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
            push_prepaid(meter, fills, capacity, Some(fill))?;
        }
        Ok(Ok(()))
    })
}

fn read_skeleton_diagnostics(
    check: &SkeletonCheck<'_, '_>,
    fills: &mut [Option<String>],
    unused: &mut Vec<Span>,
    capacity: &mut u64,
) -> Result<Result<(), &'static str>, CompilerError> {
    let SkeletonCheck {
        request,
        view,
        index,
        offset,
        shape,
        holes,
        ..
    } = *check;
    let meter = request.control();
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
            return push_prepaid(meter, unused, capacity, span);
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
    Ok(Ok(()))
}

fn place_unused(
    check: &SkeletonCheck<'_, '_>,
    unused: &[Span],
    fills: &mut [Option<String>],
) -> Result<Result<Uses, &'static str>, CompilerError> {
    let SkeletonCheck {
        request,
        view,
        index,
        file,
        shape,
        holes,
        ..
    } = *check;
    let meter = request.control();
    let placed = projection::Projection::run_view(view, request, |projection| {
        let operand = match slots(shape).zip(holes).next() {
            Some((Slot::Operand, start)) => projection.written_hole_type(file, start + 1)?,
            _ => None,
        };
        let bindings = unused_bindings(meter, projection, view, index, unused);
        let placed = match &bindings {
            Ok(bindings) => place_uses(meter, shape, holes, operand.as_deref(), bindings, fills),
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
                if binding.declaration != *span {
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

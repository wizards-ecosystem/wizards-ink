use crate::ast::{ExprId, PatId};
use crate::check::infer::TableStorage;
use crate::check::transaction::MapStorage;
use crate::check::transaction::retire;
use crate::check::transaction::retire::Retirement;
use crate::check::types::{ConformanceId, ConstId, EnumId, FnId, InterfaceId, StructId, Ty};
use crate::check::{ArgSource, CallTarget, NameRes, PatRes, world::Evidence};
use crate::check::{
    Binding, BodyInfo, CallRes, ClosureInfo, Hole, ModuleTables, StorageRoot, linear,
};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_vec};
use crate::compiler_control::materialize::{copy_text, reserve_set};
use crate::diagnostics::{Diagnostic, FixIt, Label, TextEdit};
use crate::span::Span;
use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::hash::Hash;

use super::identity::Kind;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::check) enum BindingUse {
    Definition(Kind, u32),
    Expr(usize, ExprId),
    Pat(usize, PatId),
    Span(usize, Span),
}

type BindingObserver<'a> = dyn Fn(BindingUse) -> Result<(), CompilerError> + 'a;

pub(in crate::check) struct FunctionBinding {
    pub(in crate::check) id: FnId,
    pub(in crate::check) source_module: usize,
}

pub(in crate::check) struct SpanBinding {
    pub(in crate::check) source: Span,
    pub(in crate::check) target: Span,
}

pub(in crate::check) struct ModuleBinding {
    pub(in crate::check) target: usize,
    pub(in crate::check) identity: Option<(usize, usize, Span)>,
    pub(in crate::check) exprs: HashMap<u32, ExprId>,
    pub(in crate::check) pats: HashMap<u32, PatId>,
    pub(in crate::check) spans: Vec<SpanBinding>,
    pub(in crate::check) expr_capacity: u64,
    pub(in crate::check) pat_capacity: u64,
    pub(in crate::check) span_capacity: u64,
}

pub(in crate::check) struct Bindings {
    pub(in crate::check) modules: HashMap<usize, ModuleBinding>,
    pub(in crate::check) functions: HashMap<u32, FunctionBinding>,
    pub(in crate::check) constants: HashMap<u32, ConstId>,
    pub(in crate::check) structs: HashMap<u32, StructId>,
    pub(in crate::check) enums: HashMap<u32, EnumId>,
    pub(in crate::check) interfaces: HashMap<u32, InterfaceId>,
    pub(in crate::check) conformances: HashMap<u32, ConformanceId>,
    pub(in crate::check) effects: HashMap<u32, crate::check::effects::EffectId>,
}

pub(in crate::check) struct Rebinding<'a> {
    pub(in crate::check) budget: &'a dyn Budget,
    pub(in crate::check) bindings: &'a Bindings,
    pub(in crate::check) module: usize,
    pub(in crate::check) observer: Option<&'a BindingObserver<'a>>,
}

impl Bindings {
    pub(in crate::check) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(9)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let modules = retire::admit(budget, 1, HashMap::new)?;
        let functions = retire::admit(budget, 1, HashMap::new)?;
        let constants = retire::admit(budget, 1, HashMap::new)?;
        let structs = retire::admit(budget, 1, HashMap::new)?;
        let enums = retire::admit(budget, 1, HashMap::new)?;
        let interfaces = retire::admit(budget, 1, HashMap::new)?;
        let conformances = retire::admit(budget, 1, HashMap::new)?;
        let effects = retire::admit(budget, 1, HashMap::new)?;
        Ok(owner
            .create(|| Self {
                modules,
                functions,
                constants,
                structs,
                enums,
                interfaces,
                conformances,
                effects,
            })
            .into_inner())
    }
}

impl ModuleBinding {
    pub(in crate::check) fn new(budget: &dyn Budget, target: usize) -> Result<Self, CompilerError> {
        budget.nodes(4)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let exprs = retire::admit(budget, 1, HashMap::new)?;
        let pats = retire::admit(budget, 1, HashMap::new)?;
        let spans = retire::admit(budget, 1, Vec::new)?;
        Ok(owner
            .create(|| Self {
                target,
                identity: None,
                exprs,
                pats,
                spans,
                expr_capacity: 0,
                pat_capacity: 0,
                span_capacity: 0,
            })
            .into_inner())
    }
}

impl Retirement for FunctionBinding {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [])
    }
}

impl Retirement for SpanBinding {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [])
    }
}

impl Retirement for ModuleBinding {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.exprs, &self.pats, &self.spans])
    }
}

impl Retirement for Bindings {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.modules,
                &self.functions,
                &self.constants,
                &self.structs,
                &self.enums,
                &self.interfaces,
                &self.conformances,
                &self.effects,
            ],
        )
    }
}

impl Rebinding<'_> {
    pub(in crate::check) fn module_id(
        &self,
        source: crate::check::types::ModuleId,
    ) -> Result<crate::check::types::ModuleId, CompilerError> {
        self.budget.lookup(8)?;
        let binding = self
            .bindings
            .modules
            .get(&(source.0 as usize))
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        let target = u32::try_from(binding.target).map_err(|_| self.budget.overflow_error())?;
        Ok(crate::check::types::ModuleId(target))
    }

    fn observe(&self, value: BindingUse) -> Result<(), CompilerError> {
        match self.observer {
            Some(observer) => observer(value),
            None => Ok(()),
        }
    }

    fn semantic<T: Copy>(
        &self,
        kind: Kind,
        values: &HashMap<u32, T>,
        index: u32,
    ) -> Result<T, CompilerError> {
        self.observe(BindingUse::Definition(kind, index))?;
        self.id(values, index)
    }

    pub(in crate::check) fn owned<T>(
        &self,
        make: impl FnOnce() -> Result<T, CompilerError>,
    ) -> Result<T, CompilerError> {
        self.budget.nodes(1)?;
        let owner = RetirementPermit::new(self.budget, 1)?;
        owner.create(make).into_inner()
    }

    fn text(&self, text: &str) -> Result<String, CompilerError> {
        self.owned(|| copy_text(self.budget, text))
    }

    pub(in crate::check) fn scalar<T: Copy>(&self, value: T) -> Result<T, CompilerError> {
        self.owned(|| Ok(value))
    }

    pub(in crate::check) fn vector<T, U>(
        &self,
        values: &[T],
        mut copy: impl FnMut(&T) -> Result<U, CompilerError>,
    ) -> Result<Vec<U>, CompilerError> {
        self.owned(|| {
            let mut output = Vec::new();
            reserve_vec(self.budget, &mut output, &mut 0, values.len())?;
            for value in values {
                self.budget.work(1)?;
                output.push(copy(value)?);
            }
            Ok(output)
        })
    }

    fn append<T, U>(
        &self,
        source: &[T],
        target: &mut Vec<U>,
        capacity: &std::cell::Cell<u64>,
        mut copy: impl FnMut(&T) -> Result<U, CompilerError>,
    ) -> Result<(), CompilerError> {
        let required = target
            .len()
            .checked_add(source.len())
            .ok_or_else(|| self.budget.overflow_error())?;
        let mut next = capacity.get();
        reserve_vec(self.budget, target, &mut next, required)?;
        capacity.set(next);
        for value in source {
            self.budget.work(1)?;
            target.push(copy(value)?);
        }
        self.budget.poll()
    }

    fn slots(&self, values: &HashSet<u32>) -> Result<HashSet<u32>, CompilerError> {
        self.owned(|| {
            let mut output = HashSet::new();
            reserve_set(self.budget, &mut output, &mut 0, values.len())?;
            for value in values {
                self.budget.work(1)?;
                output.insert(self.scalar(*value)?);
            }
            Ok(output)
        })
    }

    fn map<K: Copy + Eq + Hash + Retirement, V>(
        &self,
        source: &HashMap<K, V>,
        target: &mut HashMap<K, V>,
        storage: &MapStorage,
        mut key: impl FnMut(K) -> Result<K, CompilerError>,
        mut value: impl FnMut(&V) -> Result<V, CompilerError>,
    ) -> Result<(), CompilerError> {
        let capacity = storage.prepare_reserve_insertions(self.budget, target, source.len())?;
        capacity.commit();
        for (old_key, old_value) in source {
            self.budget.work(1)?;
            let key = key(*old_key)?;
            self.budget.lookup(std::mem::size_of::<K>() as u64)?;
            let retirement = key.retirement_work_in(self.budget)?;
            self.budget.nodes(1)?;
            let pair = RetirementPermit::new(self.budget, 1 + retirement)?;
            let entry = pair.create(|| target.entry(key)).into_inner();
            let Entry::Vacant(entry) = entry else {
                return Err(self.invalid());
            };
            let value = value(old_value)?;
            entry.insert(value);
        }
        Ok(())
    }

    fn diagnostic(&self, value: &Diagnostic) -> Result<Diagnostic, CompilerError> {
        self.diagnostic_transferred(value)
            .map(retire::Transferred::into_inner)
    }

    pub(in crate::check) fn diagnostic_transferred(
        &self,
        value: &Diagnostic,
    ) -> Result<retire::Transferred<Diagnostic>, CompilerError> {
        self.budget.nodes(1)?;
        retire::prepare_transfer_with(self.budget, 1)?.try_create(|| {
            Ok(Diagnostic {
                code: value.code,
                severity: value.severity,
                span: self.span(value.span)?,
                message: self.text(&value.message)?,
                labels: self.vector(&value.labels, |label| {
                    self.owned(|| {
                        Ok(Label {
                            span: self.span(label.span)?,
                            message: self.text(&label.message)?,
                        })
                    })
                })?,
                fixits: self.vector(&value.fixits, |fixit| {
                    self.owned(|| {
                        Ok(FixIt {
                            message: self.text(&fixit.message)?,
                            applicability: fixit.applicability,
                            edits: self.vector(&fixit.edits, |edit| {
                                self.owned(|| {
                                    Ok(TextEdit {
                                        span: self.span(edit.span)?,
                                        replacement: self.text(&edit.replacement)?,
                                    })
                                })
                            })?,
                        })
                    })
                })?,
            })
        })
    }

    fn body(&self, value: &BodyInfo) -> Result<BodyInfo, CompilerError> {
        self.owned(|| {
            Ok(BodyInfo {
                slots: value.slots,
                slot_tys: self.vector(&value.slot_tys, |ty| self.ty(ty))?,
                param_bounds: self
                    .vector(&value.param_bounds, |bounds| bounds.copy_in(self.budget))?,
                cells: self.slots(&value.cells)?,
                entry_captures: self.vector(&value.entry_captures, |entry| self.scalar(*entry))?,
            })
        })
    }

    fn closure(&self, value: &ClosureInfo) -> Result<ClosureInfo, CompilerError> {
        self.owned(|| {
            Ok(ClosureInfo {
                escaping: value.escaping,
                captures: self.vector(&value.captures, |capture| self.scalar(*capture))?,
                capture_cells: self.slots(&value.capture_cells)?,
            })
        })
    }

    fn call(&self, value: &CallRes) -> Result<CallRes, CompilerError> {
        self.owned(|| {
            Ok(CallRes {
                target: self.target(value.target)?,
                args: self.vector(&value.args, |arg| {
                    self.scalar(self.argument(value.target, *arg)?)
                })?,
                inout_sources: self.vector(&value.inout_sources, |source| {
                    self.owned(|| {
                        Ok(crate::check::InoutSource {
                            param: source.param,
                            mode: source.mode,
                            ty: self.ty(&source.ty)?,
                        })
                    })
                })?,
            })
        })
    }

    pub(in crate::check) fn drop_plan(
        &self,
        values: &[linear::Drop],
    ) -> Result<Vec<linear::Drop>, CompilerError> {
        self.vector(values, |value| {
            self.owned(|| {
                Ok(linear::Drop {
                    slot: value.slot,
                    moved: self.vector(&value.moved, |path| {
                        self.vector(path, |field| self.scalar(*field))
                    })?,
                    ty: self.ty(&value.ty)?,
                })
            })
        })
    }

    pub(in crate::check) fn tables(
        &self,
        source: &ModuleTables,
        target: &mut ModuleTables,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        let ModuleTables {
            diagnostics,
            name_res,
            marked_names,
            storage_roots,
            call_res,
            call_type_args,
            dictionaries,
            field_res,
            index_kind,
            pat_res,
            iter_slots,
            bodies,
            closures,
            opt_flatten,
            float_exprs,
            hole_owed,
            linear_exprs,
            linear_temps,
            linear_pats,
            drops,
            unwind_drops,
            pre_call_drops,
            writeback_drops,
            bindings,
            holes,
            fn_flows,
            expr_tys,
            pat_tys,
        } = source;
        macro_rules! expr_map {
            ($field:ident, $copy:expr) => {
                self.map(
                    $field,
                    &mut target.$field,
                    &storage.$field,
                    |key| self.expr(key),
                    $copy,
                )?;
            };
        }
        macro_rules! pat_map {
            ($field:ident, $copy:expr) => {
                self.map(
                    $field,
                    &mut target.$field,
                    &storage.$field,
                    |key| self.pat(key),
                    $copy,
                )?;
            };
        }
        expr_map!(name_res, |value| self.scalar(self.name(*value)?));
        expr_map!(marked_names, |value| self.owned(|| Ok(
            crate::check::MarkedName {
                declaration: self.span(value.declaration)?,
                boundary: self.span(value.boundary)?,
            }
        )));
        expr_map!(storage_roots, |value| self.owned(|| Ok(StorageRoot {
            body: self.expr(value.body)?,
            slot: value.slot,
        })));
        expr_map!(call_res, |value| self.call(value));
        expr_map!(call_type_args, |value| self.vector(value, |ty| self.ty(ty)));
        expr_map!(dictionaries, |value| self
            .vector(value, |evidence| self.scalar(self.evidence(*evidence)?)));
        expr_map!(field_res, |value| self.scalar(*value));
        expr_map!(index_kind, |value| self.scalar(*value));
        pat_map!(pat_res, |value| self.pattern(value));
        expr_map!(iter_slots, |value| self.scalar(*value));
        expr_map!(bodies, |value| self.body(value));
        expr_map!(closures, |value| self.closure(value));
        expr_map!(opt_flatten, |value| self.scalar(*value));
        expr_map!(linear_exprs, |value| self.ty(value));
        expr_map!(linear_temps, |value| self.scalar(*value));
        pat_map!(linear_pats, |value| self.ty(value));
        expr_map!(pre_call_drops, |value| self.drop_plan(value));
        expr_map!(fn_flows, |value| self.row(value));
        expr_map!(expr_tys, |value| self.ty(value));
        pat_map!(pat_tys, |value| self.ty(value));
        self.map(
            drops,
            &mut target.drops,
            &storage.drops,
            |span| self.span(span),
            |value| self.drop_plan(value),
        )?;
        self.map(
            unwind_drops,
            &mut target.unwind_drops,
            &storage.unwind_drops,
            |span| self.span(span),
            |value| self.drop_plan(value),
        )?;
        self.map(
            writeback_drops,
            &mut target.writeback_drops,
            &storage.writeback_drops,
            |(expr, ordinal)| Ok((self.expr(expr)?, ordinal)),
            |value| self.drop_plan(value),
        )?;
        let mut capacity = storage.float_exprs.get();
        let required = target
            .float_exprs
            .len()
            .checked_add(float_exprs.len())
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_set(
            self.budget,
            &mut target.float_exprs,
            &mut capacity,
            required,
        )?;
        storage.float_exprs.set(capacity);
        for expr in float_exprs {
            target.float_exprs.insert(self.scalar(self.expr(*expr)?)?);
        }
        let mut capacity = storage.hole_owed.get();
        let required = target
            .hole_owed
            .len()
            .checked_add(hole_owed.len())
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_set(self.budget, &mut target.hole_owed, &mut capacity, required)?;
        storage.hole_owed.set(capacity);
        for expr in hole_owed {
            target.hole_owed.insert(self.scalar(self.expr(*expr)?)?);
        }
        self.append(
            diagnostics,
            &mut target.diagnostics,
            &storage.diagnostics,
            |value| self.diagnostic(value),
        )?;
        self.append(bindings, &mut target.bindings, &storage.bindings, |value| {
            self.owned(|| {
                Ok(Binding {
                    name: self.text(&value.name)?,
                    ty: self.ty(&value.ty)?,
                    decl: self.span(value.decl)?,
                    visible_from: self
                        .span(Span::new(value.visible_from, value.visible_from))?
                        .start,
                    over: self.span(value.over)?,
                    assignable: value.assignable,
                    is_param: value.is_param,
                })
            })
        })?;
        self.append(holes, &mut target.holes, &storage.holes, |value| {
            self.owned(|| {
                Ok(Hole {
                    expr: self.expr(value.expr)?,
                    span: self.span(value.span)?,
                    ty: self.ty(&value.ty)?,
                    expected: value
                        .expected
                        .as_deref()
                        .map(|text| self.text(text))
                        .transpose()?,
                })
            })
        })?;
        self.budget.poll()
    }
    fn invalid(&self) -> CompilerError {
        self.budget.stop_error(CompilerError::Invalidated)
    }

    fn id<T: Copy>(&self, values: &HashMap<u32, T>, index: u32) -> Result<T, CompilerError> {
        self.budget.lookup(4)?;
        values.get(&index).copied().ok_or_else(|| self.invalid())
    }

    fn module(&self, module: usize) -> Result<&ModuleBinding, CompilerError> {
        self.budget.lookup(4)?;
        self.bindings
            .modules
            .get(&module)
            .ok_or_else(|| self.invalid())
    }

    pub(in crate::check) fn expr_in(
        &self,
        module: usize,
        id: ExprId,
    ) -> Result<ExprId, CompilerError> {
        self.observe(BindingUse::Expr(module, id))?;
        let module = self.module(module)?;
        if let Some((expressions, _, _)) = module.identity {
            self.budget.lookup(1)?;
            return ((id.0 as usize) < expressions)
                .then_some(id)
                .ok_or_else(|| self.invalid());
        }
        self.id(&module.exprs, id.0)
    }

    pub(in crate::check) fn expr(&self, id: ExprId) -> Result<ExprId, CompilerError> {
        self.expr_in(self.module, id)
    }

    pub(in crate::check) fn pat(&self, id: PatId) -> Result<PatId, CompilerError> {
        self.observe(BindingUse::Pat(self.module, id))?;
        let module = self.module(self.module)?;
        if let Some((_, patterns, _)) = module.identity {
            self.budget.lookup(1)?;
            return ((id.0 as usize) < patterns)
                .then_some(id)
                .ok_or_else(|| self.invalid());
        }
        self.id(&module.pats, id.0)
    }

    pub(in crate::check) fn span(&self, span: Span) -> Result<Span, CompilerError> {
        self.observe(BindingUse::Span(self.module, span))?;
        let module = self.module(self.module)?;
        if let Some((_, _, source)) = module.identity {
            self.budget.lookup(1)?;
            return (source.start <= span.start && span.end <= source.end)
                .then_some(span)
                .ok_or_else(|| self.invalid());
        }
        let owners = &module.spans;
        let (mut low, mut high) = (0, owners.len());
        while low < high {
            self.budget.lookup(8)?;
            let middle = low + (high - low) / 2;
            if owners[middle].source.start <= span.start {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        while let Some(index) = low.checked_sub(1) {
            low = index;
            self.budget.lookup(8)?;
            let owner = &owners[index];
            if span.end <= owner.source.end {
                let start = owner
                    .target
                    .start
                    .checked_add(span.start - owner.source.start);
                let end = owner
                    .target
                    .start
                    .checked_add(span.end - owner.source.start);
                if let (Some(start), Some(end)) = (start, end)
                    && end <= owner.target.end
                {
                    return Ok(Span::new(start, end));
                }
            }
        }
        Err(self.invalid())
    }

    pub(in crate::check) fn ty(&self, ty: &Ty) -> Result<Ty, CompilerError> {
        ty.copy_rebinding_in(
            self.budget,
            |id| self.semantic(Kind::Struct, &self.bindings.structs, id.0),
            |id| self.semantic(Kind::Enum, &self.bindings.enums, id.0),
            |id| self.effect(id),
        )
    }

    pub(in crate::check) fn ty_prepaid(
        &self,
        ty: &Ty,
    ) -> Result<crate::check::types::PrepaidTy, CompilerError> {
        ty.copy_rebinding_prepaid_in(
            self.budget,
            |id| self.semantic(Kind::Struct, &self.bindings.structs, id.0),
            |id| self.semantic(Kind::Enum, &self.bindings.enums, id.0),
            |id| self.effect(id),
        )
    }

    pub(in crate::check) fn effect(
        &self,
        id: crate::check::effects::EffectId,
    ) -> Result<crate::check::effects::EffectId, CompilerError> {
        self.semantic(Kind::Effect, &self.bindings.effects, id.0)
    }

    pub(in crate::check) fn row(
        &self,
        row: &crate::check::types::Row,
    ) -> Result<crate::check::types::Row, CompilerError> {
        crate::check::types::rebind_row(self.budget, |id| self.effect(id))(row)
    }

    pub(in crate::check) fn function_id(&self, id: FnId) -> Result<FnId, CompilerError> {
        Ok(self.function(id)?.id)
    }

    fn function(&self, id: FnId) -> Result<&FunctionBinding, CompilerError> {
        self.observe(BindingUse::Definition(Kind::Function, id.0))?;
        self.budget.lookup(4)?;
        self.bindings
            .functions
            .get(&id.0)
            .ok_or_else(|| self.invalid())
    }

    pub(in crate::check) fn name(&self, name: NameRes) -> Result<NameRes, CompilerError> {
        Ok(match name {
            NameRes::Local(_) | NameRes::Capture(_) | NameRes::Builtin(_) => name,
            NameRes::Fn(id) => NameRes::Fn(self.function(id)?.id),
            NameRes::Const(id) => {
                NameRes::Const(self.semantic(Kind::Constant, &self.bindings.constants, id.0)?)
            }
            NameRes::StructCtor(id) => {
                NameRes::StructCtor(self.semantic(Kind::Struct, &self.bindings.structs, id.0)?)
            }
            NameRes::Variant(id, variant) => NameRes::Variant(
                self.semantic(Kind::Enum, &self.bindings.enums, id.0)?,
                variant,
            ),
        })
    }

    pub(in crate::check) fn target(&self, target: CallTarget) -> Result<CallTarget, CompilerError> {
        Ok(match target {
            CallTarget::Fn(id) => CallTarget::Fn(self.function(id)?.id),
            CallTarget::StructCtor(id) => {
                CallTarget::StructCtor(self.semantic(Kind::Struct, &self.bindings.structs, id.0)?)
            }
            CallTarget::StructUpdate(id) => CallTarget::StructUpdate(self.semantic(
                Kind::Struct,
                &self.bindings.structs,
                id.0,
            )?),
            CallTarget::Variant(id, variant) => CallTarget::Variant(
                self.semantic(Kind::Enum, &self.bindings.enums, id.0)?,
                variant,
            ),
            CallTarget::Requirement {
                interface,
                requirement,
                bound,
            } => CallTarget::Requirement {
                interface: self.semantic(
                    Kind::Interface,
                    &self.bindings.interfaces,
                    interface.0,
                )?,
                requirement,
                bound,
            },
            CallTarget::Builtin(_) | CallTarget::Value => target,
        })
    }

    pub(in crate::check) fn argument(
        &self,
        target: CallTarget,
        argument: ArgSource,
    ) -> Result<ArgSource, CompilerError> {
        Ok(match argument {
            ArgSource::Default(expr) => {
                let CallTarget::Fn(function) = target else {
                    return Err(self.invalid());
                };
                ArgSource::Default(self.expr_in(self.function(function)?.source_module, expr)?)
            }
            ArgSource::Receiver | ArgSource::Given(_) => argument,
        })
    }

    pub(in crate::check) fn evidence(&self, evidence: Evidence) -> Result<Evidence, CompilerError> {
        Ok(match evidence {
            Evidence::Bound(_) => evidence,
            Evidence::Conformance(id) => Evidence::Conformance(self.semantic(
                Kind::Conformance,
                &self.bindings.conformances,
                id.0,
            )?),
        })
    }

    fn pattern_fields(&self, fields: &[(u32, PatId)]) -> Result<Vec<(u32, PatId)>, CompilerError> {
        self.budget.nodes(1)?;
        let mut rebound = retire::admit(self.budget, 1, Vec::new)?;
        reserve_vec(self.budget, &mut rebound, &mut 0, fields.len())?;
        for (field, pat) in fields {
            self.budget.work(1)?;
            let pat = self.pat(*pat)?;
            self.budget.nodes(1)?;
            rebound.push(retire::admit(self.budget, 3, || (*field, pat))?);
        }
        Ok(rebound)
    }

    pub(in crate::check) fn pattern(&self, pattern: &PatRes) -> Result<PatRes, CompilerError> {
        self.budget.nodes(1)?;
        let owner = RetirementPermit::new(self.budget, 1)?;
        match pattern {
            PatRes::Binding(slot) => Ok(owner.create(|| PatRes::Binding(*slot)).into_inner()),
            PatRes::Variant {
                enm,
                variant,
                fields,
            } => {
                let enm = self.semantic(Kind::Enum, &self.bindings.enums, enm.0)?;
                let rebound = self.pattern_fields(fields)?;
                Ok(owner
                    .create(|| PatRes::Variant {
                        enm,
                        variant: *variant,
                        fields: rebound,
                    })
                    .into_inner())
            }
            PatRes::Struct { id, fields } => {
                let id = self.semantic(Kind::Struct, &self.bindings.structs, id.0)?;
                let rebound = self.pattern_fields(fields)?;
                Ok(owner
                    .create(|| PatRes::Struct {
                        id,
                        fields: rebound,
                    })
                    .into_inner())
            }
        }
    }
}

impl Retirement for BindingUse {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [])
    }
}

impl Retirement for std::sync::Arc<Bindings> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile};

    #[test]
    fn vacant_map_entries_admit_before_values_and_preserve_duplicate_and_abnormal_targets() {
        let source = HashMap::from([(ExprId(4), 7u32)]);
        let setup = CompilerControl::new(CompilerProfile::default());
        let bindings = Bindings::new(&setup).unwrap();
        let exercise = |budget: &dyn Budget| {
            budget.nodes(1)?;
            let mut target = retire::admit(budget, 1, HashMap::new)?;
            let storage = MapStorage::default();
            let rebinding = Rebinding {
                budget,
                bindings: &bindings,
                module: 0,
                observer: None,
            };
            rebinding.map(
                &source,
                &mut target,
                &storage,
                |key| rebinding.scalar(key),
                |value| rebinding.scalar(*value),
            )?;
            assert_eq!(target, source);
            retire::finish(budget, target, Ok(()))
        };
        let measured = CompilerControl::new(CompilerProfile::default());
        exercise(&measured).unwrap();
        let usage = measured.usage();
        for (work, storage, success) in [
            (usage.work, usage.storage, true),
            (usage.work - 1, usage.storage, false),
            (usage.work, usage.storage - 1, false),
        ] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = exercise(&budget);
            if success {
                assert_eq!(result, Ok(()));
                assert_eq!(budget.usage(), usage);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
        let budget = CompilerControl::new(CompilerProfile::default());
        budget.nodes(1).unwrap();
        let mut target = retire::admit(&budget, 1, HashMap::new).unwrap();
        let storage = MapStorage::default();
        let rebinding = Rebinding {
            budget: &budget,
            bindings: &bindings,
            module: 0,
            observer: None,
        };
        rebinding
            .map(
                &source,
                &mut target,
                &storage,
                |key| rebinding.scalar(key),
                |value| rebinding.scalar(*value),
            )
            .unwrap();
        let values = std::cell::Cell::new(0);
        let result = rebinding.map(
            &source,
            &mut target,
            &storage,
            |key| rebinding.scalar(key),
            |_| {
                values.set(values.get() + 1);
                Ok(0)
            },
        );
        assert_eq!(result, Err(CompilerError::Invalidated));
        assert_eq!(values.get(), 0);
        assert_eq!(target, source);
        retire::finish(&setup, target, Ok(())).unwrap();
        for kind in 0..3 {
            let budget = CompilerControl::new(CompilerProfile::default());
            budget.nodes(1).unwrap();
            let mut target = retire::admit(&budget, 1, HashMap::new).unwrap();
            let storage = MapStorage::default();
            let rebinding = Rebinding {
                budget: &budget,
                bindings: &bindings,
                module: 0,
                observer: None,
            };
            let entered = std::cell::Cell::new(false);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                rebinding.map(
                    &source,
                    &mut target,
                    &storage,
                    |key| rebinding.scalar(key),
                    |_| {
                        entered.set(true);
                        match kind {
                            0 => Err(budget.stop_error(CompilerError::Invalidated)),
                            1 => {
                                budget.cancel_handle().cancel();
                                budget.poll().map(|()| 0)
                            }
                            2 => panic!("map value callback"),
                            _ => unreachable!(),
                        }
                    },
                )
            }));
            assert!(entered.get());
            match (kind, result) {
                (0, Ok(Err(CompilerError::Invalidated)))
                | (1, Ok(Err(CompilerError::Cancelled)))
                | (2, Err(_)) => {}
                _ => panic!("unexpected value callback outcome"),
            }
            assert!(target.is_empty());
            assert_eq!(source, HashMap::from([(ExprId(4), 7)]));
            retire::finish(&setup, target, Ok(())).unwrap();
        }
        retire::finish(&setup, bindings, Ok(())).unwrap();
    }
}

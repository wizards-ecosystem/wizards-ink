use crate::api::{Fit, HoleAt, Symbol, SymbolKind, module_id};
use crate::check::types::{FnId, Row, Ty};
use crate::check::world::ValueDef;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, admit_aggregate_owner, copy_owned_text, push_prepaid, u64_len,
};

use super::callables::copy_callable_facts;
use super::texts::copy_selected_texts;
use super::{
    Projection, admit_ty_container_owner, admit_ty_vector_owner, copy_owned_ty, retire_ty,
    type_retirement_work,
};

impl Projection<'_, '_> {
    pub(super) fn rank_fits(
        &self,
        index: usize,
        expected: &Ty,
        in_scope: &[Symbol],
        allowed: &[String],
        enclosing: Option<FnId>,
    ) -> Result<Vec<Fit>, CompilerError> {
        use crate::check::hole_fits::{Candidate, HoleFits, Kind};

        let meter = self.meter();
        let itself = enclosing.map(|id| self.session.checked.world.fn_info(id).name.as_str());
        let mut ranked = HoleFits::new_in(meter, expected, allowed, itself)?;
        for (candidate, symbol) in in_scope.iter().enumerate() {
            meter.work(1)?;
            if symbol.ty.is_none() || !ranked.accepts_in(meter, &symbol.name, &symbol.required)? {
                continue;
            }
            let Some(ty) = self.lookup_ty(index, symbol)? else {
                continue;
            };
            let retirement = type_retirement_work(meter, &ty, None)?;
            ranked.consider_in(
                meter,
                &Candidate {
                    index: candidate,
                    name: &symbol.name,
                    ty,
                    effects: &symbol.required,
                },
            )?;
            meter.work(retirement)?;
        }
        let choices = ranked.finish_in(meter)?;
        let mut choices = crate::check::hole_fits::prepare_choice_text_transfer(meter, choices)?;
        let mut output = Vec::new();
        let mut capacity = 0;
        while choices.len() != 0 {
            meter.work(1)?;
            let choice = choices
                .next()
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            let Some(symbol) = in_scope.get(choice.candidate) else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            let Some(ty) = symbol.ty.as_deref() else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            admit_aggregate_owner(meter)?;
            let fit = Fit {
                text: choice.text,
                kind: match choice.kind {
                    Kind::Exact => "exact",
                    Kind::Refine => "refine",
                },
                ty: copy_owned_text(meter, ty)?,
                required: copy_selected_texts(meter, symbol.required.iter().map(String::as_str))?,
                callable: symbol
                    .callable
                    .as_ref()
                    .map(|facts| copy_callable_facts(meter, facts))
                    .transpose()?,
            };
            push_prepaid(meter, &mut output, &mut capacity, fit)?;
        }
        drop(choices);
        meter.poll()?;
        Ok(output)
    }

    pub(super) fn describe_hole(
        &mut self,
        index: usize,
        hole: &crate::check::Hole,
    ) -> Result<HoleAt, CompilerError> {
        let meter = self.request.control();
        let offset = hole.span.start;
        let allowed_effects = self.allowed_effects_at(index, offset)?.unwrap_or_default();
        let in_scope = self.symbols_at(index, offset)?;
        let enclosing = self.fn_at(index, offset)?;
        let fits = self.rank_fits(index, &hole.ty, &in_scope, &allowed_effects, enclosing)?;
        let at = self.locate(index, hole.span)?;
        let expected = self.hole_text(hole)?;
        admit_aggregate_owner(meter)?;
        meter.poll()?;
        Ok(HoleAt {
            at,
            expected,
            allowed_effects,
            in_scope,
            fits,
        })
    }

    pub(super) fn hole_text(&self, hole: &crate::check::Hole) -> Result<String, CompilerError> {
        copy_owned_text(self.meter(), hole.expected.as_deref().unwrap_or("_"))
    }

    /// The expected type of the hole at `offset`, without ranking its fits.
    pub(in crate::api) fn written_hole_type(
        &mut self,
        file: &str,
        offset: u32,
    ) -> Result<Option<String>, CompilerError> {
        let meter = self.request.control();
        let Some(index) = self.index_of(file)? else {
            return Ok(None);
        };
        for hole in &self.session.checked.module_tables[index].holes {
            meter.work(1)?;
            if hole.span.start <= offset && offset <= hole.span.end {
                return self.hole_text(hole).map(Some);
            }
        }
        meter.poll()?;
        Ok(None)
    }

    pub(in crate::api) fn written_hole(
        &mut self,
        file: &str,
        offset: u32,
    ) -> Result<Option<(HoleAt, Ty)>, CompilerError> {
        let meter = self.request.control();
        let Some(index) = self.index_of(file)? else {
            return Ok(None);
        };
        let mut found = None;
        for hole in &self.session.checked.module_tables[index].holes {
            meter.work(1)?;
            if hole.span.start <= offset && offset <= hole.span.end {
                found = Some(hole);
                break;
            }
        }
        let Some(hole) = found else {
            meter.poll()?;
            return Ok(None);
        };
        let ty = copy_owned_ty(meter, &hole.ty)?;
        let described = self.describe_hole(index, hole)?;
        meter.poll()?;
        Ok(Some((described, ty)))
    }

    fn lookup_ty(&self, index: usize, symbol: &Symbol) -> Result<Option<Ty>, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let found = match symbol.kind {
            SymbolKind::Binding | SymbolKind::Parameter => {
                let Some(at) = symbol.declared_at.as_ref() else {
                    return Ok(None);
                };
                let Some(module) = self.index_of(&at.file)? else {
                    return Ok(None);
                };
                let mut found = None;
                for binding in &self.session.checked.module_tables[module].bindings {
                    meter.work(1)?;
                    if binding.declaration == at.span {
                        found = Some(copy_owned_ty(meter, &binding.ty)?);
                        break;
                    }
                }
                found
            }
            SymbolKind::Function => {
                let functions = match self.visible_value(index, &symbol.name)? {
                    Some(ValueDef::Fns(functions)) => Some(functions),
                    _ => {
                        meter.lookup(u64_len(meter, symbol.name.len())?)?;
                        world.prelude_fns.get(&symbol.name)
                    }
                };
                meter.work(1)?;
                match functions.and_then(|functions| functions.first()) {
                    Some(id) => {
                        let function = world.fn_info(*id);
                        Some(self.function_ty(
                            function.params.iter().map(|parameter| &parameter.ty),
                            &function.return_type,
                            Row::Uses(world.declared_row_in(meter, &function.declared_effects)?),
                        )?)
                    }
                    None => None,
                }
            }
            SymbolKind::Constant => match self.visible_value(index, &symbol.name)? {
                Some(ValueDef::Const(id)) => {
                    meter.work(1)?;
                    let Some(ty) = self.session.checked.const_tys.get(id.0 as usize) else {
                        return Err(meter.stop_error(CompilerError::Invalidated));
                    };
                    Some(copy_owned_ty(meter, ty)?)
                }
                _ => None,
            },
            SymbolKind::Variant => {
                let Some((id, variant)) = self.bare_variant(module_id(index), &symbol.name)? else {
                    return Ok(None);
                };
                let info = world.enum_info(id);
                let mut args = Vec::new();
                let mut args_capacity = 0;
                for parameter in 0..info.generics {
                    meter.work(1)?;
                    admit_ty_container_owner(meter, 0)?;
                    push_prepaid(meter, &mut args, &mut args_capacity, Ty::Param(parameter))?;
                }
                admit_ty_vector_owner(meter, &args)?;
                let result = Ty::Enum(id, args);
                meter.work(1)?;
                let Some((_, payload)) = info.variants.get(variant as usize) else {
                    return Err(meter.stop_error(CompilerError::Invalidated));
                };
                if payload.is_empty() {
                    Some(result)
                } else {
                    let function = self.function_ty(payload, &result, Row::free())?;
                    retire_ty(meter, &result)?;
                    Some(function)
                }
            }
            SymbolKind::Builtin | SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Module => {
                None
            }
        };
        meter.poll()?;
        Ok(found)
    }

    fn function_ty<'params>(
        &self,
        params: impl IntoIterator<Item = &'params Ty>,
        return_type: &Ty,
        row: Row,
    ) -> Result<Ty, CompilerError> {
        let meter = self.meter();
        let mut copied = Vec::new();
        let mut capacity = 0;
        for parameter in params {
            meter.work(1)?;
            let parameter = copy_owned_ty(meter, parameter)?;
            push_prepaid(meter, &mut copied, &mut capacity, parameter)?;
        }
        let return_type = copy_owned_ty(meter, return_type)?;
        let return_type = self.boxed_ty(return_type)?;
        admit_ty_vector_owner(meter, &copied)?;
        meter.poll()?;
        Ok(Ty::Fn(copied, return_type, row))
    }
}

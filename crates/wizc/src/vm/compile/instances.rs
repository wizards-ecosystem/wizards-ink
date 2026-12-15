use std::borrow::Cow;
use std::collections::HashMap;
use std::rc::Rc;

use crate::check::types::Ty;
use crate::check::world::Evidence;
use crate::interp::run_fn;
use crate::mono::{Discovery, InstanceId, Unit};
use wizir::code::{ScalarType, TypeId};
use wizir::ids::{ExprId, FnId, ItemId, ModuleId};

use super::bodies::Pending;
use super::{Compiler, intern_type, scalar_entry, scalar_type};

/// The instances discovery found and the program function each one became.
pub(super) struct Mono {
    pub(super) discovery: Discovery,
    functions: HashMap<InstanceId, FnId>,
    /// How many program functions each function site has so far.
    sites: HashMap<(ModuleId, ItemId), u32>,
}

impl Mono {
    pub(super) fn new(discovery: Discovery) -> Self {
        Self {
            discovery,
            functions: HashMap::new(),
            sites: HashMap::new(),
        }
    }
}

/// What a body is lowered under: the discovery unit it belongs to, and the closed type arguments
/// its types are read at; both `None` in an erased program, `theta` `None` in an erased instance.
#[derive(Clone, Default)]
pub(super) struct Instancing {
    pub(super) unit: Option<Unit>,
    pub(super) theta: Option<Rc<[Ty]>>,
}

impl Compiler<'_> {
    /// A type of the body being lowered, closed under its instance's type arguments.
    pub(super) fn close<'ty>(&self, ty: &'ty Ty) -> Cow<'ty, Ty> {
        match &self.instancing.theta {
            Some(theta) if !theta.is_empty() => Cow::Owned(ty.instantiate(theta)),
            _ => Cow::Borrowed(ty),
        }
    }

    pub(super) fn scalar_of(&self, ty: &Ty) -> Option<ScalarType> {
        scalar_type(&self.close(ty))
    }

    /// How many dictionaries the checker counts first among a closure's captures that an instance
    /// leaves out: every bound of the function it is in, which the instance meets by its types.
    pub(super) fn dictionary_captures(&self) -> u32 {
        match (&self.instancing.theta, self.frame().lexical_fn) {
            (Some(_), Some(function)) => {
                self.checked.world.fn_info(function).witnesses.len() as u32
            }
            _ => 0,
        }
    }

    /// Whether the call at `expr` passes dictionaries: a builtin's always, and a function's except
    /// to an instance, which meets its bounds by its types.
    pub(super) fn passes_dictionaries(&self, expr: ExprId) -> bool {
        let (Some(mono), Some(unit)) = (&self.mono, self.instancing.unit) else {
            return true;
        };
        mono.discovery
            .targets
            .get(&(unit, expr))
            .is_none_or(|targets| mono.discovery.instances.get(targets[0]).args.is_none())
    }

    /// The entry of a type of the body being lowered, read at its instance's arguments.
    pub(super) fn type_of(&mut self, ty: &Ty) -> TypeId {
        let closed = self.close(ty).into_owned();
        intern_type(&mut self.program.types, &closed)
    }

    /// The entry of a scalar slot's type.
    pub(super) fn scalar_type_of(&mut self, scalar: ScalarType) -> TypeId {
        scalar_entry(&mut self.program.types, scalar)
    }

    /// How the body of an instance is lowered.
    pub(super) fn instancing_of(&self, id: InstanceId) -> Instancing {
        let mono = self
            .mono
            .as_ref()
            .expect("an instance belongs to a monomorphized program");
        Instancing {
            unit: Some(Unit::Function(id)),
            theta: mono.discovery.instances.get(id).args.clone(),
        }
    }

    /// The program function an instance is, reserved and queued the first time.
    pub(super) fn instance_function(&mut self, id: InstanceId) -> FnId {
        let instancing = self.instancing_of(id);
        let mono = self
            .mono
            .as_mut()
            .expect("an instance belongs to a monomorphized program");
        if let Some(&function) = mono.functions.get(&id) {
            return function;
        }
        let checked = mono.discovery.instances.get(id).function;
        let info = self.checked.world.fn_info(checked);
        let ordinal = mono.sites.entry((info.module, info.site)).or_insert(0);
        let mut run = run_fn(info);
        run.instance = *ordinal;
        *ordinal += 1;
        let function = FnId(self.program.fns.len() as u32);
        mono.functions.insert(id, function);
        let body = self.reserve(info.name.clone(), info.module, info.span);
        self.program.fns.push(body);
        self.program.world.fns.push(run);
        self.pending.push(Pending::Fn {
            id: body,
            fn_id: checked,
            instancing,
        });
        function
    }

    /// The instances discovery found for a site of the body being lowered.
    pub(super) fn targets_at(&self, expr: ExprId) -> Option<&[InstanceId]> {
        let mono = self.mono.as_ref()?;
        let unit = self
            .instancing
            .unit
            .expect("a monomorphized body belongs to a unit");
        Some(
            mono.discovery
                .targets
                .get(&(unit, expr))
                .expect("discovery saw every call and function name lowering reaches"),
        )
    }

    /// The program function a named call or function value at `expr` reaches.
    pub(super) fn callee_at(&mut self, expr: ExprId, checked: FnId) -> FnId {
        match self.targets_at(expr).map(|targets| targets[0]) {
            Some(target) => self.instance_function(target),
            None => self.function(checked),
        }
    }

    /// The instance of the slot guard an index into a domain calls, or of the entries a `for` over
    /// an arena walks, in a monomorphized program.
    pub(super) fn helper_at(&mut self, expr: ExprId, checked: FnId, guard: bool) -> FnId {
        let target = self.mono.as_ref().map(|mono| {
            let unit = self
                .instancing
                .unit
                .expect("a monomorphized body belongs to a unit");
            let helpers = if guard {
                &mono.discovery.guards
            } else {
                &mono.discovery.loops
            };
            *helpers
                .get(&(unit, expr))
                .expect("discovery saw every domain index and loop lowering reaches")
        });
        match target {
            Some(target) => self.instance_function(target),
            None => self.function(checked),
        }
    }

    /// The dictionaries a call at `expr` passes, written as the checker recorded them; inside an
    /// instance its own bounds are its evidence, so every step names a conformance.
    pub(super) fn dictionary_steps(&self, expr: ExprId) -> Option<Vec<Evidence>> {
        if !self.passes_dictionaries(expr) {
            return None;
        }
        let steps = self.frame_tables().dictionaries.get(&expr)?;
        let own = match (&self.mono, self.instancing.unit) {
            (Some(mono), Some(Unit::Function(id))) if self.instancing.theta.is_some() => {
                Rc::clone(&mono.discovery.instances.get(id).evidence)
            }
            _ => return Some(steps.clone()),
        };
        let closed = crate::mono::close_evidence(&self.checked.world, &own, steps)
            .expect("an instance holds evidence for each of its bounds");
        Some(closed.into_iter().map(Evidence::Conformance).collect())
    }

    /// The direct call a requirement call in an instance makes: its implementation's instance and
    /// the dictionaries that implementation takes, every one a conformance.
    pub(super) fn requirement_target(
        &mut self,
        expr: ExprId,
    ) -> Option<(FnId, Vec<Evidence>, Vec<TypeId>)> {
        self.instancing.theta.as_ref()?;
        let target = self.targets_at(expr)?[0];
        let instance = self.mono.as_ref()?.discovery.instances.get(target);
        let checked = instance.function;
        let args = instance.args.clone()?;
        let steps = if self.passes_dictionaries(expr) {
            // An erased implementation takes its conformance's own bounds' dictionaries.
            let crate::check::CallTarget::Requirement { bound, .. } =
                self.frame_tables().call_resolutions[&expr].target
            else {
                unreachable!("a requirement target is a requirement call")
            };
            let (Some(mono), Some(Unit::Function(id))) = (&self.mono, self.instancing.unit) else {
                unreachable!("a requirement call in an instance is in its function's unit")
            };
            let own = &mono.discovery.instances.get(id).evidence;
            let tree = crate::mono::trees(&self.checked.world, own)[bound as usize];
            tree[1..]
                .iter()
                .copied()
                .map(Evidence::Conformance)
                .collect()
        } else {
            Vec::new()
        };
        let expected = self.dictionary_types_for_args(checked, &args);
        Some((self.instance_function(target), steps, expected))
    }

    /// The instance a resource's `close` became, or the function itself in an erased program.
    pub(super) fn close_function(&mut self, checked: FnId) -> FnId {
        let target = self.mono.as_ref().map(|mono| {
            *mono
                .discovery
                .closes
                .iter()
                .find(|&&id| mono.discovery.instances.get(id).function == checked)
                .expect("discovery took every resource's close")
        });
        match target {
            Some(target) => self.instance_function(target),
            None => self.function(checked),
        }
    }
}

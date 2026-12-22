//! Instance discovery ([ADR-0230] item 3): from what the host enters by id, a worklist over each
//! function at the closed type arguments something reaches it with.

mod instances;

use std::collections::{HashMap, HashSet};

pub use instances::{Instance, InstanceId, Instances};
use instances::{bind, closed};

use crate::ast::{self, ExprKind, LoopKind, StmtKind};
use crate::check::types::{ConformanceId, Ty};
use crate::check::world::{Evidence, World};
use crate::check::{CallTarget, Checked, IndexKind, ModuleTables, NameRes};
use crate::interp::ModuleUnit;
use wizexec::interp::ExecutionError;
use wizir::ids::Close;
use wizir::ids::ExprId;
use wizir::ids::{ConstId, FnId, ModuleId};

/// A body discovery walks: a function instance, a test or a constant.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Unit {
    Function(InstanceId),
    Test(u32),
    Const(ConstId),
}

#[derive(Debug)]
pub struct Discovery {
    pub instances: Instances,
    pub main: Option<InstanceId>,
    /// Each resource's `close`, which the host enters with no type arguments: its erased instance.
    pub closes: Vec<InstanceId>,
    pub consts: Vec<ConstId>,
    /// What a site of a body calls or names: one instance, or for a requirement called through a
    /// dictionary, each conformance's implementation in conformance order.
    pub targets: HashMap<(Unit, ExprId), Vec<InstanceId>>,
    /// The slot guard each `a[h]` into a domain calls, by the index expression.
    pub guards: HashMap<(Unit, ExprId), InstanceId>,
    /// The entries each `for` over an arena walks, by the iterable.
    pub loops: HashMap<(Unit, ExprId), InstanceId>,
}

pub fn discover(checked: &Checked, units: &[ModuleUnit<'_>]) -> Result<Discovery, ExecutionError> {
    let world = &checked.world;
    let mut walk = Walk {
        checked,
        world,
        units,
        instances: Instances::default(),
        targets: HashMap::new(),
        guards: HashMap::new(),
        loops: HashMap::new(),
        consts: Vec::new(),
        seen_consts: HashSet::new(),
    };
    let main = checked.main_fn().map(|main| {
        walk.instances
            .request(world, main, Some(Vec::new()), Vec::new(), None)
    });
    let closes = world
        .structs
        .iter()
        .filter_map(|info| match info.close {
            Some(Close::Fn(close)) if info.resource => Some(close),
            _ => None,
        })
        .map(|close| walk.instances.request(world, close, None, Vec::new(), None))
        .collect();
    for (index, test) in world.tests.iter().enumerate() {
        let context = Context {
            unit: Unit::Test(index as u32),
            module: test.module,
            instance: None,
        };
        walk.body(context, [test.body])?;
    }
    let mut next_const = 0;
    loop {
        if let Some(id) = walk.instances.next_unwalked() {
            walk.instance(id)?;
        } else if next_const < walk.consts.len() {
            walk.instances.begin_roots();
            let due = next_const..walk.consts.len();
            next_const = due.end;
            for index in due {
                let id = walk.consts[index];
                let info = world.const_info(id);
                let context = Context {
                    unit: Unit::Const(id),
                    module: info.module,
                    instance: None,
                };
                walk.body(context, [info.value])?;
            }
        } else {
            break;
        }
    }
    Ok(Discovery {
        instances: walk.instances,
        main,
        closes,
        consts: walk.consts,
        targets: walk.targets,
        guards: walk.guards,
        loops: walk.loops,
    })
}

fn broken(invariant: &'static str) -> ExecutionError {
    ExecutionError::InvalidBytecode {
        body: None,
        pc: None,
        invariant,
    }
}

struct Walk<'checked> {
    checked: &'checked Checked,
    world: &'checked World,
    units: &'checked [ModuleUnit<'checked>],
    instances: Instances,
    targets: HashMap<(Unit, ExprId), Vec<InstanceId>>,
    guards: HashMap<(Unit, ExprId), InstanceId>,
    loops: HashMap<(Unit, ExprId), InstanceId>,
    consts: Vec<ConstId>,
    seen_consts: HashSet<ConstId>,
}

/// The body being walked and the instance its types close under; `None` for one with no type
/// parameters in scope.
#[derive(Clone, Copy)]
struct Context {
    unit: Unit,
    module: ModuleId,
    instance: Option<InstanceId>,
}

impl<'checked> Walk<'checked> {
    fn ast(&self, module: ModuleId) -> &'checked ast::Module {
        self.units[module.0 as usize - wizir::language::std_modules()].ast
    }

    fn instance(&mut self, id: InstanceId) -> Result<(), ExecutionError> {
        let info = self.world.fn_info(self.instances.get(id).function);
        let context = Context {
            unit: Unit::Function(id),
            module: info.module,
            instance: Some(id),
        };
        let defaults = info.params.iter().filter_map(|param| param.default);
        self.body(context, defaults.chain([info.body]))
    }

    /// The instance's closed type arguments, or `None` inside an erased instance.
    fn theta(&self, context: Context) -> Option<std::rc::Rc<[Ty]>> {
        match context.instance {
            Some(id) => self.instances.get(id).args.clone(),
            None => Some(std::rc::Rc::from([])),
        }
    }

    /// A type of the body, closed under its instance; open inside an erased one.
    fn close_over(&self, context: Context, ty: &Ty) -> Ty {
        match self.theta(context) {
            Some(theta) if !theta.is_empty() => ty.instantiate(&theta),
            _ => ty.clone(),
        }
    }

    fn body(
        &mut self,
        context: Context,
        roots: impl IntoIterator<Item = ExprId>,
    ) -> Result<(), ExecutionError> {
        let ast = self.ast(context.module);
        let tables = self.checked.tables(context.module);
        for expr in ast.expressions_under(roots) {
            if let Some(resolution) = tables.call_resolutions.get(&expr) {
                match resolution.target {
                    CallTarget::Fn(function) => {
                        let args = tables
                            .call_type_args
                            .get(&expr)
                            .cloned()
                            .unwrap_or_default();
                        let target = self.call(context, tables, expr, function, &args)?;
                        self.targets.insert((context.unit, expr), vec![target]);
                    }
                    CallTarget::Requirement {
                        interface,
                        requirement,
                        bound,
                    } => {
                        let targets = self.requirement(context, interface, requirement, bound)?;
                        self.targets.insert((context.unit, expr), targets);
                    }
                    _ => {}
                }
            }
            match tables.name_resolutions.get(&expr) {
                Some(&NameRes::Fn(function)) => {
                    let target = self.value(context, tables, expr, function);
                    self.targets.insert((context.unit, expr), vec![target]);
                }
                Some(&NameRes::Const(id)) if self.seen_consts.insert(id) => self.consts.push(id),
                _ => {}
            }
            if let Some(&kind) = tables.index_kind.get(&expr) {
                self.domain_index(context, tables, expr, kind)?;
            }
            if let ExprKind::Block(block) = &ast.expr(expr).kind {
                for statement in &block.statements {
                    if let StmtKind::Loop(LoopKind::Iter { iterable, .. }) = statement.kind {
                        self.domain_loop(context, tables, iterable)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// The instance a named call reaches: at its closed type arguments with the evidence its
    /// dictionaries would carry, or the erased instance when the arguments stay open.
    fn call(
        &mut self,
        context: Context,
        tables: &ModuleTables,
        expr: ExprId,
        function: FnId,
        args: &[Ty],
    ) -> Result<InstanceId, ExecutionError> {
        let args: Vec<Ty> = args
            .iter()
            .map(|arg| self.close_over(context, arg))
            .collect();
        let info = self.world.fn_info(function);
        if !args.iter().all(closed) {
            return Ok(self.erased(context, function));
        }
        if args.len() != info.generics as usize {
            return Err(broken(
                "a call records one type argument per type parameter",
            ));
        }
        let steps = tables
            .dictionaries
            .get(&expr)
            .map_or(&[][..], Vec::as_slice);
        let own = context
            .instance
            .map(|id| std::rc::Rc::clone(&self.instances.get(id).evidence));
        let Some(evidence) = close_evidence(self.world, own.as_deref().unwrap_or(&[]), steps)
        else {
            return Ok(self.erased(context, function));
        };
        if trees(self.world, &evidence).len() != info.witnesses.len() {
            return Err(broken("a call's evidence meets each bound of its callee"));
        }
        Ok(self
            .instances
            .request(self.world, function, Some(args), evidence, context.instance))
    }

    fn erased(&mut self, context: Context, function: FnId) -> InstanceId {
        self.instances
            .request(self.world, function, None, Vec::new(), context.instance)
    }

    /// A requirement call through bound `bound`: in an instance, the implementation its evidence's
    /// conformance gives, at the conforming type's arguments; in an erased body, every
    /// conformance's implementation, erased, as the dictionary may name any of them.
    fn requirement(
        &mut self,
        context: Context,
        interface: crate::check::types::InterfaceId,
        requirement: u32,
        bound: u32,
    ) -> Result<Vec<InstanceId>, ExecutionError> {
        let instance = context
            .instance
            .ok_or(broken("a requirement call is inside a function"))?;
        let (lexical, args, evidence) = {
            let instance = self.instances.get(instance);
            (
                instance.function,
                instance.args.clone(),
                std::rc::Rc::clone(&instance.evidence),
            )
        };
        let Some(theta) = args else {
            let arms: Vec<FnId> = self
                .world
                .conformances
                .iter()
                .filter(|conformance| conformance.interface == Some(interface))
                .map(|conformance| {
                    conformance.implementations[requirement as usize]
                        .ok_or(broken("a conformance implements every requirement"))
                })
                .collect::<Result<_, _>>()?;
            return Ok(arms
                .into_iter()
                .map(|function| self.erased(context, function))
                .collect());
        };
        let witness = self
            .world
            .fn_info(lexical)
            .witnesses
            .get(bound as usize)
            .ok_or(broken("a requirement call names a bound of its function"))?;
        let tree = *trees(self.world, &evidence)
            .get(bound as usize)
            .ok_or(broken("an instance holds evidence for each bound"))?;
        let conformance = self.world.conformance_info(tree[0]);
        let function = conformance
            .implementations
            .get(requirement as usize)
            .copied()
            .flatten()
            .ok_or(broken("a conformance implements every requirement"))?;
        let conforming = Ty::Param(witness.param).instantiate(&theta);
        let impl_args: Vec<Ty> = conforming.children().cloned().collect();
        let info = self.world.fn_info(function);
        if impl_args.len() != info.generics as usize
            || trees(self.world, &tree[1..]).len() != info.witnesses.len()
        {
            return Err(broken(
                "an implementation takes its conformance's type parameters and bounds",
            ));
        }
        Ok(vec![self.instances.request(
            self.world,
            function,
            Some(impl_args),
            tree[1..].to_vec(),
            context.instance,
        )])
    }

    /// A function named as a value: the instance its type pins, when that is closed and the
    /// function takes no dictionaries, else the erased one.
    fn value(
        &mut self,
        context: Context,
        tables: &ModuleTables,
        expr: ExprId,
        function: FnId,
    ) -> InstanceId {
        let info = self.world.fn_info(function);
        let mut bound = vec![None; info.generics as usize];
        let pinned = info.witnesses.is_empty()
            && match &tables
                .expr_tys
                .get(&expr)
                .map(|ty| self.close_over(context, ty))
            {
                Some(Ty::Fn(params, result, _)) => {
                    params.len() == info.params.len()
                        && info
                            .params
                            .iter()
                            .zip(params)
                            .all(|(param, ty)| bind(&param.ty, ty, &mut bound))
                        && bind(&info.return_type, result, &mut bound)
                }
                _ => false,
            };
        match bound.into_iter().collect::<Option<Vec<Ty>>>() {
            Some(args) if pinned && args.iter().all(closed) => self.instances.request(
                self.world,
                function,
                Some(args),
                Vec::new(),
                context.instance,
            ),
            _ => self.erased(context, function),
        }
    }

    /// `a[h]` into a domain: the guard that finds `h`'s slot, at the handle's type arguments.
    fn domain_index(
        &mut self,
        context: Context,
        tables: &ModuleTables,
        expr: ExprId,
        kind: IndexKind,
    ) -> Result<(), ExecutionError> {
        let Some(domains) = self.world.domains else {
            return Ok(());
        };
        let locate = match kind {
            IndexKind::Slot | IndexKind::Node => domains.slot_of,
            IndexKind::Link => domains.link_slot_of,
            IndexKind::ListIndex | IndexKind::ListSlice | IndexKind::MapKey => return Ok(()),
        };
        let ExprKind::Index { index, .. } = self.ast(context.module).expr(expr).kind else {
            return Err(broken("a domain index is an index expression"));
        };
        let handle = tables
            .expr_tys
            .get(&index)
            .ok_or(broken("a domain index has a handle type"))?;
        let args: Vec<Ty> = handle.children().cloned().collect();
        let target = self.call(context, tables, expr, locate, &args)?;
        self.guards.insert((context.unit, expr), target);
        Ok(())
    }

    /// `for (h, value) in arena`: the entries the loop walks, at the arena's type argument.
    fn domain_loop(
        &mut self,
        context: Context,
        tables: &ModuleTables,
        iterable: ExprId,
    ) -> Result<(), ExecutionError> {
        let (Some(domains), Some(Ty::Struct(id, args))) =
            (self.world.domains, tables.expr_tys.get(&iterable))
        else {
            return Ok(());
        };
        if *id == domains.arena {
            let target = self.call(context, tables, iterable, domains.entries, args)?;
            self.loops.insert((context.unit, iterable), target);
        }
        Ok(())
    }
}

/// The evidence a call's dictionaries carry, each of the caller's own bounds replaced by its tree in
/// `own`, the caller instance's evidence; `None` when the caller has no tree for one.
pub(crate) fn close_evidence(
    world: &World,
    own: &[ConformanceId],
    steps: &[Evidence],
) -> Option<Vec<ConformanceId>> {
    let own = trees(world, own);
    let mut closed = Vec::new();
    for step in steps {
        match *step {
            Evidence::Conformance(id) => closed.push(id),
            Evidence::Bound(bound) => closed.extend_from_slice(own.get(bound as usize)?),
        }
    }
    Some(closed)
}

/// A preorder evidence sequence split into its trees.
pub(crate) fn trees<'evidence>(
    world: &World,
    evidence: &'evidence [ConformanceId],
) -> Vec<&'evidence [ConformanceId]> {
    let mut trees = Vec::new();
    let mut start = 0;
    while start < evidence.len() {
        let mut open = 1;
        let mut end = start;
        while open > 0 && end < evidence.len() {
            open = open + world.conformance_info(evidence[end]).witnesses.len() - 1;
            end += 1;
        }
        trees.push(&evidence[start..end]);
        start = end;
    }
    trees
}

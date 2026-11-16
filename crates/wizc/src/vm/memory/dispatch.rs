//! Closure-set dispatch, an experiment off by default: a call through a value whose reaching
//! closure set is closed with at most four forms checks those forms before the generic lookup.

use std::collections::BTreeSet;

use crate::check::types::FnId;
use crate::vm::code::{
    Body, BodyId, Callee, KnownForm, Op, Program, Reg, Root, local_operand, local_place, operand,
};

use super::Tables;
use super::liveness::{Flow, body_flows};

pub(super) fn branch_entries(code: &[Op]) -> Vec<bool> {
    let mut entries = vec![false; code.len() + 1];
    for &op in code {
        if let Some(target) = jump_target(op) {
            entries[target as usize] = true;
        }
    }
    entries
}

fn jump_target(op: Op) -> Option<u32> {
    match op {
        Op::Jump(target)
        | Op::JumpIfFalse(_, target)
        | Op::JumpIfTrue(_, target)
        | Op::JumpIfIntGe(_, _, target)
        | Op::IncrementInt(_, target) => Some(target),
        _ => None,
    }
}

pub(super) fn callee_body(program: &Program, callee: Callee) -> Option<BodyId> {
    program
        .function(callee)
        .map(|id| program.fns[id.0 as usize])
}

pub(super) fn reachable_bodies(program: &Program, entry: BodyId) -> Vec<bool> {
    let mut seen = vec![false; program.bodies.len()];
    let mut pending = vec![entry];
    while let Some(body) = pending.pop() {
        if std::mem::replace(&mut seen[body.0 as usize], true) {
            continue;
        }
        for op in &program.bodies[body.0 as usize].code {
            let next = match *op {
                Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), ..) => {
                    callee_body(program, callee)
                }
                Op::FnRef(_, id) => Some(program.fns[id.0 as usize]),
                Op::Closure(_, body, _) | Op::CallDefault(_, body) => Some(body),
                Op::ConstRef(_, id) => Some(program.consts[id.0 as usize]),
                _ => None,
            };
            pending.extend(next);
        }
    }
    seen
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Form {
    Closure(BodyId),
    Fn(FnId),
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct Reaching {
    pub(super) open: bool,
    pub(super) forms: BTreeSet<Form>,
}

impl Reaching {
    fn join(&mut self, other: &Self) -> bool {
        let before = (self.open, self.forms.len());
        self.open |= other.open;
        self.forms.extend(other.forms.iter().copied());
        before != (self.open, self.forms.len())
    }

    fn open(&mut self) -> bool {
        !std::mem::replace(&mut self.open, true)
    }
}

pub(super) struct ClosureSets<'program> {
    program: &'program Program,
    flows: Vec<Vec<Flow>>,
    entries: Vec<Vec<bool>>,
    params: Vec<Vec<Reaching>>,
    returns: Vec<Reaching>,
    summary: Vec<Vec<Reaching>>,
    pub(super) external: Vec<bool>,
    pub(super) rounds: usize,
}

pub(super) fn form_body(program: &Program, form: Form) -> BodyId {
    match form {
        Form::Closure(body) => body,
        Form::Fn(id) => program.fns[id.0 as usize],
    }
}

fn opened() -> Reaching {
    Reaching {
        open: true,
        forms: BTreeSet::new(),
    }
}

impl ClosureSets<'_> {
    /// The forms `reg` may hold just before `pc`: its definition in the same block, else every
    /// definition in the body.
    pub(super) fn at(&self, body: usize, pc: usize, reg: Reg) -> Reaching {
        self.at_depth(body, pc, reg, 0)
    }

    fn at_depth(&self, body: usize, pc: usize, reg: Reg, depth: u32) -> Reaching {
        if depth > 64 {
            return opened();
        }
        for at in (0..pc).rev() {
            if self.entries[body][at + 1] {
                break;
            }
            if self.flows[body][at].defs.contains(&reg) {
                return self.produced(body, at, reg, depth);
            }
        }
        self.summary[body][reg as usize].clone()
    }

    fn produced(&self, body: usize, at: usize, reg: Reg, depth: u32) -> Reaching {
        let op = self.program.bodies[body].code[at];
        if op.assigned_reg() != Some(reg) {
            return match op {
                Op::Call(_, _, _, _, writebacks)
                    if self.program.writebacks[writebacks as usize]
                        .iter()
                        .any(|writeback| writeback.source.place.root == Root::Local(reg)) =>
                {
                    opened()
                }
                _ => Reaching::default(),
            };
        }
        match op {
            Op::Closure(_, target, _) => Reaching {
                open: false,
                forms: BTreeSet::from([Form::Closure(target)]),
            },
            Op::FnRef(_, id) => Reaching {
                open: false,
                forms: BTreeSet::from([Form::Fn(id)]),
            },
            Op::Assign(_, local_operand!(src, _))
            | Op::Load(_, local_operand!(src, _))
            | Op::Store(_, local_operand!(src, _)) => self.at_depth(body, at, src, depth + 1),
            Op::Call(_, callee, ..) => match self.targets(body, at, callee) {
                Some(targets) => {
                    let mut value = Reaching::default();
                    for target in targets {
                        value.join(&self.returns[target.0 as usize]);
                    }
                    value
                }
                None => opened(),
            },
            _ => opened(),
        }
    }

    fn visit(
        &self,
        index: usize,
        pc: usize,
        op: Op,
        params: &mut [Vec<Reaching>],
        returns: &mut [Reaching],
        escaped: &mut BTreeSet<Form>,
    ) -> bool {
        let program = self.program;
        let mut changed = false;
        let mut tracked: Vec<Reg> = Vec::new();
        match op {
            Op::Assign(_, local_operand!(src, _))
            | Op::Load(_, local_operand!(src, _))
            | Op::Store(local_place!(_), local_operand!(src, _)) => tracked.push(src),
            Op::Return(src) => {
                let value = self.at(index, pc, src);
                if self.external[index] {
                    escaped.extend(value.forms.iter().copied());
                }
                changed |= returns[index].join(&value);
                tracked.push(src);
            }
            Op::Release(_) => tracked.extend(self.flows[index][pc].uses.iter().copied()),
            Op::Call(_, callee, start, count, wb) => {
                if let Callee::Value(reg) = callee {
                    tracked.push(reg);
                }
                let written: Vec<u32> = program.writebacks[wb as usize]
                    .iter()
                    .map(|writeback| writeback.param)
                    .collect();
                for target in self.targets(index, pc, callee).unwrap_or_default() {
                    let slot = target.0 as usize;
                    for param in 0..count.min(params[slot].len() as u32) {
                        if written.contains(&param) {
                            changed |= params[slot][param as usize].open();
                        } else {
                            let value = self.at(index, pc, start + param);
                            changed |= params[slot][param as usize].join(&value);
                            tracked.push(start + param);
                        }
                    }
                }
            }
            _ => {}
        }
        for &reg in &self.flows[index][pc].uses {
            if !tracked.contains(&reg) {
                escaped.extend(self.at(index, pc, reg).forms);
            }
        }
        changed
    }

    fn targets(&self, body: usize, pc: usize, callee: Callee) -> Option<Vec<BodyId>> {
        match callee {
            Callee::Fn(_) | Callee::Dictionary(_) => {
                callee_body(self.program, callee).map(|body| vec![body])
            }
            Callee::Value(reg) => {
                let reaching = self.at(body, pc, reg);
                (!reaching.open).then(|| {
                    reaching
                        .forms
                        .iter()
                        .map(|form| form_body(self.program, *form))
                        .collect()
                })
            }
            _ => None,
        }
    }
}

pub(super) fn closure_sets<'program>(
    program: &'program Program,
    entries: &[BodyId],
) -> ClosureSets<'program> {
    let tables = Tables::of(program);
    let mut sets = ClosureSets {
        program,
        flows: program
            .bodies
            .iter()
            .map(|body| body_flows(body, tables))
            .collect(),
        entries: program
            .bodies
            .iter()
            .map(|body| branch_entries(&body.code))
            .collect(),
        params: program
            .bodies
            .iter()
            .map(|body| vec![Reaching::default(); body.params.len()])
            .collect(),
        returns: vec![Reaching::default(); program.bodies.len()],
        summary: program
            .bodies
            .iter()
            .map(|body| vec![Reaching::default(); body.registers as usize])
            .collect(),
        external: vec![false; program.bodies.len()],
        rounds: 0,
    };
    for entry in entries {
        sets.external[entry.0 as usize] = true;
    }
    loop {
        sets.rounds += 1;
        let mut changed = false;
        let mut params = sets.params.clone();
        let mut returns = sets.returns.clone();
        let mut summary = sets.summary.clone();
        let mut escaped: BTreeSet<Form> = BTreeSet::new();
        for (index, body) in program.bodies.iter().enumerate() {
            if sets.external[index] {
                for param in &mut params[index] {
                    changed |= param.open();
                }
            }
            for (param, value) in params[index].iter().enumerate() {
                changed |= summary[index][param].join(value);
            }
            for (pc, &op) in body.code.iter().enumerate() {
                for &reg in &sets.flows[index][pc].defs {
                    let value = sets.produced(index, pc, reg, 0);
                    changed |= summary[index][reg as usize].join(&value);
                }
                changed |= sets.visit(index, pc, op, &mut params, &mut returns, &mut escaped);
            }
        }
        for form in &escaped {
            let body = form_body(program, *form).0 as usize;
            if !sets.external[body] {
                sets.external[body] = true;
                changed = true;
            }
        }
        sets.params = params;
        sets.returns = returns;
        sets.summary = summary;
        if !changed {
            return sets;
        }
    }
}

pub(super) fn entry_bodies(program: &Program, main: BodyId) -> Vec<BodyId> {
    let mut entries = vec![main];
    entries.extend(program.tests.iter().copied());
    entries.extend(program.consts.iter().copied());
    for body in &program.bodies {
        for op in &body.code {
            if let Op::CallDefault(_, target) = *op {
                entries.push(target);
            }
        }
    }
    entries
}

fn in_loop(code: &[Op]) -> Vec<bool> {
    let mut looping = vec![false; code.len()];
    for (pc, &op) in code.iter().enumerate() {
        if let Some(target) = jump_target(op)
            && (target as usize) <= pc
        {
            for slot in &mut looping[target as usize..=pc] {
                *slot = true;
            }
        }
    }
    looping
}

fn callee_graph(program: &Program, sets: &ClosureSets<'_>) -> Vec<Vec<usize>> {
    program
        .bodies
        .iter()
        .enumerate()
        .map(|(index, body)| {
            let mut next = Vec::new();
            for (pc, &op) in body.code.iter().enumerate() {
                match op {
                    Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), ..) => {
                        next.extend(callee_body(program, callee).map(|body| body.0 as usize));
                    }
                    Op::Call(_, Callee::Value(reg), ..) => next.extend(
                        sets.at(index, pc, reg)
                            .forms
                            .iter()
                            .map(|form| form_body(program, *form).0 as usize),
                    ),
                    _ => {}
                }
            }
            next.sort_unstable();
            next.dedup();
            next
        })
        .collect()
}

fn recursive(graph: &[Vec<usize>], body: usize) -> bool {
    let mut seen = vec![false; graph.len()];
    let mut pending = graph[body].clone();
    while let Some(next) = pending.pop() {
        if next == body {
            return true;
        }
        if !std::mem::replace(&mut seen[next], true) {
            pending.extend(graph[next].iter().copied());
        }
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Origin {
    Param,
    Stored,
    Capture,
    Local,
    Other,
}

fn callee_origin(body: &Body, entries: &[bool], pc: usize, reg: Reg) -> Origin {
    let definitions: Vec<usize> = (0..body.code.len())
        .filter(|&at| body.code[at].assigned_reg() == Some(reg))
        .collect();
    let in_block = (0..pc)
        .rev()
        .take_while(|&at| !entries[at + 1])
        .find(|at| definitions.contains(at));
    let reaching = match (in_block, definitions.as_slice()) {
        (Some(at), _) => Some(at),
        (None, &[only]) if only < pc && reg >= body.param_count() => Some(only),
        _ => None,
    };
    if let Some(at) = reaching {
        return match body.code[at] {
            Op::Assign(_, local_operand!(src, _))
            | Op::Load(_, local_operand!(src, _))
            | Op::Store(_, local_operand!(src, _)) => callee_origin(body, entries, at, src),
            Op::Load(_, operand!(Root::Capture(_), 0, _)) => Origin::Capture,
            Op::Load(..) | Op::ReadPath(..) => Origin::Stored,
            Op::Closure(..) | Op::FnRef(..) => Origin::Local,
            _ => Origin::Other,
        };
    }
    if reg < body.param_count() {
        Origin::Param
    } else {
        Origin::Other
    }
}

pub(super) struct Site {
    pub(super) body: BodyId,
    pub(super) pc: usize,
    pub(super) origin: Origin,
    pub(super) hot: bool,
    pub(super) reaching: Reaching,
}

impl Site {
    pub(super) fn qualifies(&self) -> bool {
        self.hot
            && matches!(self.origin, Origin::Param | Origin::Stored)
            && !self.reaching.open
            && (1..=4).contains(&self.reaching.forms.len())
    }
}

/// Every call through a value in a body `reachable` marks, with its closure set.
pub(super) fn sites<'program>(
    program: &'program Program,
    main: BodyId,
    reachable: &[bool],
) -> (ClosureSets<'program>, Vec<Site>) {
    let sets = closure_sets(program, &entry_bodies(program, main));
    let graph = callee_graph(program, &sets);
    let mut sites = Vec::new();
    for (index, body) in program.bodies.iter().enumerate() {
        if !reachable[index] {
            continue;
        }
        let looping = in_loop(&body.code);
        let entries = branch_entries(&body.code);
        let mut cyclic = None;
        for (pc, &op) in body.code.iter().enumerate() {
            let Op::Call(_, Callee::Value(reg), ..) = op else {
                continue;
            };
            let hot = looping[pc] || *cyclic.get_or_insert_with(|| recursive(&graph, index));
            let reaching = sets.at(index, pc, reg);
            sites.push(Site {
                body: BodyId(index as u32),
                pc,
                origin: callee_origin(body, &entries, pc, reg),
                hot,
                reaching,
            });
        }
    }
    (sets, sites)
}

/// Rewrites each qualifying call reachable from `main` to dispatch over its forms.
pub(in crate::vm) fn specialize(program: &mut Program, main: BodyId) {
    let reachable = reachable_bodies(program, main);
    let (_, sites) = sites(program, main, &reachable);
    for site in sites.into_iter().filter(Site::qualifies) {
        let forms: Vec<KnownForm> = site
            .reaching
            .forms
            .iter()
            .map(|form| match *form {
                Form::Closure(body) => {
                    let (module, site) = program.bodies[body.0 as usize]
                        .site
                        .expect("a closure body knows its site");
                    KnownForm::Closure { module, site, body }
                }
                Form::Fn(id) => {
                    let (module, item, _, _) = program
                        .fn_items
                        .entries()
                        .find(|entry| entry.3 == id)
                        .expect("a function value's function has an item");
                    KnownForm::Fn {
                        module: crate::check::types::ModuleId(module),
                        item,
                        id,
                    }
                }
            })
            .collect();
        let table = program.known_calls.len() as u32;
        program.known_calls.push(forms);
        let op = &mut program.bodies[site.body.0 as usize].code[site.pc];
        if let Op::Call(_, callee, ..) = op
            && let Callee::Value(reg) = *callee
        {
            *callee = Callee::Known(reg, table);
        }
    }
}

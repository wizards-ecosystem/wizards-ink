use std::collections::VecDeque;

use super::{Body, Callee, CaptureSrc, ExecutionError, Op, Program, Reg, Root, Site};
use crate::vm::code::{Mode, Operand, OwnershipClass as Class, ParamMode, Place, Proj};

const READ: &str = "ownership reads an available place";
const COPY: &str = "a linear payload is never copied";
const DISPOSE: &str = "linear ownership is explicitly disposed exactly once";
const CLAIM: &str = "cleanup claims equal independently derived linear ownership";
const JOIN: &str = "linear ownership agrees at every control-flow join";
const VACANCY: &str = "vacancy claims equal stable selected transfers";
const CLASS: &str = "ownership declarations agree with transferred payloads";

#[cfg(test)]
thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static BLOCK_SLOT_CELLS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(super) fn block_state_slot_cells(program: &Program) -> Result<usize, ExecutionError> {
    BLOCK_SLOT_CELLS.set(Some(0));
    let result = verify(program);
    let peak = BLOCK_SLOT_CELLS
        .replace(None)
        .expect("active block-state observation");
    result.map(|()| peak)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cursor {
    Before(Reg),
    Through(Reg),
    Unknown,
}

#[derive(Clone, PartialEq, Eq)]
struct Hole {
    path: Vec<Proj>,
    stable: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Payload {
    class: Class,
    borrowed: bool,
    /// The argument a `close` retires, which only a plan's `retiring` claims.
    retiring: bool,
    holes: Vec<Hole>,
    cursor: Option<Cursor>,
}

impl Payload {
    fn new(class: Class) -> Self {
        Self {
            class,
            borrowed: false,
            retiring: false,
            holes: Vec::new(),
            cursor: None,
        }
    }

    fn linear(&self) -> bool {
        self.class == Class::Linear && !self.borrowed
    }
}

#[derive(Clone, PartialEq, Eq)]
struct State {
    locals: Vec<Option<Payload>>,
    captures: Vec<Option<Payload>>,
    vacancies: Vec<Place>,
    cells: Vec<bool>,
    possible_cells: Vec<bool>,
    occupied: Vec<bool>,
    entry: bool,
}

pub(super) fn overlaps(left: &[Proj], right: &[Proj]) -> bool {
    for (left, right) in left.iter().zip(right) {
        match (left, right) {
            (Proj::Field(a), Proj::Field(b)) if a != b => return false,
            (Proj::Field(_), Proj::Field(_)) => {}
            _ => return true,
        }
    }
    true
}

impl State {
    fn entry(body: &Body) -> Self {
        let mut locals = vec![None; body.registers as usize];
        for (slot, parameter) in locals.iter_mut().zip(&body.params) {
            let mut payload = Payload::new(parameter.ownership);
            payload.borrowed = parameter.mode == ParamMode::Read;
            *slot = Some(payload);
        }
        if body.retires_argument
            && let Some(Some(argument)) = locals.first_mut()
        {
            argument.retiring = true;
        }
        Self {
            locals,
            captures: body
                .captures
                .iter()
                .map(|capture| Some(Payload::new(capture.ownership)))
                .collect(),
            vacancies: Vec::new(),
            cells: (0..body.registers)
                .map(|reg| (reg as usize) < body.params.len() && body.cells.contains(&reg))
                .collect(),
            possible_cells: (0..body.registers)
                .map(|reg| (reg as usize) < body.params.len() && body.cells.contains(&reg))
                .collect(),
            occupied: (0..body.registers)
                .map(|reg| (reg as usize) < body.params.len())
                .collect(),
            entry: true,
        }
    }

    fn slot(&self, root: Root) -> &Option<Payload> {
        match root {
            Root::Local(reg) => &self.locals[reg as usize],
            Root::Capture(index) => &self.captures[index as usize],
        }
    }

    fn slot_mut(&mut self, root: Root) -> &mut Option<Payload> {
        match root {
            Root::Local(reg) => &mut self.locals[reg as usize],
            Root::Capture(index) => &mut self.captures[index as usize],
        }
    }

    fn read(&self, root: Root, path: &[Proj], site: Site) -> Result<&Payload, ExecutionError> {
        self.read_carrying(root, path, &[], site)
    }

    /// Reads the part at `path`, whose `carried` holes move out with it.
    fn read_carrying(
        &self,
        root: Root,
        path: &[Proj],
        carried: &[Hole],
        site: Site,
    ) -> Result<&Payload, ExecutionError> {
        let payload = self.slot(root).as_ref();
        site.require(payload.is_some(), READ)?;
        let payload = payload.expect("checked payload");
        site.require(
            payload.cursor.is_none()
                && !payload
                    .holes
                    .iter()
                    .any(|hole| overlaps(path, &hole.path) && !carried.contains(hole)),
            READ,
        )?;
        Ok(payload)
    }

    /// The stable holes strictly below `path`, which a move of that part
    /// carries with it.
    fn holes_below(&self, root: Root, path: &[Proj]) -> Vec<Hole> {
        self.slot(root).as_ref().map_or_else(Vec::new, |payload| {
            payload
                .holes
                .iter()
                .filter(|hole| {
                    hole.stable && hole.path.len() > path.len() && hole.path.starts_with(path)
                })
                .cloned()
                .collect()
        })
    }

    fn local(&self, reg: Reg, site: Site) -> Result<&Payload, ExecutionError> {
        self.read(Root::Local(reg), &[], site)
    }

    fn selectors(&self, path: &[Proj], site: Site) -> Result<(), ExecutionError> {
        for step in path {
            if let Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) = step {
                self.local(*reg, site)?;
            }
        }
        Ok(())
    }

    fn take(
        &mut self,
        program: &Program,
        root: Root,
        path: &[Proj],
        carried: &[Hole],
        site: Site,
    ) -> Result<Payload, ExecutionError> {
        let payload = self.read_carrying(root, path, carried, site)?.clone();
        site.require(
            !payload.borrowed || payload.class != Class::Linear,
            "a borrowed payload cannot transfer ownership",
        )?;
        if path.is_empty() {
            if let Root::Local(reg) = root {
                self.changing(program, reg, site)?;
                self.invalidate_cursor(reg);
            }
            *self.slot_mut(root) = None;
            self.vacancies.retain(|place| place.root != root);
            Ok(payload)
        } else {
            let root = self.slot_mut(root).as_mut().expect("read payload");
            root.borrowed = false;
            root.holes.retain(|hole| !carried.contains(hole));
            root.holes.push(Hole {
                path: path.to_vec(),
                stable: true,
            });
            Ok(Payload::new(payload.class))
        }
    }

    fn operand(
        &mut self,
        program: &Program,
        operand: Operand,
        selected: Class,
        site: Site,
    ) -> Result<Payload, ExecutionError> {
        let path = &program.paths[operand.place.path as usize];
        self.selectors(path, site)?;
        let carried = if operand.mode == Mode::Move && !path.is_empty() {
            self.holes_below(operand.place.root, path)
        } else {
            Vec::new()
        };
        let mut payload = self
            .read_carrying(operand.place.root, path, &carried, site)?
            .clone();
        if !path.is_empty() {
            site.require(
                selected != Class::Linear || payload.class == Class::Linear,
                CLASS,
            )?;
            payload = Payload::new(selected);
            payload.holes = carried
                .iter()
                .map(|hole| Hole {
                    path: hole.path[path.len()..].to_vec(),
                    stable: true,
                })
                .collect();
        }
        match operand.mode {
            Mode::Copy => {
                site.require(payload.class != Class::Linear, COPY)?;
                payload.borrowed = false;
            }
            Mode::Borrow => payload.borrowed = true,
            Mode::Move => {
                let source_class = self
                    .slot(operand.place.root)
                    .as_ref()
                    .expect("read root")
                    .class;
                self.take(program, operand.place.root, path, &carried, site)?;
                if source_class == Class::Linear
                    && matches!(path.last(), Some(Proj::Index(_)))
                    && !self.vacancies.contains(&operand.place)
                {
                    self.vacancies.push(operand.place);
                }
            }
        }
        Ok(payload)
    }

    fn changing(&mut self, program: &Program, reg: Reg, site: Site) -> Result<(), ExecutionError> {
        let selects = |step: &Proj| matches!(step, Proj::Index(index) | Proj::Key(index) | Proj::Slice(index) if *index == reg);
        site.require(
            !self
                .vacancies
                .iter()
                .any(|place| program.paths[place.path as usize].iter().any(selects)),
            VACANCY,
        )?;
        for payload in self.locals.iter_mut().chain(&mut self.captures).flatten() {
            for hole in &mut payload.holes {
                if hole.path.iter().any(selects) {
                    hole.stable = false;
                }
            }
        }
        Ok(())
    }

    fn invalidate_cursor(&mut self, reg: Reg) {
        for payload in self.locals.iter_mut().chain(&mut self.captures).flatten() {
            if matches!(payload.cursor, Some(Cursor::Before(index) | Cursor::Through(index)) if index == reg)
            {
                payload.cursor = Some(Cursor::Unknown);
            }
        }
    }

    fn assign(
        &mut self,
        program: &Program,
        reg: Reg,
        payload: Payload,
        op: Op,
        site: Site,
    ) -> Result<(), ExecutionError> {
        self.changing(program, reg, site)?;
        site.require(
            !self.locals[reg as usize]
                .as_ref()
                .is_some_and(Payload::linear),
            DISPOSE,
        )?;
        match op {
            Op::IncrementInt(_, _) => {
                for value in self.locals.iter_mut().chain(&mut self.captures).flatten() {
                    if value.cursor == Some(Cursor::Through(reg)) {
                        value.cursor = Some(Cursor::Before(reg));
                    }
                }
            }
            Op::IterAdvance(..) => {}
            _ => self.invalidate_cursor(reg),
        }
        let mut payload = payload;
        if self.possible_cells[reg as usize] {
            site.require(!payload.borrowed || payload.class != Class::Linear, COPY)?;
            payload.borrowed = false;
        }
        self.occupied[reg as usize] = true;
        self.locals[reg as usize] = Some(payload);
        Ok(())
    }

    fn write(
        &mut self,
        program: &Program,
        body: &Body,
        place: Place,
        payload: Payload,
        site: Site,
    ) -> Result<(), ExecutionError> {
        let path = &program.paths[place.path as usize];
        self.selectors(path, site)?;
        if path.is_empty() {
            if let Root::Capture(index) = place.root {
                site.require(
                    compatible(payload.class, body.captures[index as usize].ownership),
                    CLASS,
                )?;
            }
            if let Root::Local(reg) = place.root {
                self.changing(program, reg, site)?;
                self.invalidate_cursor(reg);
            }
            site.require(
                !self.slot(place.root).as_ref().is_some_and(Payload::linear),
                DISPOSE,
            )?;
            let mut payload = payload;
            if let Root::Local(reg) = place.root {
                if body.cells.contains(&reg) {
                    self.cells[reg as usize] = true;
                    self.possible_cells[reg as usize] = true;
                }
                if self.possible_cells[reg as usize] {
                    site.require(!payload.borrowed || payload.class != Class::Linear, COPY)?;
                    payload.borrowed = false;
                }
                self.occupied[reg as usize] = true;
            }
            *self.slot_mut(place.root) = Some(payload);
        } else {
            let root = self.slot_mut(place.root).as_mut();
            site.require(root.is_some(), READ)?;
            let root = root.expect("checked write root");
            site.require(
                payload.class != Class::Linear || root.class == Class::Linear,
                CLASS,
            )?;
            site.require(
                !payload.linear()
                    || root
                        .holes
                        .iter()
                        .any(|hole| hole.stable && hole.path == *path),
                DISPOSE,
            )?;
            site.require(
                !root
                    .holes
                    .iter()
                    .any(|hole| overlaps(path, &hole.path) && (!hole.stable || hole.path != *path)),
                READ,
            )?;
            root.holes.retain(|hole| !hole.stable || hole.path != *path);
            self.vacancies.retain(|vacancy| *vacancy != place);
        }
        Ok(())
    }

    fn claims(
        &self,
        program: &Program,
        plan: u32,
        exact: bool,
        site: Site,
    ) -> Result<(), ExecutionError> {
        let plan = &program.cleanups[plan as usize];
        let mut entries = Vec::new();
        entries.extend(plan.entries.iter());
        let mut named = Vec::new();
        for drop in entries {
            site.require(!named.contains(&drop.slot), CLAIM)?;
            named.push(drop.slot);
            let payload = self.locals[drop.slot as usize].as_ref();
            site.require(
                payload.is_some_and(|value| !value.borrowed && !value.retiring),
                CLAIM,
            )?;
            let payload = payload.expect("checked claimed owner");
            let mut fields: Vec<Vec<u32>> = payload
                .holes
                .iter()
                .filter_map(|path| {
                    path.path
                        .iter()
                        .map(|step| {
                            if let Proj::Field(field) = step {
                                Some(*field)
                            } else {
                                None
                            }
                        })
                        .collect()
                })
                .collect();
            fields.sort();
            let mut claimed = drop.moved.clone();
            claimed.sort();
            site.require(fields == claimed, CLAIM)?;
        }
        if let Some(reg) = plan.retiring {
            site.require(!named.contains(&reg), CLAIM)?;
            named.push(reg);
            site.require(
                self.locals[reg as usize]
                    .as_ref()
                    .is_some_and(|value| value.retiring && value.holes.is_empty()),
                CLAIM,
            )?;
        }
        if exact {
            for (reg, payload) in self.locals.iter().enumerate() {
                site.require(
                    !payload.as_ref().is_some_and(Payload::linear) || named.contains(&(reg as Reg)),
                    CLAIM,
                )?;
            }
        }
        site.require(
            plan.vacancies.iter().enumerate().all(|(index, vacancy)| {
                self.vacancies.contains(vacancy) && !plan.vacancies[..index].contains(vacancy)
            }) && (!exact || plan.vacancies.len() == self.vacancies.len()),
            VACANCY,
        )
    }

    fn cleanup(&mut self, program: &Program, plan: u32, site: Site) -> Result<(), ExecutionError> {
        self.claims(program, plan, false, site)?;
        if let Some(reg) = program.cleanups[plan as usize].retiring {
            self.locals[reg as usize] = None;
        }
        for drop in &program.cleanups[plan as usize].entries {
            self.locals[drop.slot as usize] = None;
            self.vacancies
                .retain(|place| place.root != Root::Local(drop.slot));
        }
        Ok(())
    }

    fn meet(&mut self, other: &Self, site: Site) -> Result<bool, ExecutionError> {
        site.require(
            self.vacancies.len() == other.vacancies.len()
                && self
                    .vacancies
                    .iter()
                    .all(|place| other.vacancies.contains(place)),
            VACANCY,
        )?;
        let mut changed = false;
        for index in 0..self.locals.len() {
            let cells = self.cells[index] && other.cells[index];
            let possible = self.possible_cells[index] || other.possible_cells[index];
            let occupied = self.occupied[index] || other.occupied[index];
            changed |= cells != self.cells[index]
                || possible != self.possible_cells[index]
                || occupied != self.occupied[index];
            self.cells[index] = cells;
            self.possible_cells[index] = possible;
            self.occupied[index] = occupied;
        }
        if self.entry && !other.entry {
            self.entry = false;
            changed = true;
        }
        for (left, right) in self
            .locals
            .iter_mut()
            .chain(&mut self.captures)
            .zip(other.locals.iter().chain(&other.captures))
        {
            if left == right {
                continue;
            }
            match (left.as_mut(), right.as_ref()) {
                (Some(left), Some(right)) => {
                    site.require(
                        (!left.linear() && !right.linear())
                            || (left.class == right.class
                                && left.borrowed == right.borrowed
                                && left.holes.len() == right.holes.len()
                                && left.holes.iter().all(|hole| {
                                    right.holes.iter().any(|other| other.path == hole.path)
                                })),
                        JOIN,
                    )?;
                    let old = left.clone();
                    if left.class != right.class {
                        left.class = if left.class == Class::Linear || right.class == Class::Linear
                        {
                            Class::Linear
                        } else {
                            Class::Counted
                        };
                    }
                    left.borrowed |= right.borrowed;
                    for hole in &right.holes {
                        if let Some(existing) = left
                            .holes
                            .iter_mut()
                            .find(|existing| existing.path == hole.path)
                        {
                            existing.stable &= hole.stable;
                        } else {
                            left.holes.push(hole.clone());
                        }
                    }
                    left.cursor = match (left.cursor, right.cursor) {
                        (None, cursor) | (cursor, None) => cursor,
                        (Some(a), Some(b)) if a == b => Some(a),
                        _ => Some(Cursor::Unknown),
                    };
                    changed |= *left != old;
                }
                (Some(value), None) => {
                    site.require(!value.linear(), JOIN)?;
                    *left = None;
                    changed = true;
                }
                (None, Some(value)) => site.require(!value.linear(), JOIN)?,
                (None, None) => {}
            }
        }
        Ok(changed)
    }
}

fn successors(op: Op, next: usize) -> [Option<usize>; 2] {
    match op {
        Op::Jump(target) | Op::IncrementInt(_, target) => [Some(target as usize), None],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            [Some(next), Some(target as usize)]
        }
        Op::Return(_) | Op::Panic(_) | Op::Unreachable => [None, None],
        _ => [Some(next), None],
    }
}

pub(super) fn verify(program: &Program) -> Result<(), ExecutionError> {
    let mut returned = Vec::with_capacity(program.bodies.len());
    for (index, body) in program.bodies.iter().enumerate() {
        Site {
            body: Some(index as u32),
            pc: None,
        }
        .require(
            moves_linear_captures_first(body),
            "a linear capture moves into a register before the body runs",
        )?;
        returned.push(verify_body(
            program,
            body,
            Site {
                body: Some(index as u32),
                pc: None,
            },
        )?);
    }
    for (index, body) in program.bodies.iter().enumerate() {
        for (pc, op) in body.code.iter().enumerate() {
            if let Op::CallDefault(_, default) = *op {
                Site {
                    body: Some(index as u32),
                    pc: Some(pc as u32),
                }
                .require(
                    returned
                        .get(default.0 as usize)
                        .is_some_and(|classes: &Vec<Class>| {
                            classes
                                .iter()
                                .all(|&class| compatible(class, body.result_ownership[pc]))
                        }),
                    CLASS,
                )?;
            }
        }
    }
    Ok(())
}

/// A body may declare linear captures only as a spawned body does: its first
/// instructions move each of them, in order, into a register.
fn moves_linear_captures_first(body: &Body) -> bool {
    let linear = body
        .captures
        .iter()
        .enumerate()
        .filter(|(_, capture)| capture.ownership == Class::Linear)
        .map(|(index, _)| index as u32);
    let mut code = body.code.iter();
    linear.into_iter().all(|index| {
        matches!(
            code.next(),
            Some(Op::Load(
                _,
                Operand {
                    place: Place {
                        root: Root::Capture(capture),
                        path: 0,
                    },
                    mode: Mode::Move,
                },
            )) if *capture == index
        )
    })
}

/// The class of each value the body returns.
fn verify_body(program: &Program, body: &Body, site: Site) -> Result<Vec<Class>, ExecutionError> {
    if body.code.is_empty() {
        site.require(
            !body
                .params
                .iter()
                .any(crate::vm::code::ParamDecl::owns_linear),
            DISPOSE,
        )?;
        return Ok(Vec::new());
    }
    let mut returned = Vec::new();
    let mut starts = vec![0, body.code.len()];
    for (pc, &op) in body.code.iter().enumerate() {
        if matches!(
            op,
            Op::Jump(_)
                | Op::IncrementInt(..)
                | Op::JumpIfFalse(..)
                | Op::JumpIfTrue(..)
                | Op::JumpIfIntGe(..)
                | Op::Return(_)
                | Op::Panic(_)
                | Op::Unreachable
        ) {
            starts.push(pc + 1);
            starts.extend(successors(op, pc + 1).into_iter().flatten());
        }
    }
    starts.sort_unstable();
    starts.dedup();
    let mut incoming = vec![None; starts.len() - 1];
    incoming[0] = Some(State::entry(body));
    let mut queued = vec![false; incoming.len()];
    queued[0] = true;
    let mut pending = VecDeque::from([0]);
    while let Some(block) = pending.pop_front() {
        queued[block] = false;
        let mut state = incoming[block].clone().expect("reachable ownership block");
        #[cfg(test)]
        BLOCK_SLOT_CELLS.with(|peak| {
            if let Some(previous) = peak.get() {
                let cells = incoming
                    .iter()
                    .flatten()
                    .map(|state| state.locals.len() + state.captures.len())
                    .sum::<usize>()
                    + state.locals.len()
                    + state.captures.len();
                peak.set(Some(previous.max(cells)));
            }
        });
        let end = starts[block + 1];
        for pc in starts[block]..end {
            let site = Site {
                pc: Some(pc as u32),
                ..site
            };
            if !state.entry || !entry_instruction(body.code[pc]) {
                state.claims(program, body.unwind[pc], true, site)?;
            }
            if let Op::Return(reg) = body.code[pc] {
                returned.push(state.local(reg, site)?.class);
            }
            step(program, body, pc, &mut state, site)?;
            state.entry = false;
        }
        for next in successors(body.code[end - 1], end).into_iter().flatten() {
            if next == body.code.len() {
                site.require(
                    !state
                        .locals
                        .iter()
                        .chain(&state.captures)
                        .flatten()
                        .any(Payload::linear),
                    DISPOSE,
                )?;
                continue;
            }
            let target = starts.binary_search(&next).expect("ownership block target");
            let changed = if let Some(previous) = &mut incoming[target] {
                previous.meet(
                    &state,
                    Site {
                        pc: Some(next as u32),
                        ..site
                    },
                )?
            } else {
                incoming[target] = Some(state.clone());
                true
            };
            if changed && !queued[target] {
                queued[target] = true;
                pending.push_back(target);
            }
        }
    }
    Ok(returned)
}

fn step(
    program: &Program,
    body: &Body,
    pc: usize,
    state: &mut State,
    site: Site,
) -> Result<(), ExecutionError> {
    let op = body.code[pc];
    let class = body.result_ownership[pc];
    let mut result = Payload::new(class);
    match op {
        Op::Assign(_, source)
            if source.mode == Mode::Move
                && source.place.path == 0
                && state.read(source.place.root, &[], site)?.borrowed =>
        {
            let value = state.read(source.place.root, &[], site)?.clone();
            site.require(value.class != Class::Linear, COPY)?;
            site.require(value.class == class, CLASS)?;
            result = state.take(program, source.place.root, &[], &[], site)?;
        }
        Op::Assign(_, source)
        | Op::Load(_, source)
        | Op::ReadPath(_, source)
        | Op::Some(_, source)
        | Op::Decompose(_, source, _) => {
            let value = state.operand(program, source, class, site)?;
            if matches!(op, Op::Assign(..) | Op::Load(..) | Op::ReadPath(..)) {
                site.require(value.class == class, CLASS)?;
                result = value;
                if matches!(
                    op,
                    Op::ReadPath(
                        _,
                        Operand {
                            mode: Mode::Move,
                            ..
                        }
                    )
                ) {
                    result.borrowed = false;
                }
            } else if let Op::Decompose(_, _, declaration) = op {
                site.require(value.class == Class::Linear && !value.borrowed, CLASS)?;
                site.require(
                    program.decompositions[declaration as usize].product() == class,
                    CLASS,
                )?;
            } else {
                site.require(
                    compatible(
                        if value.class == Class::Linear {
                            Class::Linear
                        } else {
                            Class::Counted
                        },
                        class,
                    ),
                    CLASS,
                )?;
            }
        }
        Op::Store(target, source) | Op::WritePath(target, source) => {
            let selected = state
                .local(
                    match source.place.root {
                        Root::Local(reg) => reg,
                        _ => unreachable!("structural source domain"),
                    },
                    site,
                )?
                .class;
            let value = state.operand(program, source, selected, site)?;
            state.write(program, body, target, value, site)?;
            return Ok(());
        }
        Op::TupleWrite(root, path, source, source_path, selected) => {
            let source_path = &program.paths[source_path as usize];
            let source_class = state.read(Root::Local(source), source_path, site)?.class;
            site.require(
                if source_path.is_empty() {
                    source_class == selected
                } else {
                    selected != Class::Linear || source_class == Class::Linear
                },
                CLASS,
            )?;
            let mut value = state.take(program, Root::Local(source), source_path, &[], site)?;
            value.class = selected;
            state.write(program, body, Place { root, path }, value, site)?;
        }
        Op::Release(reg) => {
            if state.cells[reg as usize] {
                return Ok(());
            }
            state.changing(program, reg, site)?;
            let payload = state.locals[reg as usize].as_ref();
            site.require(
                (payload.is_some() || !state.occupied[reg as usize])
                    && !payload.is_some_and(Payload::linear),
                DISPOSE,
            )?;
            state.locals[reg as usize] = None;
        }
        Op::Cleanup(scratch, plan) => {
            let may_close = program.cleanups[plan as usize].entries.iter().any(|drop| {
                state.locals[drop.slot as usize]
                    .as_ref()
                    .is_some_and(Payload::linear)
            });
            state.cleanup(program, plan, site)?;
            if may_close {
                state.changing(program, scratch, site)?;
                site.require(
                    !state.locals[scratch as usize]
                        .as_ref()
                        .is_some_and(Payload::linear),
                    DISPOSE,
                )?;
                state.locals[scratch as usize] = None;
                state.occupied[scratch as usize] = true;
            }
            state.claims(
                program,
                super::super::code::resume_plan(&program.cleanups, body.unwind[pc]),
                true,
                site,
            )?;
        }
        Op::Return(reg) => {
            if body
                .params
                .get(reg as usize)
                .is_some_and(|parameter| parameter.mode == ParamMode::Inout)
            {
                site.require(state.local(reg, site)?.class != Class::Linear, COPY)?;
            } else {
                state.take(program, Root::Local(reg), &[], &[], site)?;
            }
            for (reg, parameter) in body.params.iter().enumerate() {
                if parameter.mode == ParamMode::Inout {
                    site.require(
                        compatible(state.local(reg as Reg, site)?.class, parameter.ownership),
                        CLASS,
                    )?;
                    state.locals[reg] = None;
                }
            }
            site.require(
                !state
                    .locals
                    .iter()
                    .chain(&state.captures)
                    .flatten()
                    .any(Payload::linear),
                DISPOSE,
            )?;
            return Ok(());
        }
        Op::List(_, start, count) | Op::Tuple(_, start, count) | Op::MapLit(_, start, count, _) => {
            let count = if matches!(op, Op::MapLit(..)) {
                count * 2
            } else {
                count
            };
            let mut product = Class::Counted;
            for reg in start..start + count {
                let value = state.take(program, Root::Local(reg), &[], &[], site)?;
                if value.class == Class::Linear {
                    product = Class::Linear;
                }
            }
            site.require(compatible(product, class), CLASS)?;
            if matches!(op, Op::MapLit(..)) {
                state.claims(
                    program,
                    super::super::code::resume_plan(&program.cleanups, body.unwind[pc]),
                    true,
                    site,
                )?;
            }
        }
        Op::Closure(_, target, captures) => {
            let carries = program.bodies[target.0 as usize]
                .captures
                .iter()
                .any(|capture| capture.ownership == Class::Linear);
            site.require(
                class
                    == if carries {
                        Class::Linear
                    } else {
                        Class::Counted
                    },
                CLASS,
            )?;
            for (source, declaration) in program.captures[captures as usize]
                .iter()
                .zip(&program.bodies[target.0 as usize].captures)
            {
                match source {
                    CaptureSrc::Snapshot(source) => {
                        let value = state.operand(program, *source, declaration.ownership, site)?;
                        site.require(value.class == declaration.ownership, CLASS)?;
                    }
                    CaptureSrc::Shared(root) | CaptureSrc::Boxed(root) => {
                        let value = state.read(*root, &[], site)?;
                        site.require(
                            value.class == declaration.ownership && !value.linear(),
                            CLASS,
                        )?;
                    }
                }
            }
        }
        Op::Call(..) => call(program, body, body.unwind[pc], state, op, class, site)?,
        Op::CallDefault(..) => {}
        Op::IterElem(_, source, index) => {
            state.local(index, site)?;
            let root = state.slot_mut(source.place.root).as_mut();
            site.require(root.is_some(), READ)?;
            let root = root.expect("iteration root");
            site.require(class != Class::Linear || root.class == Class::Linear, CLASS)?;
            if source.mode == Mode::Copy {
                site.require(class != Class::Linear, COPY)?;
                site.require(
                    root.holes.is_empty()
                        && root
                            .cursor
                            .is_none_or(|cursor| cursor == Cursor::Before(index)),
                    READ,
                )?;
            } else if source.mode == Mode::Move {
                site.require(
                    !root.borrowed
                        && root.holes.is_empty()
                        && root
                            .cursor
                            .is_none_or(|cursor| cursor == Cursor::Before(index)),
                    READ,
                )?;
                root.cursor = Some(Cursor::Through(index));
            }
        }
        Op::CheckPlace(root, path) => {
            state.selectors(&program.paths[path as usize], site)?;
            if path != 0 {
                state.read(root, &program.paths[path as usize], site)?;
            }
        }
        Op::Panic(reg) => {
            state.local(reg, site)?;
        }
        Op::Spawn(_, reg) => {
            if state.local(reg, site)?.class == Class::Linear {
                state.take(program, Root::Local(reg), &[], &[], site)?;
            }
        }
        Op::Concat(_, start, count) => {
            for reg in start..start + count {
                state.local(reg, site)?;
            }
        }
        Op::IterLen(_, reg) | Op::IsVariant(_, reg, _, _) => {
            site.require(state.locals[reg as usize].is_some(), READ)?;
        }
        Op::IterAdvance(index, reg) => {
            state.local(index, site)?;
            site.require(state.locals[reg as usize].is_some(), READ)?;
        }
        Op::Format(_, reg, _)
        | Op::NegInt(_, reg)
        | Op::NegFloat(_, reg)
        | Op::NumericUnary(_, reg, _)
        | Op::Not(_, reg)
        | Op::AddIntImm(_, reg, _)
        | Op::SubIntImm(_, reg, _)
        | Op::MulIntImm(_, reg, _)
        | Op::DivIntImm(_, reg, _)
        | Op::RemIntImm(_, reg, _) => {
            state.local(reg, site)?;
        }
        Op::AddInt(_, a, b)
        | Op::SubInt(_, a, b)
        | Op::MulInt(_, a, b)
        | Op::DivInt(_, a, b)
        | Op::RemInt(_, a, b)
        | Op::AddFloat(_, a, b)
        | Op::SubFloat(_, a, b)
        | Op::MulFloat(_, a, b)
        | Op::DivFloat(_, a, b)
        | Op::RemFloat(_, a, b)
        | Op::Numeric(_, a, b, _)
        | Op::Eq(_, a, b)
        | Op::Ne(_, a, b)
        | Op::Lt(_, a, b)
        | Op::Le(_, a, b)
        | Op::Gt(_, a, b)
        | Op::Ge(_, a, b)
        | Op::JumpIfIntGe(a, b, _) => {
            state.local(a, site)?;
            state.local(b, site)?;
        }
        Op::JumpIfFalse(reg, _) | Op::JumpIfTrue(reg, _) | Op::IncrementInt(reg, _) => {
            state.local(reg, site)?;
        }
        Op::Int(..)
        | Op::Float(..)
        | Op::Number(..)
        | Op::Bool(..)
        | Op::Str(..)
        | Op::Unit(..)
        | Op::FnRef(..)
        | Op::BuiltinRef(..)
        | Op::StructCtorRef(..)
        | Op::VariantRef(..)
        | Op::ConstRef(..)
        | Op::Set(..)
        | Op::Deque(..)
        | Op::None(..)
        | Op::Jump(..)
        | Op::Unreachable
        | Op::ScopeEnter
        | Op::ScopeExit => {}
    }
    if let Some(dst) = op.assigned_reg() {
        state.assign(program, dst, result, op, site)?;
    }
    Ok(())
}

fn call(
    program: &Program,
    body: &Body,
    plan: u32,
    state: &mut State,
    op: Op,
    result: Class,
    site: Site,
) -> Result<(), ExecutionError> {
    let Op::Call(_, callee, start, count, table) = op else {
        unreachable!("a call ownership transition")
    };
    if let Callee::Value(reg) = callee {
        state.local(reg, site)?;
    }
    let writebacks = &program.writebacks[table as usize];
    let mut seated = state.clone();
    let mut finals = Vec::new();
    let mut product = Class::Counted;
    for parameter in 0..count {
        let value = if let Some(writeback) = writebacks
            .iter()
            .find(|writeback| writeback.param == parameter)
        {
            let path = &program.paths[writeback.source.place.path as usize];
            if path.is_empty() {
                site.require(
                    seated.read(writeback.source.place.root, path, site)?.class
                        == writeback.ownership,
                    CLASS,
                )?;
            }
            let value = seated.operand(program, writeback.source, writeback.ownership, site)?;
            finals.push((writeback, Payload::new(value.class)));
            value
        } else {
            let reg = start + parameter;
            let value = seated.local(reg, site)?.clone();
            let read = program.reads_param(callee, parameter as usize);
            site.require(
                !read || value.borrowed || value.class != Class::Linear,
                "a read parameter borrows its linear argument",
            )?;
            if value.borrowed {
                site.require(read || value.class != Class::Linear, COPY)?;
                seated.changing(program, reg, site)?;
                *seated.slot_mut(Root::Local(reg)) = None;
                Payload::new(value.class)
            } else {
                seated.take(program, Root::Local(reg), &[], &[], site)?
            }
        };
        if value.class == Class::Linear {
            product = Class::Linear;
        }
        if let Some(parameters) = program.call_params(callee) {
            site.require(
                compatible(value.class, parameters[parameter as usize].ownership),
                CLASS,
            )?;
        }
        if let (Callee::Fn(function), Some(pc)) = (callee, site.pc)
            && body.enters_copy(pc as usize)
        {
            let copy = program.body(program.call_target(function, true));
            site.require(
                compatible(value.class, copy.params[parameter as usize].ownership),
                CLASS,
            )?;
        }
    }
    if matches!(callee, Callee::Struct(_) | Callee::Variant(..)) {
        site.require(compatible(product, result), CLASS)?;
    }
    seated.claims(
        program,
        super::super::code::resume_plan(&program.cleanups, plan),
        true,
        site,
    )?;
    for (writeback, value) in finals {
        seated.claims(program, writeback.return_plan, true, site)?;
        let place = writeback.source.place;
        if writeback.source.mode == Mode::Copy {
            // Successful delivery replaces a retained equal-typed destination.
            if place.path == 0 {
                *seated.slot_mut(place.root) = None;
            }
        }
        seated.write(program, body, place, value, site)?;
    }
    *state = seated;
    Ok(())
}

fn compatible(actual: Class, declared: Class) -> bool {
    actual == declared
        || declared == Class::Linear
        || actual == Class::None && declared == Class::Counted
}

fn entry_instruction(op: Op) -> bool {
    matches!(
        op,
        Op::Int(..)
            | Op::Float(..)
            | Op::Number(..)
            | Op::Bool(..)
            | Op::Str(..)
            | Op::Unit(..)
            | Op::FnRef(..)
            | Op::BuiltinRef(..)
            | Op::StructCtorRef(..)
            | Op::VariantRef(..)
            | Op::Assign(
                _,
                Operand {
                    place: Place {
                        root: Root::Local(_),
                        path: 0
                    },
                    ..
                }
            )
            | Op::Store(
                Place { path: 0, .. },
                Operand {
                    place: Place {
                        root: Root::Local(_),
                        path: 0
                    },
                    ..
                }
            )
    )
}

#[cfg(test)]
mod tests;

use std::collections::VecDeque;

use crate::vm::code::{
    BodyId, Mode, Operand, OwnershipClass as Class, ParamDecl, ParamMode, Place, Proj, binary,
    constant, local_operand, operand, resume_plan, unary,
};

use super::places::Cursor;
use super::{
    Body, Callee, CaptureSrc, CodeLocation, ExecutionError, Op, Program, Reg, Root, block_starts,
    successors,
};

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

    fn meet(&mut self, other: &Self, site: CodeLocation) -> Result<bool, ExecutionError> {
        site.require(
            (!self.linear() && !other.linear())
                || (self.class == other.class
                    && self.borrowed == other.borrowed
                    && self.holes.len() == other.holes.len()
                    && self
                        .holes
                        .iter()
                        .all(|hole| other.holes.iter().any(|theirs| theirs.path == hole.path))),
            JOIN,
        )?;
        let old = self.clone();
        if self.class != other.class {
            self.class = if self.class == Class::Linear || other.class == Class::Linear {
                Class::Linear
            } else {
                Class::Counted
            };
        }
        self.borrowed |= other.borrowed;
        for hole in &other.holes {
            if let Some(existing) = self
                .holes
                .iter_mut()
                .find(|existing| existing.path == hole.path)
            {
                existing.stable &= hole.stable;
            } else {
                self.holes.push(hole.clone());
            }
        }
        self.cursor = match (self.cursor, other.cursor) {
            (None, cursor) | (cursor, None) => cursor,
            (Some(left), Some(right)) => Some(left.meet(right)),
        };
        Ok(*self != old)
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

    fn slot(&self, root: Root) -> Option<&Payload> {
        match root {
            Root::Local(reg) => self.locals[reg as usize].as_ref(),
            Root::Capture(index) => self.captures[index as usize].as_ref(),
        }
    }

    fn slot_mut(&mut self, root: Root) -> &mut Option<Payload> {
        match root {
            Root::Local(reg) => &mut self.locals[reg as usize],
            Root::Capture(index) => &mut self.captures[index as usize],
        }
    }

    fn read(
        &self,
        root: Root,
        path: &[Proj],
        site: CodeLocation,
    ) -> Result<&Payload, ExecutionError> {
        self.read_carrying(root, path, &[], site)
    }

    /// The root's payload, once the part at `path`, whose `carried` holes move out
    /// with it, is readable.
    fn read_carrying(
        &self,
        root: Root,
        path: &[Proj],
        carried: &[Hole],
        site: CodeLocation,
    ) -> Result<&Payload, ExecutionError> {
        let payload = site.present(self.slot(root), READ)?;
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

    /// The stable holes strictly below `path`, which a move of that part carries with it.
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

    fn local(&self, reg: Reg, site: CodeLocation) -> Result<&Payload, ExecutionError> {
        self.read(Root::Local(reg), &[], site)
    }

    fn selectors(&self, path: &[Proj], site: CodeLocation) -> Result<(), ExecutionError> {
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
        site: CodeLocation,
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
        site: CodeLocation,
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

    fn changing(
        &mut self,
        program: &Program,
        reg: Reg,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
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
        mut payload: Payload,
        op: Op,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        self.changing(program, reg, site)?;
        site.require(!self.local_is_linear(reg), DISPOSE)?;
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
        mut payload: Payload,
        site: CodeLocation,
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
            site.require(!self.slot(place.root).is_some_and(Payload::linear), DISPOSE)?;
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
            let root = site.present(self.slot_mut(place.root).as_mut(), READ)?;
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
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        let plan = &program.cleanups[plan as usize];
        let mut named = Vec::new();
        for drop in &plan.entries {
            site.require(!named.contains(&drop.slot), CLAIM)?;
            named.push(drop.slot);
            let payload = self.locals[drop.slot as usize].as_ref();
            site.require(
                payload.is_some_and(|value| !value.borrowed && !value.retiring),
                CLAIM,
            )?;
            let fields = moved_fields(payload.expect("checked claimed owner"));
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

    fn local_is_linear(&self, reg: Reg) -> bool {
        self.locals[reg as usize]
            .as_ref()
            .is_some_and(Payload::linear)
    }

    fn holds_linear(&self) -> bool {
        self.locals
            .iter()
            .chain(&self.captures)
            .flatten()
            .any(Payload::linear)
    }

    fn release(
        &mut self,
        program: &Program,
        reg: Reg,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        if self.cells[reg as usize] {
            return Ok(());
        }
        self.changing(program, reg, site)?;
        let payload = self.locals[reg as usize].as_ref();
        site.require(
            (payload.is_some() || !self.occupied[reg as usize])
                && !payload.is_some_and(Payload::linear),
            DISPOSE,
        )?;
        self.locals[reg as usize] = None;
        Ok(())
    }

    fn tuple_write(
        &mut self,
        program: &Program,
        body: &Body,
        target: Place,
        source: Place,
        selected: Class,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        let source_path = &program.paths[source.path as usize];
        let source_class = self.read(source.root, source_path, site)?.class;
        site.require(
            if source_path.is_empty() {
                source_class == selected
            } else {
                selected != Class::Linear || source_class == Class::Linear
            },
            CLASS,
        )?;
        let mut value = self.take(program, source.root, source_path, &[], site)?;
        value.class = selected;
        self.write(program, body, target, value, site)
    }

    fn run_cleanup(
        &mut self,
        program: &Program,
        scratch: Reg,
        plan: u32,
        unwind: u32,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        let may_close = program.cleanups[plan as usize]
            .entries
            .iter()
            .any(|drop| self.local_is_linear(drop.slot));
        self.cleanup(program, plan, site)?;
        if may_close {
            self.changing(program, scratch, site)?;
            site.require(!self.local_is_linear(scratch), DISPOSE)?;
            self.locals[scratch as usize] = None;
            self.occupied[scratch as usize] = true;
        }
        self.claims(program, resume_plan(&program.cleanups, unwind), true, site)
    }

    fn returned(
        &mut self,
        program: &Program,
        body: &Body,
        reg: Reg,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        if body
            .params
            .get(reg as usize)
            .is_some_and(|parameter| parameter.mode == ParamMode::Inout)
        {
            site.require(self.local(reg, site)?.class != Class::Linear, COPY)?;
        } else {
            self.take(program, Root::Local(reg), &[], &[], site)?;
        }
        for (reg, parameter) in body.params.iter().enumerate() {
            if parameter.mode == ParamMode::Inout {
                site.require(
                    compatible(self.local(reg as Reg, site)?.class, parameter.ownership),
                    CLASS,
                )?;
                self.locals[reg] = None;
            }
        }
        site.require(!self.holds_linear(), DISPOSE)
    }

    fn take_product(
        &mut self,
        program: &Program,
        start: Reg,
        count: u32,
        site: CodeLocation,
    ) -> Result<Class, ExecutionError> {
        let mut product = Class::Counted;
        for reg in start..start + count {
            let value = self.take(program, Root::Local(reg), &[], &[], site)?;
            if value.class == Class::Linear {
                product = Class::Linear;
            }
        }
        Ok(product)
    }

    fn closure(
        &mut self,
        program: &Program,
        target: BodyId,
        captures: u32,
        class: Class,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        let declarations = &program.bodies[target.0 as usize].captures;
        let carries = declarations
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
        for (source, declaration) in program.captures[captures as usize].iter().zip(declarations) {
            match source {
                CaptureSrc::Snapshot(source) => {
                    let value = self.operand(program, *source, declaration.ownership, site)?;
                    site.require(value.class == declaration.ownership, CLASS)?;
                }
                CaptureSrc::Shared(root) | CaptureSrc::Boxed(root) => {
                    let value = self.read(*root, &[], site)?;
                    site.require(
                        value.class == declaration.ownership && !value.linear(),
                        CLASS,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn iterate(
        &mut self,
        source: Operand,
        index: Reg,
        class: Class,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        self.local(index, site)?;
        let root = site.present(self.slot_mut(source.place.root).as_mut(), READ)?;
        site.require(class != Class::Linear || root.class == Class::Linear, CLASS)?;
        let available = root.holes.is_empty()
            && root
                .cursor
                .is_none_or(|cursor| cursor == Cursor::Before(index));
        if source.mode == Mode::Copy {
            site.require(class != Class::Linear, COPY)?;
            site.require(available, READ)?;
        } else if source.mode == Mode::Move {
            site.require(!root.borrowed && available, READ)?;
            root.cursor = Some(Cursor::Through(index));
        }
        Ok(())
    }

    fn cleanup(
        &mut self,
        program: &Program,
        plan: u32,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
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

    fn meet(&mut self, other: &Self, site: CodeLocation) -> Result<bool, ExecutionError> {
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
                (Some(left), Some(right)) => changed |= left.meet(right, site)?,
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

pub(super) fn overlaps(left: &[Proj], right: &[Proj]) -> bool {
    for (left, right) in left.iter().zip(right) {
        match (left, right) {
            (Proj::Field(left), Proj::Field(right)) if left != right => return false,
            (Proj::Field(_), Proj::Field(_)) => {}
            _ => return true,
        }
    }
    true
}

pub(super) fn verify(program: &Program) -> Result<(), ExecutionError> {
    let mut returned = Vec::with_capacity(program.bodies.len());
    for (index, body) in program.bodies.iter().enumerate() {
        CodeLocation::in_body(index).require(
            moves_linear_captures_first(body),
            "a linear capture moves into a register before the body runs",
        )?;
        returned.push(verify_body(program, body, CodeLocation::in_body(index))?);
    }
    for (index, body) in program.bodies.iter().enumerate() {
        for (pc, op) in body.code.iter().enumerate() {
            if let Op::CallDefault(_, default) = *op {
                let fits = returned
                    .get(default.0 as usize)
                    .is_some_and(|classes: &Vec<Class>| {
                        classes
                            .iter()
                            .all(|&class| compatible(class, body.result_ownership[pc]))
                    });
                CodeLocation::in_body(index).at(pc).require(fits, CLASS)?;
            }
        }
    }
    Ok(())
}

#[expect(clippy::too_many_lines, reason = "one arm per bytecode instruction")]
#[expect(
    clippy::unnested_or_patterns,
    reason = "an instruction family macro sits beside single instructions"
)]
fn step(
    program: &Program,
    body: &Body,
    pc: usize,
    state: &mut State,
    site: CodeLocation,
) -> Result<(), ExecutionError> {
    let op = body.code[pc];
    let class = body.result_ownership[pc];
    let mut produced = Payload::new(class);
    match op {
        Op::Assign(_, source)
            if source.mode == Mode::Move
                && source.place.path == 0
                && state.read(source.place.root, &[], site)?.borrowed =>
        {
            let value = state.read(source.place.root, &[], site)?.clone();
            site.require(value.class != Class::Linear, COPY)?;
            site.require(value.class == class, CLASS)?;
            produced = state.take(program, source.place.root, &[], &[], site)?;
        }
        Op::Assign(_, source) | Op::Load(_, source) | Op::ReadPath(_, source) => {
            let value = state.operand(program, source, class, site)?;
            site.require(value.class == class, CLASS)?;
            produced = value;
            if matches!(op, Op::ReadPath(..)) && source.mode == Mode::Move {
                produced.borrowed = false;
            }
        }
        Op::Some(_, source) => {
            let value = state.operand(program, source, class, site)?;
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
        Op::Decompose(_, source, declaration) => {
            let value = state.operand(program, source, class, site)?;
            site.require(value.class == Class::Linear && !value.borrowed, CLASS)?;
            site.require(
                program.decompositions[declaration as usize].product() == class,
                CLASS,
            )?;
        }
        Op::Store(target, source) | Op::WritePath(target, source) => {
            let selected = state
                .local(
                    match source.place.root {
                        Root::Local(reg) => reg,
                        Root::Capture(_) => unreachable!("structural source domain"),
                    },
                    site,
                )?
                .class;
            let value = state.operand(program, source, selected, site)?;
            state.write(program, body, target, value, site)?;
            return Ok(());
        }
        Op::TupleWrite(root, path, source, source_path, selected) => {
            let target = Place { root, path };
            let source = Place {
                root: Root::Local(source),
                path: source_path,
            };
            state.tuple_write(program, body, target, source, selected, site)?;
        }
        Op::Release(reg) => state.release(program, reg, site)?,
        Op::Cleanup(scratch, plan) => {
            state.run_cleanup(program, scratch, plan, body.unwind[pc], site)?;
        }
        Op::Return(reg) => state.returned(program, body, reg, site)?,
        Op::List(_, start, count) | Op::Tuple(_, start, count) => {
            let product = state.take_product(program, start, count, site)?;
            site.require(compatible(product, class), CLASS)?;
        }
        Op::MapLit(_, start, pairs, _) => {
            let product = state.take_product(program, start, pairs * 2, site)?;
            site.require(compatible(product, class), CLASS)?;
            state.claims(
                program,
                resume_plan(&program.cleanups, body.unwind[pc]),
                true,
                site,
            )?;
        }
        Op::Closure(_, target, captures) => {
            state.closure(program, target, captures, class, site)?;
        }
        Op::Call(..) => call(program, body, body.unwind[pc], state, op, class, site)?,
        Op::IterElem(_, source, index) => state.iterate(source, index, class, site)?,
        Op::CheckPlace(root, path) => {
            state.selectors(&program.paths[path as usize], site)?;
            if path != 0 {
                state.read(root, &program.paths[path as usize], site)?;
            }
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
        binary!(_, left, right) | Op::JumpIfIntGe(left, right, _) => {
            state.local(left, site)?;
            state.local(right, site)?;
        }
        Op::Format(_, reg, _)
        | unary!(_, reg)
        | Op::Panic(reg)
        | Op::JumpIfFalse(reg, _)
        | Op::JumpIfTrue(reg, _)
        | Op::IncrementInt(reg, _) => {
            state.local(reg, site)?;
        }
        constant!(_)
        | Op::CallDefault(..)
        | Op::ConstRef(..)
        | Op::Jump(..)
        | Op::Unreachable
        | Op::ScopeEnter
        | Op::ScopeExit => {}
    }
    if let Some(dst) = op.assigned_reg() {
        state.assign(program, dst, produced, op, site)?;
    }
    Ok(())
}

fn compatible(actual: Class, declared: Class) -> bool {
    actual == declared
        || declared == Class::Linear
        || actual == Class::None && declared == Class::Counted
}

fn moved_fields(payload: &Payload) -> Vec<Vec<u32>> {
    let mut fields: Vec<Vec<u32>> = payload
        .holes
        .iter()
        .filter_map(|hole| {
            hole.path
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
    fields
}

/// Whether the first instructions move each linear capture, in order, into a register, as a spawned body does.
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
                operand!(Root::Capture(capture), 0, Mode::Move),
            )) if *capture == index
        )
    })
}

fn verify_body(
    program: &Program,
    body: &Body,
    site: CodeLocation,
) -> Result<Vec<Class>, ExecutionError> {
    if body.code.is_empty() {
        site.require(
            !body.params.iter().copied().any(ParamDecl::owns_linear),
            DISPOSE,
        )?;
        return Ok(Vec::new());
    }
    let mut returned = Vec::new();
    let starts = block_starts(body);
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
            let site = site.at(pc);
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
                site.require(!state.holds_linear(), DISPOSE)?;
                continue;
            }
            let target = starts.binary_search(&next).expect("ownership block target");
            let changed = if let Some(previous) = &mut incoming[target] {
                previous.meet(&state, site.at(next))?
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

fn call(
    program: &Program,
    body: &Body,
    plan: u32,
    state: &mut State,
    op: Op,
    result: Class,
    site: CodeLocation,
) -> Result<(), ExecutionError> {
    let Op::Call(_, callee, start, count, writebacks) = op else {
        unreachable!("a call ownership transition")
    };
    if let Callee::Value(reg) = callee {
        state.local(reg, site)?;
    }
    let writebacks = &program.writebacks[writebacks as usize];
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
    seated.claims(program, resume_plan(&program.cleanups, plan), true, site)?;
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
            | Op::Assign(_, local_operand!(_, _))
            | Op::Store(Place { path: 0, .. }, local_operand!(_, _))
    )
}

#[cfg(test)]
fn block_state_slot_cells(program: &Program) -> Result<usize, ExecutionError> {
    BLOCK_SLOT_CELLS.set(Some(0));
    let verdict = verify(program);
    let peak = BLOCK_SLOT_CELLS
        .replace(None)
        .expect("active block-state observation");
    verdict.map(|()| peak)
}

#[cfg(test)]
mod tests;

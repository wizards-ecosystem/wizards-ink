use std::collections::{BTreeMap, HashSet, VecDeque};
use std::rc::Rc;

use crate::code::{
    Access, BodyId, Mode, Operand, OwnershipClass as Class, ParamDecl, ParamMode, Place, Proj,
    Typing, local_operand, operand, resume_plan,
};

use super::places::Cursor;
use super::{
    Body, Callee, CaptureSrc, CodeLocation, InvalidBytecode, Op, Program, Reg, Root, block_starts,
    cleanup_owners, successors,
};

const READ: &str = "ownership reads an available place";
const COPY: &str = "a linear payload is never copied";
const DISPOSE: &str = "linear ownership is explicitly disposed exactly once";
const CLAIM: &str = "cleanup claims equal independently derived linear ownership";
const JOIN: &str = "linear ownership agrees at every control-flow join";
const VACANCY: &str = "vacancy claims equal stable selected transfers";
const CLASS: &str = "ownership declarations agree with transferred payloads";
const HELD: &str = "every exit releases each copyable binding held to its block's end";
const ORDER: &str = "every exit releases its block's owners in the one declared order";
const LEAVES: &str = "a held binding leaves its register only by its cleanup or its release";
const SEARCH: &str = "a cleanup searches every owner whose type can hold a resource";
const LOOK: &str = "a cleanup searches no owner whose type cannot hold a resource";
const RUNS_ONCE: &str = "a function value that is called or restarted is of no linear class";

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
        self.class.is_linear() && !self.borrowed
    }

    fn meet(&mut self, other: &Self, site: CodeLocation) -> Result<bool, InvalidBytecode> {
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
        self.class = self.class.max(other.class);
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
    /// The copyable owners held to their block's end that are bound here ([ADR-0209]).
    held: Vec<bool>,
    /// The first register past the checker's slots and shadows.
    temporaries: Reg,
    /// When each held binding was bound and each temporary written, so a plan's newest comes first.
    stamps: Vec<usize>,
    /// The checker's slots and shadows a cleanup operand names: a binding's register or its shadow.
    owners: Rc<[bool]>,
}

impl State {
    fn entry(body: &Body, owners: Rc<[bool]>) -> Self {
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
        for shadow in body.shadow_start..body.shadow_end {
            locals[shadow as usize] = Some(Payload::new(Class::None));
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
            held: (0..body.registers as usize)
                .map(|reg| {
                    owners[reg]
                        && body.params.get(reg).is_some_and(|param| {
                            param.mode == ParamMode::ByValue && !param.ownership.is_linear()
                        })
                })
                .collect(),
            stamps: (0..body.registers as usize).collect(),
            temporaries: body.shadow_end,
            owners,
        }
    }

    /// A copyable owner, and the shadow of a shadowed binding, is held from its first write; a
    /// temporary is stamped at each write and keeps its stamp when it moves.
    fn acquire_held(&mut self, body: &Body, reg: Reg, op: Op, pc: usize) {
        if matches!(op, Op::Load(_, operand) if operand.mode == Mode::Borrow) {
            return;
        }
        let stamp = body.params.len() + pc + 1;
        if reg >= body.shadow_end {
            self.stamps[reg as usize] = match op {
                Op::Assign(_, local_operand!(src, Mode::Move))
                | Op::Load(_, local_operand!(src, Mode::Move))
                | Op::Store(_, local_operand!(src, Mode::Move)) => self.stamps[src as usize],
                _ => stamp,
            };
        }
        if self.owners[reg as usize]
            && !self.held[reg as usize]
            && self.locals[reg as usize]
                .as_ref()
                .is_some_and(|payload| !payload.class.is_linear())
        {
            self.held[reg as usize] = true;
            self.stamps[reg as usize] = stamp;
        }
        if let Some(shadow) = body.shadow_of(reg)
            && self.owners[shadow as usize]
            && !self.held[shadow as usize]
        {
            self.held[shadow as usize] = true;
            self.stamps[shadow as usize] = stamp;
        }
    }

    fn holds_claimed(
        &self,
        program: &Program,
        plan: u32,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        let entries = &program.cleanups[plan as usize].entries;
        site.require(
            self.held
                .iter()
                .enumerate()
                .all(|(reg, &held)| !held || entries.iter().any(|drop| drop.slot == reg as Reg)),
            HELD,
        )?;
        let stamps: Vec<usize> = entries
            .iter()
            .map(|drop| drop.slot)
            .filter(|&reg| {
                self.held[reg as usize]
                    || (reg >= self.temporaries
                        && self.locals[reg as usize]
                            .as_ref()
                            .is_some_and(|payload| !payload.linear() && !payload.borrowed))
            })
            .map(|reg| self.stamps[reg as usize])
            .collect();
        site.require(stamps.windows(2).all(|pair| pair[0] >= pair[1]), ORDER)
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
    ) -> Result<&Payload, InvalidBytecode> {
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
    ) -> Result<&Payload, InvalidBytecode> {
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

    fn local(&self, reg: Reg, site: CodeLocation) -> Result<&Payload, InvalidBytecode> {
        self.read(Root::Local(reg), &[], site)
    }

    fn selectors(&self, path: &[Proj], site: CodeLocation) -> Result<(), InvalidBytecode> {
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
    ) -> Result<Payload, InvalidBytecode> {
        let payload = self.read_carrying(root, path, carried, site)?.clone();
        site.require(
            !payload.borrowed || !payload.class.is_linear(),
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
    ) -> Result<Payload, InvalidBytecode> {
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
            site.require(projects(payload.class, selected), CLASS)?;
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
                site.require(!payload.class.is_linear(), COPY)?;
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
                if source_class.is_linear()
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
    ) -> Result<(), InvalidBytecode> {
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
    ) -> Result<(), InvalidBytecode> {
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
            site.require(!payload.borrowed || !payload.class.is_linear(), COPY)?;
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
    ) -> Result<(), InvalidBytecode> {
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
                    site.require(!payload.borrowed || !payload.class.is_linear(), COPY)?;
                    payload.borrowed = false;
                }
                self.occupied[reg as usize] = true;
            }
            *self.slot_mut(place.root) = Some(payload);
        } else {
            let root = site.present(self.slot_mut(place.root).as_mut(), READ)?;
            site.require(projects(root.class, payload.class), CLASS)?;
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
    ) -> Result<(), InvalidBytecode> {
        let plan = &program.cleanups[plan as usize];
        let mut named = HashSet::new();
        for drop in &plan.entries {
            site.require(named.insert(drop.slot), CLAIM)?;
            let payload = self.locals[drop.slot as usize].as_ref();
            site.require(
                payload.is_some_and(|value| !value.borrowed && !value.retiring),
                CLAIM,
            )?;
            site.require(
                drop.holds_resource || payload.is_some_and(|value| value.class != Class::Resource),
                SEARCH,
            )?;
            site.require(
                !drop.holds_resource || payload.is_some_and(|value| value.class == Class::Resource),
                LOOK,
            )?;
            let fields = moved_fields(payload.expect("checked claimed owner"));
            let mut claimed = drop.moved.clone();
            claimed.sort();
            site.require(fields == claimed, CLAIM)?;
        }
        if let Some(reg) = plan.retiring {
            site.require(named.insert(reg), CLAIM)?;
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
    ) -> Result<(), InvalidBytecode> {
        if self.cells[reg as usize] {
            return Ok(());
        }
        site.require(!self.held[reg as usize], LEAVES)?;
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
    ) -> Result<(), InvalidBytecode> {
        let source_path = &program.paths[source.path as usize];
        let source_class = self.read(source.root, source_path, site)?.class;
        site.require(
            if source_path.is_empty() {
                source_class == selected
            } else {
                projects(source_class, selected)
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
        body: &Body,
        scratch: Reg,
        plan: u32,
        unwind: u32,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        let may_close = program.cleanups[plan as usize]
            .entries
            .iter()
            .any(|drop| self.local_is_linear(drop.slot));
        self.cleanup(program, body, plan, site)?;
        if may_close {
            self.changing(program, scratch, site)?;
            site.require(!self.local_is_linear(scratch), DISPOSE)?;
            self.locals[scratch as usize] = None;
            self.occupied[scratch as usize] = true;
        }
        self.claims(program, resume_plan(&program.cleanups, unwind), true, site)?;
        self.holds_claimed(program, resume_plan(&program.cleanups, unwind), site)
    }

    fn returned(
        &mut self,
        program: &Program,
        body: &Body,
        reg: Reg,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        if body
            .params
            .get(reg as usize)
            .is_some_and(|parameter| parameter.mode == ParamMode::Inout)
        {
            site.require(!self.local(reg, site)?.class.is_linear(), COPY)?;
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
        site.require(!self.holds_linear(), DISPOSE)?;
        site.require(!self.held.contains(&true), HELD)
    }

    fn take_product(
        &mut self,
        program: &Program,
        start: Reg,
        count: u32,
        site: CodeLocation,
    ) -> Result<Class, InvalidBytecode> {
        let mut product = Class::Counted;
        for reg in start..start + count {
            let value = self.take(program, Root::Local(reg), &[], &[], site)?;
            product = product.max(value.class);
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
    ) -> Result<(), InvalidBytecode> {
        let declarations = &program.bodies[target.0 as usize].captures;
        let carried = declarations
            .iter()
            .map(|capture| capture.ownership)
            .filter(|class| class.is_linear())
            .fold(Class::Counted, Class::max);
        site.require(class == carried, CLASS)?;
        for (source, declaration) in program.captures[captures as usize].iter().zip(declarations) {
            match source {
                CaptureSrc::Snapshot(source) => {
                    let value = self.operand(program, *source, declaration.ownership, site)?;
                    site.require(value.class == declaration.ownership, CLASS)?;
                }
                CaptureSrc::Shared(root) | CaptureSrc::Boxed(root) => {
                    let value = self.read(*root, &[], site)?;
                    site.require(
                        value.class == declaration.ownership && !value.class.is_linear(),
                        "a capture a closure shares holds no linear value",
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
    ) -> Result<(), InvalidBytecode> {
        self.local(index, site)?;
        let root = site.present(self.slot_mut(source.place.root).as_mut(), READ)?;
        site.require(projects(root.class, class), CLASS)?;
        let available = root.holes.is_empty()
            && root
                .cursor
                .is_none_or(|cursor| cursor == Cursor::Before(index));
        if source.mode == Mode::Copy {
            site.require(!class.is_linear(), COPY)?;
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
        body: &Body,
        plan: u32,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        self.claims(program, plan, false, site)?;
        if let Some(reg) = program.cleanups[plan as usize].retiring {
            self.locals[reg as usize] = None;
        }
        for drop in &program.cleanups[plan as usize].entries {
            self.held[drop.slot as usize] = false;
            if body.is_shadow(drop.slot) {
                continue;
            }
            self.locals[drop.slot as usize] = None;
            self.vacancies
                .retain(|place| place.root != Root::Local(drop.slot));
        }
        Ok(())
    }

    fn meet(&mut self, other: &Self, site: CodeLocation) -> Result<bool, InvalidBytecode> {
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
        for (held, other) in self.held.iter_mut().zip(&other.held) {
            changed |= *other && !*held;
            *held |= *other;
        }
        for (stamp, other) in self.stamps.iter_mut().zip(&other.stamps) {
            changed |= *other > *stamp;
            *stamp = (*stamp).max(*other);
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
            (Proj::Field(_), Proj::Field(_)) | (Proj::Payload(..), Proj::Payload(..)) => {
                if left != right {
                    return false;
                }
            }
            _ => return true,
        }
    }
    true
}

type ResultHoles = BTreeMap<usize, Vec<Vec<u32>>>;

pub(super) fn verify(program: &Program, typings: &mut [Typing]) -> Result<(), InvalidBytecode> {
    let mut returned = Vec::with_capacity(program.bodies.len());
    for (index, body) in program.bodies.iter().enumerate() {
        CodeLocation::in_body(index).require(
            moves_linear_captures_first(body),
            "a linear capture moves into a register before the body runs",
        )?;
        let (classes, holes) = verify_body(program, body, CodeLocation::in_body(index))?;
        returned.push(classes);
        typings[index].result_holes = holes;
    }
    for (index, body) in program.bodies.iter().enumerate() {
        for (pc, op) in body.code.iter().enumerate() {
            if let Op::CallDefault(_, default) = *op {
                let fits = returned
                    .get(default.0 as usize)
                    .is_some_and(|classes: &Vec<Class>| {
                        classes
                            .iter()
                            .all(|&class| hands_over(class, body.result_ownership[pc]))
                    });
                CodeLocation::in_body(index).at(pc).require(fits, CLASS)?;
            }
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm per instruction whose ownership is its own"
)]
fn step(
    program: &Program,
    body: &Body,
    pc: usize,
    state: &mut State,
    site: CodeLocation,
) -> Result<(), InvalidBytecode> {
    let op = body.code[pc];
    let class = body.result_ownership[pc];
    let mut produced = Payload::new(class);
    if let Some(reg) = moved_local(op) {
        site.require(
            !state.held[reg as usize] && body.shadow_of(reg).is_none(),
            LEAVES,
        )?;
    }
    if let Op::Supervise(_, closure, Some(_)) = op {
        site.require(!state.local(closure, site)?.class.is_linear(), RUNS_ONCE)?;
    }
    match op {
        Op::Assign(_, source)
            if source.mode == Mode::Move
                && source.place.path == 0
                && state.read(source.place.root, &[], site)?.borrowed =>
        {
            let value = state.read(source.place.root, &[], site)?.clone();
            site.require(!value.class.is_linear(), COPY)?;
            site.require(value.class == class, CLASS)?;
            produced = state.take(program, source.place.root, &[], &[], site)?;
        }
        Op::Assign(_, source) | Op::Load(_, source) | Op::ReadPath(_, source) => {
            site.require(
                source.mode != Mode::Move
                    || class != Class::None
                    || !matches!(
                        program.paths[source.place.path as usize].last(),
                        Some(Proj::Index(_))
                    ),
                "a move out of a list takes an element that owns something",
            )?;
            let value = state.operand(program, source, class, site)?;
            site.require(value.class == class, CLASS)?;
            produced = value;
            if matches!(op, Op::ReadPath(..)) && source.mode == Mode::Move {
                produced.borrowed = false;
            }
        }
        Op::Some(_, source) => {
            let value = state.operand(program, source, class, site)?;
            site.require(compatible(value.class.max(Class::Counted), class), CLASS)?;
        }
        Op::Decompose(_, source, declaration) => {
            let value = state.operand(program, source, class, site)?;
            site.require(value.class.is_linear() && !value.borrowed, CLASS)?;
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
            if let Place {
                root: Root::Local(reg),
                path: 0,
            } = target
            {
                state.acquire_held(body, reg, op, pc);
            }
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
            state.run_cleanup(program, body, scratch, plan, body.unwind[pc], site)?;
        }
        Op::Return(reg) => state.returned(program, body, reg, site)?,
        Op::List(_, start, count)
        | Op::Tuple(_, start, count)
        | Op::Dictionary(_, _, start, count) => {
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
            state.holds_claimed(
                program,
                resume_plan(&program.cleanups, body.unwind[pc]),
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
        _ => {
            for (reg, access) in op.effects(program.tables()).accesses {
                match access {
                    Access::Read(_) | Access::Update(_) => {
                        state.local(reg, site)?;
                    }
                    Access::Inspect => site.require(state.locals[reg as usize].is_some(), READ)?,
                    Access::Take(_) => {
                        state.take(program, Root::Local(reg), &[], &[], site)?;
                    }
                    Access::Drop | Access::Write | Access::Clobber => {}
                }
            }
        }
    }
    if let Some(dst) = op.assigned_reg() {
        state.assign(program, dst, produced, op, site)?;
        state.acquire_held(body, dst, op, pc);
    }
    Ok(())
}

/// The local a moving operand takes its value from.
fn moved_local(op: Op) -> Option<Reg> {
    match op {
        Op::Assign(_, operand)
        | Op::Load(_, operand)
        | Op::ReadPath(_, operand)
        | Op::Some(_, operand)
        | Op::Decompose(_, operand, _)
        | Op::Store(_, operand)
        | Op::WritePath(_, operand)
        | Op::IterElem(_, operand, _)
            if operand.mode == Mode::Move =>
        {
            match operand.place.root {
                Root::Local(reg) => Some(reg),
                Root::Capture(_) => None,
            }
        }
        Op::TupleWrite(_, _, reg, _, _) => Some(reg),
        _ => None,
    }
}

/// Whether every plan of the body releases its owners in one order: each plan, cut down to the
/// owners cleanup operands name, is a restriction of a single sequence, so the consecutive
/// pairs of all plans form no cycle.
fn plans_agree(program: &Program, body: &Body, owners: &[bool]) -> bool {
    let mut plans: Vec<u32> = body
        .unwind
        .iter()
        .flat_map(|&plan| [plan, resume_plan(&program.cleanups, plan)])
        .chain(body.code.iter().flat_map(|op| {
            match *op {
                Op::Cleanup(_, plan) => vec![plan],
                Op::Call(_, _, _, _, writebacks) => program.writebacks[writebacks as usize]
                    .iter()
                    .map(|writeback| writeback.return_plan)
                    .collect(),
                _ => Vec::new(),
            }
        }))
        .collect();
    plans.sort_unstable();
    plans.dedup();
    let mut after: Vec<Vec<Reg>> = vec![Vec::new(); owners.len()];
    for plan in plans {
        let named: Vec<Reg> = program.cleanups[plan as usize]
            .entries
            .iter()
            .map(|drop| drop.slot)
            .filter(|&slot| owners[slot as usize])
            .collect();
        for pair in named.windows(2) {
            let next = &mut after[pair[0] as usize];
            if !next.contains(&pair[1]) {
                next.push(pair[1]);
            }
        }
    }
    let mut waiting = vec![0_usize; owners.len()];
    for next in after.iter().flatten() {
        waiting[*next as usize] += 1;
    }
    let mut ready: Vec<usize> = (0..owners.len()).filter(|&reg| waiting[reg] == 0).collect();
    let mut ordered = 0;
    while let Some(reg) = ready.pop() {
        ordered += 1;
        for &next in &after[reg] {
            waiting[next as usize] -= 1;
            if waiting[next as usize] == 0 {
                ready.push(next as usize);
            }
        }
    }
    ordered == owners.len()
}

fn compatible(actual: Class, declared: Class) -> bool {
    actual <= declared
}

/// A linear value given to a callee that counts it has one owner there, whose release is its close.
/// One that can hold a resource needs an owner that closes it.
fn hands_over(given: Class, declared: Class) -> bool {
    compatible(given, declared) || (given == Class::Linear && declared == Class::Counted)
}

/// A linear part lies only inside a linear whole, and one that can hold a resource only inside one that can.
fn projects(whole: Class, part: Class) -> bool {
    !part.is_linear() || (whole.is_linear() && part <= whole)
}

fn moved_fields(payload: &Payload) -> Vec<Vec<u32>> {
    let mut fields: Vec<Vec<u32>> = payload
        .holes
        .iter()
        .filter_map(|hole| {
            hole.path
                .iter()
                .map(|step| match step {
                    Proj::Field(field) | Proj::Payload(_, field) => Some(*field),
                    _ => None,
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
        .filter(|(_, capture)| capture.ownership.is_linear())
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
) -> Result<(Vec<Class>, ResultHoles), InvalidBytecode> {
    if body.code.is_empty() {
        site.require(
            !body.params.iter().copied().any(ParamDecl::owns_linear),
            DISPOSE,
        )?;
        return Ok((Vec::new(), BTreeMap::new()));
    }
    let mut returned = Vec::new();
    let mut result_holes = BTreeMap::new();
    let owners: Rc<[bool]> = cleanup_owners(&program.cleanups, body).into();
    site.require(plans_agree(program, body, &owners), ORDER)?;
    let starts = block_starts(body);
    let mut incoming = vec![None; starts.len() - 1];
    incoming[0] = Some(State::entry(body, owners));
    let mut queued = vec![false; incoming.len()];
    queued[0] = true;
    let mut pending = VecDeque::from([0]);
    while let Some(block) = pending.pop_front() {
        queued[block] = false;
        let mut state = incoming[block].clone().expect("reachable ownership block");
        let end = starts[block + 1];
        for pc in starts[block]..end {
            let site = site.at(pc);
            if !state.entry || !entry_instruction(body.code[pc]) {
                state.claims(program, body.unwind[pc], true, site)?;
                state.holds_claimed(program, body.unwind[pc], site)?;
            }
            if let Op::Return(reg) = body.code[pc] {
                returned.push(state.local(reg, site)?.class);
            }
            step(program, body, pc, &mut state, site)?;
            if let Some(reg) = body.code[pc].assigned_reg()
                && let Some(payload) = &state.locals[reg as usize]
                && !payload.holes.is_empty()
            {
                let holes = moved_fields(payload);
                if !holes.is_empty() {
                    result_holes.insert(pc, holes);
                }
            }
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
    Ok((returned, result_holes))
}

fn call(
    program: &Program,
    body: &Body,
    plan: u32,
    state: &mut State,
    op: Op,
    result: Class,
    site: CodeLocation,
) -> Result<(), InvalidBytecode> {
    let Op::Call(_, callee, start, count, writebacks) = op else {
        unreachable!("a call ownership transition")
    };
    if let Callee::Value(reg) | Callee::Bound(reg, _) = callee {
        site.require(!state.local(reg, site)?.class.is_linear(), RUNS_ONCE)?;
    }
    let writebacks = &program.writebacks[writebacks as usize];
    let mut seated = state.clone();
    for reg in start + count..start + program.call_window(callee, count) {
        site.require(!seated.held[reg as usize], LEAVES)?;
        site.require(!seated.local_is_linear(reg), DISPOSE)?;
        seated.changing(program, reg, site)?;
        seated.invalidate_cursor(reg);
        seated.locals[reg as usize] = None;
    }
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
                !read || value.borrowed || !value.class.is_linear(),
                "a read parameter borrows its linear argument",
            )?;
            if value.borrowed {
                site.require(read || !value.class.is_linear(), COPY)?;
                seated.changing(program, reg, site)?;
                *seated.slot_mut(Root::Local(reg)) = None;
                Payload::new(value.class)
            } else {
                seated.take(program, Root::Local(reg), &[], &[], site)?
            }
        };
        product = product.max(value.class);
        if let Some(parameters) = program.call_params(callee) {
            site.require(
                hands_over(value.class, parameters[parameter as usize].ownership),
                CLASS,
            )?;
        }
    }
    if matches!(callee, Callee::Struct(_) | Callee::Variant(..)) {
        site.require(compatible(product, result), CLASS)?;
    }
    seated.claims(program, resume_plan(&program.cleanups, plan), true, site)?;
    seated.holds_claimed(program, resume_plan(&program.cleanups, plan), site)?;
    for (writeback, value) in finals {
        seated.claims(program, writeback.return_plan, true, site)?;
        seated.holds_claimed(program, writeback.return_plan, site)?;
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

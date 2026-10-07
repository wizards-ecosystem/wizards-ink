use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Datum {
    Unit,
    Bool(bool),
    Int(i64),
    List(Vec<Datum>),
    Tuple(Vec<Datum>),
    Some(Box<Datum>),
    Resource(u32),
}

impl Datum {
    fn resources(&self) -> Vec<u32> {
        let mut pending = vec![self];
        let mut found = Vec::new();
        while let Some(value) = pending.pop() {
            match value {
                Self::Resource(id) => found.push(*id),
                Self::List(items) | Self::Tuple(items) => pending.extend(items),
                Self::Some(inner) => pending.push(inner),
                Self::Unit | Self::Bool(_) | Self::Int(_) => {}
            }
        }
        found
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Selector {
    Index(usize),
    Field(usize),
}

#[derive(Clone, Copy, Debug)]
pub enum Aggregate {
    List,
    Tuple,
}

#[derive(Clone, Debug)]
pub enum Instruction {
    Literal(usize, Datum),
    Copy(usize, usize),
    Move(usize, usize),
    Release(usize),
    Borrow(usize, usize),
    Pack(usize, usize, usize, Aggregate),
    Some(usize, usize, bool),
    Project(usize, usize, Selector, bool),
    Write(usize, Selector, usize, bool),
    Jump(usize),
    Branch(usize, bool, usize),
    Cleanup(usize, Vec<usize>),
    Return(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    pub value: Datum,
    pub closed: Vec<u32>,
}

#[derive(Debug)]
pub struct Run {
    pub observation: Observation,
    pub visited: Vec<usize>,
    pub releases: Vec<(usize, usize)>,
    pub borrowed: Vec<(usize, usize, usize)>,
    pub claims_created: usize,
    pub claims_retired: usize,
}

#[derive(Debug)]
struct Owned {
    value: Datum,
    claim: usize,
}

#[derive(Debug)]
enum Slot {
    Empty,
    Owned(Owned),
    Borrow { owner: usize, generation: u64 },
}

struct Machine {
    slots: Vec<Slot>,
    generations: Vec<u64>,
    claims: Vec<bool>,
    resources: BTreeSet<u32>,
    closed: Vec<u32>,
    visited: Vec<usize>,
    releases: Vec<(usize, usize)>,
    borrowed: Vec<(usize, usize, usize)>,
}

pub fn run(
    instructions: &[Instruction],
    registers: usize,
    inputs: &[Datum],
) -> Result<Run, String> {
    if inputs.len() > registers {
        return Err("input window exceeds frame".into());
    }
    let mut machine = Machine {
        slots: (0..registers).map(|_| Slot::Empty).collect(),
        generations: vec![0; registers],
        claims: Vec::new(),
        resources: BTreeSet::new(),
        closed: Vec::new(),
        visited: Vec::new(),
        releases: Vec::new(),
        borrowed: Vec::new(),
    };
    for (register, value) in inputs.iter().enumerate() {
        for id in value.resources() {
            if !machine.resources.insert(id) {
                return Err("duplicate input resource".into());
            }
        }
        machine.put_value(register, value.clone())?;
    }
    machine.check_ownership()?;
    let mut pc = 0;
    for _ in 0..instructions.len().saturating_mul(2).saturating_add(1) {
        let instruction = instructions
            .get(pc)
            .ok_or_else(|| format!("control left the body at {pc}"))?;
        machine.visited.push(pc);
        match machine.step(instruction, pc) {
            Ok(Step::Next) => pc += 1,
            Ok(Step::Jump(target)) => pc = target,
            Ok(Step::Return(value)) => return machine.finish(value),
            Err(error) => return Err(format!("pc {pc} {instruction:?}: {error}")),
        }
        machine.check_ownership()?;
    }
    Err("acyclic instruction budget exceeded".into())
}

enum Step {
    Next,
    Jump(usize),
    Return(Owned),
}

impl Machine {
    fn value(&self, register: usize) -> Result<&Datum, String> {
        match self.slots.get(register) {
            Some(Slot::Owned(owned)) => Ok(&owned.value),
            Some(Slot::Borrow { owner, generation }) => {
                if self.generations.get(*owner) != Some(generation) {
                    return Err("borrowed owner was replaced".into());
                }
                match self.slots.get(*owner) {
                    Some(Slot::Owned(owned)) => Ok(&owned.value),
                    _ => Err("borrowed owner is absent".into()),
                }
            }
            Some(Slot::Empty) => Err(format!("read of empty register {register}")),
            None => Err("register outside frame".into()),
        }
    }

    fn copy(&self, register: usize) -> Result<Datum, String> {
        let value = self.value(register)?;
        if !value.resources().is_empty() {
            return Err("resource cannot be copied".into());
        }
        Ok(value.clone())
    }

    fn retire(&mut self, value: Owned, closing: bool) -> Result<Datum, String> {
        if !closing && !value.value.resources().is_empty() {
            return Err("resource discarded without close".into());
        }
        let live = self
            .claims
            .get_mut(value.claim)
            .ok_or("unknown ownership claim")?;
        if !std::mem::replace(live, false) {
            return Err("ownership claim retired twice".into());
        }
        Ok(value.value)
    }

    fn take(&mut self, register: usize) -> Result<Owned, String> {
        let slot = self
            .slots
            .get_mut(register)
            .ok_or("register outside frame")?;
        self.generations[register] += 1;
        match std::mem::replace(slot, Slot::Empty) {
            Slot::Owned(owned) => Ok(owned),
            Slot::Empty => Err(format!("take of empty register {register}")),
            Slot::Borrow { .. } => Err("borrow transfer outside selected projection subset".into()),
        }
    }

    fn clear(&mut self, register: usize) -> Result<(), String> {
        let slot = self
            .slots
            .get_mut(register)
            .ok_or("register outside frame")?;
        self.generations[register] += 1;
        if let Slot::Owned(owned) = std::mem::replace(slot, Slot::Empty) {
            self.retire(owned, false)?;
        }
        Ok(())
    }

    fn put(&mut self, register: usize, value: Owned) -> Result<(), String> {
        self.clear(register)?;
        self.slots[register] = Slot::Owned(value);
        Ok(())
    }

    fn put_value(&mut self, register: usize, value: Datum) -> Result<(), String> {
        let claim = self.claims.len();
        self.claims.push(true);
        self.put(register, Owned { value, claim })
    }

    fn selector(&self, selector: Selector) -> Result<usize, String> {
        match selector {
            Selector::Field(field) => Ok(field),
            Selector::Index(register) => match self.value(register)? {
                Datum::Int(index) => usize::try_from(*index).map_err(|_| "negative index".into()),
                _ => Err("index is not an Int".into()),
            },
        }
    }

    fn project(&self, source: usize, selector: Selector) -> Result<Datum, String> {
        let index = self.selector(selector)?;
        let items = match (self.value(source)?, selector) {
            (Datum::List(items), Selector::Index(_))
            | (Datum::Tuple(items), Selector::Field(_)) => items,
            _ => return Err("projection shape outside selected subset".into()),
        };
        let value = items.get(index).ok_or("projection outside aggregate")?;
        if !value.resources().is_empty() {
            return Err("resource projection outside selected subset".into());
        }
        Ok(value.clone())
    }

    fn step(&mut self, instruction: &Instruction, pc: usize) -> Result<Step, String> {
        match *instruction {
            Instruction::Literal(dst, ref value) => self.put_value(dst, value.clone())?,
            Instruction::Copy(dst, src) => self.put_value(dst, self.copy(src)?)?,
            Instruction::Move(dst, src) => {
                let value = self.take(src)?;
                self.put(dst, value)?;
            }
            Instruction::Release(register) => {
                self.clear(register)?;
                self.releases.push((pc, register));
            }
            Instruction::Borrow(dst, owner) => {
                self.copy(owner)?;
                if dst == owner || !matches!(self.slots[owner], Slot::Owned(_)) {
                    return Err("borrow requires a distinct owned root".into());
                }
                self.clear(dst)?;
                self.slots[dst] = Slot::Borrow {
                    owner,
                    generation: self.generations[owner],
                };
                self.borrowed.push((pc, dst, owner));
            }
            Instruction::Pack(dst, start, count, kind) => {
                if (start..start + count).contains(&dst) {
                    return Err("overlapping constructor window outside selected subset".into());
                }
                let mut items = Vec::new();
                for register in start..start + count {
                    let value = self.take(register)?;
                    items.push(self.retire(value, false)?);
                }
                let value = match kind {
                    Aggregate::List => Datum::List(items),
                    Aggregate::Tuple => Datum::Tuple(items),
                };
                self.put_value(dst, value)?;
            }
            Instruction::Some(dst, src, take) => {
                let value = if take {
                    let owned = self.take(src)?;
                    self.retire(owned, false)?
                } else {
                    self.copy(src)?
                };
                self.put_value(dst, Datum::Some(Box::new(value)))?;
            }
            Instruction::Project(dst, src, selector, take) => {
                let value = if take {
                    if matches!(self.slots[src], Slot::Borrow { .. }) {
                        let value = self.copy(src)?;
                        self.put_value(src, value)?;
                    }
                    let index = self.selector(selector)?;
                    let Slot::Owned(owner) = &mut self.slots[src] else {
                        return Err("moved projection root".into());
                    };
                    let items = match (&mut owner.value, selector) {
                        (Datum::List(items), Selector::Index(_))
                        | (Datum::Tuple(items), Selector::Field(_)) => items,
                        _ => return Err("projection shape outside selected subset".into()),
                    };
                    let selected = items.get_mut(index).ok_or("projection outside aggregate")?;
                    let value = std::mem::replace(selected, Datum::Unit);
                    self.generations[src] += 1;
                    value
                } else {
                    self.project(src, selector)?
                };
                self.put_value(dst, value)?;
            }
            Instruction::Write(root, selector, src, take) => {
                let index = self.selector(selector)?;
                let new = if take {
                    let owned = self.take(src)?;
                    self.retire(owned, false)?
                } else {
                    self.copy(src)?
                };
                let mut updated = self.copy(root)?;
                let items = match (&mut updated, selector) {
                    (Datum::List(items), Selector::Index(_)) => items,
                    _ => return Err("write shape outside selected subset".into()),
                };
                *items.get_mut(index).ok_or("write outside aggregate")? = new;
                self.put_value(root, updated)?;
            }
            Instruction::Jump(target) => return Ok(Step::Jump(target)),
            Instruction::Branch(register, when, target) => match self.value(register)? {
                Datum::Bool(value) if *value == when => return Ok(Step::Jump(target)),
                Datum::Bool(_) => {}
                _ => return Err("branch condition is not a Bool".into()),
            },
            Instruction::Cleanup(scratch, ref owners) => {
                self.value(scratch)?;
                for &register in owners {
                    if register == scratch {
                        return Err("cleanup scratch aliases an owner".into());
                    }
                    let owned = self.take(register)?;
                    let Datum::Resource(id) = self.retire(owned, true)? else {
                        return Err("cleanup requires a whole opaque resource".into());
                    };
                    if self.closed.contains(&id) {
                        return Err("resource closed twice".into());
                    }
                    self.closed.push(id);
                    self.put_value(scratch, Datum::Unit)?;
                }
            }
            Instruction::Return(register) => return Ok(Step::Return(self.take(register)?)),
        }
        Ok(Step::Next)
    }

    fn check_ownership(&self) -> Result<(), String> {
        let mut claims = BTreeSet::new();
        let mut resources = BTreeSet::new();
        for slot in &self.slots {
            if let Slot::Owned(owned) = slot {
                if !claims.insert(owned.claim) || self.claims.get(owned.claim) != Some(&true) {
                    return Err("register ownership is not unique and live".into());
                }
                for id in owned.value.resources() {
                    if !resources.insert(id) {
                        return Err("duplicate live resource".into());
                    }
                }
            }
        }
        for &id in &self.closed {
            if !resources.insert(id) {
                return Err("closed resource is still owned".into());
            }
        }
        if resources != self.resources {
            return Err("resource identity was lost or invented".into());
        }
        if claims.len() != self.claims.iter().filter(|live| **live).count() {
            return Err("ownership claim lost its location".into());
        }
        Ok(())
    }

    fn finish(mut self, returned: Owned) -> Result<Run, String> {
        for register in 0..self.slots.len() {
            self.clear(register)?;
        }
        let value = self.retire(returned, false)?;
        self.check_ownership()?;
        if self.claims.iter().any(|live| *live) {
            return Err("frame retained an ownership claim".into());
        }
        Ok(Run {
            observation: Observation {
                value,
                closed: self.closed,
            },
            visited: self.visited,
            releases: self.releases,
            borrowed: self.borrowed,
            claims_created: self.claims.len(),
            claims_retired: self.claims.iter().filter(|live| !**live).count(),
        })
    }
}

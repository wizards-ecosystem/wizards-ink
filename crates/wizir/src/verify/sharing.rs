//! A closure that shares its maker's cells runs only while a call its maker makes does, and no call
//! runs one that reaches a place the call writes back: native code holds that place's address.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::code::{Access, Mode, Place, local_operand};

use super::ownership::overlaps;
use super::{
    BodyId, Callee, CaptureSrc, CodeLocation, InvalidBytecode, Op, Program, Reg, Root,
    block_starts, successors,
};

const CONFINED: &str = "a closure that shares a cell is only called, or passed to a function that only calls it, while the cell lives";
const REACHED: &str = "no closure a call takes reaches one of the call's inout places";
const COPIED: &str = "a closure never writes a cell that holds its own copy";

/// What a body does with one of its captures, itself and through the closures that share it.
#[derive(Default)]
struct Use {
    paths: BTreeSet<u32>,
    written: bool,
    shared: BTreeSet<(BodyId, u32)>,
}

struct Uses(Vec<Vec<Use>>);

impl Uses {
    fn of(program: &Program) -> Self {
        Self(
            program
                .bodies
                .iter()
                .map(|body| {
                    let mut uses: Vec<Use> = body.captures.iter().map(|_| Use::default()).collect();
                    if !uses.is_empty() {
                        for &op in &body.code {
                            named(program, op, &mut uses);
                        }
                    }
                    uses
                })
                .collect(),
        )
    }

    /// Whether some use of the capture, by its body or a closure that shares it, satisfies `test`.
    fn any(
        &self,
        capture: (BodyId, u32),
        seen: &mut HashSet<(BodyId, u32)>,
        test: impl Fn(&Use) -> bool,
    ) -> bool {
        let mut pending = vec![capture];
        while let Some((body, index)) = pending.pop() {
            if seen.insert((body, index)) {
                let used = &self.0[body.0 as usize][index as usize];
                if test(used) {
                    return true;
                }
                pending.extend(&used.shared);
            }
        }
        false
    }
}

fn named(program: &Program, op: Op, uses: &mut [Use]) {
    let mut name = |Place { root, path }: Place, written: bool, shared: Option<(BodyId, u32)>| {
        if let Root::Capture(index) = root {
            let used = &mut uses[index as usize];
            if let Some(capture) = shared {
                used.shared.insert(capture);
            } else {
                used.paths.insert(path);
                used.written |= written;
            }
        }
    };
    match op {
        Op::Load(_, source) | Op::Decompose(_, source, _) => {
            name(source.place, source.mode == Mode::Move, None);
        }
        Op::Store(target, _) | Op::WritePath(target, _) => name(target, true, None),
        Op::TupleWrite(root, path, ..) => name(Place { root, path }, true, None),
        Op::CheckPlace(root, path) => name(Place { root, path }, false, None),
        Op::Call(.., writebacks) => {
            for writeback in &program.writebacks[writebacks as usize] {
                name(writeback.source.place, true, None);
            }
        }
        Op::Closure(_, target, captures) => {
            for (index, capture) in (0..).zip(&program.captures[captures as usize]) {
                match *capture {
                    CaptureSrc::Shared(root) => {
                        name(Place { root, path: 0 }, false, Some((target, index)));
                    }
                    CaptureSrc::Boxed(root) => name(Place { root, path: 0 }, false, None),
                    CaptureSrc::Snapshot(source) => name(source.place, false, None),
                }
            }
        }
        _ => {}
    }
}

/// The sharing closures a register may hold, by the instruction that made each, and whether a cell
/// one shares may have ended.
#[derive(Clone, Default, PartialEq, Eq)]
struct Held {
    made: BTreeSet<usize>,
    ended: bool,
}

type State = BTreeMap<Reg, Held>;

/// A body whose own closures are followed, or one given sharing closures as `parameters`.
struct Flow<'program> {
    program: &'program Program,
    body: BodyId,
    uses: &'program Uses,
    parameters: Option<&'program BTreeSet<Reg>>,
    /// The parameters of other bodies that take a sharing closure.
    passed: BTreeSet<(BodyId, Reg)>,
}

pub(super) fn verify(program: &Program) -> Result<(), InvalidBytecode> {
    let mut makers = Vec::new();
    let mut boxed = Vec::new();
    for (index, body) in program.bodies.iter().enumerate() {
        let mut makes = false;
        for (pc, &op) in body.code.iter().enumerate() {
            if let Op::Closure(_, target, captures) = op {
                for (capture, source) in (0..).zip(&program.captures[captures as usize]) {
                    match source {
                        CaptureSrc::Shared(_) => makes = true,
                        CaptureSrc::Boxed(_) => {
                            boxed.push((CodeLocation::in_body(index).at(pc), (target, capture)));
                        }
                        CaptureSrc::Snapshot(_) => {}
                    }
                }
            }
        }
        if makes {
            makers.push(BodyId(index as u32));
        }
    }
    if makers.is_empty() && boxed.is_empty() {
        return Ok(());
    }
    let uses = Uses::of(program);
    let mut unwritten = HashSet::new();
    for (site, capture) in boxed {
        site.require(
            !uses.any(capture, &mut unwritten, |used| used.written),
            COPIED,
        )?;
    }
    let mut taken: BTreeMap<BodyId, BTreeSet<Reg>> = BTreeMap::new();
    for body in makers {
        let mut flow = Flow {
            program,
            body,
            uses: &uses,
            parameters: None,
            passed: BTreeSet::new(),
        };
        flow.run()?;
        for (body, param) in flow.passed {
            taken.entry(body).or_default().insert(param);
        }
    }
    for (&body, parameters) in &taken {
        Flow {
            program,
            body,
            uses: &uses,
            parameters: Some(parameters),
            passed: BTreeSet::new(),
        }
        .run()?;
    }
    Ok(())
}

impl Flow<'_> {
    fn run(&mut self) -> Result<(), InvalidBytecode> {
        let body = self.program.body(self.body);
        let site = CodeLocation::in_body(self.body.0 as usize);
        let entry: State = self
            .parameters
            .into_iter()
            .flatten()
            .map(|&reg| (reg, Held::default()))
            .collect();
        site.require(entry.keys().all(|&reg| !self.is_cell(reg)), CONFINED)?;
        if body.code.is_empty() {
            return Ok(());
        }
        let starts = block_starts(body);
        let mut incoming: Vec<Option<State>> = vec![None; starts.len() - 1];
        incoming[0] = Some(entry);
        let mut pending = BTreeSet::from([0]);
        while let Some(block) = pending.pop_first() {
            let mut state = incoming[block]
                .clone()
                .expect("a queued block is reachable");
            let end = starts[block + 1];
            for pc in starts[block]..end {
                self.step(pc, &mut state, site.at(pc))?;
            }
            for next in successors(body.code[end - 1], end).into_iter().flatten() {
                let Ok(next) = starts[..starts.len() - 1].binary_search(&next) else {
                    continue;
                };
                let changed = match &mut incoming[next] {
                    Some(known) => join(known, &state),
                    slot => {
                        *slot = Some(state.clone());
                        true
                    }
                };
                if changed {
                    pending.insert(next);
                }
            }
        }
        Ok(())
    }

    fn is_cell(&self, reg: Reg) -> bool {
        let cells = &self.program.body(self.body).cells;
        cells.binary_search(&reg).is_ok()
    }

    fn step(
        &mut self,
        pc: usize,
        state: &mut State,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        let op = self.program.body(self.body).code[pc];
        let mut defined = None;
        match op {
            _ if state.is_empty() => {}
            Op::Assign(dst, local_operand!(src, 0, _))
            | Op::Load(dst, local_operand!(src, 0, _))
            | Op::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                local_operand!(src, 0, _),
            ) => {
                if let Some(held) = state.get(&src) {
                    site.require(!self.is_cell(dst), CONFINED)?;
                    defined = Some((dst, held.clone()));
                }
            }
            Op::Call(_, callee, start, count, writebacks) => {
                self.call(callee, (start, count), writebacks, state, site)?;
            }
            Op::Cleanup(_, plan) => {
                let ends = |reg| {
                    self.program.cleanups[plan as usize]
                        .entries
                        .iter()
                        .any(|drop| drop.slot == reg)
                };
                for held in state.values_mut() {
                    held.ended |= held.made.iter().any(|&pc| {
                        self.shares(pc)
                            .any(|(root, _)| matches!(root, Root::Local(reg) if ends(reg)))
                    });
                }
            }
            _ => {
                for (reg, access) in op.effects(self.program.tables()).accesses {
                    let names = matches!(
                        access,
                        Access::Read(_) | Access::Take(_) | Access::Update(_) | Access::Inspect
                    );
                    site.require(!names || !state.contains_key(&reg), CONFINED)?;
                }
            }
        }
        if !state.is_empty() {
            for reg in op.effects(self.program.tables()).changes() {
                state.remove(&reg);
            }
        }
        if let Op::Closure(dst, ..) = op
            && self.parameters.is_none()
            && self.shares(pc).next().is_some()
        {
            site.require(!self.is_cell(dst), CONFINED)?;
            defined = Some((
                dst,
                Held {
                    made: BTreeSet::from([pc]),
                    ended: false,
                },
            ));
        }
        state.extend(defined);
        Ok(())
    }

    /// The cells the closure made at `pc` shares, and the capture its body names each by.
    fn shares(&self, pc: usize) -> impl Iterator<Item = (Root, (BodyId, u32))> + '_ {
        let (target, captures) = match self.program.body(self.body).code[pc] {
            Op::Closure(_, target, captures) => {
                (target, &*self.program.captures[captures as usize])
            }
            _ => (self.body, &[][..]),
        };
        (0..)
            .zip(captures)
            .filter_map(move |(index, source)| match *source {
                CaptureSrc::Shared(root) => Some((root, (target, index))),
                CaptureSrc::Boxed(_) | CaptureSrc::Snapshot(_) => None,
            })
    }

    fn call(
        &mut self,
        callee: Callee,
        (start, count): (Reg, u32),
        writebacks: u32,
        state: &State,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        let writebacks = &self.program.writebacks[writebacks as usize];
        if let Callee::Value(reg) = callee {
            site.require(state.get(&reg).is_none_or(|held| !held.ended), CONFINED)?;
        }
        for writeback in writebacks {
            site.require(
                !matches!(writeback.source.place.root, Root::Local(reg) if state.contains_key(&reg)),
                CONFINED,
            )?;
        }
        let target = self.program.callee_body(callee);
        for (&reg, held) in state.range(start..start + count) {
            let param = reg - start;
            if writebacks.iter().any(|writeback| writeback.param == param) {
                continue;
            }
            site.require(!held.ended && self.parameters.is_none(), CONFINED)?;
            self.passed.insert((site.present(target, CONFINED)?, param));
            for writeback in writebacks {
                let place = writeback.source.place;
                let written = &self.program.paths[place.path as usize];
                let reached = held.made.iter().any(|&pc| {
                    self.shares(pc).any(|(root, capture)| {
                        root == place.root
                            && self.uses.any(capture, &mut HashSet::new(), |used| {
                                used.paths.iter().any(|&path| {
                                    overlaps(&self.program.paths[path as usize], written)
                                })
                            })
                    })
                });
                site.require(!reached, REACHED)?;
            }
        }
        Ok(())
    }
}

fn join(known: &mut State, other: &State) -> bool {
    let mut changed = false;
    for (&reg, held) in other {
        let ours = known.entry(reg).or_insert_with(|| {
            changed = true;
            Held::default()
        });
        let before = ours.made.len();
        ours.made.extend(&held.made);
        changed |= ours.made.len() != before || (held.ended && !ours.ended);
        ours.ended |= held.ended;
    }
    changed
}

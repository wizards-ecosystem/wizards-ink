use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::check::Checked;
use crate::check::effects::BehaviorFacet;
use crate::check::types::FnId;
use crate::project::{self, ModuleData};
use crate::vm::code::{
    Body, BodyId, Callee, Mode as OperandMode, Op, OwnershipClass, Program, Reg, Root,
    local_operand, local_place, operand,
};

use super::liveness::{Flow, body_flows, solve_liveness};
use super::releases::in_range;
use super::{Tables, copy_load_classes, plan_owned_registers};

pub(crate) enum Source {
    File(PathBuf),
    Project(PathBuf),
}

pub(crate) struct Member {
    pub(crate) label: String,
    pub(crate) source: Source,
    pub(crate) args: Vec<String>,
    pub(crate) files: BTreeMap<String, Vec<u8>>,
}

pub(crate) fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root")
}

fn wzi_files(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "wzi"))
        .collect();
    found.sort();
    found
}

fn label_of(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
        .replace('\\', "/")
}

pub(crate) fn population() -> Vec<Member> {
    let root = repo();
    let mut members = Vec::new();
    let file = |path: PathBuf, args: Vec<String>| Member {
        label: label_of(&root, &path),
        source: Source::File(path),
        args,
        files: BTreeMap::new(),
    };
    for dir in ["examples/v0.1", "examples/v0.2", "examples/v0.3"] {
        for path in wzi_files(&root.join(dir)) {
            let stem = path.file_stem().expect("a file name").to_string_lossy().to_string();
            members.push(file(path, vec![format!("{stem}.wzi")]));
        }
    }
    let mut projects: Vec<_> = std::fs::read_dir(root.join("examples/v0.3/packages"))
        .expect("packages")
        .map(|entry| entry.expect("package").path())
        .collect();
    projects.sort();
    projects.push(root.join("generated/selfhost"));
    for path in projects {
        members.push(Member {
            label: label_of(&root, &path),
            source: Source::Project(path),
            args: Vec::new(),
            files: BTreeMap::new(),
        });
    }
    let leetcode = root.join("evals/leetcode");
    let suite: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(leetcode.join("suite.json")).expect("suite"),
    )
    .expect("suite is JSON");
    for entry in suite.as_array().expect("suite entries") {
        let text = |key: &str| entry[key].as_str().expect("suite text").to_string();
        let driver = leetcode
            .join("comparisons")
            .join(text("family"))
            .join(text("name"))
            .join("main.wzi");
        let label = label_of(&root, &driver);
        let mut member = file(driver, vec![label, "input.txt".to_string()]);
        member.files.insert(
            "input.txt".to_string(),
            format!("{}\n", text("input")).into_bytes(),
        );
        members.push(member);
    }
    members.push(file(
        root.join("evals/backend-artifact-store/main.wzi"),
        vec!["main.wzi".to_string()],
    ));
    for dir in ["benchmarks/memory", "benchmarks/runtime"] {
        for path in wzi_files(&root.join(dir)) {
            members.push(file(path, Vec::new()));
        }
    }
    members
}

pub(crate) fn load(member: &Member) -> Result<(Vec<ModuleData>, Checked), String> {
    let (modules, entry) = match &member.source {
        Source::File(path) => (
            project::load_program(path).map_err(|error| error.to_string())?,
            0,
        ),
        Source::Project(root) => project::load_project(root).map_err(|error| error.to_string())?,
    };
    let checked = project::check_modules(&modules, entry).map_err(|error| error.to_string())?;
    if checked.has_errors() {
        return Err("does not check clean".to_string());
    }
    Ok((modules, checked))
}

fn branch_entries(code: &[Op]) -> Vec<bool> {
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

fn callee_body(program: &Program, callee: Callee) -> Option<BodyId> {
    program.function(callee).map(|id| program.fns[id.0 as usize])
}

pub(crate) fn reachable_bodies(program: &Program, entry: BodyId) -> Vec<bool> {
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

fn seating_load(
    body: &Body,
    entries: &[bool],
    flows: &[Flow],
    call: usize,
    mut reg: Reg,
) -> Option<(usize, Reg, OperandMode)> {
    for pc in (0..call).rev() {
        if entries[pc + 1] {
            return None;
        }
        if flows[pc].defs.contains(&reg) {
            match body.code[pc] {
                Op::Load(dst, local_operand!(owner, mode)) if dst == reg => {
                    return Some((pc, owner, mode));
                }
                Op::Assign(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move))
                    if dst == reg =>
                {
                    reg = src;
                }
                _ => return None,
            }
        }
    }
    None
}

pub(crate) struct E5Site {
    pub(crate) body: String,
    pub(crate) pc: usize,
    pub(crate) load: usize,
    pub(crate) callee: String,
    pub(crate) effectful: bool,
}

#[derive(Default)]
pub(crate) struct E5Census {
    pub(crate) borrowed: usize,
    pub(crate) moved: usize,
    pub(crate) copied_dead: usize,
    pub(crate) sites: Vec<E5Site>,
}

pub(crate) fn e5_sites(program: &Program, checked: &Checked, reachable: &[bool]) -> E5Census {
    let mut census = E5Census::default();
    let tables = Tables::of(program);
    let effects = &checked.effects().fns;
    for (index, body) in program.bodies.iter().enumerate() {
        if !reachable[index] {
            continue;
        }
        let flows = body_flows(body, tables);
        let (_, live_out) = solve_liveness(&body.code, &flows, body.registers as usize);
        let unwound = plan_owned_registers(tables, body);
        let classes = copy_load_classes(program, body);
        let entries = branch_entries(&body.code);
        for (pc, &op) in body.code.iter().enumerate() {
            let Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, wb) =
                op
            else {
                continue;
            };
            let function = program.function(callee).expect("a named call target");
            let summary = &effects[function.0 as usize];
            let effectful = summary.unknown
                || [
                    BehaviorFacet::State,
                    BehaviorFacet::Suspend,
                    BehaviorFacet::Terminate,
                ]
                .into_iter()
                .any(|facet| summary.facets.contains(facet));
            let written: Vec<u32> = program.writebacks[wb as usize]
                .iter()
                .map(|writeback| writeback.param)
                .collect();
            for param in (0..count).filter(|param| !written.contains(param)) {
                let Some((load, owner, mode)) =
                    seating_load(body, &entries, &flows, pc, start + param)
                else {
                    continue;
                };
                match mode {
                    OperandMode::Borrow => {
                        census.borrowed += 1;
                        continue;
                    }
                    OperandMode::Move => {
                        census.moved += 1;
                        continue;
                    }
                    OperandMode::Copy => {}
                }
                if body.cells.contains(&owner)
                    || classes[load] != OwnershipClass::Counted
                    || unwound.contains(&owner)
                    || in_range(owner, start, count)
                {
                    continue;
                }
                if !live_out[pc][owner as usize] {
                    census.copied_dead += 1;
                    continue;
                }
                census.sites.push(E5Site {
                    body: body.name.clone(),
                    pc,
                    load,
                    callee: checked.world.fn_info(function).name.clone(),
                    effectful,
                });
            }
        }
    }
    census
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Form {
    Closure(BodyId),
    Fn(FnId),
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(crate) struct Reaching {
    pub(crate) open: bool,
    pub(crate) forms: BTreeSet<Form>,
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

pub(crate) struct ClosureSets<'program> {
    program: &'program Program,
    flows: Vec<Vec<Flow>>,
    entries: Vec<Vec<bool>>,
    params: Vec<Vec<Reaching>>,
    returns: Vec<Reaching>,
    summary: Vec<Vec<Reaching>>,
    pub(crate) external: Vec<bool>,
}

fn form_body(program: &Program, form: Form) -> BodyId {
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
    pub(crate) fn at(&self, body: usize, pc: usize, reg: Reg) -> Reaching {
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

pub(crate) fn closure_sets<'program>(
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
    };
    for entry in entries {
        sets.external[entry.0 as usize] = true;
    }
    loop {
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
                let mut tracked: Vec<Reg> = Vec::new();
                match op {
                    Op::Assign(_, local_operand!(src, _))
                    | Op::Load(_, local_operand!(src, _))
                    | Op::Store(local_place!(_), local_operand!(src, _)) => tracked.push(src),
                    Op::Return(src) => {
                        let value = sets.at(index, pc, src);
                        if sets.external[index] {
                            escaped.extend(value.forms.iter().copied());
                        }
                        changed |= returns[index].join(&value);
                        tracked.push(src);
                    }
                    Op::Release(_) => tracked.extend(sets.flows[index][pc].uses.iter().copied()),
                    Op::Call(_, callee, start, count, wb) => {
                        if let Callee::Value(reg) = callee {
                            tracked.push(reg);
                        }
                        let written: Vec<u32> = program.writebacks[wb as usize]
                            .iter()
                            .map(|writeback| writeback.param)
                            .collect();
                        for target in sets.targets(index, pc, callee).unwrap_or_default() {
                            let slot = target.0 as usize;
                            for param in 0..count.min(params[slot].len() as u32) {
                                if written.contains(&param) {
                                    changed |= params[slot][param as usize].open();
                                } else {
                                    let value = sets.at(index, pc, start + param);
                                    changed |= params[slot][param as usize].join(&value);
                                    tracked.push(start + param);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                for &reg in &sets.flows[index][pc].uses {
                    if !tracked.contains(&reg) {
                        escaped.extend(sets.at(index, pc, reg).forms);
                    }
                }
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

pub(crate) fn entry_bodies(program: &Program, main: BodyId) -> Vec<BodyId> {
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
pub(crate) enum Origin {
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
    if reg < body.param_count() && definitions.is_empty() {
        Origin::Param
    } else {
        Origin::Other
    }
}

pub(crate) struct E6Site {
    pub(crate) body: BodyId,
    pub(crate) pc: usize,
    pub(crate) origin: Origin,
    pub(crate) hot: bool,
    pub(crate) reaching: Reaching,
    pub(crate) why: String,
}

fn open_callers(program: &Program, sets: &ClosureSets<'_>, body: usize) -> String {
    if sets.external[body] {
        return "external".to_string();
    }
    let params = program.bodies[body].param_count();
    let mut found = Vec::new();
    for (caller, code) in program.bodies.iter().enumerate() {
        for (pc, &op) in code.code.iter().enumerate() {
            let Op::Call(_, callee, start, count, _) = op else {
                continue;
            };
            let targets: Vec<usize> = match callee {
                Callee::Fn(_) | Callee::Dictionary(_) => callee_body(program, callee)
                    .map(|target| target.0 as usize)
                    .into_iter()
                    .collect(),
                Callee::Value(reg) => sets
                    .at(caller, pc, reg)
                    .forms
                    .iter()
                    .map(|form| form_body(program, *form).0 as usize)
                    .collect(),
                _ => Vec::new(),
            };
            if !targets.contains(&body) {
                continue;
            }
            for param in 0..count.min(params) {
                if sets.at(caller, pc, start + param).open {
                    let before = definition_before(&code.code, pc, start + param);
                    found.push(format!("{}@{pc}#{param}<{before}>", code.name));
                }
            }
        }
    }
    found.join(" ")
}

fn definition_before(code: &[Op], call: usize, reg: Reg) -> String {
    code[..call]
        .iter()
        .rev()
        .find(|op| op.assigned_reg() == Some(reg))
        .map_or_else(|| "?".to_string(), |op| format!("{op:?}"))
}

impl E6Site {
    pub(crate) fn qualifies(&self) -> bool {
        self.hot
            && matches!(self.origin, Origin::Param | Origin::Stored)
            && !self.reaching.open
            && (1..=4).contains(&self.reaching.forms.len())
    }
}

pub(crate) fn e6_sites(program: &Program, main: BodyId, reachable: &[bool]) -> Vec<E6Site> {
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
            sites.push(E6Site {
                body: BodyId(index as u32),
                pc,
                origin: callee_origin(body, &entries, pc, reg),
                hot,
                why: if reaching.open {
                    open_callers(program, &sets, index)
                } else {
                    format!(
                        "params {} reg {reg} code {:?}",
                        body.param_count(),
                        &body.code[pc.saturating_sub(6)..=pc]
                    )
                },
                reaching,
            });
        }
    }
    sites
}

fn form_name(program: &Program, checked: &Checked, form: Form) -> String {
    match form {
        Form::Closure(body) => program.bodies[body.0 as usize].name.clone(),
        Form::Fn(id) => checked.world.fn_info(id).name.clone(),
    }
}

pub(crate) fn compiled(member: &Member) -> Result<(Vec<ModuleData>, Checked, Program), String> {
    let (modules, checked) = load(member)?;
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let program = crate::vm::compile(&checked, &units).map_err(|error| error.to_string())?;
    drop(units);
    Ok((modules, checked, program))
}

#[test]
#[ignore = "experiment classifier, run by hand"]
fn classify_population() {
    let mut out = std::io::stdout().lock();
    let mut e5_programs = Vec::new();
    let mut e6_programs = Vec::new();
    let mut failed = Vec::new();
    let members = population();
    for member in &members {
        let (_, checked, program) = match compiled(member) {
            Ok(built) => built,
            Err(error) => {
                writeln!(
            out,
            "SKIP\t{}\t{error}", member.label).expect("stdout");
                failed.push(member.label.clone());
                continue;
            }
        };
        let Some(main) = checked.main_fn() else {
            writeln!(
            out,
            "SKIP\t{}\tno main", member.label).expect("stdout");
            failed.push(member.label.clone());
            continue;
        };
        let main = program.fns[main.0 as usize];
        let reachable = reachable_bodies(&program, main);
        let census = e5_sites(&program, &checked, &reachable);
        let e5 = &census.sites;
        let e5_pure = e5.iter().filter(|site| !site.effectful).count();
        for site in e5 {
            writeln!(
            out,
            
                "E5SITE\t{}\t{}\tpc {}\tload {}\tcalls {}\t{}",
                member.label,
                site.body,
                site.pc,
                site.load,
                site.callee,
                if site.effectful { "effectful" } else { "qualifies" }
            ).expect("stdout");
        }
        let e6 = e6_sites(&program, main, &reachable);
        let e6_qualifying = e6.iter().filter(|site| site.qualifies()).count();
        for site in &e6 {
            let forms: Vec<_> = site
                .reaching
                .forms
                .iter()
                .map(|form| form_name(&program, &checked, *form))
                .collect();
            writeln!(
            out,
            
                "E6SITE\t{}\t{}\tpc {}\t{:?}\thot {}\topen {}\tforms {}\t{}\t{}",
                member.label,
                program.bodies[site.body.0 as usize].name,
                site.pc,
                site.origin,
                site.hot,
                site.reaching.open,
                forms.join(","),
                if site.qualifies() { "qualifies" } else { "control" },
                site.why
            ).expect("stdout");
        }
        writeln!(
            out,
            
            "PROGRAM\t{}\te5 {} of {}\tlent {} moved {} copied_dead {}\te6 {} of {}",
            member.label,
            e5_pure,
            e5.len(),
            census.borrowed,
            census.moved,
            census.copied_dead,
            e6_qualifying,
            e6.len()
        ).expect("stdout");
        if e5_pure > 0 {
            e5_programs.push(member.label.clone());
        }
        if e6_qualifying > 0 {
            e6_programs.push(member.label.clone());
        }
    }
    writeln!(
            out,
            
        "SUMMARY\tpopulation {}\tcompiled {}\te5 opportunity {}\te6 opportunity {}",
        members.len(),
        members.len() - failed.len(),
        e5_programs.len(),
        e6_programs.len()
    ).expect("stdout");
    writeln!(
            out,
            "E5PROGRAMS\t{}", e5_programs.join(" ")).expect("stdout");
    writeln!(
            out,
            "E6PROGRAMS\t{}", e6_programs.join(" ")).expect("stdout");
}

pub(crate) struct Run {
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) exit: u8,
}

impl Run {
    fn same(&self, other: &Self) -> bool {
        (&self.stdout, &self.stderr, self.exit) == (&other.stdout, &other.stderr, other.exit)
    }
}

pub(crate) fn run(
    checked: &Checked,
    modules: &[ModuleData],
    program: &Program,
    member: &Member,
    native: Option<&crate::native::NativeProgram>,
) -> Run {
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let launch = crate::authority::Launch::unflagged(checked);
    let profile = crate::execution::ExecutionProfile::default();
    let mut driver =
        crate::runtime::SimulationDriver::with_profile(crate::interp::eval::TEST_SEED, profile);
    driver.strategy = crate::runtime::ScheduleStrategy::Fifo;
    driver.roots.insert("/".to_string());
    driver.args.clone_from(&member.args);
    driver.files.clone_from(&member.files);
    let main = checked.main_entry().expect("a program with main");
    let machine = match native {
        Some(native) => {
            crate::vm::Vm::new_native_with_profile(program, checked, &mut driver, native, profile)
        }
        None => crate::vm::Vm::new_with_profile(program, checked, &mut driver, profile),
    };
    let prepared = machine.map(|mut vm| -> Result<_, String> {
        vm.link(&launch)
            .map_err(|refusal| format!("error[{}]: {}", refusal.code, refusal.message))?;
        let args = crate::interp::entry_args(checked, main, &launch);
        Ok(vm.call_named_fn_with(main.function, args))
    });
    let outcome = match prepared {
        Ok(Ok(result)) => crate::interp::main_outcome(result, checked, &units, &mut driver),
        Ok(Err(refusal)) => crate::interp::RunOutcome::failed(refusal),
        Err(error) => crate::interp::RunOutcome::failed(format!("error: {error}")),
    };
    let mut stderr = driver.stderr.clone();
    if let Some(message) = outcome.failure.or(outcome.entry_error) {
        stderr.push_str(&message);
        stderr.push('\n');
    }
    Run {
        stdout: driver.stdout.clone(),
        stderr,
        exit: outcome.code,
    }
}

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;

fn grew(size: usize) {
    let live = LIVE.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

// SAFETY: atomic accounting cannot unwind; every call keeps `System`'s contract.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `GlobalAlloc` gives this method a valid layout.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grew(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `GlobalAlloc` gives this method a valid layout.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            grew(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller hands back `System`'s block with its layout.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller supplies `System`'s block, its layout and the new size.
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if !moved.is_null() {
            LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
            grew(new_size);
        }
        moved
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

pub(crate) struct Evidence {
    pub(crate) run: Run,
    pub(crate) counters: crate::memory::RuntimeCounters,
    pub(crate) peak_bytes: usize,
}

pub(crate) fn evidence(
    checked: &Checked,
    modules: &[ModuleData],
    program: &Program,
    member: &Member,
    native: Option<&crate::native::NativeProgram>,
) -> Evidence {
    crate::memory::reset_runtime_counters();
    let floor = LIVE.load(Ordering::Relaxed);
    PEAK.store(floor, Ordering::Relaxed);
    let run = run(checked, modules, program, member, native);
    let peak_bytes = PEAK.load(Ordering::Relaxed) - floor;
    let counters = crate::memory::runtime_counters();
    crate::memory::stop_runtime_counters();
    Evidence {
        run,
        counters,
        peak_bytes,
    }
}

pub(crate) struct Timing {
    pub(crate) median: f64,
    pub(crate) min: f64,
    pub(crate) max: f64,
}

impl std::fmt::Display for Timing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:.0} [{:.0}..{:.0}]", self.median, self.min, self.max)
    }
}

pub(crate) const SAMPLES: usize = 5;

pub(crate) fn timed(mut work: impl FnMut()) -> Timing {
    work();
    let mut samples: Vec<f64> = (0..SAMPLES)
        .map(|_| {
            let started = Instant::now();
            let mut iterations = 0_u32;
            while iterations == 0 || started.elapsed() < Duration::from_millis(250) {
                work();
                iterations += 1;
            }
            started.elapsed().as_nanos() as f64 / f64::from(iterations)
        })
        .collect();
    samples.sort_by(f64::total_cmp);
    Timing {
        median: samples[SAMPLES / 2],
        min: samples[0],
        max: samples[SAMPLES - 1],
    }
}

pub(crate) fn bytecode_bytes(program: &Program) -> usize {
    let code: usize = program.bodies.iter().map(|body| body.code.len()).sum();
    let paths: usize = program.paths.iter().map(Vec::len).sum();
    let captures: usize = program.captures.iter().map(Vec::len).sum();
    let writebacks: usize = program.writebacks.iter().map(Vec::len).sum();
    let cleanups: usize = program
        .cleanups
        .iter()
        .map(|plan| plan.entries.len() + plan.vacancies.len())
        .sum();
    code * size_of::<Op>()
        + paths * size_of::<crate::vm::code::Proj>()
        + captures * size_of::<crate::vm::code::CaptureSrc>()
        + writebacks * size_of::<crate::vm::code::Writeback>()
        + cleanups * size_of::<crate::vm::code::CleanupDrop>()
}

pub(crate) fn instructions(program: &Program) -> usize {
    program.bodies.iter().map(|body| body.code.len()).sum()
}

pub(crate) fn same_code(left: &Program, right: &Program) -> bool {
    left.bodies.len() == right.bodies.len()
        && left
            .bodies
            .iter()
            .zip(&right.bodies)
            .all(|(left, right)| left.code == right.code)
}

#[test]
#[ignore = "experiment timing, run by hand with WIZZY_E56_PROGRAM"]
fn time_program() {
    let path = PathBuf::from(std::env::var_os("WIZZY_E56_PROGRAM").expect("WIZZY_E56_PROGRAM"));
    let member = Member {
        label: path.display().to_string(),
        source: Source::File(path),
        args: Vec::new(),
        files: BTreeMap::new(),
    };
    let (modules, checked, program) = compiled(&member).expect("the program compiles");
    let first = evidence(&checked, &modules, &program, &member, None);
    let timing = timed(|| {
        run(&checked, &modules, &program, &member, None);
    });
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "TIME\t{}\tns {timing}\tstdout {:?}\tretains {}\treleases {}\tallocations {}\tpeak_bytes {}",
        member.label,
        first.run.stdout.trim_end(),
        first.counters.retains,
        first.counters.releases,
        first.counters.allocations,
        first.peak_bytes
    )
    .expect("stdout");
}

use std::collections::HashMap;
use std::rc::Rc;

use wizir::code::{BodyId, Reg, ScalarType};
use wizir::ids::{ClosureId, ItemId, ModuleId};

use super::tasks::{ScalarCapture, ScalarClosurePlan};
use super::{BodyFacts, CompiledParts, SlotTag};

const NO_SCALAR: u8 = 0;
const PRESENT: u8 = 1;
const HOT_LOOP_COMPLETE: u8 = 2;
const DIRECT: u8 = 4;
const COMPLETE: u8 = 8;
const CLOSURE_COMPLETE: u8 = 16;

/// The lowering's facts as an executable carries them in its entry table, little-endian.
pub fn encode(parts: &CompiledParts) -> Result<Vec<u8>, String> {
    let count = parts.bodies.len();
    if parts.hot_loop_complete.len() != count || parts.direct_bodies.len() != count {
        return Err(format!(
            "{count} bodies have per-body facts of another length"
        ));
    }
    let mut out = Writer(Vec::new());
    out.u64(parts.machine_stride as u64);
    out.u64(parts.stack_reserve as u64);
    out.len(count)?;
    for ((body, &hot_loop), &direct) in parts
        .bodies
        .iter()
        .zip(&parts.hot_loop_complete)
        .zip(&parts.direct_bodies)
    {
        let mut flags = 0;
        for (set, flag) in [(hot_loop, HOT_LOOP_COMPLETE), (direct, DIRECT)] {
            if set {
                flags |= flag;
            }
        }
        let Some(body) = body else {
            out.u8(flags);
            continue;
        };
        for (set, flag) in [
            (true, PRESENT),
            (body.complete, COMPLETE),
            (body.closure_complete, CLOSURE_COMPLETE),
        ] {
            if set {
                flags |= flag;
            }
        }
        out.u8(flags);
        out.scalar(body.result);
        out.len(body.captures.len())?;
        for &capture in &body.captures {
            out.scalar(Some(capture));
        }
        out.len(body.capture_preloads.len())?;
        for &(reg, capture) in &body.capture_preloads {
            out.u32(reg);
            out.len(capture)?;
        }
        if body.guard_regions.len() != body.entries.len() {
            return Err("a body's guard regions and entries cover different code".to_string());
        }
        out.len(body.entries.len())?;
        for chunk in body.entries.chunks(8) {
            out.u8(chunk
                .iter()
                .enumerate()
                .fold(0, |bits, (at, &entry)| bits | (u8::from(entry) << at)));
        }
        let guarded: Vec<_> = body
            .guard_regions
            .iter()
            .enumerate()
            .filter_map(|(pc, region)| region.map(|region| (pc, region)))
            .collect();
        out.len(guarded.len())?;
        for (pc, region) in guarded {
            out.len(pc)?;
            out.u32(region);
        }
    }
    let mut plans: Vec<_> = parts.closure_plans.iter().collect();
    plans.sort_unstable_by_key(|(key, _)| **key);
    out.len(plans.len())?;
    for (&(body, captures), plan) in plans {
        out.u32(body);
        out.u32(captures);
        out.u32(plan.body.0);
        out.u32(plan.module.0);
        match plan.site.owner() {
            ItemId::Main => out.u8(0),
            ItemId::Item(item) => {
                out.u8(1);
                out.u32(item);
            }
        }
        out.u32(plan.site.ordinal());
        out.u32(plan.instance);
        out.len(plan.captures.len())?;
        for capture in &plan.captures {
            out.u32(capture.reg);
            out.u8(u8::from(capture.moved));
        }
        out.scalar(plan.result_scalar);
    }
    Ok(out.0)
}

/// The facts `encode` wrote, refused unless every byte is read.
pub fn decode(bytes: &[u8]) -> Result<CompiledParts, String> {
    let mut input = Reader(bytes);
    let machine_stride = input.usize()?;
    let stack_reserve = input.usize()?;
    let count = input.count(1)?;
    let mut bodies = Vec::with_capacity(count);
    let mut hot_loop_complete = Vec::with_capacity(count);
    let mut direct_bodies = Vec::with_capacity(count);
    for _ in 0..count {
        let flags = input.u8()?;
        if flags & !(PRESENT | HOT_LOOP_COMPLETE | DIRECT | COMPLETE | CLOSURE_COMPLETE) != 0 {
            return Err(format!("unknown body flags {flags:#x}"));
        }
        hot_loop_complete.push(flags & HOT_LOOP_COMPLETE != 0);
        direct_bodies.push(flags & DIRECT != 0);
        if flags & PRESENT == 0 {
            if flags & (COMPLETE | CLOSURE_COMPLETE) != 0 {
                return Err("a body without native code is marked complete".to_string());
            }
            bodies.push(None);
            continue;
        }
        let result = input.scalar()?;
        let captures = (0..input.count(1)?)
            .map(|_| {
                input
                    .scalar()?
                    .ok_or_else(|| "a capture has no scalar type".to_string())
            })
            .collect::<Result<_, _>>()?;
        let capture_preloads = (0..input.count(8)?)
            .map(|_| Ok((input.u32()?, input.u32()? as usize)))
            .collect::<Result<_, String>>()?;
        let code = input.u32()? as usize;
        let mut entries = Vec::with_capacity(code.min(input.0.len().saturating_mul(8)));
        for chunk in 0..code.div_ceil(8) {
            let bits = input.u8()?;
            let used = (code - chunk * 8).min(8);
            if used < 8 && bits >> used != 0 {
                return Err("entry bits past the code".to_string());
            }
            entries.extend((0..used).map(|at| (bits >> at) & 1 != 0));
        }
        let mut guard_regions = vec![None; code];
        let mut last = None;
        for _ in 0..input.count(8)? {
            let pc = input.u32()? as usize;
            if pc >= code || last.is_some_and(|last| last >= pc) {
                return Err("guard regions are not ascending instructions of the body".to_string());
            }
            last = Some(pc);
            guard_regions[pc] = Some(input.u32()?);
        }
        bodies.push(Some(BodyFacts {
            result,
            complete: flags & COMPLETE != 0,
            closure_complete: flags & CLOSURE_COMPLETE != 0,
            captures,
            capture_preloads,
            entries,
            guard_regions,
        }));
    }
    let plan_count = input.count(30)?;
    let mut closure_plans = HashMap::with_capacity(plan_count);
    let mut last = None;
    for _ in 0..plan_count {
        let key = (input.u32()?, input.u32()?);
        if last.is_some_and(|last| last >= key) {
            return Err("closure plans are not in strictly ascending key order".to_string());
        }
        last = Some(key);
        let body = BodyId(input.u32()?);
        let module = ModuleId(input.u32()?);
        let owner = match input.u8()? {
            0 => ItemId::Main,
            1 => ItemId::Item(input.u32()?),
            other => return Err(format!("closure owner tag {other}")),
        };
        let site = ClosureId::new(owner, input.u32()?);
        let instance = input.u32()?;
        let captures = (0..input.count(5)?)
            .map(|_| {
                let reg: Reg = input.u32()?;
                let moved = match input.u8()? {
                    0 => false,
                    1 => true,
                    other => return Err(format!("capture move flag {other}")),
                };
                Ok(ScalarCapture { reg, moved })
            })
            .collect::<Result<_, String>>()?;
        let result_scalar = input.scalar()?;
        closure_plans.insert(
            key,
            Rc::new(ScalarClosurePlan {
                body,
                module,
                site,
                instance,
                captures,
                result_scalar,
            }),
        );
    }
    if !input.0.is_empty() {
        return Err(format!("{} bytes follow the facts", input.0.len()));
    }
    Ok(CompiledParts {
        bodies,
        hot_loop_complete,
        direct_bodies,
        closure_plans: Rc::new(closure_plans),
        machine_stride,
        stack_reserve,
    })
}

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn len(&mut self, value: usize) -> Result<(), String> {
        self.u32(u32::try_from(value).map_err(|_| format!("{value} exceeds a u32 count"))?);
        Ok(())
    }

    fn scalar(&mut self, scalar: Option<ScalarType>) {
        // Every slot tag of a scalar is below 64.
        self.u8(scalar.map_or(NO_SCALAR, |scalar| scalar.tag() as u8));
    }
}

struct Reader<'bytes>(&'bytes [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let (head, rest) = self
            .0
            .split_first_chunk::<N>()
            .ok_or_else(|| "the facts end early".to_string())?;
        self.0 = rest;
        Ok(*head)
    }

    fn u8(&mut self) -> Result<u8, String> {
        self.take::<1>().map(|[byte]| byte)
    }

    fn u32(&mut self) -> Result<u32, String> {
        self.take().map(u32::from_le_bytes)
    }

    fn usize(&mut self) -> Result<usize, String> {
        let value = u64::from_le_bytes(self.take()?);
        usize::try_from(value).map_err(|_| format!("{value} exceeds the address space"))
    }

    /// A count of items at least `size` bytes each, refused when the bytes left cannot hold them.
    fn count(&mut self, size: usize) -> Result<usize, String> {
        let count = self.u32()? as usize;
        if count.saturating_mul(size) > self.0.len() {
            return Err(format!(
                "{count} items cannot fit in {} bytes",
                self.0.len()
            ));
        }
        Ok(count)
    }

    fn scalar(&mut self) -> Result<Option<ScalarType>, String> {
        match self.u8()? {
            NO_SCALAR => Ok(None),
            tag => ScalarType::from_tag(i64::from(tag))
                .map(Some)
                .ok_or_else(|| format!("scalar tag {tag}")),
        }
    }
}

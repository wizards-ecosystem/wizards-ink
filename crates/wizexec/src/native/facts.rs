use std::collections::HashMap;
use std::rc::Rc;

use wizir::code::{BodyId, Reg, ScalarType};
use wizir::ids::{ClosureId, ItemId, ModuleId};

use super::tasks::{ScalarCapture, ScalarClosurePlan};
use super::{CompiledParts, SlotTag};

const NO_SCALAR: u8 = 0;
const DIRECT: u8 = 1;

/// The lowering's facts as an executable carries them in its entry table, little-endian.
pub fn encode(parts: &CompiledParts) -> Result<Vec<u8>, String> {
    let mut out = Writer(Vec::new());
    out.u64(parts.machine_stride as u64);
    out.u64(parts.stack_reserve as u64);
    out.len(parts.direct_bodies.len())?;
    for &direct in &parts.direct_bodies {
        out.u8(if direct { DIRECT } else { 0 });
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
    let direct_bodies = (0..input.count(1)?)
        .map(|_| match input.u8()? {
            0 => Ok(false),
            DIRECT => Ok(true),
            flags => Err(format!("unknown body flags {flags:#x}")),
        })
        .collect::<Result<_, String>>()?;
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

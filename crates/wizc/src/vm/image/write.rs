use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{Align, ClosureId, FmtKind, FormatSpec, ItemId};
use crate::check::MainAbi;
use crate::check::types::BuiltinId;
use crate::check::world::{Close, STD_MODULES};
use crate::execution::FailureSite;
#[cfg(not(target_family = "wasm"))]
use crate::foreign::binding::{Binding, Callback, Cross, Returns, Scalar};
#[cfg(not(target_family = "wasm"))]
use crate::foreign::declaration::{Declaration, Function, Wit};
use crate::numeric::{FloatKind, IntKind, NumKind, NumOp};
use crate::span::Span;
use crate::vm::code::{
    Body, Callee, CaptureSrc, CaptureStorage, CleanupPlan, FailureMetadata, FailureProbe,
    FailureProbePhase, FailureSiteKind, Mode, Number, Numeric, Op, Operand, OwnershipClass,
    ParamDecl, ParamMode, Place, PlanKind, Program, Proj, Root, ScalarType, Writeback,
};

use super::{Catalogue, FIRST_LEVEL, FORMAT_VERSION, ImageError, MAGIC, MAX_IMAGE_BYTES};

struct Writer {
    bytes: Vec<u8>,
    /// Catalogue builtin to its index in the image's own builtin table.
    builtins: BTreeMap<u32, u32>,
}

pub(super) fn image(program: &Program, catalogue: &Catalogue) -> Result<Vec<u8>, ImageError> {
    let mut writer = Writer {
        bytes: Vec::new(),
        builtins: BTreeMap::new(),
    };
    writer.bytes.extend_from_slice(&MAGIC);
    writer.u32(FORMAT_VERSION);
    writer.str(FIRST_LEVEL);
    writer.builtin_table(program, catalogue)?;
    writer.world(program, catalogue)?;
    writer.seq(&program.bodies, Writer::body);
    writer.fns(program)?;
    writer.seq(&program.tests, |writer, body| writer.u32(body.0));
    writer.seq(&program.consts, |writer, body| writer.u32(body.0));
    writer.option(program.main.as_ref(), |writer, main| {
        writer.u32(main.function.0);
        writer.u8(match main.abi {
            MainAbi::Ambient => 0,
            MainAbi::RootCaps => 1,
        });
    });
    writer.seq(&program.entry_effects, |writer, effect| writer.str(effect));
    writer.seq(&program.strings, |writer, text| writer.str(text));
    writer.seq(&program.numbers, |writer, number| writer.number(*number));
    writer.seq(&program.specs, |writer, spec| writer.spec(*spec));
    writer.seq(&program.paths, |writer, path| {
        writer.seq(path, |writer, proj| writer.proj(*proj));
    });
    writer.seq(&program.captures, |writer, captures| {
        writer.seq(captures, |writer, capture| writer.capture_src(*capture));
    });
    writer.seq(&program.writebacks, |writer, writebacks| {
        writer.seq(writebacks, Writer::writeback);
    });
    writer.seq(&program.cleanups, Writer::cleanup);
    writer.seq(&program.decompositions, |writer, decomposition| {
        writer.u32(decomposition.nominal.0);
        writer.seq(&decomposition.fields, |writer, class| {
            writer.ownership(*class);
        });
    });
    writer.seq(&program.dictionary_calls, |writer, call| {
        writer.u32(call.function.0);
        writer.seq(&call.params, |writer, param| writer.param(*param));
    });
    writer.seq(&program.bound_calls, |writer, call| {
        writer.seq(&call.params, |writer, param| writer.param(*param));
        writer.seq(&call.arms, |writer, arm| writer.u32(*arm));
    });
    writer.seq(&program.conformance_slots, |writer, slot| writer.u32(*slot));
    let mut closures: Vec<_> = program.closure_bodies.iter().collect();
    closures.sort_unstable_by_key(|(key, _)| **key);
    writer.seq(&closures, |writer, ((module, site), body)| {
        writer.u32(*module);
        writer.closure_id(*site);
        writer.u32(body.0);
    });
    writer.foreign(program);
    let locations: Vec<_> = program.locations.parts().collect();
    writer.seq(&locations, |writer, (path, source, shown)| {
        writer.str(path);
        writer.str(source);
        writer.option(shown.text_start().as_ref(), |writer, start| {
            writer.u32(*start);
        });
        writer.seq(shown.blocks(), |writer, (block, named)| {
            writer.span(*block);
            writer.option(named.as_ref(), |writer, named| writer.span(*named));
        });
    });
    if writer.bytes.len() > MAX_IMAGE_BYTES {
        return Err(ImageError::Unrepresentable(
            "the image is larger than the format allows",
        ));
    }
    Ok(writer.bytes)
}

/// Every builtin the program can reach: by reference, by call, or as a resource's `close`.
fn used_builtins(program: &Program) -> BTreeSet<u32> {
    let mut used = BTreeSet::new();
    for body in &program.bodies {
        for op in &body.code {
            if let Op::BuiltinRef(_, id) | Op::Call(_, Callee::Builtin(id), ..) = *op {
                used.insert(id.0);
            }
        }
    }
    for info in &program.world.structs {
        if let Some(Close::Builtin(id)) = info.close {
            used.insert(id.0);
        }
    }
    used
}

impl Writer {
    #[cfg(not(target_family = "wasm"))]
    fn foreign(&mut self, program: &Program) {
        self.seq(&program.components, |writer, site| {
            writer.u32(site.module.0);
            writer.u32(site.item);
            writer.declaration(&site.declaration);
        });
        self.seq(&program.bindings, |writer, site| {
            writer.u32(site.module.0);
            writer.u32(site.item);
            writer.binding(&site.binding);
        });
    }

    #[cfg(target_family = "wasm")]
    fn foreign(&mut self, _: &Program) {
        self.len(0);
        self.len(0);
    }

    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn i64(&mut self, value: i64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn bool(&mut self, value: bool) {
        self.u8(u8::from(value));
    }

    fn len(&mut self, len: usize) {
        self.u32(u32::try_from(len).expect("an in-memory table fits a u32 count"));
    }

    fn str(&mut self, text: &str) {
        self.len(text.len());
        self.bytes.extend_from_slice(text.as_bytes());
    }

    fn seq<T>(&mut self, items: &[T], mut each: impl FnMut(&mut Self, &T)) {
        self.len(items.len());
        for item in items {
            each(self, item);
        }
    }

    fn option<T>(&mut self, value: Option<&T>, each: impl FnOnce(&mut Self, &T)) {
        match value {
            None => self.u8(0),
            Some(value) => {
                self.u8(1);
                each(self, value);
            }
        }
    }

    fn span(&mut self, span: Span) {
        self.u32(span.start);
        self.u32(span.end);
    }

    fn builtin(&mut self, id: BuiltinId) {
        let index = self.builtins[&id.0];
        self.u32(index);
    }

    fn builtin_table(
        &mut self,
        program: &Program,
        catalogue: &Catalogue,
    ) -> Result<(), ImageError> {
        let mut table = Vec::new();
        for id in used_builtins(program) {
            let declared = program
                .builtins
                .get(id as usize)
                .ok_or(ImageError::Unrepresentable(
                    "a builtin outside the program's table",
                ))?;
            let provided = catalogue
                .builtins
                .get(id as usize)
                .filter(|provided| provided.declaration == *declared)
                .ok_or(ImageError::Unrepresentable(
                    "a builtin this toolchain's catalogue does not hold at its index",
                ))?;
            if catalogue.by_signature.get(&provided.signature) != Some(&id) {
                return Err(ImageError::Unrepresentable(
                    "two builtins of the catalogue share one signature",
                ));
            }
            table.push((provided.signature.as_str(), id));
        }
        table.sort_unstable();
        self.len(table.len());
        for (index, (signature, id)) in table.into_iter().enumerate() {
            self.str(signature);
            self.builtins.insert(id, index as u32);
        }
        Ok(())
    }

    fn world(&mut self, program: &Program, catalogue: &Catalogue) -> Result<(), ImageError> {
        let world = &program.world;
        if world.modules.len() != STD_MODULES + program.locations.len() {
            return Err(ImageError::Unrepresentable(
                "every module after the standard ones has a location",
            ));
        }
        if world.builtins.len() != catalogue.builtins.len() {
            return Err(ImageError::Unrepresentable(
                "the program's builtins are not this toolchain's catalogue",
            ));
        }
        let structs_lead = world.structs.len() >= catalogue.structs.len()
            && world
                .structs
                .iter()
                .zip(&catalogue.structs)
                .all(|(info, name)| info.name == *name);
        let enums_lead = world.enums.len() >= catalogue.enums.len()
            && world
                .enums
                .iter()
                .zip(&catalogue.enums)
                .all(|(info, (name, variants))| info.name == *name && info.variants == *variants);
        if !structs_lead || !enums_lead {
            return Err(ImageError::Unrepresentable(
                "the program's types do not begin with this toolchain's built-in types",
            ));
        }
        if program.enum_variant_arities.len() != world.enums.len()
            || program
                .enum_variant_arities
                .iter()
                .zip(&world.enums)
                .any(|(arities, info)| arities.len() != info.variants.len())
        {
            return Err(ImageError::Unrepresentable(
                "every enum variant has one arity",
            ));
        }
        self.seq(&world.modules, |writer, name| writer.str(name));
        self.seq(&world.structs, |writer, info| {
            writer.str(&info.name);
            writer.seq(&info.fields, |writer, field| writer.str(field));
            writer.option(info.close.as_ref(), |writer, close| match *close {
                Close::Fn(id) => {
                    writer.u8(0);
                    writer.u32(id.0);
                }
                Close::Builtin(id) => {
                    writer.u8(1);
                    writer.builtin(id);
                }
            });
        });
        let enums: Vec<_> = world
            .enums
            .iter()
            .zip(&program.enum_variant_arities)
            .collect();
        self.seq(&enums, |writer, (info, arities)| {
            writer.str(&info.name);
            let variants: Vec<_> = info.variants.iter().zip(arities.iter()).collect();
            writer.seq(&variants, |writer, (name, arity)| {
                writer.str(name);
                writer.u32(**arity);
            });
            writer.seq(&info.labels, |writer, labels| {
                writer.seq(labels, |writer, label| writer.str(label));
            });
        });
        for id in [world.range, world.caps, world.utf8_error] {
            self.u32(id.0);
        }
        for id in [
            world.option,
            world.result,
            world.parse_error,
            world.fs_error,
            world.desc,
            world.fault_kind,
        ] {
            self.u32(id.0);
        }
        Ok(())
    }

    fn fns(&mut self, program: &Program) -> Result<(), ImageError> {
        if program.fns.len() != program.world.fns.len() {
            return Err(ImageError::Unrepresentable("every function has one body"));
        }
        for (&body, info) in program.fns.iter().zip(&program.world.fns) {
            let body = program
                .bodies
                .get(body.0 as usize)
                .ok_or(ImageError::Unrepresentable(
                    "a function names an existing body",
                ))?;
            if body.name != info.name || body.module != info.module || body.span != info.span {
                return Err(ImageError::Unrepresentable(
                    "a function's body carries its name, module and span",
                ));
            }
        }
        let fns: Vec<_> = program.fns.iter().zip(&program.world.fns).collect();
        self.seq(&fns, |writer, (body, info)| {
            writer.u32(body.0);
            writer.item(info.site);
        });
        Ok(())
    }

    fn item(&mut self, item: ItemId) {
        match item {
            ItemId::Main => self.u8(0),
            ItemId::Item(index) => {
                self.u8(1);
                self.u32(index);
            }
        }
    }

    fn closure_id(&mut self, id: ClosureId) {
        self.item(id.owner());
        self.u32(id.ordinal());
    }

    fn body(&mut self, body: &Body) {
        self.option(body.failure_metadata.as_ref(), Self::failure_metadata);
        self.str(&body.name);
        self.u32(body.module.0);
        self.span(body.span);
        self.option(body.site.as_ref(), |writer, (module, site)| {
            writer.u32(module.0);
            writer.closure_id(*site);
        });
        self.seq(&body.params, |writer, param| writer.param(*param));
        self.seq(&body.captures, |writer, capture| {
            writer.u8(match capture.storage {
                CaptureStorage::Cell => 0,
                CaptureStorage::Snapshot => 1,
            });
            writer.ownership(capture.ownership);
        });
        self.u32(body.registers);
        self.u32(body.persistent);
        self.seq(&body.scalar, |writer, scalar| writer.bool(*scalar));
        self.seq(&body.scalar_types, |writer, ty| writer.scalar_option(*ty));
        self.seq(&body.scalar_results, |writer, ty| writer.scalar_option(*ty));
        self.seq(&body.block_fields, |writer, block| writer.bool(*block));
        self.scalar_option(body.result_scalar);
        self.seq(&body.result_ownership, |writer, class| {
            writer.ownership(*class);
        });
        self.seq(&body.unwind, |writer, plan| writer.u32(*plan));
        self.u32(body.reuse_capacity);
        self.seq(&body.cells, |writer, cell| writer.u32(*cell));
        self.seq(&body.code, |writer, op| writer.op(*op));
        self.seq(&body.spans, |writer, span| writer.span(*span));
        self.bool(body.retires_argument);
        self.seq(&body.shadows, |writer, shadow| writer.u32(*shadow));
        self.u32(body.shadow_start);
        self.u32(body.shadow_end);
        self.seq(&body.shadow_cleanups, |writer, plan| writer.u32(*plan));
        self.bool(body.holds_copies);
        self.bool(body.holds_channels);
    }

    fn failure_metadata(&mut self, metadata: &FailureMetadata) {
        self.seq(&metadata.sites, |writer, site| {
            writer.u8(match site.kind {
                FailureSiteKind::TryPropagation => 0,
                FailureSiteKind::Panic => 1,
                FailureSiteKind::Assertion => 2,
                FailureSiteKind::HostError => 3,
                FailureSiteKind::Cleanup => 4,
                FailureSiteKind::Cancellation => 5,
                FailureSiteKind::ResourceLimit => 6,
                FailureSiteKind::ChildTaskFailure => 7,
            });
            match site.origin {
                FailureSite::Source { module, span } => {
                    writer.u8(0);
                    writer.u32(module.0);
                    writer.span(span);
                }
                FailureSite::HostEntry => writer.u8(1),
            }
        });
        self.seq(&metadata.entry_probes, |writer, probe| writer.probe(*probe));
        self.seq(&metadata.instructions, |writer, probes| {
            writer.seq(probes, |writer, probe| writer.probe(*probe));
        });
    }

    fn probe(&mut self, probe: FailureProbe) {
        self.u32(probe.site.0);
        match probe.phase {
            FailureProbePhase::OutcomeBranch { failure_when_taken } => {
                self.u8(0);
                self.bool(failure_when_taken);
            }
            FailureProbePhase::Signal => self.u8(1),
            FailureProbePhase::Boundary => self.u8(2),
        }
    }

    fn param(&mut self, param: ParamDecl) {
        self.u8(match param.mode {
            ParamMode::ByValue => 0,
            ParamMode::Inout => 1,
            ParamMode::Read => 2,
        });
        self.ownership(param.ownership);
    }

    fn ownership(&mut self, class: OwnershipClass) {
        self.u8(match class {
            OwnershipClass::None => 0,
            OwnershipClass::Counted => 1,
            OwnershipClass::Linear => 2,
        });
    }

    fn int_kind(&mut self, kind: IntKind) {
        let index = IntKind::ALL
            .iter()
            .position(|known| *known == kind)
            .expect("every integer kind is listed");
        self.u8(index as u8);
    }

    fn float_kind(&mut self, kind: FloatKind) {
        self.u8(match kind {
            FloatKind::F32 => 0,
            FloatKind::F64 => 1,
        });
    }

    fn scalar_option(&mut self, ty: Option<ScalarType>) {
        match ty {
            None => self.u8(0),
            Some(ScalarType::Int) => self.u8(1),
            Some(ScalarType::Float) => self.u8(2),
            Some(ScalarType::Fixed(kind)) => {
                self.u8(3);
                self.int_kind(kind);
            }
            Some(ScalarType::Raw(kind)) => {
                self.u8(4);
                self.float_kind(kind);
            }
            Some(ScalarType::Bool) => self.u8(5),
            Some(ScalarType::Unit) => self.u8(6),
        }
    }

    fn num_kind(&mut self, kind: NumKind) {
        match kind {
            NumKind::Int(kind) => {
                self.u8(0);
                self.int_kind(kind);
            }
            NumKind::Raw(kind) => {
                self.u8(1);
                self.float_kind(kind);
            }
        }
    }

    fn numeric(&mut self, numeric: Numeric) {
        self.u8(match numeric.op {
            NumOp::Add => 0,
            NumOp::Sub => 1,
            NumOp::Mul => 2,
            NumOp::Div => 3,
            NumOp::Rem => 4,
            NumOp::BitAnd => 5,
            NumOp::BitOr => 6,
            NumOp::BitXor => 7,
            NumOp::Shl => 8,
            NumOp::Shr => 9,
            NumOp::Neg => 10,
            NumOp::BitNot => 11,
        });
        self.num_kind(numeric.kind);
    }

    fn number(&mut self, number: Number) {
        match number {
            Number::Fixed(value) => {
                self.u8(0);
                self.int_kind(value.kind());
                let bits = value.bits();
                self.u64(bits as u64);
                self.u64((bits >> 64) as u64);
            }
            Number::Raw(value) => {
                self.u8(1);
                self.float_kind(value.kind());
                self.u64(value.bits());
            }
        }
    }

    fn spec(&mut self, spec: FormatSpec) {
        self.option(spec.align.as_ref(), |writer, align| {
            writer.u8(match align {
                Align::Left => 0,
                Align::Right => 1,
                Align::Center => 2,
            });
        });
        self.bool(spec.plus);
        self.bool(spec.zero);
        self.option(spec.width.as_ref(), |writer, width| writer.u32(*width));
        self.bool(spec.comma);
        self.option(spec.precision.as_ref(), |writer, precision| {
            writer.u32(*precision);
        });
        self.option(spec.kind.as_ref(), |writer, kind| {
            writer.u8(match kind {
                FmtKind::HexLower => 0,
                FmtKind::HexUpper => 1,
                FmtKind::Binary => 2,
                FmtKind::Scientific => 3,
                FmtKind::Percent => 4,
            });
        });
    }

    fn root(&mut self, root: Root) {
        match root {
            Root::Local(reg) => {
                self.u8(0);
                self.u32(reg);
            }
            Root::Capture(index) => {
                self.u8(1);
                self.u32(index);
            }
        }
    }

    fn place(&mut self, place: Place) {
        self.root(place.root);
        self.u32(place.path);
    }

    fn operand(&mut self, operand: Operand) {
        self.place(operand.place);
        self.u8(match operand.mode {
            Mode::Copy => 0,
            Mode::Move => 1,
            Mode::Borrow => 2,
        });
    }

    fn proj(&mut self, proj: Proj) {
        let (tag, value) = match proj {
            Proj::Field(index) => (0, index),
            Proj::Index(reg) => (1, reg),
            Proj::Key(reg) => (2, reg),
            Proj::Slice(reg) => (3, reg),
        };
        self.u8(tag);
        self.u32(value);
    }

    fn capture_src(&mut self, capture: CaptureSrc) {
        match capture {
            CaptureSrc::Shared(root) => {
                self.u8(0);
                self.root(root);
            }
            CaptureSrc::Boxed(root) => {
                self.u8(1);
                self.root(root);
            }
            CaptureSrc::Snapshot(operand) => {
                self.u8(2);
                self.operand(operand);
            }
        }
    }

    fn writeback(&mut self, writeback: &Writeback) {
        self.u32(writeback.param);
        self.operand(writeback.source);
        self.ownership(writeback.ownership);
        self.span(writeback.span);
        self.u32(writeback.return_plan);
    }

    fn cleanup(&mut self, plan: &CleanupPlan) {
        self.seq(&plan.vacancies, |writer, place| writer.place(*place));
        self.seq(&plan.entries, |writer, drop| {
            writer.u32(drop.slot);
            writer.seq(&drop.moved, |writer, path| {
                writer.seq(path, |writer, index| writer.u32(*index));
            });
        });
        match plan.kind {
            PlanKind::Scope => self.u8(0),
            PlanKind::PendingCall { resume } => {
                self.u8(1);
                self.u32(resume);
            }
        }
        self.option(plan.retiring.as_ref(), |writer, reg| writer.u32(*reg));
    }

    fn callee(&mut self, callee: Callee) {
        match callee {
            Callee::Fn(id) => {
                self.u8(0);
                self.u32(id.0);
            }
            Callee::Dictionary(index) => {
                self.u8(1);
                self.u32(index);
            }
            Callee::Builtin(id) => {
                self.u8(2);
                self.builtin(id);
            }
            Callee::Struct(id) => {
                self.u8(3);
                self.u32(id.0);
            }
            Callee::Variant(id, variant) => {
                self.u8(4);
                self.u32(id.0);
                self.u32(variant);
            }
            Callee::Value(reg) => {
                self.u8(5);
                self.u32(reg);
            }
            Callee::Bound(dictionary, index) => {
                self.u8(6);
                self.u32(dictionary);
                self.u32(index);
            }
        }
    }

    fn regs(&mut self, regs: &[u32]) {
        for &reg in regs {
            self.u32(reg);
        }
    }

    #[expect(clippy::too_many_lines, reason = "one arm per instruction")]
    fn op(&mut self, op: Op) {
        match op {
            Op::Int(dst, value) => {
                self.u8(0);
                self.u32(dst);
                self.i64(value);
            }
            Op::Float(dst, value) => {
                self.u8(1);
                self.u32(dst);
                self.u64(value.to_bits());
            }
            Op::Number(dst, index) => {
                self.u8(2);
                self.regs(&[dst, index]);
            }
            Op::Bool(dst, value) => {
                self.u8(3);
                self.u32(dst);
                self.bool(value);
            }
            Op::Str(dst, index) => {
                self.u8(4);
                self.regs(&[dst, index]);
            }
            Op::Unit(dst) => {
                self.u8(5);
                self.u32(dst);
            }
            Op::Assign(dst, source) => {
                self.u8(6);
                self.u32(dst);
                self.operand(source);
            }
            Op::Release(reg) => {
                self.u8(7);
                self.u32(reg);
            }
            Op::FnRef(dst, id) => {
                self.u8(8);
                self.regs(&[dst, id.0]);
            }
            Op::BuiltinRef(dst, id) => {
                self.u8(9);
                self.u32(dst);
                self.builtin(id);
            }
            Op::StructCtorRef(dst, id) => {
                self.u8(10);
                self.regs(&[dst, id.0]);
            }
            Op::VariantRef(dst, id, variant) => {
                self.u8(11);
                self.regs(&[dst, id.0, variant]);
            }
            Op::ConstRef(dst, id) => {
                self.u8(12);
                self.regs(&[dst, id.0]);
            }
            Op::Load(dst, source) => {
                self.u8(13);
                self.u32(dst);
                self.operand(source);
            }
            Op::Store(target, source) => {
                self.u8(14);
                self.place(target);
                self.operand(source);
            }
            Op::AddInt(dst, left, right) => self.three(15, dst, left, right),
            Op::SubInt(dst, left, right) => self.three(16, dst, left, right),
            Op::MulInt(dst, left, right) => self.three(17, dst, left, right),
            Op::DivInt(dst, left, right) => self.three(18, dst, left, right),
            Op::RemInt(dst, left, right) => self.three(19, dst, left, right),
            Op::AddIntImm(dst, source, value) => self.immediate(20, dst, source, value),
            Op::SubIntImm(dst, source, value) => self.immediate(21, dst, source, value),
            Op::MulIntImm(dst, source, value) => self.immediate(22, dst, source, value),
            Op::DivIntImm(dst, source, value) => self.immediate(23, dst, source, value),
            Op::RemIntImm(dst, source, value) => self.immediate(24, dst, source, value),
            Op::NegInt(dst, source) => self.two(25, dst, source),
            Op::AddFloat(dst, left, right) => self.three(26, dst, left, right),
            Op::SubFloat(dst, left, right) => self.three(27, dst, left, right),
            Op::MulFloat(dst, left, right) => self.three(28, dst, left, right),
            Op::DivFloat(dst, left, right) => self.three(29, dst, left, right),
            Op::RemFloat(dst, left, right) => self.three(30, dst, left, right),
            Op::NegFloat(dst, source) => self.two(31, dst, source),
            Op::Numeric(dst, left, right, numeric) => {
                self.three(32, dst, left, right);
                self.numeric(numeric);
            }
            Op::NumericUnary(dst, source, numeric) => {
                self.two(33, dst, source);
                self.numeric(numeric);
            }
            Op::Not(dst, source) => self.two(34, dst, source),
            Op::Eq(dst, left, right) => self.three(35, dst, left, right),
            Op::Ne(dst, left, right) => self.three(36, dst, left, right),
            Op::Lt(dst, left, right) => self.three(37, dst, left, right),
            Op::Le(dst, left, right) => self.three(38, dst, left, right),
            Op::Gt(dst, left, right) => self.three(39, dst, left, right),
            Op::Ge(dst, left, right) => self.three(40, dst, left, right),
            Op::Jump(target) => {
                self.u8(41);
                self.u32(target);
            }
            Op::JumpIfFalse(reg, target) => self.two(42, reg, target),
            Op::JumpIfTrue(reg, target) => self.two(43, reg, target),
            Op::JumpIfIntGe(left, right, target) => self.three(44, left, right, target),
            Op::IncrementInt(reg, target) => self.two(45, reg, target),
            Op::Return(reg) => {
                self.u8(46);
                self.u32(reg);
            }
            Op::Cleanup(scratch, plan) => self.two(47, scratch, plan),
            Op::List(dst, start, count) => self.three(48, dst, start, count),
            Op::Tuple(dst, start, count) => self.three(49, dst, start, count),
            Op::Set(dst) => {
                self.u8(50);
                self.u32(dst);
            }
            Op::Deque(dst) => {
                self.u8(51);
                self.u32(dst);
            }
            Op::MapLit(dst, start, pairs, sorted) => {
                self.three(52, dst, start, pairs);
                self.bool(sorted);
            }
            Op::Closure(dst, body, captures) => self.three(53, dst, body.0, captures),
            Op::ReadPath(dst, source) => {
                self.u8(54);
                self.u32(dst);
                self.operand(source);
            }
            Op::WritePath(target, source) => {
                self.u8(55);
                self.place(target);
                self.operand(source);
            }
            Op::TupleWrite(root, path, tuple, source_path, class) => {
                self.u8(56);
                self.root(root);
                self.regs(&[path, tuple, source_path]);
                self.ownership(class);
            }
            Op::CheckPlace(root, path) => {
                self.u8(57);
                self.root(root);
                self.u32(path);
            }
            Op::Decompose(dst, source, declaration) => {
                self.u8(58);
                self.u32(dst);
                self.operand(source);
                self.u32(declaration);
            }
            Op::Call(dst, callee, start, count, writebacks) => {
                self.u8(59);
                self.u32(dst);
                self.callee(callee);
                self.regs(&[start, count, writebacks]);
            }
            Op::CallDefault(dst, body) => self.two(60, dst, body.0),
            Op::Concat(dst, start, count) => self.three(61, dst, start, count),
            Op::Format(dst, source, spec) => self.three(62, dst, source, spec),
            Op::IsVariant(dst, source, id, variant) => {
                self.u8(63);
                self.regs(&[dst, source, id.0, variant]);
            }
            Op::Some(dst, source) => {
                self.u8(64);
                self.u32(dst);
                self.operand(source);
            }
            Op::None(dst) => {
                self.u8(65);
                self.u32(dst);
            }
            Op::IterLen(dst, source) => self.two(66, dst, source),
            Op::IterAdvance(dst, source) => self.two(67, dst, source),
            Op::IterElem(dst, source, index) => {
                self.u8(68);
                self.u32(dst);
                self.operand(source);
                self.u32(index);
            }
            Op::Panic(reg) => {
                self.u8(69);
                self.u32(reg);
            }
            Op::Unreachable => self.u8(70),
            Op::Spawn(dst, source) => self.two(71, dst, source),
            Op::Supervise(dst, closure, policy) => {
                self.two(72, dst, closure);
                self.option(policy.as_ref(), |writer, reg| writer.u32(*reg));
            }
            Op::ScopeEnter => self.u8(73),
            Op::ScopeExit => self.u8(74),
            Op::BackEdge(target) => {
                self.u8(75);
                self.u32(target);
            }
        }
    }

    fn two(&mut self, code: u8, first: u32, second: u32) {
        self.u8(code);
        self.regs(&[first, second]);
    }

    fn three(&mut self, code: u8, first: u32, second: u32, third: u32) {
        self.u8(code);
        self.regs(&[first, second, third]);
    }

    fn immediate(&mut self, code: u8, dst: u32, source: u32, value: i64) {
        self.two(code, dst, source);
        self.i64(value);
    }

    #[cfg(not(target_family = "wasm"))]
    fn declaration(&mut self, declaration: &Declaration) {
        self.str(&declaration.name);
        self.str(&declaration.artifact);
        self.str(&declaration.world);
        self.seq(&declaration.imports, Self::function);
        self.seq(&declaration.functions, Self::function);
        self.seq(&declaration.resources, |writer, resource| {
            writer.len(resource.member);
            writer.str(&resource.name);
            writer.seq(&resource.methods, Self::function);
        });
    }

    #[cfg(not(target_family = "wasm"))]
    fn function(&mut self, function: &Function) {
        self.len(function.member);
        self.str(&function.name);
        self.seq(&function.params, Self::wit);
        self.wit(&function.result);
    }

    #[cfg(not(target_family = "wasm"))]
    fn wit(&mut self, wit: &Wit) {
        match wit {
            Wit::Bool => self.u8(0),
            Wit::Int(kind) => {
                self.u8(1);
                self.int_kind(*kind);
            }
            Wit::F32 => self.u8(2),
            Wit::F64 => self.u8(3),
            Wit::Float => self.u8(4),
            Wit::Text => self.u8(5),
            Wit::Bytes => self.u8(6),
            Wit::Unit => self.u8(7),
            Wit::List(item) => {
                self.u8(8);
                self.wit(item);
            }
            Wit::Option(item) => {
                self.u8(9);
                self.wit(item);
            }
            Wit::Result(ok, error) => {
                self.u8(10);
                self.wit(ok);
                self.wit(error);
            }
            Wit::Tuple(items) => {
                self.u8(11);
                self.seq(items, Self::wit);
            }
            Wit::Own(name) => {
                self.u8(12);
                self.str(name);
            }
            Wit::Borrow(name) => {
                self.u8(13);
                self.str(name);
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn binding(&mut self, binding: &Binding) {
        self.str(&binding.name);
        self.str(&binding.library);
        let class = crate::foreign::evidence::EvidenceClass::ALL
            .iter()
            .position(|known| *known == binding.class)
            .expect("every evidence class is listed");
        self.u8(class as u8);
        self.u8(match binding.affinity {
            crate::foreign::binding::Affinity::Any => 0,
            crate::foreign::binding::Affinity::Loader => 1,
        });
        self.option(binding.twin.as_ref(), |writer, twin| writer.str(twin));
        self.seq(&binding.resources, |writer, resource| {
            writer.str(&resource.name);
            writer.str(&resource.cleanup);
            writer.bool(resource.transfer);
        });
        self.seq(&binding.functions, |writer, function| {
            writer.str(&function.name);
            writer.str(&function.symbol);
            writer.seq(&function.params, Self::cross);
            match &function.returns {
                Returns::Value(scalar) => {
                    writer.u8(0);
                    writer.option(scalar.as_ref(), |writer, scalar| writer.scalar(*scalar));
                }
                Returns::Status => writer.u8(1),
                Returns::SizeOrError => writer.u8(2),
                Returns::Handle => writer.u8(3),
                Returns::NullableHandle => writer.u8(4),
            }
        });
    }

    #[cfg(not(target_family = "wasm"))]
    fn scalar(&mut self, scalar: Scalar) {
        match scalar {
            Scalar::Bool => self.u8(0),
            Scalar::Int(kind) => {
                self.u8(1);
                self.int_kind(kind);
            }
            Scalar::Float => self.u8(2),
            Scalar::F32 => self.u8(3),
            Scalar::F64 => self.u8(4),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn cross(&mut self, cross: &Cross) {
        match cross {
            Cross::Scalar(scalar) => {
                self.u8(0);
                self.scalar(*scalar);
            }
            Cross::View { writable } => {
                self.u8(1);
                self.bool(*writable);
            }
            Cross::Text => self.u8(2),
            Cross::Handle => self.u8(3),
            Cross::Callback(Callback {
                params,
                result,
                abort,
            }) => {
                self.u8(4);
                self.seq(params, |writer, scalar| writer.scalar(*scalar));
                self.option(result.as_ref(), |writer, scalar| writer.scalar(*scalar));
                self.i64(*abort);
            }
        }
    }
}

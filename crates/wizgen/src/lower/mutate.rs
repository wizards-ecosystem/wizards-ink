use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi::{self, LayoutId};
use wizir::builtin::Builtin as B;
use wizir::bytes::Operation;
use wizir::code::{Reg, Type, Writeback};

use super::body::Emit;
use super::layouts::Form;
use super::places::Target;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn builtin(
        &mut self,
        dst: Reg,
        id: wizir::ids::BuiltinId,
        start: Reg,
        count: u32,
        writes: u32,
    ) -> Result<(), String> {
        self.checkpoint();
        let declaration = self.compiler.program.world.builtins[id.0 as usize];
        let kind = declaration.row.kind;
        let writes = &self.compiler.program.writebacks[writes as usize];
        match (kind, writes.as_slice()) {
            (B::OptIsSome | B::ResIsOk, []) => self.variant(dst, start, 0)?,
            (B::OptIsNone | B::ResIsErr, []) => self.variant(dst, start, 1)?,
            (B::OptUnwrap | B::ResUnwrap | B::ResUnwrapOr, []) => {
                self.unwrap_variant(dst, start, kind == B::ResUnwrapOr)?;
            }
            (B::FaultPropagate, []) => return self.fault(dst, kind, start),
            (
                B::FaultKind
                | B::FaultMessage
                | B::FaultSummary
                | B::FaultReport
                | B::FaultSite
                | B::FaultRestarts
                | B::FaultSuppressed,
                [],
            ) => {
                self.fault(dst, kind, start)?;
            }
            (B::ChanNew | B::ChanSend | B::ChanReceive | B::ChanClose, []) => {
                self.channel(dst, kind, start)?;
            }
            (B::TaskJoin | B::TaskCancel, []) => {
                return self.task_handle(dst, start, matches!(kind, B::TaskJoin));
            }
            (
                B::Sqrt
                | B::AbsInt
                | B::AbsFloat
                | B::MinInt
                | B::MinFloat
                | B::MaxInt
                | B::MaxFloat
                | B::Convert { .. }
                | B::Integer(..)
                | B::ToBits
                | B::FromBits
                | B::TotalKey
                | B::CountOnes
                | B::CheckedAddFloat
                | B::CheckedSubFloat
                | B::CheckedMulFloat
                | B::CheckedDivFloat
                | B::CheckedRemFloat
                | B::CheckedSqrt,
                [],
            ) => {
                self.math(dst, kind, start, count)?;
            }
            (
                B::MapNew
                | B::MapLen
                | B::MapContainsKey
                | B::MapFirst
                | B::MapKeys
                | B::MapValues
                | B::SetNew
                | B::SetLen
                | B::SetContains
                | B::SetUnion
                | B::SetIntersect
                | B::SetDifference
                | B::DequeNew
                | B::HeapNew
                | B::DequeLen
                | B::HeapLen,
                [],
            ) => self.store_builtin(dst, kind, start)?,
            (B::MapRemove | B::SetAdd | B::SetRemove, [receiver]) if receiver.param == 0 => {
                self.update_table(dst, kind, start, receiver)?;
            }
            (
                B::HeapPush
                | B::HeapPop
                | B::DequePushFront
                | B::DequePushBack
                | B::DequePopFront
                | B::DequePopBack,
                [receiver],
            ) if receiver.param == 0 => self.queue_builtin(dst, kind, start, Some(receiver))?,
            (B::HeapPeek | B::DequeFront | B::DequeBack, []) => {
                self.queue_builtin(dst, kind, start, None)?;
            }
            (B::ListNew | B::BytesNew, []) => self.list(dst, start, 0)?,
            (B::StrEncodeUtf8 | B::ListToBytes | B::BytesDecodeUtf8, []) if count == 1 => {
                self.convert_bytes(dst, kind, start)?;
            }
            (B::BytesNumber(Operation::Read, number, endian), []) => {
                self.read_number(dst, start, number, endian)?;
            }
            (
                B::BytesNumber(Operation::Write | Operation::Push, ..)
                | B::ListSort
                | B::ListSwap
                | B::ListPush
                | B::BytesPush
                | B::ListPop,
                [receiver],
            ) if receiver.param == 0 => {
                self.update_sequence(dst, kind, start, receiver)?;
            }
            (B::ListConcat | B::BytesConcat, []) if count == 2 => {
                let left = self.borrowed(start)?;
                let right = self.borrowed(start + 1)?;
                let call = self
                    .b
                    .ins()
                    .call(self.runtime.concat, &[self.ctx, left, right]);
                let buffer = self.b.inst_results(call)[0];
                self.allocated(buffer);
                self.full_buffer(dst, buffer)?;
            }
            (B::ListLen | B::BytesLen, []) => self.iter_len(dst, start)?,
            (
                B::ListContains | B::ListIndexOf | B::ListMin | B::ListMax | B::ListInsertionPoint,
                [],
            ) => self.search(dst, kind, start)?,
            (B::ListSorted, []) => {
                let layout = self.read_layout(start)?;
                if matches!(self.typing.before(self.pc, start), Some(Type::Lent(_))) {
                    let values = self.read(start)?;
                    self.retain(values[0]);
                    self.own(start, values[0]);
                }
                let values = self.reorder(kind, start, Target::register(start, layout))?;
                self.take(start);
                self.write(dst, &values)?;
            }
            (B::ListGet | B::BytesGet, []) => {
                let sequence = self.sequence(start)?;
                let layout = self.read_layout(start)?;
                let index = self.single(start + 1)?;
                self.lookup(dst, sequence, layout, index, None)?;
            }
            (B::Exit, []) => return self.host_call(dst, declaration, start, count, writes),
            (
                B::Print
                | B::IoEprint
                | B::IoWrite
                | B::IoWriteBytes
                | B::IoFlush
                | B::IoReadLine
                | B::IoReadBytes
                | B::IoReadUntil
                | B::IoIsTerminal
                | B::EnvArgs
                | B::EnvExecutable
                | B::EnvVar
                | B::TimeNowMs
                | B::TimeMonotonicMs
                | B::TimeSleepMs
                | B::RandomInt
                | B::RandomFloat
                | B::FsReadText
                | B::FsWriteText
                | B::FsReadBytes
                | B::FsWriteBytes
                | B::FsExists
                | B::FsListDir
                | B::FsCanonical
                | B::FsCanonicalEntry
                | B::NativeTwin
                | B::NativeCall
                | B::ComponentInstantiate
                | B::ComponentCall
                | B::ComponentClose
                | B::Cap(_),
                _,
            ) => {
                self.host_call(dst, declaration, start, count, writes)?;
            }
            (_, []) => self.text_builtin(dst, kind, start, count)?,
            _ => return Err(format!("unsupported native mutation {kind:?}")),
        }
        for i in 0..count {
            if start + i != dst && !writes.iter().any(|write| write.param == i) {
                self.release(start + i);
            }
        }
        Ok(())
    }

    fn update_sequence(
        &mut self,
        dst: Reg,
        kind: B,
        start: Reg,
        receiver: &Writeback,
    ) -> Result<(), String> {
        let place = self.project(receiver.source.place, true)?;
        let target = if place.window.is_some() {
            let values = self.load_target(place)?;
            let temporary = Target::register(super::body::TEMPORARY, place.layout);
            self.retain(values[0]);
            self.store_target(temporary, &values)?;
            temporary
        } else {
            place
        };

        match kind {
            B::BytesNumber(op @ (Operation::Write | Operation::Push), number, endian) => {
                self.write_number(start, target, number, endian, op == Operation::Push)?;
            }
            B::ListSort | B::ListSwap => {
                self.reorder(kind, start, target)?;
            }
            B::ListPush | B::BytesPush => {
                let values = self.load_target(target)?;
                let sequence = self.reserve(target, &values, 1)?;
                self.push(target, sequence, start + 1)?;
            }
            B::ListPop => {
                let sequence: [Value; 3] = self
                    .load_target(target)?
                    .try_into()
                    .map_err(|_| "pop requires a sequence")?;
                let index = self.b.ins().iadd_imm_s(sequence[2], -1);
                self.lookup(dst, sequence, target.layout, index, Some(target))?;
            }
            _ => return Err(format!("unsupported native mutation {kind:?}")),
        }
        if kind != B::ListPop {
            self.write(dst, &[])?;
        }
        if let Some(window) = place.window {
            let segment = self.load_target(target)?;
            let failed = self.plan(receiver.return_plan);
            self.splice(place.backing(), window, &segment, failed)?;
            self.release(super::body::TEMPORARY);
        }
        Ok(())
    }

    pub(super) fn reserve(
        &mut self,
        target: Target,
        sequence: &[Value],
        additional: u32,
    ) -> Result<[Value; 3], String> {
        let &[buffer, start, len] = sequence else {
            return Err("reserve needs a sequence".to_owned());
        };
        let mut load = |offset| {
            self.b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), buffer, offset)
        };
        let count = load(abi::HEADER_COUNT);
        let used = load(abi::BUFFER_LEN);
        let capacity = load(abi::BUFFER_CAPACITY);
        let unique = self.b.ins().icmp_imm_s(IntCC::Equal, count, 1);
        let full = self.b.ins().icmp(IntCC::Equal, used, len);
        let exclusive = self.b.ins().band(unique, full);
        let spare = self.b.ins().isub(capacity, len);
        let fits = self.b.ins().icmp_imm_s(
            IntCC::UnsignedGreaterThanOrEqual,
            spare,
            i64::from(additional),
        );
        let ready = self.b.ins().band(exclusive, fits);
        let slow = self.b.create_block();
        let done = self.b.create_block();
        self.b.append_block_param(done, types::I64);
        self.b.ins().brif(ready, done, &[buffer.into()], slow, &[]);
        self.b.switch_to_block(slow);
        self.b.set_cold_block(slow);
        let window = self.sequence_slot([buffer, start, len]);
        let id = self.b.ins().iconst(types::I32, i64::from(target.layout.0));
        let extra = self.b.ins().iconst(types::I64, i64::from(additional));
        let call = self
            .b
            .ins()
            .call(self.runtime.reserve, &[self.ctx, window, id, extra]);
        let status = self.b.inst_results(call)[0];
        let failed = self.b.create_block();
        let reserved = self.b.create_block();
        self.b.ins().brif(status, failed, &[], reserved, &[]);
        self.b.switch_to_block(failed);
        let site = self.site();
        self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
        self.propagate();
        self.b.switch_to_block(reserved);
        let fresh = self.b.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            window,
            abi::SEQUENCE_BUFFER,
        );
        self.b.ins().jump(done, &[fresh.into()]);
        self.b.switch_to_block(done);
        let fresh = self.b.block_params(done)[0];
        let zero = self.b.ins().iconst(types::I64, 0);
        let sequence = [fresh, zero, len];
        self.store_target(target, &sequence)?;
        Ok(sequence)
    }

    pub(super) fn element_layout(&mut self, layout: LayoutId) -> Result<LayoutId, String> {
        let Form::Sequence { element } = self.compiler.layouts.layout(layout).form else {
            return Err("expected a native sequence".to_owned());
        };
        self.compiler.layout(element)
    }

    pub(super) fn resize(
        &mut self,
        target: Target,
        [buffer, start, _]: [Value; 3],
        len: Value,
    ) -> Result<(), String> {
        self.b
            .ins()
            .store(MemFlagsData::trusted(), len, buffer, abi::BUFFER_LEN);
        self.store_target(target, &[buffer, start, len])
    }

    fn push(&mut self, target: Target, sequence: [Value; 3], reg: Reg) -> Result<(), String> {
        let element = self.element_layout(target.layout)?;
        let address = self.unchecked_element(&sequence, element, sequence[2])?;
        let values = self.read(reg)?;
        if self.counted_layout(element) {
            if matches!(self.typing.before(self.pc, reg), Some(Type::Lent(_))) {
                self.retain(values[0]);
            } else {
                self.take(reg);
            }
        }
        self.store_element(address, element, &values)?;
        let len = self.b.ins().iadd_imm_s(sequence[2], 1);
        self.resize(target, sequence, len)
    }

    pub(super) fn lookup(
        &mut self,
        dst: Reg,
        sequence: [Value; 3],
        layout: LayoutId,
        index: Value,
        pop: Option<Target>,
    ) -> Result<(), String> {
        let element = self.element_layout(layout)?;
        let inside = self
            .b
            .ins()
            .icmp(IntCC::UnsignedLessThan, index, sequence[2]);
        self.option_if(dst, inside, |emit, option| {
            let sequence = if let Some(target) = pop {
                emit.reserve(target, &sequence, 0)?
            } else {
                sequence
            };
            let (some, payload) = emit.some_storage(option)?;
            let address = emit.unchecked_element(&sequence, element, index)?;
            let values = emit.load_element(address, element);
            if let Some(target) = pop {
                emit.resize(target, sequence, index)?;
            } else if emit.counted_layout(element) {
                emit.retain(values[0]);
            }
            emit.store_element(payload, element, &values)?;
            Ok(some)
        })
    }

    pub(super) fn option_if(
        &mut self,
        dst: Reg,
        inside: Value,
        fill: impl FnOnce(&mut Self, LayoutId) -> Result<Value, String>,
    ) -> Result<(), String> {
        let option = self.result_layout()?;
        let found = self.b.create_block();
        let missing = self.b.create_block();
        let done = self.b.create_block();
        self.b.append_block_param(done, types::I64);
        self.b.ins().brif(inside, found, &[], missing, &[]);
        self.b.switch_to_block(missing);
        let none = self.static_value(option, super::Static::Variant(1))?;
        self.b.ins().jump(done, &[none.into()]);
        self.b.switch_to_block(found);
        let some = fill(self, option)?;
        self.b.ins().jump(done, &[some.into()]);
        self.b.switch_to_block(done);
        let result = self.b.block_params(done)[0];
        self.write(dst, &[result])
    }

    pub(super) fn some_storage(&mut self, option: LayoutId) -> Result<(Value, Value), String> {
        let layout = self.compiler.layouts.layout(option);
        let variant = layout.variant(0)?;
        let [field] = variant.fields.as_slice() else {
            return Err("native Some needs one field".to_owned());
        };
        let (size, offset) = (variant.size, field.offset);
        let id = self.b.ins().iconst(types::I32, i64::from(option.0));
        let size = self.b.ins().iconst(types::I64, i64::from(size));
        let call = self.b.ins().call(self.runtime.alloc, &[self.ctx, id, size]);
        let some = self.b.inst_results(call)[0];
        self.allocated(some);
        let payload = self.b.ins().iadd_imm_s(some, i64::from(offset));
        Ok((some, payload))
    }
}

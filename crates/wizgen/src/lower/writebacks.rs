use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, Value};
use wizexec::compiled::abi::{self, LayoutId};
use wizir::code::{Body, Mode, ParamMode, Reg};

use super::body::Emit;
use super::places::Target;
use super::signatures::parts;

#[derive(Clone, Copy)]
pub(super) struct Update {
    pub(super) param: Reg,
    pub(super) target: Target,
    mode: Mode,
    plan: Option<u32>,
    returned: LayoutId,
    offset: usize,
}

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn updates(&mut self, writes: u32) -> Result<Vec<Update>, String> {
        let mut updates = Vec::new();
        for &write in &self.compiler.program.writebacks[writes as usize] {
            let target = self.project(write.source.place, true)?;
            updates.push(Update {
                param: write.param,
                target,
                mode: write.source.mode,
                plan: Some(write.return_plan),
                returned: target.layout,
                offset: 0,
            });
        }
        Ok(updates)
    }

    pub(super) fn direct_updates(
        &mut self,
        callee: &Body,
        start: Reg,
        writes: u32,
    ) -> Result<Vec<Update>, String> {
        if self.guest.is_some() {
            return self.updates(writes);
        }
        let mut updates = Vec::new();
        for (i, param) in callee.params.iter().enumerate() {
            if param.mode == ParamMode::Inout {
                let reg = start + i as Reg;
                let layout = self.read_layout(reg)?;
                updates.push(Update {
                    param: i as Reg,
                    target: Target::register(reg, layout),
                    mode: Mode::Move,
                    plan: None,
                    returned: layout,
                    offset: 0,
                });
            }
        }
        Ok(updates)
    }

    pub(super) fn pass_update(
        &mut self,
        update: &mut Update,
        converted: Option<Vec<Value>>,
        layout: LayoutId,
        offset: &mut usize,
    ) -> Result<Vec<Value>, String> {
        let target = update.target;
        let values = self.load_target(target)?;
        update.returned = layout;
        update.offset = *offset;
        *offset += parts(self.compiler.layouts.layout(layout)).len();
        if self.counted_layout(target.layout) {
            if update.mode == Mode::Copy {
                if converted.is_none() {
                    self.retain(values[0]);
                }
            } else {
                self.move_out(target, values[0]);
                if converted.is_some() {
                    self.release_pointer(values[0]);
                }
            }
        }
        Ok(converted.unwrap_or(values))
    }

    pub(super) fn deliver(
        &mut self,
        dst: Reg,
        updates: &[Update],
        returned: &[Value],
        source: LayoutId,
        target: LayoutId,
    ) -> Result<(), String> {
        let width = parts(self.compiler.layouts.layout(source)).len();
        let result = &returned[1..][..width];
        let converted = if self.compatible(source, target) {
            None
        } else {
            Some(self.adapt(source, result, target, |emit| {
                emit.failed_delivery(updates, returned, source);
            })?)
        };
        let discard = converted
            .as_ref()
            .and_then(|v| self.counted_layout(target).then(|| v[0]));
        for (i, update) in updates.iter().enumerate() {
            let target = update.target;
            let width = parts(self.compiler.layouts.layout(update.returned)).len();
            let original = &returned[update.offset..][..width];
            let failed = |emit: &mut Self| {
                if let Some(owner) = discard {
                    emit.release_pointer(owner);
                }
                emit.failed_delivery(&updates[i..], returned, source);
            };
            // A register lent as a closure takes back any function value of its signature.
            let output = if self.compatible(update.returned, target.layout)
                || self.compatible(target.layout, update.returned)
            {
                None
            } else {
                Some(self.adapt(update.returned, original, target.layout, failed)?)
            };
            let values = output.as_deref().unwrap_or(original);
            if let Some(window) = target.window {
                let refused = self.b.create_block();
                self.splice(target.backing(), window, values, refused)?;
                self.release_pointer(values[0]);
                let done = self.b.create_block();
                self.b.ins().jump(done, &[]);
                self.b.switch_to_block(refused);
                self.b.set_cold_block(refused);
                if output.is_some() {
                    self.release_pointer(values[0]);
                }
                failed(self);
                self.b.switch_to_block(done);
            } else {
                if update.mode == Mode::Copy && self.counted_layout(target.layout) {
                    let previous = self.load_target(target)?;
                    self.release_pointer(previous[0]);
                }
                self.store_target(target, values)?;
            }
            if output.is_some() && self.counted_layout(update.returned) {
                self.release_pointer(original[0]);
            }
        }
        if converted.is_some() && self.counted_layout(source) {
            self.release_pointer(result[0]);
        }
        self.write(dst, converted.as_deref().unwrap_or(result))
    }

    pub(super) fn abandon_delivered(&mut self, owners: &[Value]) {
        let depth = self.context_word(abi::CONTEXT_DEPTH);
        let occupied = self.b.ins().iadd_imm_s(depth, 1);
        self.b.ins().store(
            MemFlagsData::trusted(),
            occupied,
            self.ctx,
            abi::CONTEXT_DEPTH,
        );
        for &owner in owners {
            self.abandon_returned(owner);
        }
        self.b
            .ins()
            .store(MemFlagsData::trusted(), depth, self.ctx, abi::CONTEXT_DEPTH);
    }

    fn failed_delivery(&mut self, pending: &[Update], returned: &[Value], result: LayoutId) {
        let mut owners: Vec<Value> = pending
            .iter()
            .rev()
            .filter(|update| self.counted_layout(update.returned))
            .map(|update| returned[update.offset])
            .collect();
        if self.counted_layout(result) {
            owners.push(returned[1]);
        }
        self.abandon_delivered(&owners);
        if let Some(plan) = pending.first().and_then(|update| update.plan) {
            let block = self.plan(plan);
            self.b.ins().jump(block, &[]);
        } else {
            self.suspended_failure();
        }
    }
}

use cranelift::codegen::ir::{FuncRef, Function};
use cranelift::jit::JITBuilder;
use cranelift::module::{FuncId, Linkage, Module};
use cranelift::prelude::{
    AbiParam,
    types::{F64, I8, I32, I64},
};
use wizexec::compiled::{
    bridge::{wizzy_host_call, wizzy_outcome, wizzy_root},
    bytes::{wizzy_byte_error, wizzy_decode_utf8, wizzy_encode_utf8, wizzy_list_to_bytes},
    callbacks::{wizzy_bridge_arguments, wizzy_bridge_result},
    channel::{
        wizzy_channel_close, wizzy_channel_open, wizzy_channel_receive,
        wizzy_channel_send_with_transfer,
    },
    characters::{wizzy_character, wizzy_class, wizzy_code_point, wizzy_parse, wizzy_replace},
    columns::{wizzy_column, wizzy_set_combine},
    fault::{
        wizzy_fault_kind, wizzy_fault_propagate, wizzy_fault_restarts, wizzy_fault_suppressed,
        wizzy_fault_text, wizzy_supervise,
    },
    math::wizzy_math,
    numeric::wizzy_numeric,
    ordered::{wizzy_compare, wizzy_search, wizzy_sort, wizzy_swap},
    queues::{wizzy_queue_peek, wizzy_queue_pop, wizzy_queue_push},
    start::{
        wizzy_adapt, wizzy_alloc, wizzy_checkpoint, wizzy_cleanup, wizzy_collect, wizzy_concat,
        wizzy_depth_exceeded, wizzy_float_rem, wizzy_free, wizzy_index_error,
        wizzy_memory_exceeded, wizzy_panic, wizzy_remember, wizzy_replay, wizzy_reserve,
        wizzy_retire, wizzy_retire_index, wizzy_separate, wizzy_slice_len, wizzy_splice,
        wizzy_stack_exhausted, wizzy_suppress, wizzy_trace, wizzy_trap, wizzy_unwrap_failed,
    },
    stores::{
        wizzy_retire_key, wizzy_store_advance, wizzy_store_at, wizzy_store_erase, wizzy_store_new,
        wizzy_store_probe, wizzy_store_reserve,
    },
    tasks::{wizzy_cancel, wizzy_join, wizzy_scope, wizzy_spawn},
    text::{
        wizzy_render, wizzy_text_compare, wizzy_text_join, wizzy_text_length, wizzy_text_match,
        wizzy_text_parts, wizzy_text_repeat, wizzy_text_slice, wizzy_text_transform,
    },
};

macro_rules! runtime {
    ($($field:ident: $name:ident ($($arg:ident),*) $(-> $result:ident)?;)+) => {
        pub(super) struct Runtime<T> {
            $(pub(super) $field: T,)+
        }

        pub(crate) fn register(jit: &mut JITBuilder) {
            $(jit.symbol(wizexec::compiled_symbol!($name), $name as *const u8);)+
        }

        impl Runtime<FuncId> {
            pub(super) fn declare(module: &mut impl Module) -> Result<Self, String> {
                Ok(Self {
                    $($field: {
                        let mut signature = module.make_signature();
                        $(signature.params.push(AbiParam::new($arg));)*
                        $(signature.returns.push(AbiParam::new($result));)?
                        module.declare_function(wizexec::compiled_symbol!($name), Linkage::Import, &signature)
                            .map_err(|error| error.to_string())?
                    },)+
                })
            }

            pub(super) fn imports(&self, module: &mut impl Module, function: &mut Function) -> Runtime<FuncRef> {
                Runtime {
                    $($field: module.declare_func_in_func(self.$field, function),)+
                }
            }
        }
    };
}

runtime! {
    unwrap_failed: wizzy_unwrap_failed(I64, I64, I32) -> I32;
    trap: wizzy_trap(I64, I32, I32) -> I32;
    stack_exhausted: wizzy_stack_exhausted(I64, I32) -> I32;
    memory: wizzy_memory_exceeded(I64, I64, I32) -> I32;
    depth: wizzy_depth_exceeded(I64, I32) -> I32;
    checkpoint: wizzy_checkpoint(I64, I32, I32) -> I32;
    trace: wizzy_trace(I64, I32);
    root: wizzy_root(I64, I32) -> I64;
    outcome: wizzy_outcome(I64, I64) -> I32;
    host: wizzy_host_call(I64, I32, I64, I64, I32) -> I32;
    byte_error: wizzy_byte_error(I64, I64, I64, I32, I32) -> I32;
    encode_utf8: wizzy_encode_utf8(I64, I32, I64) -> I64;
    list_to_bytes: wizzy_list_to_bytes(I64, I32, I64) -> I64;
    decode_utf8: wizzy_decode_utf8(I64, I32, I32, I32, I64) -> I64;
    math: wizzy_math(I64, I32, I64, I64, I64, I64, I64, I32) -> I32;
    class: wizzy_class(I64, I32) -> I8;
    code_point: wizzy_code_point(I64, I64, I32) -> I64;
    character: wizzy_character(I64, I32, I32, I64) -> I64;
    parse: wizzy_parse(I64, I32, I32, I64, I32) -> I64;
    replace: wizzy_replace(I64, I32, I64, I64, I64) -> I64;
    numeric: wizzy_numeric(I64, I32, I64, I64, I64, I64, I64, I32) -> I32;
    remember: wizzy_remember(I64, I64);
    replay: wizzy_replay(I64, I64);
    rem_float: wizzy_float_rem(F64, F64) -> F64;
    channel_open: wizzy_channel_open(I64, I32, I64) -> I64;
    channel_send: wizzy_channel_send_with_transfer(I64, I64, I64, I64) -> I32;
    channel_receive: wizzy_channel_receive(I64, I64, I32, I64) -> I32;
    channel_close: wizzy_channel_close(I64, I64) -> I32;
    supervise: wizzy_supervise(I64, I64, I64, I32, I32, I64, I32) -> I64;
    fault_kind: wizzy_fault_kind(I64) -> I32;
    fault_restarts: wizzy_fault_restarts(I64) -> I64;
    fault_text: wizzy_fault_text(I64, I64, I32, I32) -> I64;
    fault_suppressed: wizzy_fault_suppressed(I64, I64, I32) -> I64;
    fault_propagate: wizzy_fault_propagate(I64, I64) -> I32;
    spawn: wizzy_spawn(I64, I64, I64, I32, I32) -> I64;
    collect: wizzy_collect(I64) -> I32;
    scope: wizzy_scope(I64, I32, I32) -> I32;
    join: wizzy_join(I64, I64, I32) -> I32;
    cancel: wizzy_cancel(I64, I64) -> I32;
    bridge_arguments: wizzy_bridge_arguments(I64, I64, I32, I64, I64) -> I32;
    bridge_result: wizzy_bridge_result(I64, I64, I32, I64) -> I32;
    adapt: wizzy_adapt(I64, I32, I64, I32, I64) -> I32;
    alloc: wizzy_alloc(I64, I32, I64) -> I64;
    index_error: wizzy_index_error(I64, I64, I64, I32) -> I32;
    splice: wizzy_splice(I64, I64, I64, I64, I64, I32) -> I32;
    concat: wizzy_concat(I64, I64, I64) -> I64;
    text_parts: wizzy_text_parts(I64, I32, I32, I64, I64, I32, I32) -> I64;
    text_join: wizzy_text_join(I64, I32, I64, I64, I32) -> I64;
    store_new: wizzy_store_new(I64, I32, I64) -> I64;
    store_reserve: wizzy_store_reserve(I64, I64) -> I64;
    store_probe: wizzy_store_probe(I64, I64, I64, I32, I32) -> I64;
    store_at: wizzy_store_at(I64, I64, I64, I32) -> I64;
    store_advance: wizzy_store_advance(I64, I64) -> I64;
    retire_key: wizzy_retire_key(I64, I64, I64, I32) -> I32;
    store_erase: wizzy_store_erase(I64, I64, I64);
    column: wizzy_column(I64, I32, I64, I32) -> I64;
    set_combine: wizzy_set_combine(I64, I64, I64, I32) -> I64;
    queue_push: wizzy_queue_push(I64, I64, I8, I64, I32) -> I32;
    queue_pop: wizzy_queue_pop(I64, I64, I8, I64, I64, I32) -> I32;
    queue_peek: wizzy_queue_peek(I64, I64, I8) -> I64;
    reserve: wizzy_reserve(I64, I64, I32, I64) -> I32;
    separate: wizzy_separate(I64, I64) -> I64;
    free: wizzy_free(I64, I64);
    retire_index: wizzy_retire_index(I64, I64, I64, I32) -> I32;
    retire: wizzy_retire(I64, I64) -> I32;
    cleanup: wizzy_cleanup(I64, I64) -> I32;
    suppress: wizzy_suppress(I64);
    slice_len: wizzy_slice_len(I64, I64, I64, I8, I64, I32) -> I64;
    text_transform: wizzy_text_transform(I64, I32, I64, I32, I32) -> I64;
    text_length: wizzy_text_length(I64, I32) -> I64;
    text_match: wizzy_text_match(I64, I64, I32) -> I8;
    text_slice: wizzy_text_slice(I64, I32, I64, I64, I64, I8, I8, I32) -> I64;
    text_repeat: wizzy_text_repeat(I64, I32, I64, I64, I32) -> I64;
    order: wizzy_compare(I64, I32, I64, I64, I32) -> I32;
    search: wizzy_search(I64, I64, I32, I64, I32) -> I64;
    sort: wizzy_sort(I64, I64, I32) -> I32;
    swap: wizzy_swap(I64, I64, I64, I64, I32) -> I32;
    compare: wizzy_text_compare(I64, I64) -> I32;
    render: wizzy_render(I64, I32, I64, I32, I32, I32, I32) -> I64;
    panic: wizzy_panic(I64, I64, I32) -> I32;
}

use std::slice;

use crate::interp::builtins::Output;
use crate::runtime::observations::SourceSite;
use wizir::span::Span;

use super::abi::{self, Context, SiteId, Status};
use super::start;

#[repr(u32)]
#[derive(Clone, Copy, Debug)]
pub enum Operation {
    Print,
    Error,
    Write,
    Flush,
}

#[repr(C)]
#[derive(Debug)]
pub struct Arguments {
    pub module: u32,
    pub start: u32,
    pub end: u32,
    pub data: *const u8,
    pub len: usize,
}

/// # Safety
/// The active task supplies its call site and lends a valid argument block. Its
/// bytes are initialized and readable throughout the call, and text is UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_host_call(
    context: *mut Context,
    operation: Operation,
    arguments: *const Arguments,
    _result: *mut u8,
    site: SiteId,
) -> Status {
    // SAFETY: The argument block is owned by the calling frame.
    let args = unsafe { &*arguments };
    let source = SourceSite {
        module: args.module,
        span: Span::new(args.start, args.end),
        body: None,
        pc: None,
    };
    // SAFETY: The emitter passes a readable window even for an empty write.
    let bytes = unsafe { slice::from_raw_parts(args.data, args.len) };
    let text = || {
        // SAFETY: Only text operations call this closure.
        unsafe { std::str::from_utf8_unchecked(bytes) }
    };
    let output = match operation {
        Operation::Print => Output::Line(text()),
        Operation::Error => Output::Error(text()),
        Operation::Write => Output::Bytes(bytes),
        Operation::Flush => Output::Flush,
    };
    // SAFETY: The synchronous output borrows this task's driver. No native storage escapes.
    unsafe { start::output(context, site, source, output) }
}

const _: abi::HostCall = wizzy_host_call;

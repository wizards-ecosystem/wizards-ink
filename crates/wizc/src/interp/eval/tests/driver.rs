use std::collections::VecDeque;
use std::io;

use crate::execution::{ConfigurationError, ExecutionProfile};
use crate::runtime::{EffectEvent, ProductionDriver, RuntimeDriver};

pub(super) struct FinishSpy<'inner> {
    inner: ProductionDriver<'inner>,
    expected: ExecutionProfile,
    pub(super) begins: usize,
    pub(super) finishes: usize,
}

impl<'inner> FinishSpy<'inner> {
    pub(super) fn new(inner: ProductionDriver<'inner>, expected: ExecutionProfile) -> Self {
        Self {
            inner,
            expected,
            begins: 0,
            finishes: 0,
        }
    }
}

impl RuntimeDriver for FinishSpy<'_> {
    fn begin_execution(&mut self, profile: ExecutionProfile) -> Result<(), ConfigurationError> {
        self.begins += 1;
        if profile != self.expected {
            return Err(ConfigurationError::DriverCallDepth {
                configured: self.expected.max_call_depth(),
                requested: profile.max_call_depth(),
            });
        }
        self.inner.begin_execution(profile)
    }

    fn stdout(&mut self, text: &str) -> io::Result<()> {
        self.inner.stdout(text)
    }

    fn stderr(&mut self, text: &str) -> io::Result<()> {
        self.inner.stderr(text)
    }

    fn read_line(&mut self) -> io::Result<Option<String>> {
        self.inner.read_line()
    }

    fn args(&mut self) -> &[String] {
        self.inner.args()
    }

    fn env_var(&mut self, name: &str) -> Option<String> {
        self.inner.env_var(name)
    }

    fn fs_read_text(&mut self, path: &crate::runtime::files::HostPath) -> io::Result<String> {
        self.inner.fs_read_text(path)
    }

    fn fs_write_text(
        &mut self,
        path: &crate::runtime::files::HostPath,
        text: &str,
    ) -> io::Result<()> {
        self.inner.fs_write_text(path, text)
    }

    fn fs_read_bytes(&mut self, path: &crate::runtime::files::HostPath) -> io::Result<Vec<u8>> {
        self.inner.fs_read_bytes(path)
    }

    fn fs_write_bytes(
        &mut self,
        path: &crate::runtime::files::HostPath,
        bytes: &[u8],
    ) -> io::Result<()> {
        self.inner.fs_write_bytes(path, bytes)
    }

    fn fs_exists(&mut self, path: &crate::runtime::files::HostPath) -> bool {
        self.inner.fs_exists(path)
    }

    fn fs_list_dir(&mut self, path: &crate::runtime::files::HostPath) -> io::Result<Vec<String>> {
        self.inner.fs_list_dir(path)
    }

    fn now_ms(&mut self) -> i64 {
        self.inner.now_ms()
    }
    fn monotonic_ms(&mut self) -> i64 {
        self.inner.monotonic_ms()
    }

    fn submit(&mut self, op: crate::runtime::host::HostOp) -> crate::runtime::host::OpId {
        self.inner.submit(op)
    }

    fn complete(&mut self, block: bool) -> Vec<crate::runtime::host::Completion> {
        self.inner.complete(block)
    }

    fn abandon(&mut self, op: crate::runtime::host::OpId) {
        self.inner.abandon(op);
    }

    fn process(
        &mut self,
        request: crate::runtime::host::ProcRequest,
    ) -> crate::runtime::host::ProcOutcome {
        self.inner.process(request)
    }

    fn entropy(&mut self) -> u64 {
        self.inner.entropy()
    }
    fn secret_bytes(&mut self, count: usize) -> std::io::Result<Vec<u8>> {
        self.inner.secret_bytes(count)
    }
    fn loads_native(&self) -> bool {
        self.inner.loads_native()
    }
    fn native(
        &mut self,
        call: &str,
        digest: &str,
    ) -> std::io::Result<crate::runtime::NativeAnswer> {
        self.inner.native(call, digest)
    }
    fn capability(&mut self, event: crate::authority::audit::CapabilityEvent) {
        self.inner.capability(event);
    }
    fn through(&mut self, capability: &'static str) {
        self.inner.through(capability);
    }
    fn network(&mut self, request: crate::runtime::NetRequest) -> crate::runtime::NetOutcome {
        self.inner.network(request)
    }

    fn request_exit(&mut self, code: u8) {
        self.inner.request_exit(code);
    }

    fn choose_task(&mut self, runnable: &[usize], event: u64) -> usize {
        self.inner.choose_task(runnable, event)
    }

    fn choose_queued_task(&mut self, runnable: &VecDeque<usize>, event: u64) -> usize {
        self.inner.choose_queued_task(runnable, event)
    }

    fn effect_trace(&self) -> &[EffectEvent] {
        self.inner.effect_trace()
    }

    fn requested_exits(&self) -> &[u8] {
        self.inner.requested_exits()
    }

    fn finish(&mut self) {
        self.finishes += 1;
        self.inner.finish();
    }
}

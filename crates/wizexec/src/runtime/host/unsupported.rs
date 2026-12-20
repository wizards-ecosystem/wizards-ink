#![expect(
    clippy::unused_self,
    reason = "this host has no processes, so no method reads state"
)]

use std::io;
use std::time::Duration;

use super::{Completion, HostOp, Identity, Liveness, OpId, Reply, SpawnSpec, Spawned};
use crate::runtime::files::Handle;
use crate::runtime::network::{NetOutcome, NetRequest};

#[derive(Default)]
pub(super) struct Os;

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "this host has no processes, pipes or sockets",
    )
}

impl Os {
    pub(super) fn spawn(
        &mut self,
        _: &SpawnSpec,
        _: Option<&std::path::Path>,
    ) -> io::Result<Spawned> {
        Err(unsupported())
    }

    pub(super) fn close(&mut self, _: Handle) {}

    pub(super) fn start(&mut self, _: OpId, _: &HostOp) -> io::Result<Option<Reply>> {
        Err(unsupported())
    }

    pub(super) fn network(&mut self, _: &NetRequest) -> NetOutcome {
        Err(unsupported())
    }

    pub(super) fn abandon(&mut self, _: OpId) {}

    pub(super) fn restore_stdin(&mut self, _: &[(u64, usize)], _: Vec<u8>) {}

    pub(super) fn pending(&self) -> usize {
        0
    }

    pub(super) fn open_handles(&self) -> usize {
        0
    }

    pub(super) fn poll(&mut self, timeout: Option<Duration>) -> Vec<Completion> {
        if let Some(wait) = timeout {
            std::thread::sleep(wait);
        }
        Vec::new()
    }

    pub(super) fn identity(&mut self, _: Handle) -> io::Result<Identity> {
        Err(unsupported())
    }

    pub(super) fn liveness(_: &Identity) -> Liveness {
        Liveness::Unavailable
    }

    pub(super) fn terminate(_: &Identity) -> io::Result<()> {
        Err(unsupported())
    }

    pub(super) fn finish(&mut self) {}
}

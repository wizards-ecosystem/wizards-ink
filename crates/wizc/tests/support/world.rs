use std::io;

use wizexec::runtime::{RuntimeDriver, SimulationDriver};

/// The oracle's host: a simulated world built from the same inputs the VM's run was given, answering the
/// requests of `[P-DRIVER]` that the oracle issues. Its host occurrences are the requests in order.
pub(super) struct World(pub(super) SimulationDriver);

fn failed(error: &io::Error) -> wizcore::HostError {
    let kind = match error.kind() {
        io::ErrorKind::NotFound => wizcore::HostErrorKind::NotFound,
        io::ErrorKind::PermissionDenied => wizcore::HostErrorKind::PermissionDenied,
        io::ErrorKind::Unsupported => wizcore::HostErrorKind::Unsupported,
        _ => wizcore::HostErrorKind::Other,
    };
    wizcore::HostError {
        kind,
        message: error.to_string(),
    }
}

impl wizcore::Driver for World {
    fn stdout(&mut self, octets: &[u8]) -> Result<(), wizcore::HostError> {
        self.0.stdout(octets).map_err(|error| failed(&error))
    }

    fn stderr(&mut self, text: &str) -> Result<(), wizcore::HostError> {
        self.0.stderr(text).map_err(|error| failed(&error))
    }

    fn flush(&mut self) -> Result<(), wizcore::HostError> {
        self.0.flush().map_err(|error| failed(&error))
    }

    fn args(&mut self) -> Vec<String> {
        self.0.args().to_vec()
    }

    fn executable(&mut self) -> Option<String> {
        self.0.executable()
    }

    fn fs_read(&mut self, path: &str) -> Result<String, wizcore::HostError> {
        self.0
            .fs_read_text(&path.into())
            .map_err(|error| failed(&error))
    }

    fn fs_write(&mut self, path: &str, text: &str) -> Result<(), wizcore::HostError> {
        self.0
            .fs_write_text(&path.into(), text)
            .map_err(|error| failed(&error))
    }

    fn fs_read_bytes(&mut self, path: &str) -> Result<Vec<u8>, wizcore::HostError> {
        self.0
            .fs_read_bytes(&path.into())
            .map_err(|error| failed(&error))
    }

    fn fs_write_bytes(&mut self, path: &str, octets: &[u8]) -> Result<(), wizcore::HostError> {
        self.0
            .fs_write_bytes(&path.into(), octets)
            .map_err(|error| failed(&error))
    }

    fn fs_exists(&mut self, path: &str) -> bool {
        self.0.fs_exists(&path.into())
    }

    fn stdin_line(&mut self) -> Result<Option<Vec<u8>>, wizcore::HostError> {
        self.0.read_line().map_err(|error| failed(&error))
    }

    fn stdin_read(
        &mut self,
        count: usize,
        until: Option<u8>,
    ) -> Result<Option<Vec<u8>>, wizcore::HostError> {
        self.0
            .read_bytes(count, until)
            .map_err(|error| failed(&error))
    }

    fn env_var(&mut self, name: &str) -> Option<String> {
        self.0.env_var(name)
    }

    fn env_names(&mut self, admits: &dyn Fn(&str) -> bool) -> Vec<String> {
        self.0.env_names(admits)
    }

    fn monotonic(&mut self) -> i64 {
        self.0.monotonic_ms()
    }

    fn now(&mut self) -> i64 {
        self.0.now_ms()
    }

    fn entropy(&mut self) -> u64 {
        self.0.entropy()
    }

    fn secret_bytes(&mut self, count: usize) -> Result<Vec<u8>, wizcore::HostError> {
        self.0.secret_bytes(count).map_err(|error| failed(&error))
    }

    fn exit(&mut self, code: u8) {
        self.0.request_exit(code);
    }

    fn fs_list(&mut self, path: &str) -> Result<Vec<String>, wizcore::HostError> {
        self.0
            .fs_list_dir(&path.into())
            .map_err(|error| failed(&error))
    }
}

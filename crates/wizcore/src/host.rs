use std::io;

pub trait Host {
    fn submit(&mut self, operation: HostOp) -> u64;
    fn complete(&mut self, block: bool) -> Vec<(u64, io::Result<Reply>)>;
    fn abandon(&mut self, operation: u64);
    /// Whether an outstanding operation may still complete; only simulation knows that none can.
    fn can_complete(&self) -> bool;
    /// Puts the octets a standard-input completion read from the stream positions of `runs` and no task took back
    /// into standard input, each run ahead of every octet read after it.
    fn restore_stdin(&mut self, runs: &[(u64, usize)], octets: Vec<u8>);
    fn process(&mut self, request: ProcRequest) -> io::Result<ProcReply>;
    fn network(&mut self, request: NetRequest) -> io::Result<()>;
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum HostOp {
    Sleep {
        ms: u64,
    },
    StdinLine,
    StdinRead {
        count: u64,
        until: Option<u8>,
    },
    Read {
        pipe: u64,
        max: u64,
    },
    Write {
        pipe: u64,
        bytes: Vec<u8>,
    },
    Wait {
        child: u64,
    },
    Connect {
        host: String,
        port: u16,
        private: bool,
    },
    Listen {
        host: String,
        port: u16,
    },
    Accept {
        listener: u64,
    },
    Recv {
        socket: u64,
        max: u64,
    },
    Send {
        socket: u64,
        bytes: Vec<u8>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExitStatus {
    Exited(i64),
    Signaled(i64),
}

#[derive(Debug)]
pub enum Reply {
    Done,
    Bytes(Vec<u8>),
    /// Standard input's octets, `None` once it has ended, with the stream position and length of each stretch of the
    /// stream they came from, in order.
    Stdin {
        octets: Option<Vec<u8>>,
        runs: Vec<(u64, usize)>,
    },
    Count(u64),
    Exit(ExitStatus),
    Socket {
        handle: u64,
        peer: String,
    },
    Listening {
        handle: u64,
        port: u16,
    },
    AddressDenied {
        host: String,
        address: std::net::IpAddr,
        reason: &'static str,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stdio {
    Inherit,
    Piped,
    Null,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SpawnSpec {
    pub exe: String,
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub stdin: Stdio,
    pub stdout: Stdio,
    pub stderr: Stdio,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Identity {
    pub pid: i64,
    pub start: i64,
    pub token: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Liveness {
    Live,
    Gone,
    Mismatched,
    Unavailable,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ProcRequest {
    Spawn(SpawnSpec),
    Close { handle: u64 },
    Identity { child: u64 },
    Liveness { id: Identity },
    Terminate { id: Identity },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Spawned {
    pub child: u64,
    pub stdin: Option<u64>,
    pub stdout: Option<u64>,
    pub stderr: Option<u64>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ProcReply {
    Spawned(Spawned),
    Identity(Identity),
    Liveness(Liveness),
    Done,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum NetRequest {
    Shutdown { socket: u64 },
    Close { handle: u64 },
}

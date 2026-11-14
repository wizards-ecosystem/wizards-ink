use super::builtins::BuiltinBehavior;
use crate::check::types::{EnumId, StructId};

pub const DIR: StructId = StructId(4);
pub const FILE: StructId = StructId(5);
pub const METADATA: StructId = StructId(6);
pub const VARS: StructId = StructId(7);
pub const CLOCK: StructId = StructId(8);
pub const SOURCE: StructId = StructId(9);
pub const CONSOLE: StructId = StructId(10);
pub const DENIAL: StructId = StructId(11);
pub const DELEGATED: StructId = StructId(12);
pub const REVOKER: StructId = StructId(13);
pub const RUNNER: StructId = StructId(14);
pub const COMMAND: StructId = StructId(15);
pub const CHILD: StructId = StructId(16);
pub const PIPE: StructId = StructId(17);
pub const IDENTITY: StructId = StructId(18);
pub const SECRETS_SOURCE: StructId = StructId(19);
pub const SECRET: StructId = StructId(20);
pub const HOST: StructId = StructId(21);
pub const LISTENER: StructId = StructId(22);
pub const SOCKET: StructId = StructId(23);
pub const BIND: StructId = StructId(24);
pub const ENFORCER: EnumId = EnumId(6);
pub const STDIO: EnumId = EnumId(7);
pub const STATUS: EnumId = EnumId(8);
pub const LIVENESS: EnumId = EnumId(9);
pub const PROCESS_ERROR: EnumId = EnumId(10);
pub const NET_ERROR: EnumId = EnumId(11);

/// One capability operation: an attenuator, a primitive over a capability value, or the delegation and revocation of one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CapOp {
    OpenDir { write: bool },
    ReadText,
    WriteText,
    ReadBytes,
    WriteBytes,
    Exists,
    ListDir,
    Stat,
    MkdirAll,
    RemoveFile,
    RemoveDirAll,
    RenameReplace,
    OpenRead,
    OpenWrite,
    OpenAppend,
    CreateNew,
    CreatePrivate,
    FileRead,
    FileWrite,
    FileSync,
    TryLock,
    FileRelease,
    EnvVars,
    EnvOnly,
    EnvGet,
    EnvNames,
    TimeClock,
    TimeNow,
    TimeMonotonic,
    TimeSleep,
    RandomSource,
    RandomInt,
    RandomFloat,
    IoConsole,
    IoPrint,
    IoEprint,
    IoReadLine,
    SecretsSource,
    SecretToken { source: bool },
    SecretBytes { source: bool },
    SecretInt { source: bool },
    SecretWrap,
    SecretWrapBytes,
    SecretEqual,
    SecretExpose,
    SecretExposeBytes,
    Delegate,
    Receive,
    Revocable,
    Revoke,
    TestRoot,
    ProcRunner,
    ProcSpawn,
    ProcTakeStdin,
    ProcTakeStdout,
    ProcTakeStderr,
    ProcRead,
    ProcWrite,
    ProcWait,
    ProcIdentity,
    ProcLiveness,
    ProcTerminate,
    PipeRelease,
    ChildRelease,
    NetHost,
    NetName,
    NetConnect,
    NetListen,
    NetAccept,
    NetRead,
    NetWrite,
    NetShutdown,
    NetLocalPort,
    ListenerRelease,
    SocketRelease,
}

impl CapOp {
    pub(super) fn effects(self) -> &'static [&'static str] {
        match self {
            Self::OpenDir { write: false }
            | Self::ReadText
            | Self::ReadBytes
            | Self::Exists
            | Self::ListDir
            | Self::Stat
            | Self::OpenRead
            | Self::FileRead => &["fs.read"],
            Self::OpenDir { write: true } => &["fs.read", "fs.write"],
            Self::WriteText
            | Self::WriteBytes
            | Self::MkdirAll
            | Self::RemoveFile
            | Self::RemoveDirAll
            | Self::RenameReplace
            | Self::OpenWrite
            | Self::OpenAppend
            | Self::CreateNew
            | Self::CreatePrivate
            | Self::FileWrite
            | Self::FileSync
            | Self::TryLock => &["fs.write"],
            Self::EnvGet | Self::EnvNames => &["env"],
            Self::TimeNow | Self::TimeMonotonic | Self::TimeSleep => &["time"],
            Self::RandomInt | Self::RandomFloat => &["random"],
            Self::IoPrint | Self::IoEprint | Self::IoReadLine => &["io"],
            Self::ProcSpawn
            | Self::ProcRead
            | Self::ProcWrite
            | Self::ProcWait
            | Self::ProcLiveness
            | Self::ProcTerminate => &["process"],
            Self::SecretToken { .. } | Self::SecretBytes { .. } | Self::SecretInt { .. } => {
                &["secrets"]
            }
            Self::NetConnect => &["net.connect"],
            Self::NetListen | Self::NetAccept => &["net.listen"],
            Self::FileRelease
            | Self::EnvVars
            | Self::EnvOnly
            | Self::TimeClock
            | Self::RandomSource
            | Self::IoConsole
            | Self::SecretsSource
            | Self::SecretWrap
            | Self::SecretWrapBytes
            | Self::SecretEqual
            | Self::SecretExpose
            | Self::SecretExposeBytes
            | Self::Delegate
            | Self::Receive
            | Self::Revocable
            | Self::Revoke
            | Self::TestRoot
            | Self::ProcRunner
            | Self::ProcTakeStdin
            | Self::ProcTakeStdout
            | Self::ProcTakeStderr
            | Self::ProcIdentity
            | Self::PipeRelease
            | Self::ChildRelease
            | Self::NetHost
            | Self::NetName
            | Self::NetRead
            | Self::NetWrite
            | Self::NetShutdown
            | Self::NetLocalPort
            | Self::ListenerRelease
            | Self::SocketRelease => &[],
        }
    }

    pub(super) fn behavior(self) -> BuiltinBehavior {
        match self {
            Self::Delegate
            | Self::Receive
            | Self::TestRoot
            | Self::EnvVars
            | Self::EnvOnly
            | Self::TimeClock
            | Self::RandomSource
            | Self::IoConsole
            | Self::SecretsSource
            | Self::SecretWrap
            | Self::SecretWrapBytes
            | Self::SecretEqual
            | Self::SecretExpose
            | Self::SecretExposeBytes
            | Self::ProcRunner
            | Self::NetName
            | Self::ProcIdentity => BuiltinBehavior::default(),
            Self::FileRelease
            | Self::PipeRelease
            | Self::ChildRelease
            | Self::ListenerRelease
            | Self::SocketRelease
            | Self::ProcTakeStdin
            | Self::ProcTakeStdout
            | Self::ProcTakeStderr
            | Self::Revocable
            | Self::Revoke
            | Self::TimeNow
            | Self::TimeMonotonic
            | Self::IoPrint
            | Self::IoEprint => BuiltinBehavior {
                state: true,
                ..BuiltinBehavior::default()
            },
            Self::TimeSleep
            | Self::IoReadLine
            | Self::ProcRead
            | Self::ProcWrite
            | Self::ProcWait
            | Self::NetConnect
            | Self::NetListen
            | Self::NetAccept
            | Self::NetRead
            | Self::NetWrite => BuiltinBehavior {
                state: true,
                suspend: true,
                ..BuiltinBehavior::default()
            },
            Self::RandomInt
            | Self::RandomFloat
            | Self::SecretToken { .. }
            | Self::SecretBytes { .. }
            | Self::SecretInt { .. } => BuiltinBehavior {
                state: true,
                nondeterministic: true,
                ..BuiltinBehavior::default()
            },
            _ => BuiltinBehavior {
                state: true,
                nonportable: true,
                ..BuiltinBehavior::default()
            },
        }
    }

    pub(super) fn first_read(self) -> bool {
        matches!(
            self,
            Self::FileRelease
                | Self::Revoke
                | Self::PipeRelease
                | Self::ChildRelease
                | Self::ListenerRelease
                | Self::SocketRelease
                | Self::ProcIdentity
                | Self::NetLocalPort
        )
    }

    pub(super) fn first_inout(self) -> bool {
        matches!(
            self,
            Self::FileRead
                | Self::FileWrite
                | Self::FileSync
                | Self::TryLock
                | Self::ProcTakeStdin
                | Self::ProcTakeStdout
                | Self::ProcTakeStderr
                | Self::ProcRead
                | Self::ProcWrite
                | Self::NetAccept
                | Self::NetRead
                | Self::NetWrite
                | Self::NetShutdown
        )
    }

    /// Whether the call parks the task on a host operation and runs again when it completes.
    pub fn parks(self) -> bool {
        matches!(
            self,
            Self::TimeSleep
                | Self::ProcRead
                | Self::ProcWrite
                | Self::ProcWait
                | Self::NetConnect
                | Self::NetListen
                | Self::NetAccept
                | Self::NetRead
                | Self::NetWrite
        )
    }
}

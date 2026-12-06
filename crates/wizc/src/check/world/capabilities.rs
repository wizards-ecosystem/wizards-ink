use super::TypeDef;
use super::bootstrap::{
    CAPS, DESC, FAULT, FAULT_KIND, OPTION, PARSE_ERROR, RANGE, RESULT, UTF8_ERROR,
};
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
pub const ENFORCER: EnumId = EnumId(6);
pub const STDIO: EnumId = EnumId(7);
pub const STATUS: EnumId = EnumId(8);
pub const LIVENESS: EnumId = EnumId(9);
pub const PROCESS_ERROR: EnumId = EnumId(10);
pub const NET_ERROR: EnumId = EnumId(11);

/// A type that is authority to hold: the name it is written with and the effect namespace it grants, empty for the root, which grants what its launch did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Capability {
    pub id: StructId,
    pub name: &'static str,
    pub effect: &'static str,
}

/// Every type that is authority to hold and may be delegated: each crosses into a task only inside `Delegated`.
pub const CAPABILITIES: [Capability; 9] = [
    Capability {
        id: CAPS,
        name: "Caps",
        effect: "",
    },
    Capability {
        id: DIR,
        name: "fs.Dir",
        effect: "fs",
    },
    Capability {
        id: VARS,
        name: "env.Vars",
        effect: "env",
    },
    Capability {
        id: CLOCK,
        name: "time.Clock",
        effect: "time",
    },
    Capability {
        id: SOURCE,
        name: "random.Source",
        effect: "random",
    },
    Capability {
        id: CONSOLE,
        name: "io.Console",
        effect: "io",
    },
    Capability {
        id: RUNNER,
        name: "process.Runner",
        effect: "process",
    },
    Capability {
        id: SECRETS_SOURCE,
        name: "secrets.Source",
        effect: "secrets",
    },
    Capability {
        id: HOST,
        name: "net.Host",
        effect: "net",
    },
];

pub fn capability(id: StructId) -> Option<Capability> {
    CAPABILITIES.into_iter().find(|held| held.id == id)
}

/// Whether a value of the struct is authority: a capability, or the right to revoke one.
pub fn holds_authority(id: StructId) -> bool {
    id == REVOKER || capability(id).is_some()
}

/// What an opaque compiler-owned nominal answers outside its module, where a declared one answers from its fields.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sealed {
    pub transfer: bool,
    pub show: bool,
    /// Not `Copy`, though it is no resource.
    pub affine: bool,
}

impl Sealed {
    pub(super) const NONE: Self = Self {
        transfer: false,
        show: false,
        affine: false,
    };
    pub(super) const TRANSFER: Self = Self {
        transfer: true,
        ..Self::NONE
    };
}

/// The compiler-owned nominal types a bare name means in every module.
const STANDARD_NOMINALS: [(&str, TypeDef); 14] = [
    ("Range", TypeDef::Struct(RANGE)),
    ("Caps", TypeDef::Struct(CAPS)),
    ("Utf8Error", TypeDef::Struct(UTF8_ERROR)),
    ("Fault", TypeDef::Struct(FAULT)),
    ("Denial", TypeDef::Struct(DENIAL)),
    ("Delegated", TypeDef::Struct(DELEGATED)),
    ("Revoker", TypeDef::Struct(REVOKER)),
    ("Secret", TypeDef::Struct(SECRET)),
    ("Option", TypeDef::Enum(OPTION)),
    ("Result", TypeDef::Enum(RESULT)),
    ("ParseError", TypeDef::Enum(PARSE_ERROR)),
    ("Desc", TypeDef::Enum(DESC)),
    ("FaultKind", TypeDef::Enum(FAULT_KIND)),
    ("Enforcer", TypeDef::Enum(ENFORCER)),
];

pub(super) fn standard_nominal(name: &str) -> Option<TypeDef> {
    STANDARD_NOMINALS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|&(_, def)| def)
}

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
    IoWrite,
    IoWriteBytes,
    IoFlush,
    IoReadBytes,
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
    /// Whether the call reaches the host with no capability argument: the `secrets` draws that take no `Source`.
    pub fn is_ambient(self) -> bool {
        matches!(
            self,
            Self::SecretToken { source: false }
                | Self::SecretBytes { source: false }
                | Self::SecretInt { source: false }
        )
    }
}

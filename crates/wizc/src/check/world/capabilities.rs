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
pub const SECRETS_SOURCE: StructId = StructId(14);
pub const SECRET: StructId = StructId(15);
pub const ENFORCER: EnumId = EnumId(6);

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
            Self::TimeNow | Self::TimeSleep => &["time"],
            Self::RandomInt | Self::RandomFloat => &["random"],
            Self::IoPrint | Self::IoEprint | Self::IoReadLine => &["io"],
            Self::SecretToken { .. } | Self::SecretBytes { .. } | Self::SecretInt { .. } => {
                &["secrets"]
            }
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
            | Self::TestRoot => &[],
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
            | Self::SecretExposeBytes => BuiltinBehavior::default(),
            Self::FileRelease
            | Self::Revocable
            | Self::Revoke
            | Self::TimeNow
            | Self::IoPrint
            | Self::IoEprint => BuiltinBehavior {
                state: true,
                ..BuiltinBehavior::default()
            },
            Self::TimeSleep | Self::IoReadLine => BuiltinBehavior {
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
        matches!(self, Self::FileRelease | Self::Revoke)
    }

    pub(super) fn first_inout(self) -> bool {
        matches!(
            self,
            Self::FileRead | Self::FileWrite | Self::FileSync | Self::TryLock
        )
    }
}

use crate::ids::{EnumId, StructId};

/// `std`, then one entry per std module. User modules are numbered after these.
pub const STD_MODULES: usize = STD_MODULE_NAMES.len();

pub const STD_MODULE_NAMES: [&str; 11] = [
    "std", "fs", "env", "io", "time", "random", "bytes", "num", "process", "secrets", "net",
];

pub const RANGE: StructId = StructId(0);
pub const CAPS: StructId = StructId(1);
pub const UTF8_ERROR: StructId = StructId(2);
pub const FAULT: StructId = StructId(3);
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

pub const OPTION: EnumId = EnumId(0);
pub const RESULT: EnumId = EnumId(1);
pub const PARSE_ERROR: EnumId = EnumId(2);
pub const FS_ERROR: EnumId = EnumId(3);
pub const DESC: EnumId = EnumId(4);
pub const FAULT_KIND: EnumId = EnumId(5);
pub const ENFORCER: EnumId = EnumId(6);
pub const STDIO: EnumId = EnumId(7);
pub const STATUS: EnumId = EnumId(8);
pub const LIVENESS: EnumId = EnumId(9);
pub const PROCESS_ERROR: EnumId = EnumId(10);
pub const NET_ERROR: EnumId = EnumId(11);
pub const FS_KIND: EnumId = EnumId(12);

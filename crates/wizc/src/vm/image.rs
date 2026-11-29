//! The WIR-M image: one canonical byte form of a compiled program, read back only through the verifier
//! ([docs/design/compiler-architecture.md], [ADR-0214]).

mod read;
mod write;

use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

use crate::check::world::World;
use crate::interp::ExecutionError;
use crate::vm::code::{BuiltinDeclaration, Program};

pub const MAGIC: [u8; 8] = *b"WIZIMG\0\0";
pub const FORMAT_VERSION: u32 = 1;
/// The language level the image's sources were checked at; empty is the first level.
pub const FIRST_LEVEL: &str = "";

/// What one image may hold; a count or length past these is refused before anything is allocated for it.
pub const MAX_IMAGE_BYTES: usize = 256 << 20;
pub const MAX_BODY_REGISTERS: u32 = 1 << 20;
pub const MAX_BODY_INSTRUCTIONS: u32 = 1 << 20;
/// Registers times instructions plus one, summed over bodies: what the dataflow verifier's state grows with.
pub const MAX_VERIFIER_CELLS: u64 = 1 << 30;
pub const MAX_FOREIGN_TYPE_DEPTH: u32 = 512;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ImageError {
    /// The bytes are not an image: why, and the byte where reading stopped.
    Malformed {
        offset: usize,
        reason: &'static str,
    },
    UnknownVersion(u32),
    UnknownLevel(String),
    /// A builtin this substrate does not provide, by its signature.
    UnknownBuiltin(String),
    /// A well-formed image whose program the verifier refuses.
    Unverified(ExecutionError),
    /// A program the encoder cannot represent, which is a compiler defect.
    Unrepresentable(&'static str),
}

impl fmt::Display for ImageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { offset, reason } => {
                write!(formatter, "invalid image at byte {offset}: {reason}")
            }
            Self::UnknownVersion(version) => write!(
                formatter,
                "image format version {version} is not one this toolchain reads (it reads {FORMAT_VERSION})"
            ),
            Self::UnknownLevel(level) => write!(
                formatter,
                "the image was checked at language level `{level}`, and this toolchain supports only the first level"
            ),
            Self::UnknownBuiltin(signature) => write!(
                formatter,
                "the image calls builtin `{signature}`, which this toolchain does not provide"
            ),
            Self::Unverified(error) => write!(formatter, "the image does not verify: {error}"),
            Self::Unrepresentable(reason) => {
                write!(formatter, "the program has no image: {reason}")
            }
        }
    }
}

impl std::error::Error for ImageError {}

/// The program's image bytes; equal programs give equal bytes.
pub fn encode(program: &Program) -> Result<Vec<u8>, ImageError> {
    write::image(program, catalogue())
}

/// The program an image holds, after the WIR-M verifier accepts it.
pub fn decode(bytes: &[u8]) -> Result<Program, ImageError> {
    let program = read::image(bytes, catalogue())?;
    crate::vm::verify::verify(&program).map_err(ImageError::Unverified)?;
    Ok(program)
}

/// What the substrate provides that an image names rather than carries: its builtins, and the
/// nominal types its runtime knows by position.
struct Catalogue {
    builtins: Vec<Provided>,
    by_signature: HashMap<String, u32>,
    structs: Vec<String>,
    enums: Vec<(String, Vec<String>)>,
}

struct Provided {
    signature: String,
    declaration: BuiltinDeclaration,
    name: &'static str,
}

fn catalogue() -> &'static Catalogue {
    static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        let world = World::new();
        let mut modules: Vec<Vec<&str>> = vec![Vec::new(); world.builtins.len()];
        for module in &world.modules {
            for value in module.values.values() {
                if let crate::check::world::ValueDef::Builtins(ids) = value {
                    for id in ids {
                        modules[id.0 as usize].push(&module.name);
                    }
                }
            }
        }
        let mut seen: HashMap<String, u32> = HashMap::new();
        let builtins: Vec<Provided> = world
            .builtins
            .iter()
            .zip(&mut modules)
            .map(|(builtin, modules)| Provided {
                signature: {
                    let signature = signature(&world, builtin, modules);
                    let earlier = seen.entry(signature.clone()).or_default();
                    *earlier += 1;
                    if *earlier == 1 {
                        signature
                    } else {
                        format!("{signature} #{earlier}")
                    }
                },
                declaration: BuiltinDeclaration {
                    kind: builtin.kind,
                    first_inout: builtin.first_inout,
                    first_read: builtin.first_read,
                    params: builtin.params.len() as u32,
                },
                name: builtin.name,
            })
            .collect();
        let mut by_signature = HashMap::new();
        for (index, provided) in builtins.iter().enumerate() {
            by_signature
                .entry(provided.signature.clone())
                .or_insert(index as u32);
        }
        Catalogue {
            builtins,
            by_signature,
            structs: world.structs.iter().map(|info| info.name.clone()).collect(),
            enums: world
                .enums
                .iter()
                .map(|info| {
                    (
                        info.name.clone(),
                        info.variants.iter().map(|(name, _)| name.clone()).collect(),
                    )
                })
                .collect(),
        }
    })
}

/// A builtin's identity across toolchains: the standard modules that publish it, its name, and its
/// checked signature as the checker shows types.
fn signature(
    world: &World,
    builtin: &crate::check::world::BuiltinSig,
    modules: &mut [&str],
) -> String {
    let params: Vec<String> = builtin
        .params
        .iter()
        .map(|ty| crate::check::types::display(ty, world))
        .collect();
    modules.sort_unstable();
    let published: String = modules.iter().flat_map(|module| [module, "."]).collect();
    format!(
        "{published}{}({}) -> {}",
        builtin.name,
        params.join(", "),
        crate::check::types::display(&builtin.return_type, world)
    )
}

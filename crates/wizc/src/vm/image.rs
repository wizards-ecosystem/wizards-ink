//! The WIR-M image: one canonical byte form of a compiled program, read back only through the verifier
//! ([docs/design/compiler-architecture.md], [ADR-0214]).

mod read;
mod write;

use std::fmt;
use std::sync::OnceLock;

use crate::check::types::BuiltinId;
use crate::check::world::{FunctionEntry, World};
use crate::interp::ExecutionError;
use crate::vm::code::Program;

pub const MAGIC: [u8; 8] = *b"WIZIMG\0\0";
pub const FORMAT_VERSION: u32 = 4;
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

/// One fixed-width little-endian field of an image, as the encoder wrote it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Field {
    pub offset: usize,
    pub width: u8,
    pub site: Site,
}

/// What a field is: an instruction's opcode or one of its operands, or a length or other datum of a named part.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Site {
    Opcode,
    Operand { code: u8, index: u8 },
    Count(&'static str),
    Data(&'static str),
}

/// The program's image bytes with every field the encoder wrote, so a tool can change one field and keep the
/// image's framing.
pub fn encode_fields(program: &Program) -> Result<(Vec<u8>, Vec<Field>), ImageError> {
    write::image_fields(program, catalogue())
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
    world: World,
    structs: Vec<String>,
    enums: Vec<(String, Vec<String>)>,
}

fn catalogue() -> &'static Catalogue {
    static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        let world = World::new();
        Catalogue {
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
            world,
        }
    })
}

impl Catalogue {
    fn signature(&self, id: BuiltinId) -> Option<String> {
        let entry = self.world.builtins.get(id.0 as usize)?;
        self.signatures(|other| other.module == entry.module && other.name == entry.name)
            .find(|(other, _)| *other == id)
            .map(|(_, signature)| signature)
    }

    fn builtin(&self, signature: &str) -> Option<BuiltinId> {
        self.signatures(|entry| {
            entry
                .module
                .map_or(Some(signature), |module| {
                    signature.strip_prefix(module)?.strip_prefix('.')
                })
                .and_then(|rest| rest.strip_prefix(&*entry.name))
                .is_some_and(|rest| rest.starts_with('('))
        })
        .find(|(_, other)| other == signature)
        .map(|(id, _)| id)
    }

    /// A builtin's identity across toolchains: the standard module that publishes it, its name, and its
    /// checked signature as the checker shows types, with overloads that show alike numbered in source order.
    fn signatures(
        &self,
        published: impl Fn(&FunctionEntry) -> bool,
    ) -> impl Iterator<Item = (BuiltinId, String)> {
        let mut shown: Vec<String> = Vec::new();
        self.world
            .builtins
            .iter()
            .enumerate()
            .filter(move |(_, entry)| published(entry))
            .map(move |(index, entry)| {
                let row = entry.row();
                let params: Vec<String> = row
                    .params
                    .iter()
                    .map(|ty| crate::check::types::display(ty, &self.world))
                    .collect();
                let signature = format!(
                    "{}{}{}({}) -> {}",
                    entry.module.unwrap_or_default(),
                    if entry.module.is_some() { "." } else { "" },
                    entry.name,
                    params.join(", "),
                    crate::check::types::display(&row.return_type, &self.world)
                );
                let alike = shown
                    .iter()
                    .filter(|earlier| **earlier == signature)
                    .count();
                shown.push(signature.clone());
                let signature = if alike == 0 {
                    signature
                } else {
                    format!("{signature} #{}", alike + 1)
                };
                (BuiltinId(index as u32), signature)
            })
    }
}

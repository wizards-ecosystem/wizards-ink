//! The WIR-M image: one canonical byte form of a compiled program, read back only through the verifier
//! ([docs/design/compiler-architecture.md], [ADR-0214]).

mod read;
mod write;

#[cfg(not(target_family = "wasm"))]
use std::collections::BTreeSet;
use std::fmt;
use std::sync::OnceLock;

#[cfg(not(target_family = "wasm"))]
use crate::code::{BindingSite, ComponentSite};
use crate::code::{Program, Shape};
use crate::language::{self, Nominal};
use crate::verify::InvalidBytecode;

pub const MAGIC: [u8; 8] = *b"WIZIMG\0\0";
#[cfg(not(target_family = "wasm"))]
const DECLARATIONS_MAGIC: [u8; 8] = *b"WIZDECL\0";
pub const FORMAT_VERSION: u32 = 12;
/// The language level the image's sources were checked at; empty is the first level.
pub const FIRST_LEVEL: &str = "";

/// What one image may hold; a count or length past these is refused before anything is allocated for it.
pub const MAX_IMAGE_BYTES: usize = 256 << 20;
pub const MAX_BODY_REGISTERS: u32 = 1 << 20;
pub const MAX_BODY_INSTRUCTIONS: u32 = 1 << 20;
/// Summed over bodies: registers times instructions for the dataflow passes, and the registers,
/// instructions and frame entries the type pass reads once each.
pub const MAX_VERIFIER_CELLS: u64 = 1 << 30;
/// How many facts about calls and closures the verifier keeps at once.
pub const MAX_VERIFIER_FACTS: usize = 1 << 22;
pub(crate) const TOO_MANY_FACTS: &str =
    "a program keeps within the verifier's limit on calls and closures";
pub const MAX_FOREIGN_TYPE_DEPTH: u32 = 512;
/// How many type parameters a declaration, body or conformance may have.
pub const MAX_GENERICS: u32 = 256;

/// Reject oversized inputs before the verifier allocates its register state.
pub fn check_verifier_size(program: &Program) -> Result<(), ImageError> {
    let mut size = VerifierSize::default();
    for body in &program.bodies {
        if !size.instructions(body.registers, body.code.len()) || !size.frames(&body.frames) {
            return Err(ImageError::Unrepresentable(
                "the program exceeds the verifier's register, instruction or frame limits",
            ));
        }
    }
    Ok(())
}

#[derive(Default)]
struct VerifierSize(u64);

impl VerifierSize {
    fn instructions(&mut self, registers: u32, count: usize) -> bool {
        if registers > MAX_BODY_REGISTERS || count > MAX_BODY_INSTRUCTIONS as usize {
            return false;
        }
        let count = count as u64;
        self.0 = self
            .0
            .saturating_add((count + 1) * u64::from(registers) + count);
        self.0 <= MAX_VERIFIER_CELLS
    }

    fn frames(&mut self, frames: &[crate::code::Frame]) -> bool {
        for frame in frames {
            self.0 = self
                .0
                .saturating_add(frame.registers.as_ref().map_or(0, Vec::len) as u64);
            if self.0 > MAX_VERIFIER_CELLS {
                return false;
            }
        }
        true
    }
}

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
    Unverified(InvalidBytecode),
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

#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Default)]
pub struct Declarations {
    pub modules: Vec<String>,
    pub bindings: Vec<BindingSite>,
    pub components: Vec<ComponentSite>,
}

#[cfg(not(target_family = "wasm"))]
pub fn encode_declarations(program: &Program) -> Result<Vec<u8>, ImageError> {
    write::declarations(program)
}

#[cfg(not(target_family = "wasm"))]
pub fn decode_declarations(bytes: &[u8]) -> Result<Declarations, ImageError> {
    read::declarations(bytes)
}

#[cfg(not(target_family = "wasm"))]
fn declaration_sites(
    modules: &[String],
    bindings: &[BindingSite],
    components: &[ComponentSite],
) -> Result<(), &'static str> {
    let mut names = BTreeSet::new();
    if !modules.iter().all(|module| names.insert(module.as_str())) {
        return Err("module names in declarations are unique");
    }
    let mut sites = BTreeSet::new();
    let mut names = BTreeSet::new();
    for (module, item, name) in components
        .iter()
        .map(|site| (site.module.0, site.item, site.declaration.name.as_str()))
        .chain(
            bindings
                .iter()
                .map(|site| (site.module.0, site.item, site.binding.name.as_str())),
        )
    {
        if module as usize >= modules.len() {
            return Err("a declaration site names an existing module");
        }
        if !sites.insert((module, item)) || !names.insert((module, name)) {
            return Err("declaration sites and names are unambiguous within a module");
        }
    }
    Ok(())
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
    let mut program = read::image(bytes, catalogue())?;
    let (typings, types) = crate::verify::verify(&program).map_err(ImageError::Unverified)?;
    for (body, typing) in program.bodies.iter_mut().zip(typings) {
        body.typing = typing;
    }
    program.types = types;
    Ok(program)
}

/// A type table entry's tag, in the order the format lists them.
const fn shape_tag(shape: &Shape) -> u8 {
    match shape {
        Shape::Never => 0,
        Shape::Int => 1,
        Shape::Float => 2,
        Shape::Fixed(_) => 3,
        Shape::Raw(_) => 4,
        Shape::Bool => 5,
        Shape::Unit => 6,
        Shape::Str => 7,
        Shape::Bytes => 8,
        Shape::List(_) => 9,
        Shape::Map(..) => 10,
        Shape::Set(_) => 11,
        Shape::Deque(_) => 12,
        Shape::Heap(_) => 13,
        Shape::Tuple(_) => 14,
        Shape::Struct(..) => 15,
        Shape::Enum(..) => 16,
        Shape::Closure(..) => 17,
        Shape::Callable(..) => 18,
        Shape::Task(_) => 19,
        Shape::Chan(_) => 20,
        Shape::Param(_) => 21,
        Shape::Dict(..) => 22,
    }
}
/// The nominal types the substrate's runtime knows by position, which an image's type tables begin with.
struct Catalogue {
    structs: Vec<String>,
    enums: Vec<(String, Vec<String>)>,
}

fn catalogue() -> &'static Catalogue {
    static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        let mut catalogue = Catalogue {
            structs: Vec::new(),
            enums: Vec::new(),
        };
        for row in language::types() {
            match row.nominal() {
                Nominal::Struct(name) => catalogue.structs.push(name.to_string()),
                Nominal::Enum(name, variants) => catalogue.enums.push((
                    name.to_string(),
                    variants.into_iter().map(str::to_string).collect(),
                )),
            }
        }
        catalogue
    })
}

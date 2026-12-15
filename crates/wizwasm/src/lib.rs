#![forbid(unsafe_code)]

mod arithmetic;
mod blocks;
mod code;
mod layout;

use std::fmt;

use wasm_encoder::{
    CodeSection, ConstExpr, DataSection, ElementSection, Elements, EntityType, ExportKind,
    ExportSection, FunctionSection, GlobalSection, GlobalType, ImportSection, MemorySection,
    MemoryType, Module, RefType, TableSection, TableType, TypeSection, ValType,
};
use wizrt::{Image, ImportSet, MAX_ARTIFACT_BYTES};

use blocks::Blocks;
use layout::Layout;

#[derive(Clone, Copy, Debug)]
pub struct Symbols<'names> {
    pub driver: &'names str,
    pub stdout: &'names str,
    pub stderr: &'names str,
    pub memory: &'names str,
    pub entry: &'names str,
}

pub const WIZZY: Symbols<'static> = Symbols {
    driver: "wizzy.target",
    stdout: "stdout",
    stderr: "stderr",
    memory: "memory",
    entry: "main",
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum Exit {
    Success = 0,
    Panic = 1,
    Overflow = 2,
    DivisionByZero = 3,
    Steps = 4,
    Frames = 5,
    Registers = 6,
    Output = 7,
    Stdout = 8,
    Stderr = 9,
    Reentrant = 10,
}

impl Exit {
    // Non-negative block results are indices in the private function table.
    const fn encoded(self) -> i32 {
        !(self as i32)
    }
}

#[derive(Debug)]
pub enum EmitError {
    Symbols,
    Size,
    Validation(wasmparser::BinaryReaderError),
}

impl fmt::Display for EmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Symbols => f.write_str("invalid or ambiguous WebAssembly target names"),
            Self::Size => f.write_str("program exceeds the core WebAssembly output limit"),
            Self::Validation(error) => write!(f, "invalid generated WebAssembly: {error}"),
        }
    }
}

impl std::error::Error for EmitError {}

struct Console {
    stdout: Option<u32>,
    stderr: Option<u32>,
}

const BLOCK: u32 = 0;
const WRITE: u32 = 1;

pub fn emit(image: &Image, names: Symbols<'_>) -> Result<Vec<u8>, EmitError> {
    if names.entry == names.memory
        || names.stdout == names.stderr
        || [
            names.driver,
            names.stdout,
            names.stderr,
            names.entry,
            names.memory,
        ]
        .iter()
        .any(|name| name.is_empty() || name.len() > 1024)
    {
        return Err(EmitError::Symbols);
    }
    let layout = Layout::new(image)?;
    let blocks = Blocks::new(image);
    let mut types = TypeSection::new();
    types.ty().function([], [ValType::I32]);
    types.ty().function([ValType::I32; 2], [ValType::I32]);

    let mut imports = ImportSection::new();
    let used = image.imports();
    let mut console = |required, field: &str| {
        used.contains(required).then(|| {
            let index = imports.len();
            imports.import(names.driver, field, EntityType::Function(WRITE));
            index
        })
    };
    let console = Console {
        stdout: console(ImportSet::STDOUT, names.stdout),
        stderr: console(ImportSet::STDERR, names.stderr),
    };
    let entry = imports.len();
    let mut functions = FunctionSection::new();
    let mut code = CodeSection::new();
    functions.function(BLOCK);
    code.function(&code::entry(&layout));
    for block in &blocks.order {
        let body = code::compile(image, &layout, &console, &blocks, *block);
        if code.byte_len() + body.byte_len() > MAX_ARTIFACT_BYTES {
            return Err(EmitError::Size);
        }
        functions.function(BLOCK);
        code.function(&body);
    }

    let count = blocks.order.len() as u32;
    let mut tables = TableSection::new();
    tables.table(TableType {
        element_type: RefType::FUNCREF,
        table64: false,
        minimum: u64::from(count),
        maximum: Some(u64::from(count)),
        shared: false,
    });
    let mut elements = ElementSection::new();
    let indices: Vec<_> = (entry + 1..entry + 1 + count).collect();
    elements.active(
        None,
        &ConstExpr::i32_const(0),
        Elements::Functions(indices.into()),
    );

    let mut memories = MemorySection::new();
    let pages = u64::from(layout.end).div_ceil(65536);
    memories.memory(MemoryType {
        minimum: pages,
        maximum: Some(pages),
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    let mut globals = GlobalSection::new();
    for _ in 0..code::GLOBALS {
        globals.global(
            GlobalType {
                val_type: ValType::I32,
                mutable: true,
                shared: false,
            },
            &ConstExpr::i32_const(0),
        );
    }
    let mut exports = ExportSection::new();
    exports.export(names.memory, ExportKind::Memory, 0);
    exports.export(names.entry, ExportKind::Func, entry);
    let mut data = DataSection::new();
    data.active(0, &ConstExpr::i32_const(0), layout.data);
    let mut module = Module::new();
    module
        .section(&types)
        .section(&imports)
        .section(&functions)
        .section(&tables)
        .section(&memories)
        .section(&globals)
        .section(&exports)
        .section(&elements)
        .section(&code)
        .section(&data);
    let bytes = module.finish();
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err(EmitError::Size);
    }
    wasmparser::Validator::new()
        .validate_all(&bytes)
        .map_err(EmitError::Validation)?;
    Ok(bytes)
}

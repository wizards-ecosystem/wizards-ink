use std::collections::HashMap;

use crate::code::TypeId;
use crate::ids::{BuiltinId, Close, EnumId, FnId, ItemId, ModuleId, StructId};
use crate::language::Function;
use crate::language::std_modules;
use crate::span::Span;

/// What a running program reads of the checked world: names, shapes and the prelude's own types.
#[derive(Clone, Debug)]
pub struct RunWorld {
    pub modules: Vec<String>,
    pub structs: Vec<RunStruct>,
    pub enums: Vec<RunEnum>,
    pub fns: Vec<RunFn>,
    /// The builtins the code uses; a `BuiltinId` in its code names an entry here.
    pub builtins: Vec<BuiltinDeclaration>,
    pub range: StructId,
    pub caps: StructId,
    pub utf8_error: StructId,
    pub option: EnumId,
    pub result: EnumId,
    pub parse_error: EnumId,
    pub fs_error: EnumId,
    pub desc: EnumId,
    pub fault_kind: EnumId,
    /// The prelude's `Arena` and `Graph`, which show as domains ([ADR-0206]).
    pub domains: Option<RunDomains>,
    pub fn_sites: HashMap<(ModuleId, ItemId, u32), FnId>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RunDomains {
    pub arena: StructId,
    pub graph: StructId,
}

#[derive(Clone, Copy, Debug)]
pub struct BuiltinDeclaration {
    /// Its place in the world's builtins.
    pub id: BuiltinId,
    pub row: &'static Function,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunStruct {
    pub name: String,
    /// How many type parameters its field types name.
    pub generics: u32,
    pub fields: Vec<String>,
    /// Each field's type over the type parameters.
    pub field_types: Vec<TypeId>,
    /// The `close` a resource is abandoned to; `None` for a plain struct.
    pub close: Option<Close>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunEnum {
    pub name: String,
    pub generics: u32,
    pub variants: Vec<String>,
    /// Each variant's payload types over the type parameters.
    pub payloads: Vec<Vec<TypeId>>,
    /// Each variant's payload labels; empty when no variant is labeled.
    pub labels: Vec<Vec<String>>,
}

impl RunEnum {
    pub fn variant_labels(&self, variant: u32) -> &[String] {
        self.labels.get(variant as usize).map_or(&[], Vec::as_slice)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunFn {
    pub name: String,
    pub module: ModuleId,
    pub site: ItemId,
    /// Which of the functions at one site it is: a generic function's instances share its site.
    pub instance: u32,
    pub span: Span,
}

impl Default for RunWorld {
    fn default() -> Self {
        Self {
            modules: Vec::new(),
            structs: Vec::new(),
            enums: Vec::new(),
            fns: Vec::new(),
            builtins: Vec::new(),
            range: crate::prelude::RANGE,
            caps: crate::prelude::CAPS,
            utf8_error: crate::prelude::UTF8_ERROR,
            option: crate::prelude::OPTION,
            result: crate::prelude::RESULT,
            parse_error: crate::prelude::PARSE_ERROR,
            fs_error: crate::prelude::FS_ERROR,
            desc: crate::prelude::DESC,
            fault_kind: crate::prelude::FAULT_KIND,
            domains: None,
            fn_sites: HashMap::new(),
        }
    }
}

impl RunWorld {
    /// Indexes functions by site; false when two claim one.
    pub fn index_sites(&mut self) -> bool {
        self.fn_sites.clear();
        self.fn_sites.reserve(self.fns.len());
        for (index, info) in self.fns.iter().enumerate() {
            let Ok(index) = u32::try_from(index) else {
                return false;
            };
            if self
                .fn_sites
                .insert((info.module, info.site, info.instance), FnId(index))
                .is_some()
            {
                return false;
            }
        }
        true
    }

    pub fn struct_info(&self, id: StructId) -> &RunStruct {
        &self.structs[id.0 as usize]
    }

    pub fn enum_info(&self, id: EnumId) -> &RunEnum {
        &self.enums[id.0 as usize]
    }

    pub fn fn_info(&self, id: FnId) -> &RunFn {
        &self.fns[id.0 as usize]
    }

    pub fn fn_id(&self, module: ModuleId, site: ItemId, instance: u32) -> FnId {
        self.fn_sites[&(module, site, instance)]
    }

    pub fn builtin(&self, id: BuiltinId) -> &'static str {
        let row = self.builtins[id.0 as usize].row;
        &row.name
    }

    pub fn module(&self, id: ModuleId) -> &str {
        &self.modules[id.0 as usize]
    }
}

/// The text of every module, so a running program can render where a failure was.
#[derive(Debug, Default)]
pub struct Locations(Vec<Located>);

#[derive(Debug)]
struct Located {
    path: String,
    source: String,
}

impl Locations {
    pub fn from_parts(parts: Vec<(String, String)>) -> Self {
        Self(
            parts
                .into_iter()
                .map(|(path, source)| Located { path, source })
                .collect(),
        )
    }

    /// Each module's shown path and source, in module order.
    pub fn parts(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|located| (located.path.as_str(), located.source.as_str()))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// A module's shown path and source; `None` for a standard module or one past the program's.
    pub fn module(&self, module: ModuleId) -> Option<(&str, &str)> {
        let located = self
            .0
            .get((module.0 as usize).checked_sub(std_modules())?)?;
        Some((&located.path, &located.source))
    }

    /// Whether rendering `span` of `module` lands on a character of its source.
    pub fn locatable(&self, module: ModuleId, span: Span) -> bool {
        self.module(module)
            .is_some_and(|(_, source)| source.is_char_boundary(span.start as usize))
    }
}

/// The package a module belongs to, from its qualified name; `""` for the root package.
pub fn owner_of(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(package, _)| package)
}

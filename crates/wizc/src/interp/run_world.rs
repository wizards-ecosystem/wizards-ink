use std::collections::HashMap;

use wizir::language::Function;

use crate::ast::ItemId;
use crate::check::types::{BuiltinId, EnumId, FnId, ModuleId, StructId};
use crate::check::world::{Close, World};
use crate::span::Span;

/// What a running program reads of the checked world: names, shapes and the prelude's own types.
#[derive(Clone, Debug)]
pub struct RunWorld {
    pub modules: Vec<String>,
    pub structs: Vec<RunStruct>,
    pub enums: Vec<RunEnum>,
    pub fns: Vec<RunFn>,
    /// The builtins the code uses; a `BuiltinId` in its code names an entry here.
    pub(crate) builtins: Vec<BuiltinDeclaration>,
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
    pub(crate) fn_sites: HashMap<(ModuleId, ItemId), FnId>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RunDomains {
    pub arena: StructId,
    pub graph: StructId,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BuiltinDeclaration {
    /// Its place in the world's builtins.
    pub id: BuiltinId,
    pub row: &'static Function,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunStruct {
    pub name: String,
    pub fields: Vec<String>,
    /// The `close` a resource is abandoned to; `None` for a plain struct.
    pub close: Option<Close>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunEnum {
    pub name: String,
    pub variants: Vec<String>,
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
    pub span: Span,
}

impl RunFn {
    pub(crate) fn of(info: &crate::check::world::FnInfo) -> Self {
        Self {
            name: info.name.clone(),
            module: info.module,
            site: info.site,
            span: info.span,
        }
    }
}

impl Default for RunWorld {
    fn default() -> Self {
        Self {
            modules: Vec::new(),
            structs: Vec::new(),
            enums: Vec::new(),
            fns: Vec::new(),
            builtins: Vec::new(),
            range: StructId(0),
            caps: StructId(0),
            utf8_error: StructId(0),
            option: EnumId(0),
            result: EnumId(0),
            parse_error: EnumId(0),
            fs_error: EnumId(0),
            desc: EnumId(0),
            fault_kind: EnumId(0),
            domains: None,
            fn_sites: HashMap::new(),
        }
    }
}

impl RunWorld {
    /// The world for code whose builtin ids are the world's.
    pub fn of(world: &World) -> Self {
        Self::compiled(
            world,
            (0..world.builtins.len() as u32)
                .map(|index| BuiltinDeclaration {
                    id: BuiltinId(index),
                    row: world.builtin(BuiltinId(index)).written,
                })
                .collect(),
            world.fns.iter().map(RunFn::of).collect(),
        )
    }

    /// The world of a compiled program: its builtins and its functions, each a checked function.
    pub(crate) fn compiled(
        world: &World,
        builtins: Vec<BuiltinDeclaration>,
        fns: Vec<RunFn>,
    ) -> Self {
        let mut run = Self {
            modules: world
                .modules
                .iter()
                .map(|module| module.name.clone())
                .collect(),
            structs: world
                .structs
                .iter()
                .map(|info| RunStruct {
                    name: info.name.clone(),
                    fields: info.fields.iter().map(|(name, _)| name.clone()).collect(),
                    close: if info.resource { info.close } else { None },
                })
                .collect(),
            enums: world
                .enums
                .iter()
                .map(|info| RunEnum {
                    name: info.name.clone(),
                    variants: info.variants.iter().map(|(name, _)| name.clone()).collect(),
                    labels: info.labels.clone(),
                })
                .collect(),
            fns,
            builtins,
            range: world.range,
            caps: world.caps,
            utf8_error: world.utf8_error,
            option: world.option,
            result: world.result,
            parse_error: world.parse_error,
            fs_error: world.fs_error,
            desc: world.desc,
            fault_kind: world.fault_kind,
            domains: world.domains.map(|domains| RunDomains {
                arena: domains.arena,
                graph: domains.graph,
            }),
            fn_sites: HashMap::new(),
        };
        assert!(
            run.index_sites(),
            "the checker gives every function its own site"
        );
        run
    }

    /// Indexes functions by site; false when two claim one.
    pub(crate) fn index_sites(&mut self) -> bool {
        self.fn_sites.clear();
        self.fn_sites.reserve(self.fns.len());
        for (index, info) in self.fns.iter().enumerate() {
            let Ok(index) = u32::try_from(index) else {
                return false;
            };
            if self
                .fn_sites
                .insert((info.module, info.site), FnId(index))
                .is_some()
            {
                return false;
            }
        }
        true
    }

    pub(crate) fn domain_layout(&self) -> Option<crate::interp::heap::DomainLayout> {
        let arena = self.domains?.arena;
        let values = self
            .structs
            .get(arena.0 as usize)?
            .fields
            .iter()
            .position(|field| field == "values")?;
        Some(crate::interp::heap::DomainLayout {
            arena: arena.0,
            values,
        })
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

    pub fn fn_id(&self, module: ModuleId, site: ItemId) -> FnId {
        self.fn_sites[&(module, site)]
    }

    pub fn builtin(&self, id: BuiltinId) -> &'static str {
        let row = self.builtins[id.0 as usize].row;
        &row.name
    }

    pub fn module(&self, id: ModuleId) -> &str {
        &self.modules[id.0 as usize]
    }
}

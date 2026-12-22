#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct StructId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct EnumId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct FnId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ConstId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct BuiltinId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ModuleId(pub u32);

/// A closure's identity in one module, stable while an item or `main` grows by appended source.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ClosureId {
    owner: ItemId,
    ordinal: u32,
}

impl ClosureId {
    pub fn new(owner: ItemId, ordinal: u32) -> Self {
        Self { owner, ordinal }
    }

    pub fn owner(self) -> ItemId {
        self.owner
    }

    pub fn ordinal(self) -> u32 {
        self.ordinal
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum ItemId {
    Main,
    Item(u32),
}

/// A resource's `close`: a function a program declares, or the release builtin the bootstrap registers for a built-in resource.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Close {
    Fn(FnId),
    Builtin(BuiltinId),
}

/// What a launch hands `main`. The checker decides it; everyone else reads it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MainAbi {
    Ambient,
    RootCaps,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MainEntry {
    pub function: FnId,
    pub abi: MainAbi,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ExprId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct PatId(pub u32);

/// The node a cleanup plan belongs to; a statement is named by its block and its position there ([ADR-0229]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Site {
    Expr(ExprId),
    Pat(PatId),
    Stmt(ExprId, u32),
}

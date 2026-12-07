use crate::foreign::evidence::EvidenceClass;
use crate::numeric::IntKind;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Affinity {
    Any,
    Loader,
}

/// A number or flag in the table's classes: an integer of a declared width, or a float.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scalar {
    Bool,
    Int(IntKind),
    Float,
    F32,
    F64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Callback {
    pub params: Vec<Scalar>,
    pub result: Option<Scalar>,
    pub abort: i64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Cross {
    Scalar(Scalar),
    View { writable: bool },
    Text,
    Handle,
    Callback(Callback),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Returns {
    Value(Option<Scalar>),
    Status,
    SizeOrError,
    Handle,
    NullableHandle,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Function {
    pub name: String,
    pub symbol: String,
    pub params: Vec<Cross>,
    pub returns: Returns,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Resource {
    pub name: String,
    pub cleanup: String,
    pub transfer: bool,
}

/// What a `binding` item declares, in the form the runtime calls through.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Binding {
    pub name: String,
    pub library: String,
    pub class: EvidenceClass,
    pub affinity: Affinity,
    pub twin: Option<String>,
    pub resources: Vec<Resource>,
    /// One for each member of the item, in order.
    pub functions: Vec<Function>,
}

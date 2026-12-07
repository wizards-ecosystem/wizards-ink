use crate::numeric::IntKind;

/// A declared type in its canonical ABI form.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Wit {
    Bool,
    Int(IntKind),
    F32,
    F64,
    Float,
    Text,
    Bytes,
    Unit,
    List(Box<Self>),
    Option(Box<Self>),
    Result(Box<Self>, Box<Self>),
    Tuple(Vec<Self>),
    Own(String),
    Borrow(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Function {
    /// Where the declaration writes it among its members.
    pub member: usize,
    pub name: String,
    pub params: Vec<Wit>,
    pub result: Wit,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Resource {
    pub member: usize,
    pub name: String,
    pub methods: Vec<Function>,
}

/// What a `component` item declares, in the form the artifact is checked against.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Declaration {
    pub name: String,
    pub artifact: String,
    pub world: String,
    pub imports: Vec<Function>,
    pub functions: Vec<Function>,
    pub resources: Vec<Resource>,
}

use crate::numeric::NumOp;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    OrElse,
}

impl BinOp {
    /// How it is written, for a message that shows an expression back.
    pub fn spelling(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::BitAnd => "&",
            Self::BitOr => "|",
            Self::BitXor => "^",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::And => "&&",
            Self::Or => "||",
            Self::OrElse => "??",
        }
    }

    pub fn numeric(self) -> Option<NumOp> {
        Some(match self {
            Self::Add => NumOp::Add,
            Self::Sub => NumOp::Sub,
            Self::Mul => NumOp::Mul,
            Self::Div => NumOp::Div,
            Self::Rem => NumOp::Rem,
            Self::BitAnd => NumOp::BitAnd,
            Self::BitOr => NumOp::BitOr,
            Self::BitXor => NumOp::BitXor,
            Self::Shl => NumOp::Shl,
            Self::Shr => NumOp::Shr,
            _ => return None,
        })
    }

    /// Whether it compares two values, and so has two sides worth showing when an `assert` on it fails.
    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            Self::Eq | Self::Ne | Self::Lt | Self::Le | Self::Gt | Self::Ge
        )
    }
}

/// The most a format's width or precision asks for ([spec/08](../../../docs/spec/08-strings.md)).
pub const MAX_FORMAT_COUNT: u32 = u16::MAX as u32;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct FormatSpec {
    pub align: Option<Align>,
    pub plus: bool,
    pub zero: bool,
    pub width: Option<u32>,
    pub comma: bool,
    pub precision: Option<u32>,
    pub kind: Option<FmtKind>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Right,
    Center,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FmtKind {
    HexLower,
    HexUpper,
    Binary,
    Scientific,
    Percent,
}

//! Operators, and the built-in queries on types and their members. Shared
//! vocabulary for every layer, like integer types: the meaning of `+` does not
//! change between AST, HIR and MIR.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    /// `-x` (signed integers only)
    Neg,
    /// `!x`: logical not on `bool`, bitwise not on integers
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
}

/// A built-in query on a type, `is_copy(t)` (ADR 0131) or one of the eight
/// on its kind (ADR 0145): one form in HIR and one operation in MIR, with the
/// query as a part of each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeQuery {
    Copy,
    Integer,
    Signed,
    Pointer,
    Reference,
    Array,
    Slice,
    Struct,
    Enum,
}

impl TypeQuery {
    /// Every query, each once.
    pub const ALL: [TypeQuery; 9] = [
        TypeQuery::Copy,
        TypeQuery::Integer,
        TypeQuery::Signed,
        TypeQuery::Pointer,
        TypeQuery::Reference,
        TypeQuery::Array,
        TypeQuery::Slice,
        TypeQuery::Struct,
        TypeQuery::Enum,
    ];

    /// The built-in function that asks it, as source, dumps and diagnostics
    /// write it.
    pub fn name(self) -> &'static str {
        match self {
            TypeQuery::Copy => "is_copy",
            TypeQuery::Integer => "is_integer",
            TypeQuery::Signed => "is_signed",
            TypeQuery::Pointer => "is_pointer",
            TypeQuery::Reference => "is_reference",
            TypeQuery::Array => "is_array",
            TypeQuery::Slice => "is_slice",
            TypeQuery::Struct => "is_struct",
            TypeQuery::Enum => "is_enum",
        }
    }

    /// The query that the built-in function `name` asks, if it asks one.
    pub fn from_name(name: &str) -> Option<TypeQuery> {
        TypeQuery::ALL
            .into_iter()
            .find(|query| query.name() == name)
    }
}

/// A built-in query on a member of a type, `has_field(t, name)` or another
/// (ADR 0148): one form in HIR and one operation in MIR, with the query and
/// the name as parts of each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberQuery {
    HasField,
    FieldType,
}

impl MemberQuery {
    /// Every query, each once.
    pub const ALL: [MemberQuery; 2] = [MemberQuery::HasField, MemberQuery::FieldType];

    /// The built-in function that asks it, as source, dumps and diagnostics
    /// write it.
    pub fn name(self) -> &'static str {
        match self {
            MemberQuery::HasField => "has_field",
            MemberQuery::FieldType => "field_type",
        }
    }

    /// The query that the built-in function `name` asks, if it asks one.
    pub fn from_name(name: &str) -> Option<MemberQuery> {
        MemberQuery::ALL
            .into_iter()
            .find(|query| query.name() == name)
    }

    /// Whether its answer is a type, and may then be written where a type
    /// is; every other answers with a `bool`.
    pub fn gives_type(self) -> bool {
        match self {
            MemberQuery::HasField => false,
            MemberQuery::FieldType => true,
        }
    }
}

/// `&&` and `||`. Not a [`BinOp`]: the right side is evaluated only when
/// needed, so they are control flow rather than operations on two values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogicalOp {
    And,
    Or,
}

impl LogicalOp {
    pub fn symbol(self) -> &'static str {
        match self {
            LogicalOp::And => "&&",
            LogicalOp::Or => "||",
        }
    }
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
        }
    }

    /// Comparisons produce `bool` from two operands of one type.
    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        )
    }

    /// `&`, `|` and `^`, which also apply to `bool`.
    pub fn is_bitwise(self) -> bool {
        matches!(self, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor)
    }

    pub fn is_shift(self) -> bool {
        matches!(self, BinOp::Shl | BinOp::Shr)
    }
}

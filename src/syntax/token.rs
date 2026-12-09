use std::fmt;

use crate::span::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Ident,
    /// A loop label `'name` (ADR 0153): `'` and an identifier, as one token;
    /// the name is read from the source text, after the `'`.
    Label,
    /// Integer literal; its value is read from the source text.
    Int,
    /// Byte literal `b'x'`.
    Byte,
    /// Byte string `b"..."` (ADR 0031).
    ByteString,
    /// String literal `"..."`, which only `asm` takes (ADR 0079); its
    /// bytes are read from the source text, as a byte string's.
    String,

    // Keywords
    AlignOf,
    As,
    /// `asm`, which starts an inline assembly expression (ADR 0079).
    Asm,
    Break,
    Comptime,
    Const,
    Continue,
    /// `crate`, the root of the module tree, at the start of a path
    /// (ADR 0049).
    Crate,
    /// `critical`, which runs a block with interrupts masked (ADR 0078).
    Critical,
    Else,
    Entry,
    Enum,
    Extern,
    False,
    Fn,
    /// `for`, which starts a loop over an integer range (ADR 0152).
    For,
    If,
    /// `impl`, which declares the functions of a type (ADR 0113).
    Impl,
    /// `interrupt`, which declares a handler: `interrupt fn NAME() at VECTOR`
    /// (ADR 0084).
    Interrupt,
    Let,
    Loop,
    Match,
    /// `mod`, which declares a module (ADR 0049).
    Mod,
    Mut,
    OffsetOf,
    Panic,
    /// `pub`, which makes an item visible outside its module (ADR 0050).
    Pub,
    Return,
    /// `self`, the receiver of a method and the name of its parameter
    /// (ADR 0113).
    SelfValue,
    /// `Self`, the type of an `impl` (ADR 0113).
    SelfType,
    SizeOf,
    Static,
    Struct,
    /// `super`, the parent module, at the start of a path (ADR 0049).
    Super,
    True,
    /// `type`, the type of types and the expression naming it (ADR 0125).
    Type,
    /// `unsafe`, which marks a block and a function whose callers uphold a
    /// condition the compiler does not check (ADR 0119).
    Unsafe,
    /// `use`, which brings a name into a module (ADR 0049).
    Use,
    Volatile,
    /// `where`, which begins the requirements of a generic function
    /// (ADR 0149).
    Where,
    While,

    // Punctuation
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Arrow,
    Colon,
    /// `::`, between the segments of a path (ADR 0035, 0049).
    ColonColon,
    /// `=>`, between a pattern and its arm's expression (ADR 0037).
    FatArrow,
    /// `_`, the wildcard pattern, and never a name (ADR 0037).
    Underscore,
    Comma,
    Semi,
    Dot,
    /// `..`, which ends a struct literal that leaves out fields (ADR 0059).
    DotDot,
    /// `..=`, between the ends of a bit field's bits (ADR 0059).
    DotDotEq,
    /// `?`, after an `Option` or a `Result`, which passes its failure on
    /// (ADR 0046).
    Question,

    /// `#`, which starts an attribute.
    Pound,

    // Operators
    Bang,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Amp,
    Pipe,
    Caret,
    Shl,
    Shr,
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    AmpEq,
    PipeEq,
    CaretEq,
    ShlEq,
    ShrEq,
    EqEq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,

    Eof,
}

impl TokenKind {
    pub fn keyword(text: &str) -> Option<TokenKind> {
        Some(match text {
            "align_of" => TokenKind::AlignOf,
            "as" => TokenKind::As,
            "asm" => TokenKind::Asm,
            "break" => TokenKind::Break,
            "comptime" => TokenKind::Comptime,
            "const" => TokenKind::Const,
            "continue" => TokenKind::Continue,
            "crate" => TokenKind::Crate,
            "critical" => TokenKind::Critical,
            "else" => TokenKind::Else,
            "entry" => TokenKind::Entry,
            "enum" => TokenKind::Enum,
            "extern" => TokenKind::Extern,
            "false" => TokenKind::False,
            "fn" => TokenKind::Fn,
            "for" => TokenKind::For,
            "if" => TokenKind::If,
            "impl" => TokenKind::Impl,
            "interrupt" => TokenKind::Interrupt,
            "let" => TokenKind::Let,
            "loop" => TokenKind::Loop,
            "match" => TokenKind::Match,
            "mod" => TokenKind::Mod,
            "mut" => TokenKind::Mut,
            "offset_of" => TokenKind::OffsetOf,
            "panic" => TokenKind::Panic,
            "pub" => TokenKind::Pub,
            "return" => TokenKind::Return,
            "self" => TokenKind::SelfValue,
            "Self" => TokenKind::SelfType,
            "size_of" => TokenKind::SizeOf,
            "static" => TokenKind::Static,
            "struct" => TokenKind::Struct,
            "super" => TokenKind::Super,
            "true" => TokenKind::True,
            "type" => TokenKind::Type,
            "unsafe" => TokenKind::Unsafe,
            "use" => TokenKind::Use,
            "volatile" => TokenKind::Volatile,
            "where" => TokenKind::Where,
            "while" => TokenKind::While,
            "_" => TokenKind::Underscore,
            _ => return None,
        })
    }

    /// How the token is named in diagnostics.
    pub fn describe(self) -> &'static str {
        match self {
            TokenKind::Ident => "identifier",
            TokenKind::Label => "loop label",
            TokenKind::Int => "integer literal",
            TokenKind::Byte => "byte literal",
            TokenKind::ByteString => "byte string",
            TokenKind::AlignOf => "`align_of`",
            TokenKind::String => "string literal",
            TokenKind::As => "`as`",
            TokenKind::Asm => "`asm`",
            TokenKind::Break => "`break`",
            TokenKind::Comptime => "`comptime`",
            TokenKind::Const => "`const`",
            TokenKind::Continue => "`continue`",
            TokenKind::Crate => "`crate`",
            TokenKind::Critical => "`critical`",
            TokenKind::Else => "`else`",
            TokenKind::Entry => "`entry`",
            TokenKind::Enum => "`enum`",
            TokenKind::Extern => "`extern`",
            TokenKind::False => "`false`",
            TokenKind::Fn => "`fn`",
            TokenKind::For => "`for`",
            TokenKind::If => "`if`",
            TokenKind::Impl => "`impl`",
            TokenKind::Interrupt => "`interrupt`",
            TokenKind::Let => "`let`",
            TokenKind::Loop => "`loop`",
            TokenKind::Match => "`match`",
            TokenKind::Mod => "`mod`",
            TokenKind::Mut => "`mut`",
            TokenKind::OffsetOf => "`offset_of`",
            TokenKind::Panic => "`panic`",
            TokenKind::Pub => "`pub`",
            TokenKind::Return => "`return`",
            TokenKind::SelfValue => "`self`",
            TokenKind::SelfType => "`Self`",
            TokenKind::SizeOf => "`size_of`",
            TokenKind::Static => "`static`",
            TokenKind::Struct => "`struct`",
            TokenKind::Super => "`super`",
            TokenKind::True => "`true`",
            TokenKind::Type => "`type`",
            TokenKind::Unsafe => "`unsafe`",
            TokenKind::Use => "`use`",
            TokenKind::Volatile => "`volatile`",
            TokenKind::Where => "`where`",
            TokenKind::While => "`while`",
            TokenKind::LParen => "`(`",
            TokenKind::RParen => "`)`",
            TokenKind::LBrace => "`{`",
            TokenKind::RBrace => "`}`",
            TokenKind::LBracket => "`[`",
            TokenKind::RBracket => "`]`",
            TokenKind::Arrow => "`->`",
            TokenKind::Colon => "`:`",
            TokenKind::ColonColon => "`::`",
            TokenKind::FatArrow => "`=>`",
            TokenKind::Underscore => "`_`",
            TokenKind::Comma => "`,`",
            TokenKind::Semi => "`;`",
            TokenKind::Dot => "`.`",
            TokenKind::DotDot => "`..`",
            TokenKind::DotDotEq => "`..=`",
            TokenKind::Question => "`?`",
            TokenKind::Pound => "`#`",
            TokenKind::Bang => "`!`",
            TokenKind::Plus => "`+`",
            TokenKind::Minus => "`-`",
            TokenKind::Star => "`*`",
            TokenKind::Slash => "`/`",
            TokenKind::Percent => "`%`",
            TokenKind::Amp => "`&`",
            TokenKind::Pipe => "`|`",
            TokenKind::Caret => "`^`",
            TokenKind::Shl => "`<<`",
            TokenKind::Shr => "`>>`",
            TokenKind::Eq => "`=`",
            TokenKind::PlusEq => "`+=`",
            TokenKind::MinusEq => "`-=`",
            TokenKind::StarEq => "`*=`",
            TokenKind::SlashEq => "`/=`",
            TokenKind::PercentEq => "`%=`",
            TokenKind::AmpEq => "`&=`",
            TokenKind::PipeEq => "`|=`",
            TokenKind::CaretEq => "`^=`",
            TokenKind::ShlEq => "`<<=`",
            TokenKind::ShrEq => "`>>=`",
            TokenKind::EqEq => "`==`",
            TokenKind::Ne => "`!=`",
            TokenKind::Lt => "`<`",
            TokenKind::Le => "`<=`",
            TokenKind::Gt => "`>`",
            TokenKind::Ge => "`>=`",
            TokenKind::AndAnd => "`&&`",
            TokenKind::OrOr => "`||`",
            TokenKind::Eof => "end of file",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} {:?}", self.kind, self.span)
    }
}

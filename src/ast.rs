//! Positions are UTF-8 byte offsets into the original input, including any BOM.
pub type FileId = usize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span {
    pub file: FileId,
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self {
            file: 0,
            start,
            end,
        }
    }

    pub fn at(file: FileId, start: usize, end: usize) -> Self {
        Self { file, start, end }
    }
}

#[derive(Clone, Debug)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Byte,
    Char,
    View,
    Void,
    Int,
    Bool,
    String,
    Builder,
    Named(String),
    Shared(String, bool), // true if nullable
    Null,
    Error,
}

impl std::fmt::Display for Ty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ty::Byte => f.write_str("byte"),
            Ty::Char => f.write_str("char"),
            Ty::View => f.write_str("StringView"),
            Ty::Void => f.write_str("void"),
            Ty::Int => f.write_str("int"),
            Ty::Bool => f.write_str("bool"),
            Ty::String => f.write_str("string"),
            Ty::Builder => f.write_str("StringBuilder"),
            Ty::Named(name) => f.write_str(&display_name(name)),
            Ty::Shared(name, opt) => write!(
                f,
                "Shared<{}>{}",
                display_name(name),
                if *opt { "?" } else { "" }
            ),
            Ty::Null => f.write_str("null"),
            Ty::Error => f.write_str("<error>"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TypeRef {
    pub ty: Ty,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Read,
    Mut,
    Move,
}

pub fn display_name(key: &str) -> String {
    key.strip_prefix("std$").unwrap_or(key).replace('$', ".")
}

#[derive(Clone, Debug, Default)]
pub struct Program {
    /// The parser leaves allow_library=false. The project loader sets it for api without Main.
    pub allow_library: bool,
    pub imports: Vec<Name>,
    pub enums: Vec<EnumDecl>,
    pub types: Vec<TypeDecl>,
    pub functions: Vec<Function>,
}

#[derive(Clone, Debug)]
pub struct EnumDecl {
    pub public: bool,
    pub name: Name,
    pub variants: Vec<Variant>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub name: Name,
    pub payload: Option<TypeRef>,
}

#[derive(Clone, Debug)]
pub struct TypeDecl {
    pub public: bool,
    pub name: Name,
    pub mutable: bool,
    pub fields: Vec<Field>,
    pub methods: Vec<Function>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: Name,
    pub mutable: bool,
    pub ty: TypeRef,
}

#[derive(Clone, Debug)]
pub struct Function {
    pub public: bool,
    pub throws: Option<TypeRef>,
    /// Only approved private declarations in the embedded std.io may lack a body.
    pub external: bool,
    pub name: Name,
    pub mutable: bool,
    pub params: Vec<Param>,
    pub ret: TypeRef,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub mode: Mode,
    pub name: Name,
    pub ty: TypeRef,
}

pub type Block = Vec<Stmt>;

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    Yield(Expr),
    Throw(Expr),
    Match(Expr, Vec<Arm<Block>>),
    Bind {
        mutable: bool,
        name: Name,
        init: Expr,
    },
    Assign {
        target: Expr,
        op: AssignOp,
        value: Expr,
    },
    Expr(Expr),
    Return(Option<Expr>),
    If {
        binding: Option<Name>,
        condition: Expr,
        then_block: Block,
        else_block: Block,
    },
    While {
        condition: Expr,
        body: Block,
    },
    Block(Block),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Byte(u8),
    Char(char),
    Block(Block),
    Match(Box<Expr>, Vec<Arm<Expr>>),
    /// The operand is a Call. The optional mapping is a dotted enum case path.
    Try(Box<Expr>, Option<Name>),
    Int(i64), // include 2147483648 so unary minus can spell INT_MIN
    Bool(bool),
    String(String),
    Interpolate(Vec<Expr>), // literal segments are String nodes
    Null,
    Name(Name), // includes this and string in string.From
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Member(Box<Expr>, Name),
    Call(Box<Expr>, Vec<Arg>),
    Shared(Name, Vec<Arg>),
    With(Box<Expr>, Vec<(Name, Expr)>),
}

#[derive(Clone, Debug)]
pub struct Arm<T> {
    /// Full dotted path, e.g. Kind.Word, Ok, Err. The binding includes explicit "_".
    pub pattern: Name,
    pub binding: Option<Name>,
    pub body: T,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Arg {
    pub mode: Mode,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

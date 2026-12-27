//! Positions are UTF-8 byte offsets into the original input, including any BOM.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

#[derive(Clone, Debug)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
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
            Ty::Void => f.write_str("void"),
            Ty::Int => f.write_str("int"),
            Ty::Bool => f.write_str("bool"),
            Ty::String => f.write_str("string"),
            Ty::Builder => f.write_str("StringBuilder"),
            Ty::Named(name) => f.write_str(name),
            Ty::Shared(name, opt) => write!(f, "Shared<{}>{}", name, if *opt { "?" } else { "" }),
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

#[derive(Clone, Debug)]
pub struct Program {
    pub types: Vec<TypeDecl>,
    pub functions: Vec<Function>,
}

#[derive(Clone, Debug)]
pub struct TypeDecl {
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

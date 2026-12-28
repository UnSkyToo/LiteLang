//! Positions are UTF-8 byte offsets into the original input, including any BOM.
pub type FileId = usize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span {
    pub file: FileId,
    /// Distinguishes synthesized syntax at one offset and specialized copies.
    /// Never serialized as a byte coordinate.
    pub context: u32,
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self {
            file: 0,
            context: 0,
            start,
            end,
        }
    }

    pub fn at(file: FileId, start: usize, end: usize) -> Self {
        Self {
            file,
            start,
            end,
            context: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Param(String),
    Generic(String, Vec<Ty>),
    Option(Box<Ty>),
    List(Box<Ty>),
    ListBuilder(Box<Ty>),
    ListView(Box<Ty>),
    Byte,
    Char,
    View,
    Void,
    Int,
    Bool,
    String,
    Builder,
    Named(String),
    Shared(SharedTarget, bool), // true if nullable
    Null,
    Error,
}

impl std::fmt::Display for Ty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ty::Param(n) => f.write_str(n),
            Ty::Generic(n, args) => write!(
                f,
                "{}<{}>",
                display_name(n),
                args.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Ty::Option(t) => write!(f, "Option<{t}>"),
            Ty::List(t) => write!(f, "List<{t}>"),
            Ty::ListBuilder(t) => write!(f, "ListBuilder<{t}>"),
            Ty::ListView(t) => write!(f, "ListView<{t}>"),
            Ty::Byte => f.write_str("byte"),
            Ty::Char => f.write_str("char"),
            Ty::View => f.write_str("StringView"),
            Ty::Void => f.write_str("void"),
            Ty::Int => f.write_str("int"),
            Ty::Bool => f.write_str("bool"),
            Ty::String => f.write_str("string"),
            Ty::Builder => f.write_str("StringBuilder"),
            Ty::Named(name) => f.write_str(&display_name(name)),
            Ty::Shared(target, opt) => write!(
                f,
                "Shared<{}>{}",
                target.record(),
                if *opt { "?" } else { "" }
            ),
            Ty::Null => f.write_str("null"),
            Ty::Error => f.write_str("<error>"),
        }
    }
}

/// Handles are not ordinary generic arguments. Preserve the complete nominal
/// target until its concrete object layout is assigned during specialization.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SharedTarget {
    pub name: String,
    pub args: Vec<Ty>,
}

impl SharedTarget {
    pub fn record(&self) -> Ty {
        if self.args.is_empty() {
            Ty::Named(self.name.clone())
        } else {
            Ty::Generic(self.name.clone(), self.args.clone())
        }
    }
}

impl From<&str> for SharedTarget {
    fn from(s: &str) -> Self {
        Self {
            name: s.into(),
            args: vec![],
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
    /// Module ownership for visibility checks on declarations in distinct files.
    pub modules: std::collections::BTreeMap<FileId, String>,
    pub interfaces: Vec<Interface>,
    /// Import path span to its explicit file-local alias, if any.
    pub aliases: std::collections::BTreeMap<Span, Name>,
    pub error_decls: Vec<Span>,
    /// The parser leaves allow_library=false. The project loader sets it for api without Main.
    pub allow_library: bool,
    pub imports: Vec<Name>,
    pub enums: Vec<EnumDecl>,
    pub types: Vec<TypeDecl>,
    pub functions: Vec<Function>,
}

#[derive(Clone, Debug)]
pub struct Interface {
    pub name: Name,
    pub public: bool,
    pub methods: Vec<Function>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Constraint {
    pub parameter: Name,
    pub bounds: Vec<Name>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct EnumDecl {
    pub key: bool,
    pub constraints: Vec<Constraint>,
    pub type_params: Vec<Name>,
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
    pub key: bool,
    pub implements: Vec<Name>,
    pub constraints: Vec<Constraint>,
    pub type_params: Vec<Name>,
    pub unique: bool,
    pub constructor: Option<Span>,
    pub public: bool,
    pub name: Name,
    pub mutable: bool,
    pub fields: Vec<Field>,
    pub methods: Vec<Function>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub public: bool,
    pub span: Span,
    pub name: Name,
    pub mutable: bool,
    pub ty: TypeRef,
}

#[derive(Clone, Debug)]
pub struct Function {
    /// Subset of type_params declared with borrow, retaining the keyword span.
    pub borrowed: Vec<Name>,
    pub constraints: Vec<Constraint>,
    /// Rejected parameter slots in source order. Never include an invented signature.
    pub error_params: Vec<Span>,
    pub type_params: Vec<Name>,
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
    Error,
    Break,
    Continue,
    Foreach {
        binding: Name,
        source: Expr,
        body: Block,
    },
    Destructure {
        ty: TypeRef,
        fields: Vec<(Name, Name)>,
        value: Expr,
    },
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
    Spread(Box<Expr>),
    /// Dictionary/Set or their builders. Dictionary entries use Pair;
    /// other items and spreads are expressions in source order.
    Collection(Name, Vec<TypeRef>, Vec<Expr>),
    Pair(Box<Expr>, Box<Expr>),
    Error,
    Move(Box<Expr>),
    Generic(Box<Expr>, Vec<TypeRef>),
    OptionalMember(Box<Expr>, Name),
    List(Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Slice(Box<Expr>, Option<Box<Expr>>, Option<Box<Expr>>),
    FromEnd(Box<Expr>),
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
    SharedGeneric(Name, Vec<TypeRef>, Vec<Arg>),
    With(Box<Expr>, Vec<(Name, Expr)>),
}

#[derive(Clone, Debug)]
pub struct Arm<T> {
    pub type_args: Vec<TypeRef>,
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
    Coalesce,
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

impl Ty {
    pub fn table(&self) -> Option<(&Ty, Option<&Ty>, bool)> {
        if let Ty::Generic(name, args) = self {
            match (name.as_str(), args.as_slice()) {
                ("Dictionary" | "DictionaryBuilder", [k, v]) => {
                    return Some((k, Some(v), name == "DictionaryBuilder"));
                }
                ("Set" | "SetBuilder", [k]) => return Some((k, None, name == "SetBuilder")),
                _ => {}
            }
        }
        None
    }
    pub fn applied(name: &str, mut args: Vec<Ty>) -> Ty {
        if args.len() == 1 {
            let t = Box::new(args.pop().unwrap());
            match name {
                "List" => Self::List(t),
                "ListView" => Self::ListView(t),
                "ListBuilder" => Self::ListBuilder(t),
                "Option" => Self::Option(t),
                _ => Self::Generic(name.to_owned(), vec![*t]),
            }
        } else {
            Self::Generic(name.to_owned(), args)
        }
    }

    pub fn substitute(&self, params: &[Name], args: &[Ty]) -> Self {
        let sub = |t: &Ty| t.substitute(params, args);
        match self {
            Self::Param(n) => params
                .iter()
                .position(|p| p.text == *n)
                .and_then(|i| args.get(i))
                .cloned()
                .unwrap_or_else(|| self.clone()),
            Self::Generic(n, ts) => Self::Generic(n.clone(), ts.iter().map(sub).collect()),
            Self::List(t) => Self::List(Box::new(sub(t))),
            Self::ListBuilder(t) => Self::ListBuilder(Box::new(sub(t))),
            Self::ListView(t) => Self::ListView(Box::new(sub(t))),
            Self::Shared(t, opt) => Self::Shared(
                SharedTarget {
                    name: t.name.clone(),
                    args: t.args.iter().map(sub).collect(),
                },
                *opt,
            ),
            Self::Option(t) => Self::Option(Box::new(sub(t))),
            _ => self.clone(),
        }
    }
}

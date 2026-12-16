//! Abstract syntax tree.

use crate::source::Span;

pub type ExprId = u32;

#[derive(Clone, Debug)]
pub enum TypeExpr {
    /// `int`, `User`, `Box<int>`
    Named { name: String, args: Vec<TypeExpr>, span: Span },
    /// `int[]`
    Array(Box<TypeExpr>, Span),
    /// `(int, error)`
    Tuple(Vec<TypeExpr>, Span),
    /// `func(int, int): int`
    Func(Vec<TypeExpr>, Option<Box<TypeExpr>>, Span),
    /// `string?`
    Optional(Box<TypeExpr>, Span),
}

impl TypeExpr {
    pub fn span(&self) -> Span {
        match self {
            TypeExpr::Named { span, .. } => *span,
            TypeExpr::Array(_, s) | TypeExpr::Tuple(_, s) | TypeExpr::Func(_, _, s) | TypeExpr::Optional(_, s) => *s,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    MatMul,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Coalesce,
}

impl BinOp {
    pub fn as_str(self) -> &'static str {
        use BinOp::*;
        match self {
            Add => "+",
            Sub => "-",
            Mul => "*",
            Div => "/",
            Rem => "%",
            MatMul => "@",
            Eq => "==",
            Ne => "!=",
            Lt => "<",
            Le => "<=",
            Gt => ">",
            Ge => ">=",
            And => "&&",
            Or => "||",
            BitAnd => "&",
            BitOr => "|",
            BitXor => "^",
            Shl => "<<",
            Shr => ">>",
            Coalesce => "??",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub variadic: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Body {
    Expr(Box<Expr>),
    Block(Block),
}

#[derive(Clone, Debug)]
pub enum Pattern {
    Wildcard(Span),
    /// literal expression pattern (int, string, bool, float), may be a range `1..5`
    Lit(Box<Expr>),
    Range(Box<Expr>, Box<Expr>),
    /// `Color.Red` or `Red`
    Path(Vec<String>, Span),
    /// bind to a name (identifier not resolving to an enum variant)
    Or(Vec<Pattern>),
}

#[derive(Clone, Debug)]
pub struct MatchArm {
    pub pat: Pattern,
    pub guard: Option<Expr>,
    pub body: Body,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(u64),
    Float(f64),
    Str(String),
    Bool(bool),
    Nil,
    Template(Vec<TemplateSeg>),
    Ident(String),
    Array(Vec<Expr>),
    /// `Name<args> { field: value, ... }`
    StructLit {
        name: String,
        targs: Vec<TypeExpr>,
        fields: Vec<(String, Expr, Span)>,
    },
    /// `{ key: value }` anonymous object literal (used for JSON-like data)
    ObjectLit(Vec<(String, Expr)>),
    Tuple(Vec<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Call {
        callee: Box<Expr>,
        targs: Vec<TypeExpr>,
        args: Vec<Expr>,
    },
    Field(Box<Expr>, String, Span),
    Index(Box<Expr>, Box<Expr>),
    Slice(Box<Expr>, Option<Box<Expr>>, Option<Box<Expr>>),
    Range(Box<Expr>, Box<Expr>),
    Lambda {
        params: Vec<Param>,
        ret: Option<TypeExpr>,
        body: Body,
        is_async: bool,
    },
    /// `chan<int>(10)`
    ChanNew {
        elem: TypeExpr,
        cap: Option<Box<Expr>>,
    },
    /// `accelerate(mode) { ... }`
    Accelerate {
        mode: Option<(String, Span)>,
        body: Block,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Await(Box<Expr>),
    Cast(TypeExpr, Box<Expr>),
}

#[derive(Clone, Debug)]
pub enum TemplateSeg {
    Lit(String),
    Expr(Expr),
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub id: ExprId,
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    /// `let a = 1`, `let a: int = 1`, `let a, b = f()`, `a := 1`, `const A = 1`
    Let {
        names: Vec<(String, Span)>,
        ty: Option<TypeExpr>,
        init: Option<Expr>,
        is_const: bool,
    },
    Assign {
        op: AssignOp,
        target: Expr,
        value: Expr,
    },
    /// `a, b = b, a`
    MultiAssign {
        targets: Vec<Expr>,
        value: Expr,
    },
    IncDec {
        target: Expr,
        inc: bool,
    },
    Expr(Expr),
    If {
        cond: Expr,
        then: Block,
        els: Option<Box<Stmt>>,
    },
    While {
        cond: Expr,
        body: Block,
    },
    /// C-style for
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        post: Option<Box<Stmt>>,
        body: Block,
    },
    /// `for x in xs`, `for i, x in xs`
    ForIn {
        key: Option<(String, Span)>,
        value: (String, Span),
        iter: Expr,
        body: Block,
    },
    Return(Vec<Expr>),
    Break,
    Continue,
    Block(Block),
    Defer(Expr),
    Spawn(Expr),
    Group(Block),
    /// `using name = expr { body }`: `name.close()` runs when the block exits
    Using {
        name: (String, Span),
        init: Expr,
        body: Block,
    },
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct FuncDecl {
    pub name: String,
    pub name_span: Span,
    pub tparams: Vec<(String, Option<String>)>,
    pub receiver: Option<Param>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub body: Block,
    pub is_async: bool,
    /// `export func`: exported to JavaScript on the wasm target
    pub exported: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct FieldDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct StructDecl {
    pub name: String,
    pub tparams: Vec<(String, Option<String>)>,
    pub fields: Vec<FieldDecl>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct InterfaceMethod {
    pub name: String,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct InterfaceDecl {
    pub name: String,
    pub methods: Vec<InterfaceMethod>,
    pub embeds: Vec<String>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct EnumDecl {
    pub name: String,
    pub variants: Vec<(String, Span)>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Item {
    Func(FuncDecl),
    Struct(StructDecl),
    Interface(InterfaceDecl),
    Enum(EnumDecl),
    Import(String, Option<String>, Span),
    /// top-level statement (scripts): collected into the implicit `main`
    Stmt(Stmt),
}

#[derive(Clone, Debug, Default)]
pub struct Module {
    pub items: Vec<Item>,
}

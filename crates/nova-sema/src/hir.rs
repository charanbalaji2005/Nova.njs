//! Typed high-level IR produced by the checker and consumed by the backends.
//!
//! All names are resolved, generics are monomorphised, closures carry
//! explicit capture lists, methods are resolved to functions, and builtin
//! operations are explicit.

use nova_syntax::Span;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntTy {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
}

impl IntTy {
    pub fn bits(self) -> u32 {
        match self {
            IntTy::I8 | IntTy::U8 => 8,
            IntTy::I16 | IntTy::U16 => 16,
            IntTy::I32 | IntTy::U32 => 32,
            IntTy::I64 | IntTy::U64 => 64,
        }
    }
    pub fn signed(self) -> bool {
        matches!(self, IntTy::I8 | IntTy::I16 | IntTy::I32 | IntTy::I64)
    }
    pub fn name(self) -> &'static str {
        match self {
            IntTy::I8 => "int8",
            IntTy::I16 => "int16",
            IntTy::I32 => "int32",
            IntTy::I64 => "int",
            IntTy::U8 => "uint8",
            IntTy::U16 => "uint16",
            IntTy::U32 => "uint32",
            IntTy::U64 => "uint",
        }
    }
    pub fn min(self) -> i128 {
        if self.signed() {
            -(1i128 << (self.bits() - 1))
        } else {
            0
        }
    }
    pub fn max(self) -> i128 {
        if self.signed() {
            (1i128 << (self.bits() - 1)) - 1
        } else {
            (1i128 << self.bits()) - 1
        }
    }
}

pub type StructId = usize;
pub type EnumId = usize;
pub type IfaceId = usize;
pub type FuncId = usize;
pub type LocalId = usize;
pub type GlobalId = usize;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Int(IntTy),
    F32,
    F64,
    Bool,
    Str,
    Void,
    Array(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Struct(StructId),
    Tuple(Vec<Ty>),
    Func(Vec<Ty>, Box<Ty>),
    Optional(Box<Ty>),
    Error,
    Chan(Box<Ty>),
    Future(Box<Ty>),
    Tensor,
    Enum(EnumId),
    Iface(IfaceId),
    /// HTTP request / response / server handles
    Opaque(&'static str),
    /// type of the `nil` literal before coercion
    Nil,
    /// expression that never produces a value (return, panic) or an error
    Never,
}

impl Ty {
    pub const INT: Ty = Ty::Int(IntTy::I64);
    pub fn is_numeric(&self) -> bool {
        matches!(self, Ty::Int(_) | Ty::F32 | Ty::F64)
    }
    pub fn is_int(&self) -> bool {
        matches!(self, Ty::Int(_))
    }
    pub fn is_float(&self) -> bool {
        matches!(self, Ty::F32 | Ty::F64)
    }
    /// fits in a single 64-bit scalar register
    pub fn is_scalar(&self) -> bool {
        matches!(
            self,
            Ty::Int(_)
                | Ty::F32
                | Ty::F64
                | Ty::Bool
                | Ty::Str
                | Ty::Array(_)
                | Ty::Map(..)
                | Ty::Func(..)
                | Ty::Error
                | Ty::Chan(_)
                | Ty::Future(_)
                | Ty::Tensor
                | Ty::Enum(_)
                | Ty::Opaque(_)
        )
    }
}

#[derive(Clone, Debug)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
    /// anonymous object literal `{a: 1}`
    pub anonymous: bool,
}

#[derive(Clone, Debug)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct IfaceDef {
    pub name: String,
    pub methods: Vec<(String, Vec<Ty>, Ty)>,
}

/// vtable for (struct, interface) pair; entries are method FuncIds in the
/// interface's method order.
#[derive(Clone, Debug)]
pub struct VTable {
    pub sid: StructId,
    pub iface: IfaceId,
    pub methods: Vec<FuncId>,
}

#[derive(Clone, Debug)]
pub struct LocalDecl {
    pub name: String,
    pub ty: Ty,
    /// captured by reference by some closure → lives in a heap cell
    pub boxed: bool,
    /// method receiver: the local *is* a pointer to the caller's value
    pub by_ref: bool,
}

#[derive(Clone, Debug)]
pub struct Func {
    pub name: String,
    pub params: Vec<LocalId>,
    pub ret: Ty,
    pub locals: Vec<LocalDecl>,
    pub body: Block,
    /// closure: locals initialised from the environment on entry
    pub captures: Vec<LocalId>,
    pub is_closure: bool,
    /// has a by-ref receiver as first param
    pub is_method: bool,
    /// no observable side effects (used to validate parallel offload)
    pub pure_: bool,
    pub has_defer: bool,
    pub exported: bool,
    /// declaration span (debug info)
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Global {
    pub name: String,
    pub ty: Ty,
}

#[derive(Clone, Debug, Default)]
pub struct Program {
    pub structs: Vec<StructDef>,
    pub enums: Vec<EnumDef>,
    pub ifaces: Vec<IfaceDef>,
    pub vtables: Vec<VTable>,
    pub funcs: Vec<Func>,
    pub globals: Vec<Global>,
    pub entry: FuncId,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub enum Place {
    Local(LocalId),
    Global(GlobalId),
    Field(Box<Place>, usize),
    /// array element: array value, index
    Index(Box<Expr>, Box<Expr>),
    /// map entry
    MapEntry(Box<Expr>, Box<Expr>),
    /// struct field reached through a non-place expression (e.g. element of
    /// an array returned by a call). Address computed from the expression.
    Deref(Box<Expr>),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Let(LocalId, Expr),
    Assign(Place, Expr),
    Expr(Expr),
    If(Expr, Block, Option<Block>),
    /// loop with optional continue-target block (post statement of C-style for)
    Loop {
        cond: Option<Expr>,
        body: Block,
        post: Option<Block>,
    },
    /// iterate over a channel until closed
    ChanLoop {
        chan: Expr,
        var: LocalId,
        body: Block,
    },
    Return(Option<Expr>),
    Break,
    Continue,
    Defer(Expr),
    Spawn(Expr),
    Group(Block),
    Block(Block),
    /// run `body`; the `close` closure runs when it exits (normally, by
    /// return, break or continue)
    Using {
        close: Expr,
        body: Block,
    },
    /// source location of the following statement (debug info)
    Loc(Span),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArithOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Runtime/builtin operations. Argument conventions are documented per
/// variant; the backend maps each to runtime calls or inline code.
#[derive(Clone, Debug, PartialEq)]
pub enum Builtin {
    Print,
    Panic,
    Assert,
    Len,
    ErrorNew,
    ErrorMessage,
    Sync,
    // strings
    StrConcat,
    StrEq,
    StrCmp,
    StrMethod(&'static str),
    // arrays
    ArrayPush,
    ArrayPop,
    ArraySlice,
    ArrayMap,
    ArrayFilter,
    ArrayReduce,
    ArrayForEach,
    ArraySort,
    ArrayReverse,
    ArrayJoin,
    ArrayContains,
    ArrayIndexOf,
    ArraySum,
    ArrayNew,
    /// parallel map over a numeric array with a pure closure (accelerate)
    ArrayParMap,
    // maps
    MapNew,
    MapHas,
    MapDelete,
    MapKeys,
    MapValues,
    MapGet,
    // channels
    ChanSend,
    ChanRecv,
    ChanClose,
    ChanLen,
    // futures
    FutureSpawn,
    FutureAwait,
    // math (f64 → f64 unless noted)
    Math(&'static str),
    // time
    TimeNow,
    TimeSleep,
    // random
    RandomFloat,
    RandomInt,
    RandomSeed,
    // fs
    FsRead,
    FsWrite,
    FsExists,
    // os
    OsArgs,
    OsExit,
    OsEnv,
    // json
    JsonEncode,
    // tensors
    Tensor(&'static str),
    // acceleration
    AccelInfo,
    // http
    Http(&'static str),
    // runtime.gc / runtime.memory
    Gc(&'static str),
    // file handles
    File(&'static str),
    // string conversion
    ToStr,
    ParseInt,
    ParseFloat,
}

#[derive(Clone, Debug)]
pub enum Callee {
    Direct(FuncId),
    Indirect(Box<Expr>),
    /// method call through an interface: (iface value, method index)
    Dynamic(Box<Expr>, usize),
    Builtin(Builtin),
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(i128),
    Float(f64),
    Bool(bool),
    Str(String),
    /// zero / nil value of `ty`
    Zero,
    Local(LocalId),
    Global(GlobalId),
    /// reference to a top-level function as a closure value
    FuncRef(FuncId),
    MakeClosure {
        func: FuncId,
        captures: Vec<LocalId>,
    },
    Call(Callee, Vec<Expr>),
    /// method call with by-ref receiver: function, receiver place, args
    MethodCall(FuncId, Place, Vec<Expr>),
    Unary(crate::hir::UnaryOp, Box<Expr>),
    Arith(ArithOp, Box<Expr>, Box<Expr>),
    Cmp(CmpOp, Box<Expr>, Box<Expr>),
    LogicAnd(Box<Expr>, Box<Expr>),
    LogicOr(Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    /// statements followed by a result expression
    Seq(Vec<Stmt>, Box<Expr>),
    StructLit(Vec<Expr>),
    Field(Box<Expr>, usize),
    TupleLit(Vec<Expr>),
    TupleGet(Box<Expr>, usize),
    ArrayLit(Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Cast(Box<Expr>),
    /// wrap value into Optional
    Some(Box<Expr>),
    /// optional has value?
    IsSome(Box<Expr>),
    /// unwrap optional (checked)
    Unwrap(Box<Expr>),
    /// `a ?? b`
    Coalesce(Box<Expr>, Box<Expr>),
    /// is error/handle null
    IsNull(Box<Expr>),
    /// struct value → interface value
    ToIface(Box<Expr>, usize),
    ChanNew(Option<Box<Expr>>),
    Accelerate {
        mode: u32,
        body: Box<Expr>,
    },
    EnumVal(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub ty: Ty,
}

impl Expr {
    pub fn new(kind: ExprKind, ty: Ty) -> Expr {
        Expr { kind, ty }
    }
    pub fn void() -> Expr {
        Expr::new(ExprKind::Zero, Ty::Void)
    }
}

/// Accelerate modes, shared with the runtime ABI.
pub const ACCEL_AUTO: u32 = 0;
pub const ACCEL_CPU: u32 = 1;
pub const ACCEL_SIMD: u32 = 2;
pub const ACCEL_PARALLEL: u32 = 3;
pub const ACCEL_GPU: u32 = 4;
pub const ACCEL_CUDA: u32 = 5;
pub const ACCEL_GPUX: u32 = 6;

// ------------------------------------------------------------------ display

pub struct TyDisplay<'a>(pub &'a Ty, pub &'a Program);

impl fmt::Display for TyDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let p = self.1;
        match self.0 {
            Ty::Int(i) => write!(f, "{}", i.name()),
            Ty::F32 => write!(f, "float32"),
            Ty::F64 => write!(f, "float64"),
            Ty::Bool => write!(f, "bool"),
            Ty::Str => write!(f, "string"),
            Ty::Void => write!(f, "void"),
            Ty::Array(t) => write!(f, "{}[]", TyDisplay(t, p)),
            Ty::Map(k, v) => write!(f, "map<{}, {}>", TyDisplay(k, p), TyDisplay(v, p)),
            Ty::Struct(s) => write!(f, "{}", p.structs.get(*s).map(|s| s.name.as_str()).unwrap_or("?struct")),
            Ty::Tuple(ts) => {
                write!(f, "(")?;
                for (i, t) in ts.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", TyDisplay(t, p))?;
                }
                write!(f, ")")
            }
            Ty::Func(ps, r) => {
                write!(f, "func(")?;
                for (i, t) in ps.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", TyDisplay(t, p))?;
                }
                write!(f, ")")?;
                if **r != Ty::Void {
                    write!(f, ": {}", TyDisplay(r, p))?;
                }
                Ok(())
            }
            Ty::Optional(t) => write!(f, "{}?", TyDisplay(t, p)),
            Ty::Error => write!(f, "error"),
            Ty::Chan(t) => write!(f, "chan<{}>", TyDisplay(t, p)),
            Ty::Future(t) => write!(f, "future<{}>", TyDisplay(t, p)),
            Ty::Tensor => write!(f, "tensor"),
            Ty::Enum(e) => write!(f, "{}", p.enums.get(*e).map(|s| s.name.as_str()).unwrap_or("?enum")),
            Ty::Iface(i) => write!(f, "{}", p.ifaces.get(*i).map(|s| s.name.as_str()).unwrap_or("?iface")),
            Ty::Opaque(n) => write!(f, "{n}"),
            Ty::Nil => write!(f, "nil"),
            Ty::Never => write!(f, "never"),
        }
    }
}

use proc_macro2::{Span, TokenStream as TokenStream2};
use syn::Type;

use crate::jvm::types::{ArrayElemKind, JvmValType};

// ============================================================================
// Stage 1 Output: Core HIR (Untyped, desugared surface syntax)
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IntSign {
    Positive,
    Negative,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ArithOp {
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LogicOp {
    And,
    Or,
}

pub struct HirCatch {
    pub span: Span,
    pub name: String,
    pub ty: Box<Type>,
    pub body: Vec<HirStmt>,
}

pub enum HirStmt {
    Let {
        span: Span,
        name: String,
        annotated_ty: Option<Box<Type>>,
        init: HirExpr,
    },
    Assign {
        span: Span,
        target: HirLValue,
        value: HirExpr,
    },
    CompoundAssign {
        span: Span,
        target: HirLValue,
        op: ArithOp,
        value: HirExpr,
    },
    If {
        cond: HirExpr,
        then_body: Vec<HirStmt>,
        else_body: Option<Vec<HirStmt>>,
    },
    While {
        cond: HirExpr,
        body: Vec<HirStmt>,
        /// Optional step statements executed at the end of each iteration and
        /// before jumping back on `continue` (used by `for` loop desugaring).
        post: Vec<HirStmt>,
    },
    Try {
        span: Span,
        body: Vec<HirStmt>,
        catches: Vec<HirCatch>,
        finally: Option<Vec<HirStmt>>,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    Return {
        value: Option<HirExpr>,
    },
    Block(Vec<HirStmt>),
    Println {
        arg: Option<HirExpr>,
    },
    JvmRaw {
        code_ident: syn::Ident,
        body: TokenStream2,
    },
    Expr {
        expr: HirExpr,
        has_semi: bool,
    },
    InitField {
        span: Span,
        field: String,
        value: HirExpr,
    },
}

pub enum HirLValue {
    Var {
        span: Span,
        name: String,
    },
    InstanceField {
        span: Span,
        field: String,
    },
    ObjectField {
        span: Span,
        object: Box<HirExpr>,
        field: String,
    },
    ArrayIndex {
        span: Span,
        array: HirExpr,
        index: HirExpr,
    },
}

pub struct HirExpr {
    pub span: Span,
    pub kind: HirExprKind,
}

impl HirExpr {
    pub fn new(span: Span, kind: HirExprKind) -> Self {
        Self { span, kind }
    }
}

pub enum HirExprKind {
    IntLit {
        lit: syn::LitInt,
        sign: IntSign,
    },
    FloatLit(syn::LitFloat),
    BoolLit(bool),
    StrLit(String),
    This,
    Var(String),
    Path(syn::Path),
    InstanceField(String),
    ObjectField {
        object: Box<HirExpr>,
        field: String,
    },
    MethodCall {
        receiver: Box<HirExpr>,
        method: String,
        args: Vec<HirExpr>,
    },
    ArrayIndex {
        array: Box<HirExpr>,
        index: Box<HirExpr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<HirExpr>,
    },
    Binary {
        op: ArithOp,
        left: Box<HirExpr>,
        right: Box<HirExpr>,
    },
    Cmp {
        op: CmpOp,
        left: Box<HirExpr>,
        right: Box<HirExpr>,
    },
    Logic {
        op: LogicOp,
        left: Box<HirExpr>,
        right: Box<HirExpr>,
    },
    Cast {
        expr: Box<HirExpr>,
        ty: Box<Type>,
    },
    IfExpr {
        cond: Box<HirExpr>,
        then_expr: Box<HirExpr>,
        else_expr: Box<HirExpr>,
    },
    Call {
        func: HirCallee,
        args: Vec<HirExpr>,
    },
    NativeBlock(syn::Macro),
    JvmRaw {
        code_ident: syn::Ident,
        ret_ty: Box<Type>,
        body: TokenStream2,
    },
}

pub enum HirCallee {
    Qualified(syn::Path),
    Named(String),
    Builtin(BuiltinCall),
}

pub enum BuiltinCall {
    GetStatic {
        owner: Box<syn::Expr>,
        field: Box<syn::Expr>,
        desc: Box<syn::Expr>,
    },
    PutStatic {
        owner: Box<syn::Expr>,
        field: Box<syn::Expr>,
        desc: Box<syn::Expr>,
        value: Box<HirExpr>,
    },
    GetField {
        obj: Box<HirExpr>,
        owner: Box<syn::Expr>,
        field: Box<syn::Expr>,
        desc: Box<syn::Expr>,
    },
    PutField {
        obj: Box<HirExpr>,
        owner: Box<syn::Expr>,
        field: Box<syn::Expr>,
        desc: Box<syn::Expr>,
        value: Box<HirExpr>,
    },
    NewObject {
        class: Box<syn::Expr>,
    },
    Construct {
        class: Box<syn::Expr>,
        desc: Box<syn::Expr>,
        args: Vec<HirExpr>,
    },
    CheckCast {
        value: Box<HirExpr>,
        class: Box<syn::Expr>,
    },
    InstanceOf {
        value: Box<HirExpr>,
        class: Box<syn::Expr>,
    },
}

// ============================================================================
// Stage 2 Output: Typed IR (All types, slots, casts, and pops resolved)
// ============================================================================

pub(super) enum TirStmt {
    StoreLocal {
        slot: u16,
        ty: JvmValType,
        value: TirExpr,
    },
    ClassFieldSet {
        class_path: TokenStream2,
        field: String,
        object: TirExpr,
        value: TirExpr,
    },
    ArrayStore {
        elem_kind: ArrayElemKind,
        array: TirExpr,
        index: TirExpr,
        value: TirExpr,
    },
    If {
        cond: TirCond,
        then_body: Vec<TirStmt>,
        else_body: Option<Vec<TirStmt>>,
    },
    While {
        cond: TirCond,
        body: Vec<TirStmt>,
        post: Vec<TirStmt>,
    },
    Try {
        body: Vec<TirStmt>,
        catches: Vec<TirCatch>,
        finally: Option<TirFinally>,
    },
    Break,
    Continue,
    Return {
        value: Option<TirExpr>,
        ty: JvmValType,
    },
    Block(Vec<TirStmt>),
    Println {
        arg: Option<TirExpr>,
    },
    JvmRaw {
        code_ident: syn::Ident,
        body: TokenStream2,
    },
    EvalAndDiscard {
        expr: TirExpr,
    },
}

pub(super) struct TirCatch {
    pub(super) slot: u16,
    pub(super) catch_class: TokenStream2,
    pub(super) body: Vec<TirStmt>,
}

pub(super) struct TirFinally {
    pub(super) body: Vec<TirStmt>,
    pub(super) state_slot: u16,
    pub(super) throwable_slot: u16,
    pub(super) return_slot: Option<u16>,
    pub(super) return_ty: JvmValType,
}

pub(super) struct TirExpr {
    pub(super) ty: JvmValType,
    pub(super) kind: TirExprKind,
}

impl TirExpr {
    pub(super) fn new(ty: JvmValType, kind: TirExprKind) -> Self {
        Self { ty, kind }
    }
}

pub(super) enum TirConst {
    Int(i32),
    AutoInt(i64),
    Long(i64),
    Float(f32),
    Double(f64),
    Str(String),
    Null,
}

pub(super) enum TirCastOp {
    Noop,
    I2b,
    I2s,
    I2c,
    I2l,
    I2f,
    I2d,
    L2i,
    L2f,
    L2d,
    F2i,
    F2l,
    F2d,
    D2i,
    D2l,
    D2f,
    CheckCastExpr(TokenStream2),
    DynamicPrimitive { dst: JvmValType, narrow: TirNarrow },
}

#[derive(Clone, Copy)]
pub(super) enum TirNarrow {
    None,
    I2b,
    I2s,
    I2c,
}

pub(super) enum TirExprKind {
    Const(TirConst),
    LoadThis,
    LoadArg(usize),
    LoadLocal(u16),
    RustConst(TokenStream2),
    ExternalRustConst(TokenStream2),
    GetStatic {
        owner: TokenStream2,
        name: String,
        descriptor: TokenStream2,
    },
    StaticFieldGet {
        class_path: TokenStream2,
        field: String,
    },
    StaticFieldSet {
        class_path: TokenStream2,
        field: String,
        value: Box<TirExpr>,
    },
    ClassFieldGet {
        class_path: TokenStream2,
        field: String,
        object: Box<TirExpr>,
    },
    ArrayLoad {
        elem_kind: ArrayElemKind,
        array: Box<TirExpr>,
        index: Box<TirExpr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<TirExpr>,
    },
    Binary {
        op: ArithOp,
        op_ty: JvmValType,
        left: Box<TirExpr>,
        right: Box<TirExpr>,
    },
    Cast {
        expr: Box<TirExpr>,
        cast_op: TirCastOp,
    },
    MaterializeBool(Box<TirCond>),
    IfExpr {
        cond: Box<TirCond>,
        then_expr: Box<TirExpr>,
        else_expr: Box<TirExpr>,
    },
    SiblingCall {
        owner: TokenStream2,
        name: String,
        descriptor: TokenStream2,
        args: Vec<TirExpr>,
    },
    ConstructorCall {
        class: TokenStream2,
        descriptor: TokenStream2,
        args: Vec<TirExpr>,
    },
    NewObjectArray {
        elem_class: TokenStream2,
        len: Box<TirExpr>,
    },
    DynamicEmitCall {
        emit_path: TokenStream2,
        kind_path: TokenStream2,
        descriptor_path: TokenStream2,
        args: Vec<TirExpr>,
    },
    Builtin(TirBuiltin),
    NativeInvoke {
        captures: Vec<TirExpr>,
        invoke_op: TokenStream2,
    },
    JvmRaw {
        code_ident: syn::Ident,
        body: TokenStream2,
    },
}

pub(super) enum TirBuiltin {
    GetStatic {
        owner: Box<syn::Expr>,
        field: Box<syn::Expr>,
        desc: Box<syn::Expr>,
    },
    PutStatic {
        owner: Box<syn::Expr>,
        field: Box<syn::Expr>,
        desc: Box<syn::Expr>,
        value: Box<TirExpr>,
    },
    GetField {
        obj: Box<TirExpr>,
        owner: Box<syn::Expr>,
        field: Box<syn::Expr>,
        desc: Box<syn::Expr>,
    },
    PutField {
        obj: Box<TirExpr>,
        owner: Box<syn::Expr>,
        field: Box<syn::Expr>,
        desc: Box<syn::Expr>,
        value: Box<TirExpr>,
    },
    NewObject {
        class: Box<syn::Expr>,
    },
    Construct {
        class: Box<syn::Expr>,
        desc: Box<syn::Expr>,
        args: Vec<TirExpr>,
    },
    CheckCast {
        value: Box<TirExpr>,
        class: Box<syn::Expr>,
    },
    InstanceOf {
        value: Box<TirExpr>,
        class: Box<syn::Expr>,
    },
}

pub(super) enum TirCond {
    Not(Box<TirCond>),
    And(Box<TirCond>, Box<TirCond>),
    Or(Box<TirCond>, Box<TirCond>),
    Cmp {
        op: CmpOp,
        cmp_ty: JvmValType,
        left: Box<TirExpr>,
        right: Box<TirExpr>,
    },
    Truth(Box<TirExpr>),
}

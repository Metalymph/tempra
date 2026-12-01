//! High-level Intermediate Representation (HIR) for Tempra.
//!
//! The HIR is a simplified and normalized version of the AST,
//! stripped of syntax-only details and tokens, making it easier
//! to perform type checking and lowering to MIR.

pub use tempra_ast::{ImportPathKind, ParameterKind, Visibility};
use tempra_span::Span;

pub struct HirFile {
    pub items: Vec<HirItem>,
    pub top_level_statements: Vec<HirStatement>,
}

impl HirFile {
    /// Whether any function declaration or extend method carries a capability contract.
    /// This only inspects retained syntax, including unused generic templates;
    /// it does not infer capabilities or decide whether a contract is satisfied.
    pub fn contains_capability_contracts(&self) -> bool {
        self.items.iter().any(|item| match item {
            HirItem::Function(function) => {
                function.deny_contract.is_some() || function.pure_span.is_some()
            }
            HirItem::Extend(extension) => extension
                .methods
                .iter()
                .any(|method| method.deny_contract.is_some() || method.pure_span.is_some()),
            _ => false,
        })
    }
}

#[derive(Debug, Clone)]
pub enum HirItem {
    Import(HirImport),
    Function(HirFunction),
    Struct(HirStruct),
    Enum(HirEnum),
    Extend(HirExtend),
    Interface(HirInterface),
}

#[derive(Debug, Clone)]
pub struct HirImport {
    pub span: Span,
    pub path: Vec<String>,
    pub kind: ImportPathKind,
}

#[derive(Debug, Clone)]
pub struct HirGenericParam {
    pub span: Span,
    pub name: String,
    pub constraint: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HirFunction {
    pub span: Span,
    /// Preserved syntax-only deny intent, including specialized clauses.
    /// Canonical capability conversion belongs to the driver.
    pub deny_contract: Option<tempra_ast::DenyContract>,
    /// Preserved `@pure` intent; canonical expansion belongs exclusively to the driver.
    pub pure_span: Option<Span>,
    pub visibility: Visibility,
    pub name: String,
    pub generic_parameters: Vec<HirGenericParam>,
    pub parameters: Vec<HirParameter>,
    pub return_type: Option<HirType>,
    pub is_fallible: bool,
    pub is_extern: bool,
    pub body: Option<HirBlock>,
}

#[derive(Debug, Clone)]
pub struct HirParameter {
    pub span: Span,
    pub name: String,
    pub ty: HirType,
    pub is_inout: bool,
    pub kind: ParameterKind,
}

#[derive(Debug, Clone)]
pub struct HirStruct {
    pub span: Span,
    pub visibility: Visibility,
    pub name: String,
    pub generic_params: Vec<HirGenericParam>,
    pub fields: Vec<HirStructField>,
}

#[derive(Debug, Clone)]
pub struct HirStructField {
    pub span: Span,
    pub visibility: Visibility,
    pub name: String,
    pub ty: HirType,
    pub is_mutable: bool,
    pub default_value: Option<HirExpression>,
}

#[derive(Debug, Clone)]
pub struct HirEnum {
    pub span: Span,
    pub visibility: Visibility,
    pub name: String,
    pub generic_params: Vec<HirGenericParam>,
    pub variants: Vec<HirEnumVariant>,
}

#[derive(Debug, Clone)]
pub struct HirEnumVariant {
    pub span: Span,
    pub name: String,
    pub payload: Vec<HirType>,
}

#[derive(Debug, Clone)]
pub struct HirEnumConstructor {
    pub span: Span,
    pub enum_name: String,
    pub variant_name: String,
    /// Checked semantic arguments; never reconstructed from erased payload types.
    pub type_args: Vec<crate::Type>,
    pub payloads: Vec<HirExpression>,
}

#[derive(Debug, Clone)]
pub struct HirEnumConstructorPattern {
    pub span: Span,
    pub enum_name: String,
    pub variant_name: String,
    pub payloads: Vec<HirPattern>,
}

#[derive(Debug, Clone)]
pub struct HirExtend {
    pub span: Span,
    pub target: HirType,
    pub methods: Vec<HirFunction>,
}

#[derive(Debug, Clone)]
pub enum HirStatement {
    Let(HirLet),
    Var(HirVar),
    Return(Option<HirExpression>),
    Break(Span),
    Continue(Span),
    For(HirFor),
    Expr(HirExpression),
}
impl HirStatement {
    pub fn span(&self) -> Span {
        match self {
            HirStatement::Let(l) => l.span,
            HirStatement::Var(v) => v.span,
            HirStatement::Return(Some(e)) => e.span(),
            HirStatement::Return(None) => Span::new(0, 0), // FIXME: Store span in Return
            HirStatement::Break(span) => *span,
            HirStatement::Continue(span) => *span,
            HirStatement::For(f) => f.span,
            HirStatement::Expr(e) => e.span(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct HirLet {
    pub span: Span,
    pub name: String,
    pub ty: Option<HirType>,
    pub value: HirExpression,
}

#[derive(Debug, Clone)]
pub struct HirVar {
    pub span: Span,
    pub name: String,
    pub ty: Option<HirType>,
    pub value: HirExpression,
}

#[derive(Debug, Clone)]
pub struct HirFor {
    pub span: Span,
    pub binding: String,
    pub iterable: HirExpression,
    pub filter: Option<HirExpression>,
    pub body: HirBlock,
}

#[derive(Debug, Clone)]
pub enum HirExpression {
    Name(Span, String),
    Integer(Span, String),
    Float(Span, String),
    String(Span, String),
    Bool(Span, bool),

    Unary(HirUnary),
    Binary(HirBinary),
    IsType(HirIsTypeExpr),
    IsPattern(HirIsPatternExpr),
    AsOptional(HirAsOptionalExpr),
    AsForced(HirAsForcedExpr),
    Try(HirTryExpr),
    Unwrap(HirUnwrapExpr),

    Call(HirCall),
    Member(HirMember),
    Index(HirIndex),
    Slice(HirSlice),

    Block(HirBlock),
    If(HirIf),
    Match(HirMatch),
    For(HirForExpr),

    Tuple(Span, Vec<HirExpression>),
    Array(Span, Vec<HirExpression>),
    StructLiteral(HirStructLiteral),
    EnumConstructor(HirEnumConstructor),
    Closure(HirClosure),
    Comptime(HirComptimeExpr),
}

impl HirExpression {
    pub fn span(&self) -> Span {
        match self {
            HirExpression::Name(span, _) => *span,
            HirExpression::Integer(span, _) => *span,
            HirExpression::Float(span, _) => *span,
            HirExpression::String(span, _) => *span,
            HirExpression::Bool(span, _) => *span,
            HirExpression::Unary(e) => e.span,
            HirExpression::Binary(e) => e.span,
            HirExpression::IsType(e) => e.span,
            HirExpression::IsPattern(e) => e.span,
            HirExpression::AsOptional(e) => e.span,
            HirExpression::AsForced(e) => e.span,
            HirExpression::Try(e) => e.span,
            HirExpression::Call(e) => e.span,
            HirExpression::Member(e) => e.span,
            HirExpression::Index(e) => e.span,
            HirExpression::Slice(e) => e.span,
            HirExpression::Block(e) => e.span,
            HirExpression::If(e) => e.span,
            HirExpression::Match(e) => e.span,
            HirExpression::For(e) => e.span,
            HirExpression::Tuple(span, _) => *span,
            HirExpression::Array(span, _) => *span,
            HirExpression::StructLiteral(e) => e.span,
            HirExpression::Unwrap(e) => e.span,
            HirExpression::EnumConstructor(e) => e.span,
            HirExpression::Closure(e) => e.span,
            HirExpression::Comptime(e) => e.span,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HirUnary {
    pub span: Span,
    pub op: HirUnaryOp,
    pub expr: Box<HirExpression>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HirUnaryOp {
    Not,
    Negate,
}

#[derive(Debug, Clone)]
pub struct HirBinary {
    pub span: Span,
    pub left: Box<HirExpression>,
    pub op: HirBinaryOp,
    pub right: Box<HirExpression>,
}

#[derive(Debug, Clone)]
pub struct HirIsTypeExpr {
    pub span: Span,
    pub value: Box<HirExpression>,
    pub ty: HirType,
}

#[derive(Debug, Clone)]
pub struct HirIsPatternExpr {
    pub span: Span,
    pub value: Box<HirExpression>,
    pub pattern: HirPattern,
}

#[derive(Debug, Clone)]
pub struct HirAsOptionalExpr {
    pub span: Span,
    pub expr: Box<HirExpression>,
    pub ty: HirType,
}

#[derive(Debug, Clone)]
pub struct HirAsForcedExpr {
    pub span: Span,
    pub expr: Box<HirExpression>,
    pub ty: HirType,
}

#[derive(Debug, Clone)]
pub struct HirTryExpr {
    pub span: Span,
    pub expr: Box<HirExpression>,
}

#[derive(Debug, Clone)]
pub struct HirUnwrapExpr {
    pub span: Span,
    pub expr: Box<HirExpression>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HirBinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Eq,
    NotEq,
    Less,
    LessEq,
    Greater,
    GreaterEq,
    And,
    Or,
    Pipe,
    ShiftRight,
    Assign,
}

#[derive(Debug, Clone)]
pub enum HirCallArgument {
    Positional(HirExpression),
    Named(HirNamedArgument),
}

#[derive(Debug, Clone)]
pub struct HirNamedArgument {
    pub name: String,
    pub value: HirExpression,
}

#[derive(Debug, Clone)]
pub struct HirCall {
    pub span: Span,
    pub callee: Box<HirExpression>,
    pub type_args: Option<Vec<HirType>>,
    pub args: Vec<HirCallArgument>,
    /// Exclusive markers preserved from the source call, indexed by argument.
    pub inout_arguments: Vec<bool>,
}

#[derive(Debug, Clone)]
pub struct HirMember {
    pub span: Span,
    pub object: Box<HirExpression>,
    pub field: String,
}

#[derive(Debug, Clone)]
pub struct HirIndex {
    pub span: Span,
    pub object: Box<HirExpression>,
    pub index: Box<HirExpression>,
}

#[derive(Debug, Clone)]
pub struct HirSlice {
    pub span: Span,
    pub object: Box<HirExpression>,
    pub start: Box<HirExpression>,
    pub end: Box<HirExpression>,
}

#[derive(Debug, Clone)]
pub struct HirIf {
    pub span: Span,
    pub condition: Box<HirExpression>,
    pub then_block: HirBlock,
    pub else_branch: Option<Box<HirExpression>>,
    pub is_comptime: bool,
}

#[derive(Debug, Clone)]
pub struct HirMatch {
    pub span: Span,
    pub value: Box<HirExpression>,
    pub arms: Vec<HirMatchArm>,
    pub is_comptime: bool,
}

#[derive(Debug, Clone)]
pub struct HirComptimeExpr {
    pub span: Span,
    pub expression: Box<HirExpression>,
}

#[derive(Debug, Clone)]
pub struct HirMatchArm {
    pub span: Span,
    pub pattern: HirPattern,
    pub guard: Option<HirExpression>,
    pub value: HirExpression,
    pub is_else: bool,
}

#[derive(Debug, Clone)]
pub struct HirForExpr {
    pub span: Span,
    pub binding: String,
    pub iterable: Box<HirExpression>,
    pub filter: Option<Box<HirExpression>>,
    pub body: HirBlock,
}

#[derive(Debug, Clone)]
pub struct HirStructLiteral {
    pub span: Span,
    pub ty: HirType,
    pub fields: Vec<(String, HirExpression)>,
}

#[derive(Debug, Clone)]
pub struct HirClosure {
    pub span: Span,
    pub captures: Vec<HirCapture>,
    pub parameters: Vec<HirParameter>,
    pub return_type: Option<HirType>,
    pub body: HirBlock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HirCaptureMode {
    Ref,
    Inout,
    Consume,
}

#[derive(Debug, Clone)]
pub enum HirCapture {
    Named(HirCaptureNamed),
    RecursiveSelf(Span),
}

#[derive(Debug, Clone)]
pub struct HirCaptureNamed {
    pub span: Span,
    pub mode: HirCaptureMode,
    pub name: String,
}

impl HirCapture {
    pub fn span(&self) -> Span {
        match self {
            HirCapture::Named(n) => n.span,
            HirCapture::RecursiveSelf(s) => *s,
        }
    }
}

#[derive(Debug, Clone)]
pub enum HirType {
    Named(Span, String),
    Array(Span, Box<HirType>),
    Tuple(Span, Vec<HirType>),
    Apply(Span, Box<HirType>, Vec<HirType>),
    Optional(Span, Box<HirType>),
    Result(Span, Box<HirType>, Box<HirType>),
    Function(Span, Vec<HirType>, Box<HirType>),
    SelfType(Span),
    Projection(Span, Box<HirType>, String),
}

impl HirType {
    pub fn span(&self) -> Span {
        match self {
            HirType::Named(span, _) => *span,
            HirType::Array(span, _) => *span,
            HirType::Tuple(span, _) => *span,
            HirType::Apply(span, _, _) => *span,
            HirType::Optional(span, _) => *span,
            HirType::Result(span, _, _) => *span,
            HirType::Function(span, _, _) => *span,
            HirType::SelfType(span) => *span,
            HirType::Projection(span, _, _) => *span,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HirBlock {
    pub span: Span,
    pub statements: Vec<HirStatement>,
}

#[derive(Debug, Clone)]
pub enum HirPattern {
    Wildcard(Span),
    Identifier(Span, String),
    Literal(Span, Box<HirExpression>),
    EnumCase(Span, String, Vec<HirPattern>),
    Struct(Span, String, Vec<(String, Option<HirPattern>)>),
    Tuple(Span, Vec<HirPattern>),
    EnumConstructor(HirEnumConstructorPattern),
    Or(Span, Vec<HirPattern>),
}

impl HirPattern {
    pub fn span(&self) -> Span {
        match self {
            HirPattern::Wildcard(span) => *span,
            HirPattern::Identifier(span, _) => *span,
            HirPattern::Literal(span, _) => *span,
            HirPattern::EnumCase(span, _, _) => *span,
            HirPattern::Struct(span, _, _) => *span,
            HirPattern::Tuple(span, _) => *span,
            HirPattern::EnumConstructor(e) => e.span,
            HirPattern::Or(span, _) => *span,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HirInterface {
    pub span: Span,
    pub visibility: Visibility,
    pub name: String,
    pub methods: Vec<HirInterfaceMethod>,
    pub associated_types: Vec<HirInterfaceAssociatedType>,
}

#[derive(Debug, Clone)]
pub struct HirInterfaceAssociatedType {
    pub span: Span,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct HirInterfaceMethod {
    pub span: Span,
    pub name: String,
    pub parameters: Vec<HirParameter>,
    pub return_type: HirType,
}

use std::fmt;
use std::rc::Rc;
use tempra_bytecode::function::{FunctionId, SignatureId};

/// A non-owning read-only or exclusive handle to an owner in an active VM frame.
/// No pointer to a frame or `Rc` ownership is kept by the handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmBorrow {
    pub owner_frame: u64,
    pub local_id: tempra_bytecode::function::LocalId,
    /// An exclusive handle permits writes through its captured alias only.
    pub mutable: bool,
    /// Immutable UTF-8 terminal, never eligible for exclusive promotion.
    pub byte_view: bool,
    /// Absolute half-open interval in the owning array or UTF-8 buffer; None for whole-place loans.
    pub range: Option<(usize, usize)>,
    /// Reference into the verified module's exclusive element contracts.
    /// Retained across reborrows and read downgrades; no owned shape is copied.
    pub element: Option<(FunctionId, u32)>,
    /// Optional constant-pool static field path in a frame-owned nominal root.
    pub field: Option<tempra_bytecode::constant::ConstId>,
    /// Index into the root frame's immutable projection arena, if indexed.
    pub indexed: Option<u32>,
}

/// Callable plus ordered captured values. Capture values precede explicit
/// arguments in the synthesized target's parameter list.
#[derive(Debug, Clone, PartialEq)]
pub struct VmClosure {
    pub function_id: FunctionId,
    pub signature_id: SignatureId,
    pub captures: Vec<VmValue>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VmValue {
    Unit,
    Bool(bool),
    Int64(i64),
    UInt64(u64),
    UInt8(u8),
    Float64(f64),
    String(String),
    /// A first-class typed callable; empty captures require no heap allocation.
    Closure(VmClosure),
    /// Non-owning borrow of a local in another active frame.
    BorrowedLocal(VmBorrow),
    /// Read-only view of a live owner slot. This descriptor owns neither the
    /// buffer nor an allocation retaining the frame.
    ReadLoan(VmBorrow),
    /// Immutable module constant, not a frame loan. External boundaries reject this internal descriptor.
    StaticView {
        constant: tempra_bytecode::ConstId,
        start: usize,
        end: usize,
    },
    Enum(String, String, Vec<VmValue>), // enum_name, variant_name, payloads
    Tuple(Vec<VmValue>),
    Array(Rc<Vec<VmValue>>),
    Struct {
        name: String,
        fields: Vec<(String, VmValue)>,
    },
}

impl VmValue {
    pub fn type_name(&self) -> &'static str {
        match self {
            VmValue::Unit => "Unit",
            VmValue::Bool(_) => "Bool",
            VmValue::Int64(_) => "Int64",
            VmValue::UInt64(_) => "UInt64",
            VmValue::UInt8(_) => "UInt8",
            VmValue::Float64(_) => "Float64",
            VmValue::String(_) => "String",
            VmValue::Closure(_) => "Closure",
            VmValue::BorrowedLocal(_) => "BorrowedLocal",
            VmValue::Enum(_, _, _) => "Enum",
            VmValue::Tuple(_) => "Tuple",
            VmValue::Array(_) => "Array",
            VmValue::ReadLoan(_) | VmValue::StaticView { .. } => "Slice",
            VmValue::Struct { .. } => "Struct", // We could return the actual name, but matching the signature is simpler for now
        }
    }
}

impl fmt::Display for VmValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VmValue::Unit => write!(f, "()"),
            VmValue::Bool(b) => write!(f, "{}", b),
            VmValue::Int64(i) => write!(f, "{}", i),
            VmValue::UInt64(u) => write!(f, "{}", u),
            VmValue::UInt8(b) => write!(f, "{}", b),
            VmValue::Float64(v) => write!(f, "{}", v),
            VmValue::String(s) => write!(f, "{:?}", s),
            VmValue::Closure(closure) => write!(f, "<closure @{}>", closure.function_id.0),
            VmValue::BorrowedLocal(handle) => write!(
                f,
                "<borrow frame={} local=${}>",
                handle.owner_frame, handle.local_id.0
            ),
            VmValue::ReadLoan(handle) => write!(
                f,
                "<read loan frame={} local=${} range={:?}>",
                handle.owner_frame, handle.local_id.0, handle.range
            ),
            VmValue::StaticView {
                constant,
                start,
                end,
            } => write!(f, "<static view #{} {}..{}>", constant.0, start, end),
            VmValue::Enum(_e, v, payloads) => {
                if payloads.is_empty() {
                    write!(f, "{}", v)
                } else {
                    write!(f, "{}(", v)?;
                    for (i, p) in payloads.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{}", p)?;
                    }
                    write!(f, ")")
                }
            }
            VmValue::Tuple(elements) => {
                write!(f, "(")?;
                for (i, element) in elements.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", element)?;
                }
                write!(f, ")")
            }
            VmValue::Array(arr) => {
                write!(f, "[")?;
                for (i, v) in arr.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", v)?;
                }
                write!(f, "]")
            }
            VmValue::Struct { name, fields } => {
                write!(f, "{} {{ ", name)?;
                for (i, (fname, fval)) in fields.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}: {}", fname, fval)?;
                }
                write!(f, " }}")
            }
        }
    }
}

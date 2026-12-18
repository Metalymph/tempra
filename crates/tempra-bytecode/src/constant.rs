use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConstId(pub u32);

impl fmt::Display for ConstId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum BytecodeConstant {
    Unit,
    Bool(bool),
    Int64(i64),
    UInt64(u64),
    Float64(f64),
    String(String),
    FieldList(Vec<String>),
    /// Immutable bytes certified by an explicit static producer.
    StaticBytes(String),
    StaticArray(BytecodeStaticArray),
}

/// Homogeneous immutable scalar storage. Empty arrays retain element identity.
#[derive(Debug, Clone, PartialEq)]
pub enum BytecodeStaticArray {
    Bool(Vec<bool>),
    Int64(Vec<i64>),
    UInt64(Vec<u64>),
    UInt8(Vec<u8>),
    Float64(Vec<f64>),
}

impl BytecodeStaticArray {
    pub fn len(&self) -> usize {
        match self {
            Self::Bool(values) => values.len(),
            Self::Int64(values) => values.len(),
            Self::UInt64(values) => values.len(),
            Self::UInt8(values) => values.len(),
            Self::Float64(values) => values.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl fmt::Display for BytecodeConstant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BytecodeConstant::Unit => write!(f, "()"),
            BytecodeConstant::Bool(b) => write!(f, "{}", b),
            BytecodeConstant::Int64(i) => write!(f, "{}", i),
            BytecodeConstant::UInt64(u) => write!(f, "{}", u),
            BytecodeConstant::Float64(v) => write!(f, "{}", v),
            BytecodeConstant::String(s) => write!(f, "{:?}", s),
            BytecodeConstant::FieldList(fs) => write!(f, "fields {:?}", fs),
            BytecodeConstant::StaticBytes(s) => write!(f, "static bytes {:?}", s),
            BytecodeConstant::StaticArray(a) => write!(f, "static array {:?}", a),
        }
    }
}

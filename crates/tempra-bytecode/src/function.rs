use crate::opcode::BytecodeInstr;
use crate::owned_layout::OwnedReadShape;
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionId(pub u32);

impl fmt::Display for FunctionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalId(pub u32);

impl fmt::Display for LocalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Stable index into a module's structurally interned callable signatures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignatureId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BytecodeType {
    Unit,
    Bool,
    Int64,
    UInt64,
    UInt8,
    Float64,
    String,
    /// Verifier-only escape hatch for dynamic types (Enums, Structs, Arrays).
    /// Used when the bytecode verifier doesn't have enough metadata to perform full static type checking
    /// for complex user-defined types.
    Any,
    /// An indirect callable whose full signature is in `BytecodeModule::signatures`.
    Callable(SignatureId),
    /// Internal exclusive slice argument; valid only for direct inout parameters.
    ExclusiveSlice,
    /// Read-only slice descriptor. Return provenance is checked separately.
    ReadSlice,
}

/// Function-valued signature excluding any captured/hidden parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BytecodeSignature {
    pub params: Vec<BytecodeType>,
    pub ret: BytecodeType,
}

impl fmt::Display for BytecodeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BytecodeType::Unit => write!(f, "Unit"),
            BytecodeType::Bool => write!(f, "Bool"),
            BytecodeType::Int64 => write!(f, "Int64"),
            BytecodeType::UInt64 => write!(f, "UInt64"),
            BytecodeType::UInt8 => write!(f, "UInt8"),
            BytecodeType::Float64 => write!(f, "Float64"),
            BytecodeType::String => write!(f, "String"),
            BytecodeType::Any => write!(f, "Any"),
            BytecodeType::Callable(id) => write!(f, "Callable(#{})", id.0),
            BytecodeType::ExclusiveSlice => write!(f, "ExclusiveSlice"),
            BytecodeType::ReadSlice => write!(f, "ReadSlice"),
        }
    }
}

/// Verified return contract. Static refers only to immutable module storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BytecodeReturnProvenance {
    #[default]
    Owned,
    Borrowed(u32),
    Static,
}

impl BytecodeReturnProvenance {
    pub fn borrowed_parameter(self) -> Option<u32> {
        match self {
            Self::Borrowed(index) => Some(index),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BytecodeFunction {
    pub name: String,
    pub params: Vec<BytecodeType>,
    /// Access modes for direct calls, indexed by parameter. An inout parameter
    /// receives a non-owning exclusive frame handle, never an ordinary copy.
    pub inout_params: Vec<bool>,
    /// Exact element type for every exclusive slice parameter (and no other parameter).
    pub exclusive_slice_elements: BTreeMap<u32, OwnedReadShape>,
    /// Exact owned type for each erased (Any) whole-place inout parameter.
    /// Leaf parameters retain their exact BytecodeType instead.
    pub whole_place_contracts: BTreeMap<u32, OwnedReadShape>,
    /// Verified owned, parameter-derived or immutable-module return.
    pub return_provenance: BytecodeReturnProvenance,
    pub ret: BytecodeType,
    pub is_extern: bool,
    pub locals: Vec<BytecodeType>,
    pub max_stack: u32,
    pub code: Vec<BytecodeInstr>,
}

impl BytecodeFunction {
    pub fn new(name: String, params: Vec<BytecodeType>, ret: BytecodeType) -> Self {
        let inout_params = vec![false; params.len()];
        Self {
            name,
            params,
            inout_params,
            exclusive_slice_elements: BTreeMap::new(),
            whole_place_contracts: BTreeMap::new(),
            return_provenance: BytecodeReturnProvenance::Owned,
            ret,
            is_extern: false,
            locals: Vec::new(),
            max_stack: 0,
            code: Vec::new(),
        }
    }
}

use crate::bytecode::BytecodeModule;
use crate::constant::ConstId;
use crate::error::BytecodeError;
use crate::function::{BytecodeFunction, BytecodeType, FunctionId, LocalId, SignatureId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstrOffset(pub usize);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BytecodeInstr {
    // Constants
    ConstUnit,
    ConstBool(bool),
    ConstI64(ConstId),
    ConstU64(ConstId),
    ConstF64(ConstId),
    ConstString(ConstId),
    ConstStaticBytes(ConstId),
    ConstStaticArray(ConstId),

    // Locals
    LoadLocal(LocalId),
    StoreLocal(LocalId),

    // Stack
    Pop,
    Dup,

    // Arithmetic
    AddI64,
    SubI64,
    MulI64,
    DivI64,
    AddU64,
    SubU64,
    MulU64,
    DivU64,
    AddF64,
    SubF64,
    MulF64,
    DivF64,

    // Comparison
    Eq,
    LtI64,
    GtI64,
    LtU64,
    GtU64,
    LtF64,
    GtF64,

    // Bool
    Not,
    And,
    Or,

    // Control flow
    Jump(InstrOffset),
    JumpIfFalse(InstrOffset),
    Return,
    Unreachable,

    // Calls
    Call(FunctionId, u16), // ID, argc
    /// Target function ID, followed by the number of captured values on stack.
    MakeClosure(FunctionId, u16),
    /// The stack contains the callable followed by arguments (left to right).
    CallClosure(SignatureId, u16), // expected signature, argc
    // VM Parity 2B.1e.1: borrowed closure bytecode ISA.
    // BorrowLocal is a *borrow handle*, not LoadLocal (which copies a value).
    // It may only be consumed by a verified MakeClosureRef in 2B.1e.2.
    BorrowLocal(LocalId),
    MakeClosureRef(FunctionId, u16), // target, borrowed capture count
    /// Exclusive borrow handle for an inout capture.
    BorrowLocalMut(LocalId),
    /// Closure with exclusively borrowed mutable capture storage.
    MakeClosureInout(FunctionId, u16),
    /// Bounds on stack (start, end); borrow an array owner or reborrow an incoming view.
    BorrowSliceMut(LocalId),
    /// Index on stack; read an incoming exclusive slice element.
    InoutSliceGet(LocalId),
    /// Index and value on stack; mutate the original owner via an incoming view.
    InoutSliceSet(LocalId),
    InoutSliceLen(LocalId),
    /// Produce a non-owning read view of an exclusive slice parameter.
    ReadInoutSlice(LocalId),
    /// Produce a full read-only loan of an array place, owned or incoming
    /// whole-place inout (no stack operands).
    BorrowReadArray(LocalId),
    /// Borrow the UTF-8 bytes of a frame-owned String local.
    BorrowReadBytes(LocalId),
    /// Full projected array loan: root slot, nominal layout name, static field path.
    BorrowReadFieldArray(LocalId, ConstId, ConstId),
    BorrowReadFieldBytes(LocalId, ConstId, ConstId),
    /// Select an owned nested array through an index and optional nominal suffix.
    ProjectReadIndexArray(ConstId),
    ProjectReadIndexBytes(ConstId),
    /// Read descriptor and bounds on stack; promote to an exclusive direct-call operand.
    BorrowProjectedSliceMut(LocalId),

    // Enum-like
    MakeEnum(ConstId, ConstId, u16), // enum_name, variant_name, payload_count
    Tag,
    Unwrap(ConstId, u16), // variant_name, payload_index

    // Array/Slice
    MakeArray(u16), // count
    MakeTuple(u16), // count
    GetIndex,
    StringScalarAt,
    Slice,
    Len,
    Size,
    /// Retired owning byte-view opcode. Verifiers reject it; id 46 is reserved.
    Bytes,
    ArrayPush,

    // Structs
    MakeStruct(ConstId, ConstId, u16), // name_id, field_list_id, field_count
    GetField(ConstId),                 // field_name_id
    SetField(ConstId),                 // field_name_id

    // Superinstructions
    AddI64LL(LocalId, LocalId), // LoadLocal a; LoadLocal b; AddI64
    AddI64LC(LocalId, ConstId), // LoadLocal a; ConstI64 b; AddI64
}

pub const BYTECODE_OPCODE_COUNT: usize = 74;

impl BytecodeInstr {
    pub fn opcode_id(&self) -> usize {
        match self {
            BytecodeInstr::ConstUnit => 0,
            BytecodeInstr::ConstBool(_) => 1,
            BytecodeInstr::ConstI64(_) => 2,
            BytecodeInstr::ConstU64(_) => 3,
            BytecodeInstr::ConstF64(_) => 4,
            BytecodeInstr::ConstStaticBytes(_) => 72,
            BytecodeInstr::ConstStaticArray(_) => 73,
            BytecodeInstr::ConstString(_) => 5,
            BytecodeInstr::LoadLocal(_) => 6,
            BytecodeInstr::StoreLocal(_) => 7,
            BytecodeInstr::Pop => 8,
            BytecodeInstr::Dup => 9,
            BytecodeInstr::AddI64 => 10,
            BytecodeInstr::SubI64 => 11,
            BytecodeInstr::MulI64 => 12,
            BytecodeInstr::DivI64 => 13,
            BytecodeInstr::AddU64 => 14,
            BytecodeInstr::SubU64 => 15,
            BytecodeInstr::MulU64 => 16,
            BytecodeInstr::DivU64 => 17,
            BytecodeInstr::AddF64 => 18,
            BytecodeInstr::SubF64 => 19,
            BytecodeInstr::MulF64 => 20,
            BytecodeInstr::DivF64 => 21,
            BytecodeInstr::Eq => 22,
            BytecodeInstr::LtI64 => 23,
            BytecodeInstr::GtI64 => 24,
            BytecodeInstr::LtU64 => 25,
            BytecodeInstr::GtU64 => 26,
            BytecodeInstr::LtF64 => 27,
            BytecodeInstr::GtF64 => 28,
            BytecodeInstr::Not => 29,
            BytecodeInstr::And => 30,
            BytecodeInstr::Or => 31,
            BytecodeInstr::Jump(_) => 32,
            BytecodeInstr::JumpIfFalse(_) => 33,
            BytecodeInstr::Return => 34,
            BytecodeInstr::Unreachable => 35,
            BytecodeInstr::Call(_, _) => 36,
            BytecodeInstr::MakeEnum(_, _, _) => 37,
            BytecodeInstr::Tag => 38,
            BytecodeInstr::Unwrap(_, _) => 39,
            BytecodeInstr::MakeArray(_) => 40,
            BytecodeInstr::MakeTuple(_) => 41,
            BytecodeInstr::GetIndex => 42,
            BytecodeInstr::Slice => 43,
            BytecodeInstr::Len => 44,
            BytecodeInstr::Size => 45,
            BytecodeInstr::Bytes => 46,
            BytecodeInstr::MakeStruct(_, _, _) => 47,
            BytecodeInstr::GetField(_) => 48,
            BytecodeInstr::SetField(_) => 49,
            BytecodeInstr::ArrayPush => 50,
            BytecodeInstr::AddI64LL(_, _) => 51,
            BytecodeInstr::AddI64LC(_, _) => 52,
            BytecodeInstr::MakeClosure(_, _) => 53,
            BytecodeInstr::CallClosure(_, _) => 54,
            BytecodeInstr::BorrowLocal(_) => 55,
            BytecodeInstr::MakeClosureRef(_, _) => 56,
            BytecodeInstr::BorrowLocalMut(_) => 57,
            BytecodeInstr::MakeClosureInout(_, _) => 58,
            BytecodeInstr::BorrowSliceMut(_) => 59,
            BytecodeInstr::InoutSliceGet(_) => 60,
            BytecodeInstr::InoutSliceSet(_) => 61,
            BytecodeInstr::InoutSliceLen(_) => 62,
            BytecodeInstr::ReadInoutSlice(_) => 63,
            BytecodeInstr::BorrowReadArray(_) => 64,
            BytecodeInstr::BorrowReadFieldArray(_, _, _) => 65,
            BytecodeInstr::BorrowReadFieldBytes(_, _, _) => 70,
            BytecodeInstr::ProjectReadIndexBytes(_) => 71,
            BytecodeInstr::ProjectReadIndexArray(_) => 66,
            BytecodeInstr::BorrowProjectedSliceMut(_) => 67,
            BytecodeInstr::BorrowReadBytes(_) => 68,
            BytecodeInstr::StringScalarAt => 69,
        }
    }

    pub fn opcode_name(&self) -> &'static str {
        match self {
            BytecodeInstr::ConstUnit => "ConstUnit",
            BytecodeInstr::ConstBool(_) => "ConstBool",
            BytecodeInstr::ConstI64(_) => "ConstI64",
            BytecodeInstr::ConstU64(_) => "ConstU64",
            BytecodeInstr::ConstF64(_) => "ConstF64",
            BytecodeInstr::ConstString(_) => "ConstString",
            BytecodeInstr::ConstStaticBytes(_) => "ConstStaticBytes",
            BytecodeInstr::ConstStaticArray(_) => "ConstStaticArray",
            BytecodeInstr::LoadLocal(_) => "LoadLocal",
            BytecodeInstr::StoreLocal(_) => "StoreLocal",
            BytecodeInstr::Pop => "Pop",
            BytecodeInstr::Dup => "Dup",
            BytecodeInstr::AddI64 => "AddI64",
            BytecodeInstr::SubI64 => "SubI64",
            BytecodeInstr::MulI64 => "MulI64",
            BytecodeInstr::DivI64 => "DivI64",
            BytecodeInstr::AddU64 => "AddU64",
            BytecodeInstr::SubU64 => "SubU64",
            BytecodeInstr::MulU64 => "MulU64",
            BytecodeInstr::DivU64 => "DivU64",
            BytecodeInstr::AddF64 => "AddF64",
            BytecodeInstr::SubF64 => "SubF64",
            BytecodeInstr::MulF64 => "MulF64",
            BytecodeInstr::DivF64 => "DivF64",
            BytecodeInstr::Eq => "Eq",
            BytecodeInstr::LtI64 => "LtI64",
            BytecodeInstr::GtI64 => "GtI64",
            BytecodeInstr::LtU64 => "LtU64",
            BytecodeInstr::GtU64 => "GtU64",
            BytecodeInstr::LtF64 => "LtF64",
            BytecodeInstr::GtF64 => "GtF64",
            BytecodeInstr::Not => "Not",
            BytecodeInstr::And => "And",
            BytecodeInstr::Or => "Or",
            BytecodeInstr::Jump(_) => "Jump",
            BytecodeInstr::JumpIfFalse(_) => "JumpIfFalse",
            BytecodeInstr::Return => "Return",
            BytecodeInstr::Unreachable => "Unreachable",
            BytecodeInstr::Call(_, _) => "Call",
            BytecodeInstr::MakeEnum(_, _, _) => "MakeEnum",
            BytecodeInstr::Tag => "Tag",
            BytecodeInstr::Unwrap(_, _) => "Unwrap",
            BytecodeInstr::MakeArray(_) => "MakeArray",
            BytecodeInstr::MakeTuple(_) => "MakeTuple",
            BytecodeInstr::GetIndex => "GetIndex",
            BytecodeInstr::StringScalarAt => "StringScalarAt",
            BytecodeInstr::Slice => "Slice",
            BytecodeInstr::Len => "Len",
            BytecodeInstr::Size => "Size",
            BytecodeInstr::Bytes => "Bytes",
            BytecodeInstr::MakeStruct(_, _, _) => "MakeStruct",
            BytecodeInstr::GetField(_) => "GetField",
            BytecodeInstr::SetField(_) => "SetField",
            BytecodeInstr::ArrayPush => "ArrayPush",
            BytecodeInstr::AddI64LL(_, _) => "AddI64LL",
            BytecodeInstr::AddI64LC(_, _) => "AddI64LC",
            BytecodeInstr::MakeClosure(_, _) => "MakeClosure",
            BytecodeInstr::CallClosure(_, _) => "CallClosure",
            BytecodeInstr::BorrowLocal(_) => "BorrowLocal",
            BytecodeInstr::MakeClosureRef(_, _) => "MakeClosureRef",
            BytecodeInstr::BorrowLocalMut(_) => "BorrowLocalMut",
            BytecodeInstr::MakeClosureInout(_, _) => "MakeClosureInout",
            BytecodeInstr::BorrowSliceMut(_) => "BorrowSliceMut",
            BytecodeInstr::InoutSliceGet(_) => "InoutSliceGet",
            BytecodeInstr::InoutSliceSet(_) => "InoutSliceSet",
            BytecodeInstr::InoutSliceLen(_) => "InoutSliceLen",
            BytecodeInstr::ReadInoutSlice(_) => "ReadInoutSlice",
            BytecodeInstr::BorrowReadArray(_) => "BorrowReadArray",
            BytecodeInstr::BorrowReadBytes(_) => "BorrowReadBytes",
            BytecodeInstr::BorrowReadFieldArray(_, _, _) => "BorrowReadFieldArray",
            BytecodeInstr::BorrowReadFieldBytes(_, _, _) => "BorrowReadFieldBytes",
            BytecodeInstr::ProjectReadIndexBytes(_) => "ProjectReadIndexBytes",
            BytecodeInstr::ProjectReadIndexArray(_) => "ProjectReadIndexArray",
            BytecodeInstr::BorrowProjectedSliceMut(_) => "BorrowProjectedSliceMut",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackEffect {
    pub pops: u16,
    pub pushes: u16,
}

pub fn stack_effect(
    instr: &BytecodeInstr,
    module: &BytecodeModule,
    func: &BytecodeFunction,
) -> Result<StackEffect, BytecodeError> {
    let effect = match instr {
        BytecodeInstr::ConstUnit
        | BytecodeInstr::ConstBool(_)
        | BytecodeInstr::ConstI64(_)
        | BytecodeInstr::ConstU64(_)
        | BytecodeInstr::ConstF64(_)
        | BytecodeInstr::ConstString(_)
        | BytecodeInstr::ConstStaticBytes(_)
        | BytecodeInstr::ConstStaticArray(_) => StackEffect { pops: 0, pushes: 1 },
        BytecodeInstr::LoadLocal(_) => StackEffect { pops: 0, pushes: 1 },
        BytecodeInstr::StoreLocal(_) => StackEffect { pops: 1, pushes: 0 },
        BytecodeInstr::Pop => StackEffect { pops: 1, pushes: 0 },
        BytecodeInstr::Dup => StackEffect { pops: 1, pushes: 2 },
        BytecodeInstr::AddI64
        | BytecodeInstr::SubI64
        | BytecodeInstr::MulI64
        | BytecodeInstr::DivI64
        | BytecodeInstr::AddU64
        | BytecodeInstr::SubU64
        | BytecodeInstr::MulU64
        | BytecodeInstr::DivU64
        | BytecodeInstr::AddF64
        | BytecodeInstr::SubF64
        | BytecodeInstr::MulF64
        | BytecodeInstr::DivF64 => StackEffect { pops: 2, pushes: 1 },
        BytecodeInstr::Eq
        | BytecodeInstr::LtI64
        | BytecodeInstr::GtI64
        | BytecodeInstr::LtU64
        | BytecodeInstr::GtU64
        | BytecodeInstr::LtF64
        | BytecodeInstr::GtF64
        | BytecodeInstr::And
        | BytecodeInstr::Or => StackEffect { pops: 2, pushes: 1 },
        BytecodeInstr::Not => StackEffect { pops: 1, pushes: 1 },
        BytecodeInstr::Jump(_) => StackEffect { pops: 0, pushes: 0 },
        BytecodeInstr::JumpIfFalse(_) => StackEffect { pops: 1, pushes: 0 },
        BytecodeInstr::Unreachable => StackEffect { pops: 0, pushes: 0 },
        BytecodeInstr::Return => {
            let pops = if func.ret == BytecodeType::Unit { 0 } else { 1 };
            StackEffect { pops, pushes: 0 }
        }
        BytecodeInstr::MakeClosure(id, capture_count) => {
            let target = module
                .functions
                .get(id.0 as usize)
                .ok_or(BytecodeError::InvalidFunctionId(*id))?;
            if *capture_count as usize > target.params.len() {
                return Err(BytecodeError::Message(format!(
                    "closure capture count {} exceeds function parameter count {}",
                    capture_count,
                    target.params.len()
                )));
            }
            StackEffect {
                pops: *capture_count,
                pushes: 1,
            }
        }
        BytecodeInstr::BorrowSliceMut(_) => StackEffect { pops: 2, pushes: 1 },
        BytecodeInstr::InoutSliceGet(_) => StackEffect { pops: 1, pushes: 1 },
        BytecodeInstr::InoutSliceSet(_) => StackEffect { pops: 2, pushes: 0 },
        BytecodeInstr::InoutSliceLen(_) => StackEffect { pops: 0, pushes: 1 },
        BytecodeInstr::ReadInoutSlice(_) => StackEffect { pops: 2, pushes: 1 },
        BytecodeInstr::ProjectReadIndexArray(_) | BytecodeInstr::ProjectReadIndexBytes(_) => {
            StackEffect { pops: 2, pushes: 1 }
        }
        BytecodeInstr::BorrowProjectedSliceMut(_) => StackEffect { pops: 3, pushes: 1 },
        BytecodeInstr::BorrowReadArray(id)
        | BytecodeInstr::BorrowReadBytes(id)
        | BytecodeInstr::BorrowReadFieldArray(id, _, _)
        | BytecodeInstr::BorrowReadFieldBytes(id, _, _) => {
            if id.0 as usize >= func.locals.len() {
                return Err(BytecodeError::Message(format!(
                    "read array owner local ${} is out of bounds",
                    id.0
                )));
            }
            StackEffect { pops: 0, pushes: 1 }
        }
        BytecodeInstr::BorrowLocal(id) | BytecodeInstr::BorrowLocalMut(id) => {
            if id.0 as usize >= func.locals.len() {
                return Err(BytecodeError::Message(format!(
                    "borrowed local ${} is out of bounds",
                    id.0
                )));
            }
            StackEffect { pops: 0, pushes: 1 }
        }
        BytecodeInstr::MakeClosureRef(target_id, capture_count)
        | BytecodeInstr::MakeClosureInout(target_id, capture_count) => {
            let target = module
                .functions
                .get(target_id.0 as usize)
                .ok_or(BytecodeError::InvalidFunctionId(*target_id))?;
            if usize::from(*capture_count) > target.params.len() {
                return Err(BytecodeError::Message(format!(
                    "borrowed closure has {} captures but target accepts {} parameters",
                    capture_count,
                    target.params.len()
                )));
            }
            StackEffect {
                pops: *capture_count,
                pushes: 1,
            }
        }
        BytecodeInstr::CallClosure(signature_id, argc) => {
            let signature = module
                .signatures
                .get(signature_id.0 as usize)
                .ok_or_else(|| {
                    BytecodeError::Message(format!(
                        "invalid callable signature ID #{}",
                        signature_id.0
                    ))
                })?;
            if usize::from(*argc) != signature.params.len() {
                return Err(BytecodeError::Message(format!(
                    "closure arity mismatch: expected {}, found {}",
                    signature.params.len(),
                    argc
                )));
            }
            let pops = argc
                .checked_add(1)
                .ok_or_else(|| BytecodeError::Message("too many indirect-call operands".into()))?;
            StackEffect {
                pops,
                pushes: u16::from(signature.ret != BytecodeType::Unit),
            }
        }
        BytecodeInstr::Call(id, argc) => {
            let target = module
                .functions
                .get(id.0 as usize)
                .ok_or(BytecodeError::InvalidFunctionId(*id))?;
            StackEffect {
                pops: *argc,
                pushes: if target.ret == BytecodeType::Unit {
                    0
                } else {
                    1
                },
            }
        }
        BytecodeInstr::MakeEnum(_name, _variant, argc) => StackEffect {
            pops: *argc,
            pushes: 1,
        },
        BytecodeInstr::Tag => StackEffect { pops: 1, pushes: 1 },
        BytecodeInstr::Unwrap(_variant, _idx) => StackEffect { pops: 1, pushes: 1 },
        BytecodeInstr::MakeArray(count) => StackEffect {
            pops: *count,
            pushes: 1,
        },
        BytecodeInstr::MakeTuple(count) => StackEffect {
            pops: *count,
            pushes: 1,
        },
        BytecodeInstr::GetIndex | BytecodeInstr::StringScalarAt => {
            StackEffect { pops: 2, pushes: 1 }
        }
        BytecodeInstr::Slice => StackEffect { pops: 3, pushes: 1 },
        BytecodeInstr::Len => StackEffect { pops: 1, pushes: 1 },
        BytecodeInstr::Size => StackEffect { pops: 1, pushes: 1 },
        BytecodeInstr::Bytes => StackEffect { pops: 1, pushes: 1 },
        BytecodeInstr::ArrayPush => StackEffect { pops: 2, pushes: 1 },
        BytecodeInstr::MakeStruct(_name, _fields, count) => StackEffect {
            pops: *count,
            pushes: 1,
        },
        BytecodeInstr::GetField(_) => StackEffect { pops: 1, pushes: 1 },
        BytecodeInstr::SetField(_) => StackEffect { pops: 2, pushes: 1 },
        BytecodeInstr::AddI64LL(_, _) | BytecodeInstr::AddI64LC(_, _) => {
            StackEffect { pops: 0, pushes: 1 }
        }
    };
    Ok(effect)
}

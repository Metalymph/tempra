use crate::bytecode::BytecodeModule;
use crate::constant::{BytecodeConstant, BytecodeStaticArray, ConstId};
use crate::function::{
    BytecodeFunction, BytecodeReturnProvenance, BytecodeSignature, BytecodeType, FunctionId,
    LocalId, SignatureId,
};
use crate::opcode::{BytecodeInstr, InstrOffset};
use crate::owned_layout::{OwnedReadShape, MAX_OWNED_LAYOUT_DEPTH};
use crate::verify::verify_module;
use std::fmt;
use std::io::{self, Read, Write};

#[derive(Debug, PartialEq)]
pub enum BytecodeSerializeError {
    InvalidMagic,
    UnsupportedVersion,
    UnexpectedEof,
    InvalidTag,
    Utf8Error,
    TrailingBytes,
    VerifyError(crate::verify::BytecodeVerifyError),
    IoError(String),
    Message(String),
}

impl fmt::Display for BytecodeSerializeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BytecodeSerializeError::InvalidMagic => write!(f, "Invalid magic number"),
            BytecodeSerializeError::UnsupportedVersion => write!(f, "Unsupported format version"),
            BytecodeSerializeError::UnexpectedEof => write!(f, "Unexpected end of file"),
            BytecodeSerializeError::InvalidTag => write!(f, "Invalid enum tag"),
            BytecodeSerializeError::Utf8Error => write!(f, "Invalid UTF-8 sequence"),
            BytecodeSerializeError::TrailingBytes => write!(f, "Trailing bytes after decode"),
            BytecodeSerializeError::VerifyError(e) => write!(f, "Verification error: {}", e),
            BytecodeSerializeError::IoError(e) => write!(f, "IO error: {}", e),
            BytecodeSerializeError::Message(m) => write!(f, "{}", m),
        }
    }
}

impl std::error::Error for BytecodeSerializeError {}

impl From<io::Error> for BytecodeSerializeError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            BytecodeSerializeError::UnexpectedEof
        } else {
            BytecodeSerializeError::IoError(e.to_string())
        }
    }
}

impl From<std::string::FromUtf8Error> for BytecodeSerializeError {
    fn from(_: std::string::FromUtf8Error) -> Self {
        BytecodeSerializeError::Utf8Error
    }
}

impl From<crate::verify::BytecodeVerifyError> for BytecodeSerializeError {
    fn from(e: crate::verify::BytecodeVerifyError) -> Self {
        BytecodeSerializeError::VerifyError(e)
    }
}

const MAGIC: &[u8; 4] = b"TMBC";
// v10: LoadLocal materializes values; raw handle copies are no longer legal.
// v16: exact exclusive-slice element contracts.
// v17: exact erased whole-place inout contracts.
const FORMAT_VERSION: u32 = 26;

#[derive(Debug, Clone, PartialEq)]
pub struct BytecodeCacheHeader {
    pub format_version: u32,
    pub compiler_fingerprint: String,
    pub source_hash: [u8; 32],
    pub language_version: String,
    pub stdlib_abi_version: String,
}

impl Default for BytecodeCacheHeader {
    fn default() -> Self {
        Self {
            format_version: FORMAT_VERSION,
            compiler_fingerprint: "unknown".to_string(),
            source_hash: [0; 32],
            language_version: "0.1.0".to_string(),
            stdlib_abi_version: "0.1.0".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BytecodeCacheArtifact {
    pub header: BytecodeCacheHeader,
    pub module: BytecodeModule,
}

// --- Encoding ---

pub fn encode_module(module: &BytecodeModule) -> Result<Vec<u8>, BytecodeSerializeError> {
    let artifact = BytecodeCacheArtifact {
        header: BytecodeCacheHeader::default(),
        module: module.clone(),
    };
    encode_artifact(&artifact)
}

pub fn encode_artifact(
    artifact: &BytecodeCacheArtifact,
) -> Result<Vec<u8>, BytecodeSerializeError> {
    let mut buf = Vec::new();

    // Magic
    buf.write_all(MAGIC)?;

    // Header
    write_u32(&mut buf, artifact.header.format_version)?;
    write_string(&mut buf, &artifact.header.compiler_fingerprint)?;
    buf.write_all(&artifact.header.source_hash)?;
    write_string(&mut buf, &artifact.header.language_version)?;
    write_string(&mut buf, &artifact.header.stdlib_abi_version)?;

    // Module
    write_u32(&mut buf, artifact.module.version)?;

    // Constants
    write_u32(&mut buf, artifact.module.constants.len() as u32)?;
    for c in &artifact.module.constants {
        match c {
            BytecodeConstant::Unit => buf.write_all(&[0])?,
            BytecodeConstant::Bool(b) => {
                buf.write_all(&[1])?;
                buf.write_all(&[*b as u8])?;
            }
            BytecodeConstant::Int64(i) => {
                buf.write_all(&[2])?;
                write_i64(&mut buf, *i)?;
            }
            BytecodeConstant::UInt64(u) => {
                buf.write_all(&[3])?;
                write_u64(&mut buf, *u)?;
            }
            BytecodeConstant::Float64(f) => {
                buf.write_all(&[4])?;
                write_u64(&mut buf, f.to_bits())?;
            }
            BytecodeConstant::String(s) => {
                buf.write_all(&[5])?;
                write_string(&mut buf, s)?;
            }
            BytecodeConstant::StaticBytes(s) => {
                buf.write_all(&[7])?;
                write_string(&mut buf, s)?;
            }
            BytecodeConstant::StaticArray(array) => {
                buf.write_all(&[8])?;
                let count = u32::try_from(array.len()).map_err(|_| {
                    BytecodeSerializeError::Message("static array too large".into())
                })?;
                let kind = match array {
                    BytecodeStaticArray::Bool(_) => 0,
                    BytecodeStaticArray::Int64(_) => 1,
                    BytecodeStaticArray::UInt64(_) => 2,
                    BytecodeStaticArray::UInt8(_) => 3,
                    BytecodeStaticArray::Float64(_) => 4,
                };
                buf.write_all(&[kind])?;
                write_u32(&mut buf, count)?;
                match array {
                    BytecodeStaticArray::Bool(v) => {
                        for value in v {
                            buf.write_all(&[u8::from(*value)])?;
                        }
                    }
                    BytecodeStaticArray::Int64(v) => {
                        for value in v {
                            write_i64(&mut buf, *value)?;
                        }
                    }
                    BytecodeStaticArray::UInt64(v) => {
                        for value in v {
                            write_u64(&mut buf, *value)?;
                        }
                    }
                    BytecodeStaticArray::UInt8(v) => buf.write_all(v)?,
                    BytecodeStaticArray::Float64(v) => {
                        for value in v {
                            write_u64(&mut buf, value.to_bits())?;
                        }
                    }
                }
            }
            BytecodeConstant::FieldList(fs) => {
                buf.write_all(&[6])?;
                write_u32(&mut buf, fs.len() as u32)?;
                for f in fs {
                    write_string(&mut buf, f)?;
                }
            }
        }
    }

    // Callable signatures precede functions because function param/local types
    // may refer to signature IDs. Signatures are emitted in canonical interning order.
    write_u32(&mut buf, artifact.module.signatures.len() as u32)?;
    for signature in &artifact.module.signatures {
        write_u32(&mut buf, signature.params.len() as u32)?;
        for param in &signature.params {
            write_type(&mut buf, param)?;
        }
        write_type(&mut buf, &signature.ret)?;
    }

    // Functions
    write_u32(&mut buf, artifact.module.functions.len() as u32)?;
    for f in &artifact.module.functions {
        write_string(&mut buf, &f.name)?;

        write_u32(&mut buf, f.params.len() as u32)?;
        for p in &f.params {
            write_type(&mut buf, p)?;
        }
        if f.inout_params.len() != f.params.len() {
            return Err(BytecodeSerializeError::Message(
                "inout access flags must match function arity".into(),
            ));
        }
        for access in &f.inout_params {
            buf.write_all(&[u8::from(*access)])?;
        }

        write_u32(&mut buf, f.exclusive_slice_elements.len() as u32)?;
        for (parameter, element) in &f.exclusive_slice_elements {
            write_u32(&mut buf, *parameter)?;
            write_owned_shape(&mut buf, element, 0)?;
        }

        write_u32(&mut buf, f.whole_place_contracts.len() as u32)?;
        for (parameter, shape) in &f.whole_place_contracts {
            write_u32(&mut buf, *parameter)?;
            write_owned_shape(&mut buf, shape, 0)?;
        }

        write_type(&mut buf, &f.ret)?;
        match f.return_provenance {
            BytecodeReturnProvenance::Owned => buf.write_all(&[0])?,
            BytecodeReturnProvenance::Static => buf.write_all(&[2])?,
            BytecodeReturnProvenance::Borrowed(parameter) => {
                buf.write_all(&[1])?;
                write_u32(&mut buf, parameter)?;
            }
        }

        write_u32(&mut buf, f.locals.len() as u32)?;
        for l in &f.locals {
            write_type(&mut buf, l)?;
        }

        write_u32(&mut buf, f.max_stack)?;

        write_u32(&mut buf, f.code.len() as u32)?;
        for instr in &f.code {
            write_instr(&mut buf, instr)?;
        }
    }

    // Concrete owned layouts, in canonical name/field order.
    write_u32(&mut buf, artifact.module.owned_struct_layouts.len() as u32)?;
    for (name, fields) in &artifact.module.owned_struct_layouts {
        write_string(&mut buf, name)?;
        write_u32(&mut buf, fields.len() as u32)?;
        for (field, shape) in fields {
            write_string(&mut buf, field)?;
            write_owned_shape(&mut buf, shape, 0)?;
        }
    }
    write_u32(&mut buf, artifact.module.owned_enum_layouts.len() as u32)?;
    for (name, variants) in &artifact.module.owned_enum_layouts {
        write_string(&mut buf, name)?;
        write_u32(&mut buf, variants.len() as u32)?;
        for (variant, payloads) in variants {
            write_string(&mut buf, variant)?;
            write_u32(&mut buf, payloads.len() as u32)?;
            for shape in payloads {
                write_owned_shape(&mut buf, shape, 0)?;
            }
        }
    }
    Ok(buf)
}

fn write_owned_shape(w: &mut impl Write, shape: &OwnedReadShape, depth: usize) -> io::Result<()> {
    use OwnedReadShape::*;
    if depth >= MAX_OWNED_LAYOUT_DEPTH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "owned layout nesting exceeds limit",
        ));
    }
    let tag = match shape {
        Unit => 0,
        Bool => 1,
        Int64 => 2,
        UInt64 => 3,
        UInt8 => 4,
        Float64 => 5,
        String => 6,
        Array(_) => 7,
        Tuple(_) => 8,
        Option(_) => 9,
        Result(_, _) => 10,
        Struct(_) => 11,
        Enum(_) => 12,
    };
    w.write_all(&[tag])?;
    match shape {
        Array(inner) | Option(inner) => write_owned_shape(w, inner, depth + 1)?,
        Tuple(elements) => {
            write_u32(w, elements.len() as u32)?;
            for element in elements {
                write_owned_shape(w, element, depth + 1)?;
            }
        }
        Result(ok, err) => {
            write_owned_shape(w, ok, depth + 1)?;
            write_owned_shape(w, err, depth + 1)?;
        }
        Struct(name) | Enum(name) => write_string(w, name)?,
        _ => {}
    }
    Ok(())
}

fn write_u32(w: &mut impl Write, v: u32) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

fn write_u64(w: &mut impl Write, v: u64) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

fn write_i64(w: &mut impl Write, v: i64) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

fn write_string(w: &mut impl Write, s: &str) -> io::Result<()> {
    let bytes = s.as_bytes();
    write_u32(w, bytes.len() as u32)?;
    w.write_all(bytes)
}

fn write_type(w: &mut impl Write, ty: &BytecodeType) -> io::Result<()> {
    let tag = match ty {
        BytecodeType::Unit => 0,
        BytecodeType::Bool => 1,
        BytecodeType::Int64 => 2,
        BytecodeType::UInt64 => 3,
        BytecodeType::Float64 => 4,
        BytecodeType::String => 5,
        BytecodeType::Any => 6,
        BytecodeType::UInt8 => 7,
        BytecodeType::Callable(_) => 8,
        BytecodeType::ExclusiveSlice => 9,
        BytecodeType::ReadSlice => 10,
    };
    w.write_all(&[tag])?;
    if let BytecodeType::Callable(id) = ty {
        write_u32(w, id.0)?;
    }
    Ok(())
}

fn write_instr(w: &mut impl Write, instr: &BytecodeInstr) -> io::Result<()> {
    match instr {
        BytecodeInstr::ConstUnit => w.write_all(&[0]),
        BytecodeInstr::ConstBool(b) => w.write_all(&[1, *b as u8]),
        BytecodeInstr::ConstI64(id) => {
            w.write_all(&[2])?;
            write_u32(w, id.0)
        }
        BytecodeInstr::ConstU64(id) => {
            w.write_all(&[3])?;
            write_u32(w, id.0)
        }
        BytecodeInstr::ConstF64(id) => {
            w.write_all(&[4])?;
            write_u32(w, id.0)
        }
        BytecodeInstr::ConstStaticArray(id) => {
            w.write_all(&[73])?;
            write_u32(w, id.0)
        }
        BytecodeInstr::ConstStaticBytes(id) => {
            w.write_all(&[72])?;
            write_u32(w, id.0)
        }
        BytecodeInstr::ConstString(id) => {
            w.write_all(&[5])?;
            write_u32(w, id.0)
        }
        BytecodeInstr::LoadLocal(id) => {
            w.write_all(&[6])?;
            write_u32(w, id.0)
        }
        BytecodeInstr::StoreLocal(id) => {
            w.write_all(&[7])?;
            write_u32(w, id.0)
        }
        BytecodeInstr::Pop => w.write_all(&[8]),
        BytecodeInstr::Dup => w.write_all(&[9]),
        BytecodeInstr::AddI64 => w.write_all(&[10]),
        BytecodeInstr::SubI64 => w.write_all(&[11]),
        BytecodeInstr::MulI64 => w.write_all(&[12]),
        BytecodeInstr::DivI64 => w.write_all(&[13]),
        BytecodeInstr::AddU64 => w.write_all(&[14]),
        BytecodeInstr::SubU64 => w.write_all(&[15]),
        BytecodeInstr::MulU64 => w.write_all(&[16]),
        BytecodeInstr::DivU64 => w.write_all(&[17]),
        BytecodeInstr::AddF64 => w.write_all(&[18]),
        BytecodeInstr::SubF64 => w.write_all(&[19]),
        BytecodeInstr::MulF64 => w.write_all(&[20]),
        BytecodeInstr::DivF64 => w.write_all(&[21]),
        BytecodeInstr::Eq => w.write_all(&[22]),
        BytecodeInstr::LtI64 => w.write_all(&[23]),
        BytecodeInstr::GtI64 => w.write_all(&[24]),
        BytecodeInstr::LtU64 => w.write_all(&[25]),
        BytecodeInstr::GtU64 => w.write_all(&[26]),
        BytecodeInstr::LtF64 => w.write_all(&[27]),
        BytecodeInstr::GtF64 => w.write_all(&[28]),
        BytecodeInstr::Not => w.write_all(&[29]),
        BytecodeInstr::And => w.write_all(&[30]),
        BytecodeInstr::Or => w.write_all(&[31]),
        BytecodeInstr::Jump(off) => {
            w.write_all(&[32])?;
            write_u32(w, off.0 as u32)
        }
        BytecodeInstr::JumpIfFalse(off) => {
            w.write_all(&[33])?;
            write_u32(w, off.0 as u32)
        }
        BytecodeInstr::Return => w.write_all(&[34]),
        BytecodeInstr::Unreachable => w.write_all(&[35]),
        BytecodeInstr::BorrowLocal(id) => {
            w.write_all(&[55])?;
            write_u32(w, id.0)
        }
        BytecodeInstr::MakeClosureRef(target, captures) => {
            w.write_all(&[56])?;
            write_u32(w, target.0)?;
            w.write_all(&captures.to_le_bytes())
        }
        BytecodeInstr::BorrowLocalMut(id) => {
            w.write_all(&[57])?;
            write_u32(w, id.0)
        }
        BytecodeInstr::BorrowSliceMut(id)
        | BytecodeInstr::BorrowProjectedSliceMut(id)
        | BytecodeInstr::InoutSliceGet(id)
        | BytecodeInstr::InoutSliceSet(id)
        | BytecodeInstr::InoutSliceLen(id)
        | BytecodeInstr::ReadInoutSlice(id)
        | BytecodeInstr::BorrowReadArray(id)
        | BytecodeInstr::BorrowReadBytes(id) => {
            w.write_all(&[instr.opcode_id() as u8])?;
            write_u32(w, id.0)
        }
        BytecodeInstr::BorrowReadFieldArray(local, owner, field)
        | BytecodeInstr::BorrowReadFieldBytes(local, owner, field) => {
            w.write_all(&[instr.opcode_id() as u8])?;
            write_u32(w, local.0)?;
            write_u32(w, owner.0)?;
            write_u32(w, field.0)
        }
        BytecodeInstr::ProjectReadIndexArray(suffix)
        | BytecodeInstr::ProjectReadIndexBytes(suffix) => {
            w.write_all(&[instr.opcode_id() as u8])?;
            write_u32(w, suffix.0)
        }
        BytecodeInstr::MakeClosureInout(target, captures) => {
            w.write_all(&[58])?;
            write_u32(w, target.0)?;
            w.write_all(&captures.to_le_bytes())
        }
        BytecodeInstr::MakeClosure(id, captures) => {
            w.write_all(&[53])?;
            write_u32(w, id.0)?;
            w.write_all(&captures.to_le_bytes())
        }
        BytecodeInstr::CallClosure(signature_id, argc) => {
            w.write_all(&[54])?;
            write_u32(w, signature_id.0)?;
            w.write_all(&argc.to_le_bytes())
        }
        BytecodeInstr::Call(id, argc) => {
            w.write_all(&[36])?;
            write_u32(w, id.0)?;
            w.write_all(&argc.to_le_bytes())
        }
        BytecodeInstr::MakeEnum(enum_id, variant_id, count) => {
            w.write_all(&[37])?;
            write_u32(w, enum_id.0)?;
            write_u32(w, variant_id.0)?;
            w.write_all(&count.to_le_bytes())
        }
        BytecodeInstr::Tag => w.write_all(&[38]),
        BytecodeInstr::Unwrap(variant_id, idx) => {
            w.write_all(&[39])?;
            write_u32(w, variant_id.0)?;
            w.write_all(&idx.to_le_bytes())
        }
        BytecodeInstr::MakeArray(count) => {
            w.write_all(&[40])?;
            w.write_all(&count.to_le_bytes())
        }
        BytecodeInstr::MakeTuple(count) => {
            w.write_all(&[41])?;
            w.write_all(&count.to_le_bytes())
        }
        BytecodeInstr::GetIndex => w.write_all(&[42]),
        BytecodeInstr::StringScalarAt => w.write_all(&[69]),
        BytecodeInstr::Slice => w.write_all(&[43]),
        BytecodeInstr::Len => w.write_all(&[44]),
        BytecodeInstr::Size => w.write_all(&[45]),
        BytecodeInstr::Bytes => w.write_all(&[46]),
        BytecodeInstr::MakeStruct(name, fields, count) => {
            w.write_all(&[47])?;
            write_u32(w, name.0)?;
            write_u32(w, fields.0)?;
            w.write_all(&count.to_le_bytes())
        }
        BytecodeInstr::GetField(name) => {
            w.write_all(&[48])?;
            write_u32(w, name.0)
        }
        BytecodeInstr::SetField(name) => {
            w.write_all(&[49])?;
            write_u32(w, name.0)
        }
        BytecodeInstr::ArrayPush => w.write_all(&[50]),
        BytecodeInstr::AddI64LL(a, b) => {
            w.write_all(&[51])?;
            write_u32(w, a.0)?;
            write_u32(w, b.0)
        }
        BytecodeInstr::AddI64LC(a, id) => {
            w.write_all(&[52])?;
            write_u32(w, a.0)?;
            write_u32(w, id.0)
        }
    }
}

// --- Decoding ---

pub fn decode_artifact(bytes: &[u8]) -> Result<BytecodeCacheArtifact, BytecodeSerializeError> {
    let mut cursor = io::Cursor::new(bytes);

    // Magic
    let mut magic = [0u8; 4];
    cursor.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(BytecodeSerializeError::InvalidMagic);
    }

    // Header
    let format_version = read_u32(&mut cursor)?;
    if format_version != FORMAT_VERSION {
        return Err(BytecodeSerializeError::UnsupportedVersion);
    }
    let compiler_fingerprint = read_string(&mut cursor)?;
    let mut source_hash = [0u8; 32];
    cursor.read_exact(&mut source_hash)?;
    let language_version = read_string(&mut cursor)?;
    let stdlib_abi_version = read_string(&mut cursor)?;

    let header = BytecodeCacheHeader {
        format_version,
        compiler_fingerprint,
        source_hash,
        language_version,
        stdlib_abi_version,
    };

    // Module
    let mut module = BytecodeModule::new();
    module.version = read_u32(&mut cursor)?;
    if module.version != 4 {
        return Err(BytecodeSerializeError::UnsupportedVersion);
    }

    // Constants
    let const_len = read_u32(&mut cursor)?;
    for _ in 0..const_len {
        let mut tag = [0u8; 1];
        cursor.read_exact(&mut tag)?;
        let c = match tag[0] {
            0 => BytecodeConstant::Unit,
            1 => {
                let mut b = [0u8; 1];
                cursor.read_exact(&mut b)?;
                BytecodeConstant::Bool(b[0] != 0)
            }
            2 => BytecodeConstant::Int64(read_i64(&mut cursor)?),
            3 => BytecodeConstant::UInt64(read_u64(&mut cursor)?),
            4 => BytecodeConstant::Float64(f64::from_bits(read_u64(&mut cursor)?)),
            5 => BytecodeConstant::String(read_string(&mut cursor)?),
            7 => BytecodeConstant::StaticBytes(read_string(&mut cursor)?),
            8 => {
                let mut kind = [0];
                cursor.read_exact(&mut kind)?;
                let count = read_u32(&mut cursor)? as usize;
                let width = match kind[0] {
                    0 | 3 => 1,
                    1 | 2 | 4 => 8,
                    _ => return Err(BytecodeSerializeError::InvalidTag),
                };
                let remaining = cursor
                    .get_ref()
                    .len()
                    .saturating_sub(cursor.position() as usize);
                if count > remaining / width {
                    return Err(BytecodeSerializeError::UnexpectedEof);
                }
                let array = match kind[0] {
                    0 => {
                        let mut v = Vec::with_capacity(count);
                        for _ in 0..count {
                            let mut byte = [0];
                            cursor.read_exact(&mut byte)?;
                            match byte[0] {
                                0 => v.push(false),
                                1 => v.push(true),
                                _ => return Err(BytecodeSerializeError::InvalidTag),
                            }
                        }
                        BytecodeStaticArray::Bool(v)
                    }
                    1 => BytecodeStaticArray::Int64(
                        (0..count)
                            .map(|_| read_i64(&mut cursor))
                            .collect::<io::Result<Vec<_>>>()?,
                    ),
                    2 => BytecodeStaticArray::UInt64(
                        (0..count)
                            .map(|_| read_u64(&mut cursor))
                            .collect::<io::Result<Vec<_>>>()?,
                    ),
                    3 => {
                        let mut v = vec![0; count];
                        cursor.read_exact(&mut v)?;
                        BytecodeStaticArray::UInt8(v)
                    }
                    4 => BytecodeStaticArray::Float64(
                        (0..count)
                            .map(|_| read_u64(&mut cursor).map(f64::from_bits))
                            .collect::<io::Result<Vec<_>>>()?,
                    ),
                    _ => return Err(BytecodeSerializeError::InvalidTag),
                };
                BytecodeConstant::StaticArray(array)
            }
            6 => {
                let count = read_u32(&mut cursor)?;
                let mut fs = Vec::with_capacity(count as usize);
                for _ in 0..count {
                    fs.push(read_string(&mut cursor)?);
                }
                BytecodeConstant::FieldList(fs)
            }
            _ => return Err(BytecodeSerializeError::InvalidTag),
        };
        module.constants.push(c);
    }

    // Callable signatures, indexed by SignatureId.
    let signature_len = read_u32(&mut cursor)?;
    for _ in 0..signature_len {
        let param_len = read_u32(&mut cursor)?;
        let mut params = Vec::with_capacity(param_len as usize);
        for _ in 0..param_len {
            params.push(read_type(&mut cursor)?);
        }
        let ret = read_type(&mut cursor)?;
        module.signatures.push(BytecodeSignature { params, ret });
    }

    // Functions
    let fn_len = read_u32(&mut cursor)?;
    for _ in 0..fn_len {
        let name = read_string(&mut cursor)?;

        let param_len = read_u32(&mut cursor)?;
        let mut params = Vec::with_capacity(param_len as usize);
        for _ in 0..param_len {
            params.push(read_type(&mut cursor)?);
        }
        let mut inout_params = Vec::with_capacity(param_len as usize);
        for _ in 0..param_len {
            let mut access = [0u8; 1];
            cursor.read_exact(&mut access)?;
            match access[0] {
                0 => inout_params.push(false),
                1 => inout_params.push(true),
                _ => return Err(BytecodeSerializeError::InvalidTag),
            }
        }

        let element_count = read_u32(&mut cursor)?;
        if element_count > param_len {
            return Err(BytecodeSerializeError::Message(
                "exclusive slice element metadata exceeds function arity".into(),
            ));
        }
        let mut exclusive_slice_elements = std::collections::BTreeMap::new();
        for _ in 0..element_count {
            let parameter = read_u32(&mut cursor)?;
            let element = read_owned_shape(&mut cursor, 0)?;
            if exclusive_slice_elements
                .insert(parameter, element)
                .is_some()
            {
                return Err(BytecodeSerializeError::Message(
                    "duplicate exclusive slice element metadata".into(),
                ));
            }
        }
        let contract_count = read_u32(&mut cursor)?;
        if contract_count > param_len {
            return Err(BytecodeSerializeError::Message(
                "whole-place contract metadata exceeds function arity".into(),
            ));
        }
        let mut whole_place_contracts = std::collections::BTreeMap::new();
        for _ in 0..contract_count {
            let parameter = read_u32(&mut cursor)?;
            let shape = read_owned_shape(&mut cursor, 0)?;
            if whole_place_contracts.insert(parameter, shape).is_some() {
                return Err(BytecodeSerializeError::Message(
                    "duplicate whole-place contract metadata".into(),
                ));
            }
        }
        let ret = read_type(&mut cursor)?;

        let mut f = BytecodeFunction::new(name, params, ret);
        f.whole_place_contracts = whole_place_contracts;
        f.exclusive_slice_elements = exclusive_slice_elements;
        f.inout_params = inout_params;
        let mut return_tag = [0u8; 1];
        cursor.read_exact(&mut return_tag)?;
        f.return_provenance = match return_tag[0] {
            0 => BytecodeReturnProvenance::Owned,
            1 => BytecodeReturnProvenance::Borrowed(read_u32(&mut cursor)?),
            2 => BytecodeReturnProvenance::Static,
            _ => return Err(BytecodeSerializeError::InvalidTag),
        };

        let local_len = read_u32(&mut cursor)?;
        for _ in 0..local_len {
            f.locals.push(read_type(&mut cursor)?);
        }

        f.max_stack = read_u32(&mut cursor)?;

        let code_len = read_u32(&mut cursor)?;
        for _ in 0..code_len {
            f.code.push(read_instr(&mut cursor)?);
        }

        module.functions.push(f);
    }

    let layout_count = read_u32(&mut cursor)?;
    for _ in 0..layout_count {
        let name = read_layout_name(&mut cursor)?;
        let mut fields = std::collections::BTreeMap::new();
        for _ in 0..read_u32(&mut cursor)? {
            let field = read_layout_name(&mut cursor)?;
            let shape = read_owned_shape(&mut cursor, 0)?;
            if fields.insert(field, shape).is_some() {
                return Err(BytecodeSerializeError::Message(
                    "duplicate owned layout field".into(),
                ));
            }
        }
        if module.owned_struct_layouts.insert(name, fields).is_some() {
            return Err(BytecodeSerializeError::Message(
                "duplicate owned layout name".into(),
            ));
        }
    }

    for _ in 0..read_u32(&mut cursor)? {
        let name = read_layout_name(&mut cursor)?;
        let mut variants = std::collections::BTreeMap::new();
        for _ in 0..read_u32(&mut cursor)? {
            let variant = read_layout_name(&mut cursor)?;
            let mut payloads = Vec::new();
            for _ in 0..read_u32(&mut cursor)? {
                payloads.push(read_owned_shape(&mut cursor, 0)?);
            }
            if variants.insert(variant, payloads).is_some() {
                return Err(BytecodeSerializeError::Message(
                    "duplicate owned enum variant".into(),
                ));
            }
        }
        if module.owned_enum_layouts.insert(name, variants).is_some() {
            return Err(BytecodeSerializeError::Message(
                "duplicate owned enum name".into(),
            ));
        }
    }

    // Check trailing bytes
    if cursor.position() < bytes.len() as u64 {
        return Err(BytecodeSerializeError::TrailingBytes);
    }

    Ok(BytecodeCacheArtifact { header, module })
}

pub fn decode_and_verify_artifact(
    bytes: &[u8],
) -> Result<BytecodeCacheArtifact, BytecodeSerializeError> {
    let artifact = decode_artifact(bytes)?;
    verify_module(&artifact.module)?;
    Ok(artifact)
}

fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

fn read_i64(r: &mut impl Read) -> io::Result<i64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(i64::from_le_bytes(b))
}

fn read_string(r: &mut impl Read) -> Result<String, BytecodeSerializeError> {
    let len = read_u32(r)?;
    let mut b = vec![0u8; len as usize];
    r.read_exact(&mut b)?;
    Ok(String::from_utf8(b)?)
}

// Read incrementally rather than allocating an untrusted length in advance.
fn read_layout_name(r: &mut impl Read) -> Result<String, BytecodeSerializeError> {
    let len = read_u32(r)?;
    let mut bytes = Vec::new();
    for _ in 0..len {
        let mut byte = [0];
        r.read_exact(&mut byte)?;
        bytes.push(byte[0]);
    }
    Ok(String::from_utf8(bytes)?)
}

fn read_owned_shape(
    r: &mut impl Read,
    depth: usize,
) -> Result<OwnedReadShape, BytecodeSerializeError> {
    use OwnedReadShape as Shape;
    if depth >= MAX_OWNED_LAYOUT_DEPTH {
        return Err(BytecodeSerializeError::Message(
            "owned layout nesting exceeds limit".into(),
        ));
    }
    let mut tag = [0];
    r.read_exact(&mut tag)?;
    Ok(match tag[0] {
        0 => Shape::Unit,
        1 => Shape::Bool,
        2 => Shape::Int64,
        3 => Shape::UInt64,
        4 => Shape::UInt8,
        5 => Shape::Float64,
        6 => Shape::String,
        7 => Shape::Array(Box::new(read_owned_shape(r, depth + 1)?)),
        8 => {
            let mut elements = Vec::new();
            for _ in 0..read_u32(r)? {
                elements.push(read_owned_shape(r, depth + 1)?);
            }
            Shape::Tuple(elements)
        }
        9 => Shape::Option(Box::new(read_owned_shape(r, depth + 1)?)),
        10 => Shape::Result(
            Box::new(read_owned_shape(r, depth + 1)?),
            Box::new(read_owned_shape(r, depth + 1)?),
        ),
        11 => Shape::Struct(read_layout_name(r)?),
        12 => Shape::Enum(read_layout_name(r)?),
        _ => return Err(BytecodeSerializeError::InvalidTag),
    })
}

fn read_type(r: &mut impl Read) -> Result<BytecodeType, BytecodeSerializeError> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    match b[0] {
        0 => Ok(BytecodeType::Unit),
        1 => Ok(BytecodeType::Bool),
        2 => Ok(BytecodeType::Int64),
        3 => Ok(BytecodeType::UInt64),
        4 => Ok(BytecodeType::Float64),
        5 => Ok(BytecodeType::String),
        6 => Ok(BytecodeType::Any),
        7 => Ok(BytecodeType::UInt8),
        8 => Ok(BytecodeType::Callable(SignatureId(read_u32(r)?))),
        9 => Ok(BytecodeType::ExclusiveSlice),
        10 => Ok(BytecodeType::ReadSlice),
        _ => Err(BytecodeSerializeError::InvalidTag),
    }
}

fn read_instr(r: &mut impl Read) -> Result<BytecodeInstr, BytecodeSerializeError> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    match b[0] {
        0 => Ok(BytecodeInstr::ConstUnit),
        1 => {
            let mut v = [0u8; 1];
            r.read_exact(&mut v)?;
            Ok(BytecodeInstr::ConstBool(v[0] != 0))
        }
        2 => Ok(BytecodeInstr::ConstI64(ConstId(read_u32(r)?))),
        3 => Ok(BytecodeInstr::ConstU64(ConstId(read_u32(r)?))),
        4 => Ok(BytecodeInstr::ConstF64(ConstId(read_u32(r)?))),
        5 => Ok(BytecodeInstr::ConstString(ConstId(read_u32(r)?))),
        6 => Ok(BytecodeInstr::LoadLocal(LocalId(read_u32(r)?))),
        7 => Ok(BytecodeInstr::StoreLocal(LocalId(read_u32(r)?))),
        8 => Ok(BytecodeInstr::Pop),
        9 => Ok(BytecodeInstr::Dup),
        10 => Ok(BytecodeInstr::AddI64),
        11 => Ok(BytecodeInstr::SubI64),
        12 => Ok(BytecodeInstr::MulI64),
        13 => Ok(BytecodeInstr::DivI64),
        14 => Ok(BytecodeInstr::AddU64),
        15 => Ok(BytecodeInstr::SubU64),
        16 => Ok(BytecodeInstr::MulU64),
        17 => Ok(BytecodeInstr::DivU64),
        18 => Ok(BytecodeInstr::AddF64),
        19 => Ok(BytecodeInstr::SubF64),
        20 => Ok(BytecodeInstr::MulF64),
        21 => Ok(BytecodeInstr::DivF64),
        22 => Ok(BytecodeInstr::Eq),
        23 => Ok(BytecodeInstr::LtI64),
        24 => Ok(BytecodeInstr::GtI64),
        25 => Ok(BytecodeInstr::LtU64),
        26 => Ok(BytecodeInstr::GtU64),
        27 => Ok(BytecodeInstr::LtF64),
        28 => Ok(BytecodeInstr::GtF64),
        29 => Ok(BytecodeInstr::Not),
        30 => Ok(BytecodeInstr::And),
        31 => Ok(BytecodeInstr::Or),
        32 => Ok(BytecodeInstr::Jump(InstrOffset(read_u32(r)? as usize))),
        33 => Ok(BytecodeInstr::JumpIfFalse(InstrOffset(
            read_u32(r)? as usize
        ))),
        34 => Ok(BytecodeInstr::Return),
        35 => Ok(BytecodeInstr::Unreachable),
        53 => {
            let target = FunctionId(read_u32(r)?);
            let mut count = [0u8; 2];
            r.read_exact(&mut count)?;
            Ok(BytecodeInstr::MakeClosure(
                target,
                u16::from_le_bytes(count),
            ))
        }
        54 => {
            let signature_id = SignatureId(read_u32(r)?);
            let mut argc = [0u8; 2];
            r.read_exact(&mut argc)?;
            Ok(BytecodeInstr::CallClosure(
                signature_id,
                u16::from_le_bytes(argc),
            ))
        }
        55 => Ok(BytecodeInstr::BorrowLocal(LocalId(read_u32(r)?))),
        57 => Ok(BytecodeInstr::BorrowLocalMut(LocalId(read_u32(r)?))),
        59 => Ok(BytecodeInstr::BorrowSliceMut(LocalId(read_u32(r)?))),
        60 => Ok(BytecodeInstr::InoutSliceGet(LocalId(read_u32(r)?))),
        61 => Ok(BytecodeInstr::InoutSliceSet(LocalId(read_u32(r)?))),
        62 => Ok(BytecodeInstr::InoutSliceLen(LocalId(read_u32(r)?))),
        63 => Ok(BytecodeInstr::ReadInoutSlice(LocalId(read_u32(r)?))),
        64 => Ok(BytecodeInstr::BorrowReadArray(LocalId(read_u32(r)?))),
        68 => Ok(BytecodeInstr::BorrowReadBytes(LocalId(read_u32(r)?))),
        65 => Ok(BytecodeInstr::BorrowReadFieldArray(
            LocalId(read_u32(r)?),
            ConstId(read_u32(r)?),
            ConstId(read_u32(r)?),
        )),
        66 => Ok(BytecodeInstr::ProjectReadIndexArray(ConstId(read_u32(r)?))),
        70 => Ok(BytecodeInstr::BorrowReadFieldBytes(
            LocalId(read_u32(r)?),
            ConstId(read_u32(r)?),
            ConstId(read_u32(r)?),
        )),
        71 => Ok(BytecodeInstr::ProjectReadIndexBytes(ConstId(read_u32(r)?))),
        67 => Ok(BytecodeInstr::BorrowProjectedSliceMut(LocalId(read_u32(
            r,
        )?))),
        58 => {
            let target_id = FunctionId(read_u32(r)?);
            let mut count = [0u8; 2];
            r.read_exact(&mut count)?;
            Ok(BytecodeInstr::MakeClosureInout(
                target_id,
                u16::from_le_bytes(count),
            ))
        }
        56 => {
            let target_id = FunctionId(read_u32(r)?);
            let mut capture_count = [0u8; 2];
            r.read_exact(&mut capture_count)?;
            Ok(BytecodeInstr::MakeClosureRef(
                target_id,
                u16::from_le_bytes(capture_count),
            ))
        }
        36 => {
            let func_id = read_u32(r)?;
            let mut argc_bytes = [0u8; 2];
            r.read_exact(&mut argc_bytes)?;
            let argc = u16::from_le_bytes(argc_bytes);
            Ok(BytecodeInstr::Call(FunctionId(func_id), argc))
        }
        37 => {
            let enum_id = ConstId(read_u32(r)?);
            let variant_id = ConstId(read_u32(r)?);
            let mut count_bytes = [0u8; 2];
            r.read_exact(&mut count_bytes)?;
            let count = u16::from_le_bytes(count_bytes);
            Ok(BytecodeInstr::MakeEnum(enum_id, variant_id, count))
        }
        38 => Ok(BytecodeInstr::Tag),
        39 => {
            let variant_id = ConstId(read_u32(r)?);
            let mut idx_bytes = [0u8; 2];
            r.read_exact(&mut idx_bytes)?;
            let idx = u16::from_le_bytes(idx_bytes);
            Ok(BytecodeInstr::Unwrap(variant_id, idx))
        }
        40 => {
            let mut count_bytes = [0u8; 2];
            r.read_exact(&mut count_bytes)?;
            let count = u16::from_le_bytes(count_bytes);
            Ok(BytecodeInstr::MakeArray(count))
        }
        41 => {
            let mut count_bytes = [0u8; 2];
            r.read_exact(&mut count_bytes)?;
            let count = u16::from_le_bytes(count_bytes);
            Ok(BytecodeInstr::MakeTuple(count))
        }
        42 => Ok(BytecodeInstr::GetIndex),
        69 => Ok(BytecodeInstr::StringScalarAt),
        72 => Ok(BytecodeInstr::ConstStaticBytes(ConstId(read_u32(r)?))),
        73 => Ok(BytecodeInstr::ConstStaticArray(ConstId(read_u32(r)?))),
        43 => Ok(BytecodeInstr::Slice),
        44 => Ok(BytecodeInstr::Len),
        45 => Ok(BytecodeInstr::Size),
        46 => Ok(BytecodeInstr::Bytes),
        47 => {
            let name = ConstId(read_u32(r)?);
            let fields = ConstId(read_u32(r)?);
            let mut count_bytes = [0u8; 2];
            r.read_exact(&mut count_bytes)?;
            let count = u16::from_le_bytes(count_bytes);
            Ok(BytecodeInstr::MakeStruct(name, fields, count))
        }
        48 => Ok(BytecodeInstr::GetField(ConstId(read_u32(r)?))),
        49 => Ok(BytecodeInstr::SetField(ConstId(read_u32(r)?))),
        50 => Ok(BytecodeInstr::ArrayPush),
        51 => {
            let a = LocalId(read_u32(r)?);
            let b = LocalId(read_u32(r)?);
            Ok(BytecodeInstr::AddI64LL(a, b))
        }
        52 => {
            let a = LocalId(read_u32(r)?);
            let id = ConstId(read_u32(r)?);
            Ok(BytecodeInstr::AddI64LC(a, id))
        }
        _ => Err(BytecodeSerializeError::InvalidTag),
    }
}

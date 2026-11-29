//! Canonical, reversible identities for concrete generic struct instances.
//!
//! The reserved prefix is not a source identifier. Length-prefixed names and
//! explicitly tagged type trees avoid collisions from display-name mangling.
use std::fmt::Write;
use tempra_hir::Type;

const PREFIX: &str = "@nominal:";
const MAX_DEPTH: usize = 64;
const MAX_BYTES: usize = 65536;

/// Return an opaque nominal key, preserving the complete source type identity.
pub(crate) fn struct_key(name: &str, args: &[Type]) -> Option<String> {
    if name.is_empty() || name.starts_with(PREFIX) {
        return None;
    }
    if args.is_empty() {
        return Some(name.to_owned());
    }
    let mut out = PREFIX.to_owned();
    out.push('N');
    encode_nominal(name, args, &mut out, 1)?;
    (out.len() <= MAX_BYTES).then_some(out)
}

/// Recover semantic arguments for layout substitution and lowering inference.
pub(crate) fn struct_type(key: &str) -> Option<Type> {
    if let Some(mut rest) = key.strip_prefix(PREFIX) {
        if key.len() > MAX_BYTES {
            return None;
        }
        let ty = decode(&mut rest, 0)?;
        if let Type::Struct(name, args) = &ty {
            if rest.is_empty() && !args.is_empty() && struct_key(name, args).as_deref() == Some(key)
            {
                return Some(ty);
            }
        }
        None
    } else {
        Some(Type::Struct(key.to_owned(), Vec::new()))
    }
}

fn encode(ty: &Type, out: &mut String, depth: usize) -> Option<()> {
    if depth >= MAX_DEPTH || out.len() > MAX_BYTES {
        return None;
    }
    let tag = match ty {
        Type::Unit => 'u',
        Type::Bool => 'b',
        Type::String => 's',
        Type::Int => 'i',
        Type::Int8 => 'j',
        Type::Int16 => 'k',
        Type::Int32 => 'l',
        Type::Int64 => 'm',
        Type::UInt8 => 'n',
        Type::UInt16 => 'o',
        Type::UInt32 => 'p',
        Type::UInt64 => 'q',
        Type::Float32 => 'r',
        Type::Float64 => 't',
        Type::Never => 'v',
        Type::BuiltinError => 'e',
        Type::Array(_) => 'A',
        Type::Slice(_) => 'S',
        Type::Option(_) => 'O',
        Type::ArrayIter(_) => 'I',
        Type::SliceIter(_) => 'J',
        Type::Tuple(_) => 'T',
        Type::Result(_, _) => 'R',
        Type::Function(_, _) => 'F',
        Type::Struct(_, _) => 'N',
        Type::Enum(_, _) => 'E',
        _ => return None,
    };
    out.push(tag);
    match ty {
        Type::Array(inner)
        | Type::Slice(inner)
        | Type::Option(inner)
        | Type::ArrayIter(inner)
        | Type::SliceIter(inner) => encode(inner, out, depth + 1)?,
        Type::Result(ok, err) => {
            encode(ok, out, depth + 1)?;
            encode(err, out, depth + 1)?;
        }
        Type::Tuple(items) => encode_list(items, out, depth + 1)?,
        Type::Function(params, ret) => {
            encode_list(params, out, depth + 1)?;
            encode(ret, out, depth + 1)?;
        }
        Type::Struct(name, args) | Type::Enum(name, args) => {
            encode_nominal(name, args, out, depth + 1)?;
        }
        _ => {}
    }
    (out.len() <= MAX_BYTES).then_some(())
}

fn encode_nominal(name: &str, args: &[Type], out: &mut String, depth: usize) -> Option<()> {
    if name.is_empty() || name.starts_with(PREFIX) || name.len() > MAX_BYTES {
        return None;
    }
    write!(out, "{}:{}", name.len(), name).ok()?;
    encode_list(args, out, depth)
}

fn encode_list(items: &[Type], out: &mut String, depth: usize) -> Option<()> {
    write!(out, "{}:", items.len()).ok()?;
    for item in items {
        encode(item, out, depth)?;
    }
    Some(())
}

fn number(input: &mut &str) -> Option<usize> {
    let (number, rest) = (*input).split_once(':')?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value = number.parse().ok()?;
    *input = rest;
    Some(value)
}

fn decode_list(input: &mut &str, depth: usize) -> Option<Vec<Type>> {
    let count = number(input)?;
    // Each type consumes at least one byte. Never reserve from an unchecked count.
    if count > input.len() {
        return None;
    }
    (0..count).map(|_| decode(input, depth)).collect()
}

fn decode(input: &mut &str, depth: usize) -> Option<Type> {
    if depth >= MAX_DEPTH {
        return None;
    }
    let tag = input.as_bytes().first().copied()?;
    *input = (*input).get(1..)?;
    Some(match tag {
        b'u' => Type::Unit,
        b'b' => Type::Bool,
        b's' => Type::String,
        b'i' => Type::Int,
        b'j' => Type::Int8,
        b'k' => Type::Int16,
        b'l' => Type::Int32,
        b'm' => Type::Int64,
        b'n' => Type::UInt8,
        b'o' => Type::UInt16,
        b'p' => Type::UInt32,
        b'q' => Type::UInt64,
        b'r' => Type::Float32,
        b't' => Type::Float64,
        b'v' => Type::Never,
        b'e' => Type::BuiltinError,
        b'A' => Type::Array(Box::new(decode(input, depth + 1)?)),
        b'S' => Type::Slice(Box::new(decode(input, depth + 1)?)),
        b'O' => Type::Option(Box::new(decode(input, depth + 1)?)),
        b'I' => Type::ArrayIter(Box::new(decode(input, depth + 1)?)),
        b'J' => Type::SliceIter(Box::new(decode(input, depth + 1)?)),
        b'T' => Type::Tuple(decode_list(input, depth + 1)?),
        b'R' => Type::Result(
            Box::new(decode(input, depth + 1)?),
            Box::new(decode(input, depth + 1)?),
        ),
        b'F' => Type::Function(
            decode_list(input, depth + 1)?,
            Box::new(decode(input, depth + 1)?),
        ),
        b'N' | b'E' => {
            let len = number(input)?;
            let name = (*input).get(..len)?.to_owned();
            *input = (*input).get(len..)?;
            let args = decode_list(input, depth + 1)?;
            if tag == b'N' {
                Type::Struct(name, args)
            } else {
                Type::Enum(name, args)
            }
        }
        _ => return None,
    })
}

//! Owned read-element layouts retained independently of erased bytecode types.
use std::collections::{BTreeMap, HashMap, HashSet};

/// Closed shape language: no borrowed or callable variant can be certified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnedReadShape {
    Unit,
    Bool,
    Int64,
    UInt64,
    UInt8,
    Float64,
    String,
    Array(Box<Self>),
    Tuple(Vec<Self>),
    Option(Box<Self>),
    Result(Box<Self>, Box<Self>),
    Struct(String),
    Enum(String),
}

impl OwnedReadShape {
    /// Stack representation of a certified exclusive element. Aggregates
    /// are erased on the stack; their full contract is checked separately.
    pub fn exclusive_element_type(&self) -> Option<crate::function::BytecodeType> {
        use crate::function::BytecodeType as Type;
        Some(match self {
            Self::Bool => Type::Bool,
            Self::Int64 => Type::Int64,
            Self::UInt64 => Type::UInt64,
            Self::UInt8 => Type::UInt8,
            Self::Float64 => Type::Float64,
            Self::String => Type::String,
            Self::Array(_)
            | Self::Tuple(_)
            | Self::Option(_)
            | Self::Result(_, _)
            | Self::Struct(_)
            | Self::Enum(_) => Type::Any,
            Self::Unit => return None,
        })
    }
}

/// Canonically ordered concrete nominal fields. Names reference this table.
pub type OwnedStructLayouts = BTreeMap<String, BTreeMap<String, OwnedReadShape>>;

/// Canonically ordered variants with ordered concrete payload shapes.
pub type OwnedEnumLayouts = BTreeMap<String, BTreeMap<String, Vec<OwnedReadShape>>>;

/// Maximum nesting of a certified shape, including nominal references.
pub const MAX_OWNED_LAYOUT_DEPTH: usize = 64;

/// Reject unknown names, internal names, empty field names and recursive layouts.
/// The verifier does not trust a serialized ownership flag.
pub fn validate_owned_layouts(layouts: &OwnedStructLayouts) -> bool {
    validate_nominal_layouts(layouts, &OwnedEnumLayouts::new())
}

fn check(
    ty: &OwnedReadShape,
    layouts: &OwnedStructLayouts,
    enums: &OwnedEnumLayouts,
    active: &mut HashSet<String>,
    checked: &mut HashMap<String, usize>,
    depth: usize,
) -> bool {
    if depth >= MAX_OWNED_LAYOUT_DEPTH {
        return false;
    }
    match ty {
        OwnedReadShape::Struct(name) | OwnedReadShape::Enum(name) => {
            if name.is_empty()
                || name.starts_with('$')
                || (matches!(name.as_str(), "Option" | "Result")
                    && matches!(ty, OwnedReadShape::Enum(_)))
                || (layouts.contains_key(name) && enums.contains_key(name))
                || !active.insert(name.clone())
            {
                return false;
            }
            if (matches!(ty, OwnedReadShape::Struct(_)) && !layouts.contains_key(name))
                || (matches!(ty, OwnedReadShape::Enum(_)) && !enums.contains_key(name))
            {
                active.remove(name);
                return false;
            }
            if checked.get(name).is_some_and(|previous| *previous >= depth) {
                active.remove(name);
                return true;
            }
            let valid = match ty {
                OwnedReadShape::Struct(_) => layouts.get(name).is_some_and(|fields| {
                    fields.iter().all(|(field, ty)| {
                        !field.is_empty() && check(ty, layouts, enums, active, checked, depth + 1)
                    })
                }),
                OwnedReadShape::Enum(_) => enums.get(name).is_some_and(|variants| {
                    !variants.is_empty()
                        && variants.iter().all(|(variant, payloads)| {
                            !variant.is_empty()
                                && payloads
                                    .iter()
                                    .all(|ty| check(ty, layouts, enums, active, checked, depth + 1))
                        })
                }),
                _ => unreachable!(),
            };
            active.remove(name);
            if valid {
                checked.insert(name.clone(), depth);
            }
            valid
        }
        OwnedReadShape::Array(inner) | OwnedReadShape::Option(inner) => {
            check(inner, layouts, enums, active, checked, depth + 1)
        }
        OwnedReadShape::Tuple(elements) => elements
            .iter()
            .all(|ty| check(ty, layouts, enums, active, checked, depth + 1)),
        OwnedReadShape::Result(ok, err) => {
            check(ok, layouts, enums, active, checked, depth + 1)
                && check(err, layouts, enums, active, checked, depth + 1)
        }
        _ => true,
    }
}
/// Validate an explicit shape root, including its complete nominal closure
/// and the depth of the path from this root.
pub fn validate_owned_shape(
    shape: &OwnedReadShape,
    layouts: &OwnedStructLayouts,
    enums: &OwnedEnumLayouts,
) -> bool {
    check(
        shape,
        layouts,
        enums,
        &mut HashSet::new(),
        &mut HashMap::new(),
        0,
    )
}

/// Validate both tables in one traversal so mixed nominal cycles are rejected.
pub fn validate_nominal_layouts(layouts: &OwnedStructLayouts, enums: &OwnedEnumLayouts) -> bool {
    let mut checked = HashMap::new();
    layouts.keys().all(|name| {
        check(
            &OwnedReadShape::Struct(name.clone()),
            layouts,
            enums,
            &mut HashSet::new(),
            &mut checked,
            0,
        )
    }) && enums.keys().all(|name| {
        check(
            &OwnedReadShape::Enum(name.clone()),
            layouts,
            enums,
            &mut HashSet::new(),
            &mut checked,
            0,
        )
    })
}

/// Decode the canonical static field path operand without allocating.
/// A single field uses String; multiple fields use FieldList.
pub fn projected_field_path(constant: &crate::constant::BytecodeConstant) -> Option<&[String]> {
    use crate::constant::BytecodeConstant;
    let path = match constant {
        BytecodeConstant::String(name) => std::slice::from_ref(name),
        BytecodeConstant::FieldList(path) if path.len() >= 2 => path.as_slice(),
        _ => return None,
    };
    (path.len() < MAX_OWNED_LAYOUT_DEPTH && path.iter().all(|name| !name.is_empty()))
        .then_some(path)
}

/// Resolve a static field path through the certified nominal layout table.
/// Every intermediate field must itself be a concrete struct.
pub fn projected_field_shape<'a>(
    layouts: &'a OwnedStructLayouts,
    owner: &str,
    path: &[String],
) -> Option<&'a OwnedReadShape> {
    let (last, prefix) = path.split_last()?;
    let mut fields = layouts.get(owner)?;
    for name in prefix {
        let OwnedReadShape::Struct(next) = fields.get(name)? else {
            return None;
        };
        fields = layouts.get(next)?;
    }
    fields.get(last)
}

/// Decode the indexed projection suffix. Empty means the indexed element is
/// itself an array. Otherwise the first entry is the exact nominal identity
/// and the remaining nonempty entries form a certified static field path.
pub fn indexed_projection_suffix<'a>(
    constant: &'a crate::constant::BytecodeConstant,
    layouts: &OwnedStructLayouts,
) -> Option<&'a [String]> {
    indexed_read_projection_suffix(constant, layouts, false)
}

/// Decode a terminal array or immutable String path without changing its identity.
pub fn indexed_read_projection_suffix<'a>(
    constant: &'a crate::constant::BytecodeConstant,
    layouts: &OwnedStructLayouts,
    bytes: bool,
) -> Option<&'a [String]> {
    let crate::constant::BytecodeConstant::FieldList(path) = constant else {
        return None;
    };
    if path.is_empty() {
        return Some(path);
    }
    let (owner, fields) = path.split_first()?;
    if fields.is_empty()
        || fields.len() >= MAX_OWNED_LAYOUT_DEPTH
        || path.iter().any(|part| part.is_empty())
        || !match (bytes, projected_field_shape(layouts, owner, fields)) {
            (true, Some(OwnedReadShape::String)) | (false, Some(OwnedReadShape::Array(_))) => true,
            _ => false,
        }
    {
        return None;
    }
    Some(path)
}

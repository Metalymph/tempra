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
}

/// Canonically ordered concrete nominal fields. Names reference this table.
pub type OwnedStructLayouts = BTreeMap<String, BTreeMap<String, OwnedReadShape>>;

/// Maximum nesting of a certified shape, including nominal references.
pub const MAX_OWNED_LAYOUT_DEPTH: usize = 64;

/// Reject unknown names, internal names, empty field names and recursive layouts.
/// The verifier does not trust a serialized ownership flag.
pub fn validate_owned_layouts(layouts: &OwnedStructLayouts) -> bool {
    fn check(
        ty: &OwnedReadShape,
        layouts: &OwnedStructLayouts,
        active: &mut HashSet<String>,
        checked: &mut HashMap<String, usize>,
        depth: usize,
    ) -> bool {
        if depth >= MAX_OWNED_LAYOUT_DEPTH {
            return false;
        }
        match ty {
            OwnedReadShape::Struct(name) => {
                if name.is_empty() || name.starts_with('$') || !active.insert(name.clone()) {
                    return false;
                }
                if checked.get(name).is_some_and(|previous| *previous >= depth) {
                    active.remove(name);
                    return true;
                }
                let valid = layouts.get(name).is_some_and(|fields| {
                    fields.iter().all(|(field, ty)| {
                        !field.is_empty() && check(ty, layouts, active, checked, depth + 1)
                    })
                });
                active.remove(name);
                if valid {
                    checked.insert(name.clone(), depth);
                }
                valid
            }
            OwnedReadShape::Array(inner) | OwnedReadShape::Option(inner) => {
                check(inner, layouts, active, checked, depth + 1)
            }
            OwnedReadShape::Tuple(elements) => elements
                .iter()
                .all(|ty| check(ty, layouts, active, checked, depth + 1)),
            OwnedReadShape::Result(ok, err) => {
                check(ok, layouts, active, checked, depth + 1)
                    && check(err, layouts, active, checked, depth + 1)
            }
            _ => true,
        }
    }
    let mut checked = HashMap::new();
    layouts.keys().all(|name| {
        check(
            &OwnedReadShape::Struct(name.clone()),
            layouts,
            &mut HashSet::new(),
            &mut checked,
            0,
        )
    })
}

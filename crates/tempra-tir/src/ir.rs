use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TirValueId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TirBlockId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TirFunctionId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TirSlotId(pub usize);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TirType {
    Unit,
    Bool,
    Int64,
    UInt64,
    UInt8,
    Float64,
    String,
    Never,
    Tag,
    Array(Box<TirType>),
    Slice(Box<TirType>),
    Tuple(Vec<TirType>),
    Struct(String),
    Enum(String),
    Option(Box<TirType>),
    Result(Box<TirType>, Box<TirType>),
    Function(Vec<TirType>, Box<TirType>),
}

impl TirType {
    /// Certify a structural exclusive slice element without nominal layouts.
    pub fn is_exclusive_slice_element(&self) -> bool {
        self.is_exclusive_slice_element_with_nominal_layouts(
            &OwnedStructLayouts::new(),
            &OwnedEnumLayouts::new(),
        )
    }

    /// Certify a complete owned element, excluding direct Unit elements
    /// until their stack representation is independently supported.
    pub fn is_exclusive_slice_element_with_nominal_layouts(
        &self,
        layouts: &OwnedStructLayouts,
        enums: &OwnedEnumLayouts,
    ) -> bool {
        *self != Self::Unit && self.is_owned_read_element_with_nominal_layouts(layouts, enums)
    }

    /// Whether a value has a fully explicit, owned, duplicable shape for
    /// read-loan element extraction. Nominal layouts, callables and views
    /// require separate ownership contracts and are deliberately excluded.
    pub fn is_owned_read_element(&self) -> bool {
        match self {
            Self::Unit
            | Self::Bool
            | Self::Int64
            | Self::UInt64
            | Self::UInt8
            | Self::Float64
            | Self::String => true,
            Self::Array(inner) | Self::Option(inner) => inner.is_owned_read_element(),
            Self::Tuple(elements) => elements.iter().all(Self::is_owned_read_element),
            Self::Result(ok, err) => ok.is_owned_read_element() && err.is_owned_read_element(),
            _ => false,
        }
    }
}

/// Canonical, concrete field layouts for certified struct instances.
/// Layouts contain only owned shapes; recursive nominal cycles are excluded.
pub type OwnedStructLayouts = BTreeMap<String, BTreeMap<String, TirType>>;

/// Certified enum variants and their ordered concrete payload types.
pub type OwnedEnumLayouts = BTreeMap<String, BTreeMap<String, Vec<TirType>>>;

impl TirType {
    /// Certify a read element against concrete nominal layouts. Unknown,
    /// recursive and borrowed layouts are rejected conservatively.
    pub fn is_owned_read_element_with_layouts(&self, layouts: &OwnedStructLayouts) -> bool {
        self.is_owned_read_element_with_nominal_layouts(layouts, &OwnedEnumLayouts::new())
    }

    /// Validate the complete mixed nominal graph, including enum payloads.
    pub fn is_owned_read_element_with_nominal_layouts(
        &self,
        layouts: &OwnedStructLayouts,
        enums: &OwnedEnumLayouts,
    ) -> bool {
        fn check(
            ty: &TirType,
            layouts: &OwnedStructLayouts,
            enums: &OwnedEnumLayouts,
            active: &mut HashSet<String>,
            checked: &mut HashMap<String, usize>,
            depth: usize,
        ) -> bool {
            if depth >= 64 {
                return false;
            }
            match ty {
                TirType::Struct(name) | TirType::Enum(name) => {
                    if name.is_empty()
                        || name.starts_with('$')
                        || (matches!(name.as_str(), "Option" | "Result")
                            && matches!(ty, TirType::Enum(_)))
                        || (layouts.contains_key(name) && enums.contains_key(name))
                        || !active.insert(name.clone())
                    {
                        return false;
                    }
                    if (matches!(ty, TirType::Struct(_)) && !layouts.contains_key(name))
                        || (matches!(ty, TirType::Enum(_)) && !enums.contains_key(name))
                    {
                        active.remove(name);
                        return false;
                    }
                    if checked.get(name).is_some_and(|previous| *previous >= depth) {
                        active.remove(name);
                        return true;
                    }
                    let valid = match ty {
                        TirType::Struct(_) => layouts.get(name).is_some_and(|fields| {
                            fields.iter().all(|(field, ty)| {
                                !field.is_empty()
                                    && check(ty, layouts, enums, active, checked, depth + 1)
                            })
                        }),
                        TirType::Enum(_) => enums.get(name).is_some_and(|variants| {
                            !variants.is_empty()
                                && variants.iter().all(|(variant, payloads)| {
                                    !variant.is_empty()
                                        && payloads.iter().all(|ty| {
                                            check(ty, layouts, enums, active, checked, depth + 1)
                                        })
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
                TirType::Array(inner) | TirType::Option(inner) => {
                    check(inner, layouts, enums, active, checked, depth + 1)
                }
                TirType::Tuple(elements) => elements
                    .iter()
                    .all(|ty| check(ty, layouts, enums, active, checked, depth + 1)),
                TirType::Result(ok, err) => {
                    check(ok, layouts, enums, active, checked, depth + 1)
                        && check(err, layouts, enums, active, checked, depth + 1)
                }
                _ => ty.is_owned_read_element(),
            }
        }
        check(
            self,
            layouts,
            enums,
            &mut HashSet::new(),
            &mut HashMap::new(),
            0,
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TirConst {
    Unit,
    Bool(bool),
    Int64(i64),
    UInt64(u64),
    Float64(f64),
    String(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TirKey {
    Field(String),
    Index(usize),
}

/// Origin of an exclusive array view. Parameter indices refer to an incoming
/// exclusive slice, not to a value materialized from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TirSliceSource {
    Owner(TirSlotId),
    Parameter(usize),
}

#[derive(Debug, Clone)]
pub enum TirInstr {
    Const(TirValueId, TirConst),
    Make(TirValueId, TirType, Option<String>, Vec<TirValueId>),
    MakeStruct(TirValueId, String, Vec<(String, TirValueId)>), // dest, struct_name, fields
    Get(TirValueId, TirValueId, TirKey),
    Set(TirValueId, TirValueId, TirKey, TirValueId), // dest, object, key, value
    Tag(TirValueId, TirValueId),
    Unwrap(TirValueId, TirValueId, String, u16),

    Slot(TirSlotId, TirType),
    /// Bind a declared slot to an incoming non-slice inout parameter's storage.
    /// This is a place binding, not a copy of the parameter's value.
    BindInout(TirSlotId, usize),
    Load(TirValueId, TirSlotId),
    /// Materialize an exclusive storage operand only at a verified direct call.
    /// It must not be used as an ordinary SSA value or escape the call.
    BorrowInout(TirValueId, TirSlotId),
    /// Exclusive subview consumed by a direct call; bounds are relative to source.
    BorrowSliceInout(TirValueId, TirSliceSource, TirValueId, TirValueId),
    /// Promote a verified local projection into a direct-call exclusive operand.
    BorrowProjectedSliceInout(TirValueId, TirSlotId, TirValueId, TirValueId, TirValueId),
    /// Access an element or length of an incoming exclusive slice parameter.
    InoutSliceGet(TirValueId, usize, TirValueId),
    InoutSliceSet(usize, TirValueId, TirValueId),
    InoutSliceLen(TirValueId, usize),
    /// Read-only subview of an incoming exclusive slice; bounds relative to it.
    ReadInoutSlice(TirValueId, usize, TirValueId, TirValueId),
    /// Non-owning read view of an initialized array of explicitly owned elements,
    /// including a verified scalar-array BindInout alias. Bounds are applied
    /// separately with Slice, preserving operand evaluation order.
    BorrowReadArray(TirValueId, TirSlotId),
    /// Read loan of an array reached through a nonempty static field path of a certified, frame-owned struct.
    /// The last operand is the claimed element type, independently verified.
    BorrowReadFieldArray(TirValueId, TirSlotId, String, Vec<String>, TirType),
    /// Select an array inside a local frame read loan by one checked index.
    /// A nonempty suffix starts with the selected nominal type, then fields.
    ProjectReadIndexArray(TirValueId, TirValueId, TirValueId, Vec<String>, TirType),
    Store(TirSlotId, TirValueId),

    Call(TirValueId, TirFunctionId, Vec<TirValueId>),
    // The referenced function receives captured values first, then call arguments.
    // The captured environment may be empty and requires no heap allocation.
    MakeClosure(TirValueId, TirFunctionId, Vec<TirValueId>),
    // VM Parity 2B.1b: borrowed capture representation (not yet executable).
    // Unlike MakeClosure, the environment names ORIGINAL storage slots; no
    // captured value is copied or moved by this instruction. Borrow lifetimes
    // and non-escaping enforcement belong to the later capture lowering gate.
    MakeClosureRef(TirValueId, TirFunctionId, Vec<TirSlotId>),
    /// Exclusive, non-owning captured storage. Only mutated through its owner handle.
    /// A separate instruction prevents read-only borrows from being silently upgraded.
    MakeClosureInout(TirValueId, TirFunctionId, Vec<TirSlotId>),
    CallClosure(TirValueId, TirValueId, Vec<TirValueId>),

    Add(TirValueId, TirValueId, TirValueId),
    Sub(TirValueId, TirValueId, TirValueId),
    Mul(TirValueId, TirValueId, TirValueId),
    Div(TirValueId, TirValueId, TirValueId),
    Eq(TirValueId, TirValueId, TirValueId),
    Lt(TirValueId, TirValueId, TirValueId),
    Gt(TirValueId, TirValueId, TirValueId),
    And(TirValueId, TirValueId, TirValueId),
    Or(TirValueId, TirValueId, TirValueId),
    Not(TirValueId, TirValueId),

    // Array/Slice dynamic operations
    GetIndex(TirValueId, TirValueId, TirValueId), // dest, object, index
    Slice(TirValueId, TirValueId, TirValueId, TirValueId), // dest, object, start, end
    Len(TirValueId, TirValueId),                  // dest, object
    Size(TirValueId, TirValueId),                 // dest, object
    Bytes(TirValueId, TirValueId),                // dest, object
    ArrayPush(TirValueId, TirValueId, TirValueId), // dest, array, value — produces new array with value appended
}

#[derive(Debug, Clone)]
pub enum TirTerminator {
    Br(TirBlockId),
    CondBr(TirValueId, TirBlockId, TirBlockId),
    Ret(Option<TirValueId>),
    Unreachable,
}

#[derive(Debug, Clone)]
pub struct TirBlock {
    pub id: TirBlockId,
    pub instrs: Vec<TirInstr>,
    pub terminator: Option<TirTerminator>,
}

#[derive(Debug, Clone)]
pub struct TirFunction {
    pub id: TirFunctionId,
    pub name: String,
    pub params: Vec<(TirValueId, TirType)>,
    /// Access modes, one per runtime parameter. Never a user-visible type.
    pub inout_params: Vec<bool>,
    /// Runtime parameter supplying the read-only returned slice, if any.
    /// The verifier must prove this contract on every reachable return.
    pub return_borrow: Option<usize>,
    pub return_type: TirType,
    pub is_extern: bool,
    pub blocks: Vec<TirBlock>,
    pub next_value_id: usize,
    pub next_block_id: usize,
    pub next_slot_id: usize,
    pub debug_slots: HashMap<TirSlotId, String>,
}

#[derive(Debug, Clone, Default)]
pub struct TirModule {
    /// Concrete owned struct layouts required by non-owning read elements.
    pub owned_struct_layouts: OwnedStructLayouts,
    /// Concrete owned enum payload layouts.
    pub owned_enum_layouts: OwnedEnumLayouts,
    pub functions: Vec<TirFunction>,
}

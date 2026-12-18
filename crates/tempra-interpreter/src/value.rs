use std::cell::{Cell, Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use tempra_hir::*;

#[derive(Debug, Clone)]
pub enum Value {
    Unit,
    Bool(bool),
    Int64(i64),
    UInt64(u64),
    UInt8(u8),
    Float64(f64),
    String(String),

    Array(Rc<RefCell<Vec<Value>>>),
    Slice(SliceValue),
    Tuple(Vec<Value>),

    Struct(StructInstance),

    Command(CommandValue),
    CommandResult(CommandResultValue),

    Result(Box<ValueResult>),
    Option(OptionValue),
    Error(String),
    Regex(RegexValue),
    Enum(Box<EnumValue>),
    Closure(Rc<ClosureValue>),
    Cell(Rc<OwnerSlot>),
    Namespace(String),
    Type(Type),
    ArrayIter(ArrayIterValue),
    SliceIter(SliceIterValue),
    StringIter { text: String, offset: usize },
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumValue {
    pub enum_name: String,
    pub variant_name: String,
    pub payloads: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ValueResult {
    Ok(Value),
    Err(Value),
}

#[derive(Debug, Clone, PartialEq)]
pub enum OptionValue {
    Some(Box<Value>),
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandValue {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub check: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandResultValue {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub success: bool,
}

/// Stable slot identity with a version for whole-value replacement. A stale
/// descriptor must not resolve a new value merely because the slot survives.
#[derive(Debug)]
pub struct OwnerSlot {
    value: RefCell<Value>,
    generation: Cell<Option<u64>>,
}

impl OwnerSlot {
    pub fn new(value: Value) -> Self {
        Self {
            value: RefCell::new(value),
            generation: Cell::new(Some(0)),
        }
    }

    pub fn borrow(&self) -> Ref<'_, Value> {
        self.value.borrow()
    }

    pub(crate) fn borrow_mut(&self) -> RefMut<'_, Value> {
        self.value.borrow_mut()
    }

    pub(crate) fn replace(&self, value: Value) {
        *self.value.borrow_mut() = value;
        self.invalidate();
    }

    fn invalidate(&self) {
        // Exhaustion fails closed, rather than wrapping and reviving a loan.
        self.generation
            .set(self.generation.get().and_then(|n| n.checked_add(1)));
    }
}

/// A read or exclusive view resolves a lexical owner slot at use time.
/// The descriptor never retains the slot or its backing buffer.
#[derive(Debug, Clone)]
pub struct BorrowPlace {
    root: Weak<OwnerSlot>,
    generation: Option<u64>,
    path: Vec<PlaceStep>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PlaceStep {
    Field(String),
    Index(usize),
}

impl PartialEq for BorrowPlace {
    fn eq(&self, other: &Self) -> bool {
        self.root.ptr_eq(&other.root)
            && self.generation == other.generation
            && self.path == other.path
    }
}

impl BorrowPlace {
    pub(crate) fn new(root: &Rc<OwnerSlot>) -> Self {
        Self {
            root: Rc::downgrade(root),
            generation: root.generation.get(),
            path: Vec::new(),
        }
    }

    fn live_root(&self) -> Option<Rc<OwnerSlot>> {
        let root = self.root.upgrade()?;
        (self.generation.is_some() && self.generation == root.generation.get()).then_some(root)
    }

    pub(crate) fn field(mut self, field: String) -> Self {
        self.path.push(PlaceStep::Field(field));
        self
    }

    pub(crate) fn index(mut self, index: usize) -> Self {
        self.path.push(PlaceStep::Index(index));
        self
    }

    pub(crate) fn with_value<T>(&self, f: impl FnOnce(&Value) -> T) -> Option<T> {
        fn visit<T, F: FnOnce(&Value) -> T>(value: &Value, path: &[PlaceStep], f: F) -> Option<T> {
            match path.split_first() {
                None => Some(f(value)),
                Some((PlaceStep::Field(field), rest)) => match value {
                    Value::Struct(record) => visit(record.fields.get(field)?, rest, f),
                    _ => None,
                },
                Some((PlaceStep::Index(index), rest)) => match value {
                    Value::Array(array) => {
                        let values = array.try_borrow().ok()?;
                        visit(values.get(*index)?, rest, f)
                    }
                    _ => None,
                },
            }
        }
        let root = self.live_root()?;
        let value = root.value.try_borrow().ok()?;
        visit(&value, &self.path, f)
    }

    /// Detach owning copies on every array edge of a mutable projection.
    /// A mutation through an existing exclusive view keeps its descriptor
    /// generation; an ordinary owner write invalidates prior views.
    pub(crate) fn mutate_array(
        &self,
        invalidate: bool,
        f: impl FnOnce(&mut Vec<Value>) -> Option<()>,
    ) -> Option<()> {
        fn visit<F: FnOnce(&mut Vec<Value>) -> Option<()>>(
            value: &mut Value,
            path: &[PlaceStep],
            f: F,
        ) -> Option<()> {
            match path.split_first() {
                None => match value {
                    Value::Array(array) => {
                        drop(array.try_borrow().ok()?);
                        f(Rc::make_mut(array).get_mut())
                    }
                    _ => None,
                },
                Some((PlaceStep::Field(field), rest)) => match value {
                    Value::Struct(record) => visit(record.fields.get_mut(field)?, rest, f),
                    _ => None,
                },
                Some((PlaceStep::Index(index), rest)) => match value {
                    Value::Array(array) => {
                        drop(array.try_borrow().ok()?);
                        visit(Rc::make_mut(array).get_mut().get_mut(*index)?, rest, f)
                    }
                    _ => None,
                },
            }
        }
        let root = self.live_root()?;
        let mut value = root.value.try_borrow_mut().ok()?;
        visit(&mut value, &self.path, f)?;
        if invalidate {
            root.invalidate();
        }
        Some(())
    }

    pub(crate) fn array(&self) -> Option<Rc<RefCell<Vec<Value>>>> {
        self.with_value(|value| match value {
            Value::Array(array) => Some(array.clone()),
            _ => None,
        })
        .flatten()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SliceParent {
    Values(BorrowPlace),
    Bytes(BorrowPlace),
}

#[derive(Debug, Clone)]
pub struct SliceValue {
    pub parent: SliceParent,
    pub start: usize,
    pub end: usize,
}

impl PartialEq for SliceValue {
    fn eq(&self, other: &Self) -> bool {
        if self.start != other.start || self.end != other.end || !self.is_live() || !other.is_live()
        {
            return false;
        }
        match (&self.parent, &other.parent) {
            (SliceParent::Values(a), SliceParent::Values(b))
            | (SliceParent::Bytes(a), SliceParent::Bytes(b)) => a
                .with_value(|left| b.with_value(|right| left == right))
                .flatten()
                .unwrap_or(false),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArrayIterValue {
    pub array: Rc<RefCell<Vec<Value>>>,
    pub index: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SliceIterValue {
    pub slice: SliceValue,
    pub index: usize,
}

impl SliceValue {
    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Check the entire descriptor, including empty ranges and expired owners.
    pub fn is_live(&self) -> bool {
        if self.start > self.end {
            return false;
        }
        match &self.parent {
            SliceParent::Values(place) => place
                .with_value(|value| match value {
                    Value::Array(array) => {
                        array.try_borrow().ok().is_some_and(|a| self.end <= a.len())
                    }
                    _ => false,
                })
                .unwrap_or(false),
            SliceParent::Bytes(place) => place
                .with_value(|value| match value {
                    Value::String(text) => self.end <= text.len(),
                    _ => false,
                })
                .unwrap_or(false),
        }
    }

    pub fn get(&self, index: usize) -> Option<Value> {
        if index >= self.len() || !self.is_live() {
            return None;
        }
        let absolute = self.start.checked_add(index)?;
        match &self.parent {
            SliceParent::Values(place) => place
                .with_value(|value| match value {
                    Value::Array(array) => array.try_borrow().ok()?.get(absolute).cloned(),
                    _ => None,
                })
                .flatten(),
            SliceParent::Bytes(place) => place
                .with_value(|value| match value {
                    Value::String(text) => text.as_bytes().get(absolute).copied().map(Value::UInt8),
                    _ => None,
                })
                .flatten(),
        }
    }

    /// Explicit owned materialization; an expired view is not an empty slice.
    pub fn to_vec(&self) -> Option<Vec<Value>> {
        if !self.is_live() {
            return None;
        }
        (0..self.len()).map(|i| self.get(i)).collect()
    }
}

/// The structured Regex IR — a real value type, not just a text pattern.
#[derive(Debug, Clone, PartialEq)]
pub enum RegexValue {
    Text(String),
    Any,
    Seq(Vec<RegexValue>),
    Alt(Vec<RegexValue>),
    Optional(Box<RegexValue>),
    ZeroOrMore(Box<RegexValue>),
    OneOrMore(Box<RegexValue>),
    Start,
    End,
    Digit,
    Space,
    Word,
}

impl RegexValue {
    pub fn is_match(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        for pos in 0..=chars.len() {
            if self.match_at(&chars, pos).is_some() {
                return true;
            }
        }
        false
    }

    pub fn replace_all(&self, text: &str, replacement: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut result = String::new();
        let mut scan_pos = 0usize;
        let mut emit_pos = 0usize;

        while scan_pos <= chars.len() {
            match self.match_at(&chars, scan_pos) {
                Some(end) if end > scan_pos => {
                    for ch in &chars[emit_pos..scan_pos] {
                        result.push(*ch);
                    }
                    result.push_str(replacement);
                    emit_pos = end;
                    scan_pos = end;
                }
                Some(_end) => {
                    // Zero-width match rule:
                    // emit one replacement at this position, then advance by at least one scalar.
                    for ch in &chars[emit_pos..scan_pos] {
                        result.push(*ch);
                    }
                    result.push_str(replacement);
                    if scan_pos < chars.len() {
                        result.push(chars[scan_pos]);
                        emit_pos = scan_pos + 1;
                        scan_pos += 1;
                    } else {
                        emit_pos = scan_pos;
                        scan_pos += 1;
                    }
                }
                None => {
                    scan_pos += 1;
                }
            }
        }

        for ch in &chars[emit_pos..] {
            result.push(*ch);
        }
        result
    }

    fn match_at(&self, chars: &[char], pos: usize) -> Option<usize> {
        Self::match_here(self, chars, pos)
    }

    fn match_here(re: &RegexValue, chars: &[char], pos: usize) -> Option<usize> {
        match re {
            RegexValue::Text(s) => {
                let tc: Vec<char> = s.chars().collect();
                if pos + tc.len() > chars.len() {
                    return None;
                }
                for (i, &c) in tc.iter().enumerate() {
                    if chars[pos + i] != c {
                        return None;
                    }
                }
                Some(pos + tc.len())
            }
            RegexValue::Any => {
                if pos < chars.len() {
                    Some(pos + 1)
                } else {
                    None
                }
            }
            RegexValue::Seq(parts) => {
                let mut cur = pos;
                for p in parts {
                    cur = Self::match_here(p, chars, cur)?;
                }
                Some(cur)
            }
            RegexValue::Alt(alts) => {
                for a in alts {
                    if let Some(end) = Self::match_here(a, chars, pos) {
                        return Some(end);
                    }
                }
                None
            }
            RegexValue::Optional(inner) => Some(Self::match_here(inner, chars, pos).unwrap_or(pos)),
            RegexValue::ZeroOrMore(inner) => {
                let mut cur = pos;
                loop {
                    match Self::match_here(inner, chars, cur) {
                        Some(next) if next > cur => cur = next,
                        _ => break,
                    }
                }
                Some(cur)
            }
            RegexValue::OneOrMore(inner) => {
                let first = Self::match_here(inner, chars, pos)?;
                let mut cur = first;
                loop {
                    match Self::match_here(inner, chars, cur) {
                        Some(next) if next > cur => cur = next,
                        _ => break,
                    }
                }
                Some(cur)
            }
            RegexValue::Start => {
                if pos == 0 {
                    Some(0)
                } else {
                    None
                }
            }
            RegexValue::End => {
                if pos == chars.len() {
                    Some(pos)
                } else {
                    None
                }
            }
            RegexValue::Digit => {
                if pos < chars.len() && chars[pos].is_ascii_digit() {
                    Some(pos + 1)
                } else {
                    None
                }
            }
            RegexValue::Space => {
                if pos < chars.len() && chars[pos].is_whitespace() {
                    Some(pos + 1)
                } else {
                    None
                }
            }
            RegexValue::Word => {
                if pos < chars.len() && (chars[pos].is_alphanumeric() || chars[pos] == '_') {
                    Some(pos + 1)
                } else {
                    None
                }
            }
        }
    }
}

impl std::fmt::Display for RegexValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegexValue::Text(s) => write!(f, "Regex.text({:?})", s),
            RegexValue::Any => write!(f, "Regex.any()"),
            RegexValue::Seq(parts) => {
                write!(f, "Regex.seq(")?;
                for (i, p) in parts.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", p)?;
                }
                write!(f, ")")
            }
            RegexValue::Alt(alts) => {
                write!(f, "Regex.alt(")?;
                for (i, a) in alts.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", a)?;
                }
                write!(f, ")")
            }
            RegexValue::Optional(inner) => write!(f, "Regex.optional({})", inner),
            RegexValue::ZeroOrMore(inner) => write!(f, "Regex.zero_or_more({})", inner),
            RegexValue::OneOrMore(inner) => write!(f, "Regex.one_or_more({})", inner),
            RegexValue::Start => write!(f, "Regex.start()"),
            RegexValue::End => write!(f, "Regex.end()"),
            RegexValue::Digit => write!(f, "Regex.digit()"),
            RegexValue::Space => write!(f, "Regex.space()"),
            RegexValue::Word => write!(f, "Regex.word()"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructInstance {
    pub name: String,
    pub fields: HashMap<String, Value>,
}

#[derive(Debug, Clone)]
pub struct ClosureValue {
    pub params: Vec<HirParameter>,
    pub body: HirBlock,
    pub captures: HashMap<String, Value>,
    pub is_recursive: bool,
}

impl PartialEq for ClosureValue {
    fn eq(&self, _other: &Self) -> bool {
        false // Closures are not comparable
    }
}

impl Value {
    /// Reject expired descriptors hidden inside ordinary values. At a public
    /// execution boundary no dynamic descriptor may escape, even if live.
    /// Track identity on shared/cyclic host objects (including recursive self).
    pub(crate) fn check_views(&self, external: bool) -> Result<(), &'static str> {
        use std::collections::HashSet;
        fn visit(
            value: &Value,
            external: bool,
            seen: &mut HashSet<(u8, *const ())>,
            depth: usize,
        ) -> Result<(), &'static str> {
            if depth >= 128 {
                return Err("borrowed boundary value nesting exceeds limit");
            }
            let next = depth + 1;
            let check_view = |view: &SliceValue| {
                if !view.is_live() {
                    Err("borrowed return owner expired")
                } else if external {
                    Err("dynamic view cannot cross public HIR boundary")
                } else {
                    Ok(())
                }
            };
            match value {
                Value::Slice(view) => check_view(view)?,
                Value::SliceIter(iter) => check_view(&iter.slice)?,
                Value::Array(array) | Value::ArrayIter(ArrayIterValue { array, .. }) => {
                    if seen.insert((0, Rc::as_ptr(array).cast())) {
                        let values = array
                            .try_borrow()
                            .map_err(|_| "borrowed boundary array unavailable")?;
                        for value in values.iter() {
                            visit(value, external, seen, next)?;
                        }
                    }
                }
                Value::Tuple(values) => {
                    for value in values {
                        visit(value, external, seen, next)?;
                    }
                }
                Value::Struct(record) => {
                    let mut fields: Vec<_> = record.fields.iter().collect();
                    fields.sort_by_key(|(left, _)| *left);
                    for (_, value) in fields {
                        visit(value, external, seen, next)?;
                    }
                }
                Value::Enum(record) => {
                    for value in &record.payloads {
                        visit(value, external, seen, next)?;
                    }
                }
                Value::Option(OptionValue::Some(value)) => visit(value, external, seen, next)?,
                Value::Result(result) => match result.as_ref() {
                    ValueResult::Ok(value) | ValueResult::Err(value) => {
                        visit(value, external, seen, next)?
                    }
                },
                Value::Closure(closure) => {
                    if seen.insert((1, Rc::as_ptr(closure).cast())) {
                        let mut captures: Vec<_> = closure.captures.iter().collect();
                        captures.sort_by_key(|(left, _)| *left);
                        for (_, value) in captures {
                            visit(value, external, seen, next)?;
                        }
                    }
                }
                Value::Cell(cell) if seen.insert((2, Rc::as_ptr(cell).cast())) => {
                    let value = cell
                        .value
                        .try_borrow()
                        .map_err(|_| "borrowed boundary cell unavailable")?;
                    visit(&value, external, seen, next)?;
                }
                _ => {}
            }
            Ok(())
        }
        visit(self, external, &mut HashSet::new(), 0)
    }

    /// Returns a human-readable type name for use in runtime error messages.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Unit => "Unit",
            Value::Bool(_) => "Bool",
            Value::Int64(_) => "Int",
            Value::UInt64(_) => "UInt64",
            Value::UInt8(_) => "UInt8",
            Value::Float64(_) => "Float",
            Value::String(_) => "String",
            Value::Array(_) => "Array",
            Value::Slice(_) => "Slice",
            Value::Tuple(_) => "Tuple",
            Value::Struct(_) => "Struct",
            Value::Command(_) => "Command",
            Value::CommandResult(_) => "CommandResult",
            Value::Result(_) => "Result",
            Value::Option(_) => "Option",
            Value::Error(_) => "Error",
            Value::Regex(_) => "Regex",
            Value::Enum(_) => "Enum",
            Value::Closure(_) => "Function",
            Value::Cell(c) => c.borrow().type_name(),
            Value::Namespace(_) => "Namespace",
            Value::Type(_) => "Type",
            Value::ArrayIter(_) => "ArrayIter",
            Value::SliceIter(_) => "SliceIter",
            Value::StringIter { .. } => "StringIter",
        }
    }

    pub fn to_repr(&self) -> String {
        match self {
            Value::String(s) => format!("\"{}\"", s),
            Value::Array(arr) => {
                let elems: Vec<String> = arr.borrow().iter().map(|v| v.to_repr()).collect();
                format!("[{}]", elems.join(", "))
            }
            Value::Slice(slice) => match slice.to_vec() {
                Some(values) => format!(
                    "[{}]",
                    values
                        .iter()
                        .map(Value::to_repr)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                None => "<expired slice>".to_string(),
            },
            Value::Tuple(tup) => {
                let elems: Vec<String> = tup.iter().map(|v| v.to_repr()).collect();
                format!("({})", elems.join(", "))
            }
            Value::Struct(s) => {
                let mut fields: Vec<String> = s
                    .fields
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k, v.to_repr()))
                    .collect();
                fields.sort();
                format!("{} {{ {} }}", s.name, fields.join(", "))
            }
            Value::Enum(e) => {
                if e.payloads.is_empty() {
                    e.variant_name.clone()
                } else {
                    let elems: Vec<String> = e.payloads.iter().map(|v| v.to_repr()).collect();
                    format!("{}({})", e.variant_name, elems.join(", "))
                }
            }
            Value::Closure(_) => "fn(...)".to_string(),
            Value::Namespace(n) => n.clone(),
            Value::ArrayIter(_) => "ArrayIter(...)".to_string(),
            Value::SliceIter(_) => "SliceIter(...)".to_string(),
            Value::StringIter { .. } => "StringIter(...)".to_string(),
            _ => self.to_string(),
        }
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Unit => write!(f, "()"),
            Value::Bool(b) => write!(f, "{}", b),
            Value::Int64(i) => write!(f, "{}", i),
            Value::UInt64(i) => write!(f, "{}", i),
            Value::UInt8(i) => write!(f, "{}", i),
            Value::Float64(fl) => write!(f, "{}", fl),
            Value::String(s) => write!(f, "{}", s), // Direct string output for print
            Value::Array(arr) => {
                write!(f, "[")?;
                for (i, val) in arr.borrow().iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", val.to_repr())?;
                }
                write!(f, "]")
            }
            Value::Slice(_) => {
                write!(f, "{}", self.to_repr())
            }
            Value::Tuple(tup) => {
                write!(f, "(")?;
                for (i, val) in tup.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", val.to_repr())?;
                }
                write!(f, ")")
            }
            Value::Struct(s) => {
                write!(f, "{} {{ ", s.name)?;
                let mut keys: Vec<&String> = s.fields.keys().collect();
                keys.sort();
                for (i, k) in keys.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}: {}", k, s.fields.get(*k).unwrap().to_repr())?;
                }
                write!(f, " }}")
            }
            Value::Command(c) => {
                write!(f, "Command(\"{}\", args={:?}", c.program, c.args)?;
                if let Some(cwd) = &c.cwd {
                    write!(f, ", cwd=\"{}\"", cwd)?;
                }
                if c.check {
                    write!(f, ", check=true")?;
                }
                write!(f, ")")
            }
            Value::CommandResult(r) => write!(
                f,
                "CommandResult(exit_code={}, success={})",
                r.exit_code, r.success
            ),
            Value::Result(res) => match res.as_ref() {
                ValueResult::Ok(v) => write!(f, "Ok({})", v.to_repr()),
                ValueResult::Err(v) => write!(f, "Err({})", v.to_repr()),
            },
            Value::Error(msg) => write!(f, "Error(\"{}\")", msg),
            Value::Regex(re) => write!(f, "{}", re),
            Value::Option(opt) => match opt {
                OptionValue::Some(v) => write!(f, "Some({})", v.to_repr()),
                OptionValue::None => write!(f, "None"),
            },
            Value::Enum(e) => {
                if e.payloads.is_empty() {
                    write!(f, "{}", e.variant_name)
                } else {
                    write!(f, "{}(", e.variant_name)?;
                    for (i, p) in e.payloads.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{}", p.to_repr())?;
                    }
                    write!(f, ")")
                }
            }
            Value::Closure(_) => write!(f, "fn(...)"),
            Value::Cell(c) => write!(f, "Ref({})", c.borrow().to_repr()),
            Value::Namespace(n) => write!(f, "{}", n),
            Value::Type(t) => write!(f, "{}", t),
            Value::ArrayIter(_) => write!(f, "ArrayIter(...)"),
            Value::SliceIter(_) => write!(f, "SliceIter(...)"),
            Value::StringIter { .. } => write!(f, "StringIter(...)"),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Unit, Value::Unit) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int64(a), Value::Int64(b)) => a == b,
            (Value::UInt64(a), Value::UInt64(b)) => a == b,
            (Value::UInt8(a), Value::UInt8(b)) => a == b,
            (Value::Float64(a), Value::Float64(b)) => a == b,
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Array(a), Value::Array(b)) => *a.borrow() == *b.borrow(),
            (Value::Slice(a), Value::Slice(b)) => a == b,
            (Value::Tuple(a), Value::Tuple(b)) => a == b,
            (Value::Struct(a), Value::Struct(b)) => a == b,
            (Value::Command(a), Value::Command(b)) => a == b,
            (Value::CommandResult(a), Value::CommandResult(b)) => a == b,
            (Value::Result(a), Value::Result(b)) => a == b,
            (Value::Option(a), Value::Option(b)) => a == b,
            (Value::Error(a), Value::Error(b)) => a == b,
            (Value::Regex(a), Value::Regex(b)) => a == b,
            (Value::Enum(a), Value::Enum(b)) => a == b,
            (Value::Closure(a), Value::Closure(b)) => Rc::ptr_eq(a, b),
            (Value::Cell(a), Value::Cell(b)) => Rc::ptr_eq(a, b) || *a.borrow() == *b.borrow(),
            (Value::Namespace(a), Value::Namespace(b)) => a == b,
            (Value::Type(a), Value::Type(b)) => a == b,
            (Value::ArrayIter(a), Value::ArrayIter(b)) => a == b,
            (Value::SliceIter(a), Value::SliceIter(b)) => a == b,
            (
                Value::StringIter { text: a, offset: i },
                Value::StringIter { text: b, offset: j },
            ) => a == b && i == j,
            _ => false,
        }
    }
}

#[cfg(test)]
mod slot_generation_tests {
    use super::*;

    #[test]
    fn a4_1df_hir_generation_exhaustion_does_not_revive_descriptors() {
        let owner = Rc::new(OwnerSlot::new(Value::String("A".into())));
        owner.generation.set(Some(u64::MAX));
        let place = BorrowPlace::new(&owner);
        assert_eq!(
            place.with_value(Clone::clone),
            Some(Value::String("A".into()))
        );
        owner.replace(Value::String("B".into()));
        assert!(place.with_value(Clone::clone).is_none());
        assert!(BorrowPlace::new(&owner).with_value(Clone::clone).is_none());
        owner.replace(Value::String("A".into()));
        assert!(place.with_value(Clone::clone).is_none());
    }

    #[test]
    fn a4_1df_hir_external_boundary_rejects_live_nested_dynamic_view() {
        let owner = Rc::new(OwnerSlot::new(Value::String("A".into())));
        let view = SliceValue {
            parent: SliceParent::Bytes(BorrowPlace::new(&owner)),
            start: 0,
            end: 1,
        };
        let nested = Value::Tuple(vec![Value::Option(OptionValue::Some(Box::new(
            Value::Slice(view),
        )))]);
        assert_eq!(nested.check_views(false), Ok(()));
        assert_eq!(
            nested.check_views(true),
            Err("dynamic view cannot cross public HIR boundary")
        );
        drop(owner);
        assert_eq!(
            nested.check_views(false),
            Err("borrowed return owner expired")
        );
    }
}

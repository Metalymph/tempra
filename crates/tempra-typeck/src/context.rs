use crate::env::ScopeStack;
use crate::error::TypeError;
use crate::types::{resolve_named_type, ComptimeValue, GenericParamId, Type};
use std::collections::{HashMap, HashSet};
use tempra_ast::Visibility;
use tempra_hir::types::substitute_self;
use tempra_hir::*;
use tempra_span::Span;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericParam {
    pub id: crate::types::GenericParamId,
    pub name: String,
    pub constraint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SpecializationKey {
    /// Temporary: use function name for Phase 2 bookkeeping.
    /// Phase 3 must transition to a stable FunctionId.
    pub function_name: String,
    /// Ordered list of type arguments (T, U, etc.).
    pub type_args: Vec<Type>,
    /// Ordered list of compile-time values for 'comptime' parameters.
    /// NOTE: Runtime parameters MUST NOT enter the specialization key.
    /// NOTE: Float comptime values remain unsupported due to Hash/Eq requirements.
    pub comptime_args: Vec<ComptimeValue>,
}

/// Deduplicated specialization requests in deterministic first-request order.
///
/// The hash set is used only for membership. Iteration always follows the
/// order in which unique requests were first observed during semantic
/// traversal.
#[derive(Debug, Clone, Default)]
pub struct SpecializationRegistry {
    ordered: Vec<SpecializationKey>,
    seen: HashSet<SpecializationKey>,
}

impl SpecializationRegistry {
    /// Records a specialization request without changing the order of an
    /// existing request.
    pub fn insert(&mut self, key: SpecializationKey) -> bool {
        if !self.seen.insert(key.clone()) {
            return false;
        }
        self.ordered.push(key);
        true
    }

    /// Iterates over unique requests in deterministic first-request order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &SpecializationKey> {
        self.ordered.iter()
    }

    /// Returns the number of unique specialization requests.
    pub fn len(&self) -> usize {
        self.ordered.len()
    }

    /// Returns whether no specialization has been requested.
    pub fn is_empty(&self) -> bool {
        self.ordered.is_empty()
    }
}

impl<'a> IntoIterator for &'a SpecializationRegistry {
    type Item = &'a SpecializationKey;
    type IntoIter = std::slice::Iter<'a, SpecializationKey>;

    fn into_iter(self) -> Self::IntoIter {
        self.ordered.iter()
    }
}

#[derive(Debug, Clone)]
pub struct FunctionParam {
    pub name: String,
    pub ty: Type,
    pub is_inout: bool,
    pub kind: tempra_ast::ParameterKind,
}

/// Metadata about a function signature used during type checking.
#[derive(Debug, Clone)]
pub struct FunctionSignature {
    pub visibility: Visibility,
    pub generic_params: Vec<GenericParam>,
    pub params: Vec<FunctionParam>,
    pub return_type: Type,
    pub is_fallible: bool,
}

/// Metadata about a struct definition.
#[derive(Debug, Clone)]
pub struct StructInfo {
    pub visibility: Visibility,
    pub generic_params: Vec<GenericParam>,
    pub fields: HashMap<String, StructFieldInfo>,
    pub field_order: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct StructFieldInfo {
    pub visibility: Visibility,
    pub ty: Type,
    pub is_mutable: bool,
    pub has_default: bool,
}

/// Metadata about an enum definition.
#[derive(Debug, Clone)]
pub struct EnumInfo {
    pub visibility: Visibility,
    pub generic_params: Vec<GenericParam>,
    pub variants: HashMap<String, Vec<Type>>,
}

#[derive(Debug, Clone)]
pub struct InterfaceInfo {
    pub name: String,
    pub visibility: Visibility,
    pub methods: HashMap<String, InterfaceMethodRequirementInfo>,
    pub(crate) method_order: Vec<String>,
    pub associated_types: Vec<String>,
}

impl InterfaceInfo {
    pub(crate) fn insert_method(&mut self, name: String, method: InterfaceMethodRequirementInfo) {
        if !self.methods.contains_key(&name) {
            self.method_order.push(name.clone());
        }
        self.methods.insert(name, method);
    }

    pub(crate) fn methods_in_declaration_order(
        &self,
    ) -> impl Iterator<Item = (&str, &InterfaceMethodRequirementInfo)> {
        self.method_order
            .iter()
            .filter_map(|name| self.methods.get(name).map(|method| (name.as_str(), method)))
    }
}

#[derive(Debug, Clone)]
pub struct InterfaceMethodRequirementInfo {
    pub name: String,
    pub params: Vec<Type>,
    pub param_inout: Vec<bool>,
    pub return_type: Type,
}

/// Global type-checking context that is built in a registration pass and
/// then queried during the checking pass.
#[derive(Clone)]
pub struct TypeContext {
    pub functions: HashMap<String, FunctionSignature>,
    /// Proven, single-source borrowed-return contracts (§14.9), keyed by qualified name.
    pub borrow_summaries: std::collections::BTreeMap<String, crate::borrow_summary::BorrowSummary>,
    /// Inferred non-escaping callback parameters (§16.5).
    pub callback_summaries:
        std::collections::BTreeMap<String, crate::callback_contract::CallbackSummary>,
    /// Candidates for a concrete, non-escaping builtin Slice observation.
    pub(crate) slice_observers: std::collections::BTreeMap<String, (usize, String)>,
    /// Closed builtin iterator observer templates; concrete calls are checked separately.
    pub(crate) borrowed_iterator_observers: std::collections::BTreeMap<String, usize>,
    /// Closed direct edges, certified in declaration order from concrete observer templates.
    pub(crate) borrowed_iterator_forwarders: std::collections::BTreeMap<String, String>,
    /// A candidate forwarding body must resolve its single symbolic call to this target.
    pub(crate) active_iterator_forward_target: Option<String>,
    pub structs: HashMap<String, StructInfo>,
    pub enums: HashMap<String, EnumInfo>,
    pub interfaces: HashMap<String, InterfaceInfo>,
    interface_order: Vec<String>,
    pub variant_to_enums: HashMap<String, Vec<String>>,
    /// Methods defined in 'extend' blocks, keyed by the target type.
    pub extends: HashMap<Type, Vec<String>>,
    pub scopes: ScopeStack,
    pub errors: Vec<TypeError>,
    pub current_return_type: Option<Type>,
    pub current_is_fallible: bool,
    /// The name of the interface currently being checked, if any.
    pub current_interface: Option<String>,
    pub current_generic_params: Vec<GenericParamId>,
    pub current_generic_params_info: Vec<GenericParam>,
    pub next_generic_param_id: u32,
    pub is_comptime: bool,
    pub interpreter: Option<tempra_interpreter::interpreter::Interpreter>,
    /// Bookkeeping for specializations requested during typechecking.
    pub specialization_log: SpecializationRegistry,
    /// Collected typecheck facts.
    pub facts: crate::facts::TypecheckFacts,
    /// Helper declaration span maps.
    pub struct_field_spans: HashMap<(String, String), Span>,
    pub enum_variant_spans: HashMap<(String, String), Span>,
    pub method_spans: HashMap<(String, String), Span>,
    pub function_spans: HashMap<String, Span>,
    pub source_text: Option<String>,
    pub current_module: String,
    pub imports: HashMap<String, String>,
    pub modules: HashSet<String>,
    pub is_single_file_fallback: bool,
    pub module_facts: HashMap<String, crate::facts::TypecheckFacts>,
}

impl Default for TypeContext {
    fn default() -> Self {
        Self::new()
    }
}

/// Work limit for one concrete-layout ownership proof. Each materialized
/// type node is charged before cloning, including repeated generic arguments.
/// Exhaustion is conservative: no owned-layout proof is produced.
#[derive(Debug)]
pub struct TypeExpansionBudget {
    remaining_nodes: usize,
}

impl Default for TypeExpansionBudget {
    fn default() -> Self {
        Self {
            remaining_nodes: 4096,
        }
    }
}

impl TypeExpansionBudget {
    /// Consume one unit of traversal or construction work.
    pub fn charge_node(&mut self) -> Option<()> {
        self.remaining_nodes = self.remaining_nodes.checked_sub(1)?;
        Some(())
    }

    /// Charge the complete concrete type tree before a deep clone or hash.
    /// Repeated subtrees count separately; unresolved types cannot certify.
    pub fn charge_type(&mut self, ty: &Type) -> Option<()> {
        self.charge_type_at(ty, 0)
    }

    fn charge_type_at(&mut self, ty: &Type, depth: usize) -> Option<()> {
        if depth >= 64 {
            return None;
        }
        self.charge_node()?;
        match ty {
            Type::GenericParam { .. }
            | Type::Projection { .. }
            | Type::Associated(_, _)
            | Type::SelfType
            | Type::Unknown
            | Type::Error => return None,
            Type::Array(inner)
            | Type::Slice(inner)
            | Type::Option(inner)
            | Type::ArrayIter(inner)
            | Type::SliceIter(inner)
            | Type::Meta(inner) => self.charge_type_at(inner, depth + 1)?,
            Type::Tuple(items) | Type::Struct(_, items) | Type::Enum(_, items) => {
                for item in items {
                    self.charge_type_at(item, depth + 1)?;
                }
            }
            Type::Result(ok, err) => {
                self.charge_type_at(ok, depth + 1)?;
                self.charge_type_at(err, depth + 1)?;
            }
            Type::Function(params, ret) => {
                for param in params {
                    self.charge_type_at(param, depth + 1)?;
                }
                self.charge_type_at(ret, depth + 1)?;
            }
            _ => {}
        }
        Some(())
    }
}

fn substitute(
    ty: &Type,
    args: &HashMap<GenericParamId, &Type>,
    budget: &mut TypeExpansionBudget,
    depth: usize,
) -> Option<Type> {
    if depth >= 64 {
        return None;
    }
    budget.charge_node()?;
    fn list(
        items: &[Type],
        args: &HashMap<GenericParamId, &Type>,
        budget: &mut TypeExpansionBudget,
        depth: usize,
    ) -> Option<Vec<Type>> {
        items
            .iter()
            .map(|ty| substitute(ty, args, budget, depth))
            .collect()
    }
    Some(match ty {
        Type::GenericParam { id, .. } => {
            let concrete = *args.get(id)?;
            budget.charge_type_at(concrete, depth)?;
            (*concrete).clone()
        }
        Type::Projection { .. }
        | Type::Associated(_, _)
        | Type::SelfType
        | Type::Unknown
        | Type::Error => return None,
        Type::Array(t) => Type::Array(Box::new(substitute(t, args, budget, depth + 1)?)),
        Type::Slice(t) => Type::Slice(Box::new(substitute(t, args, budget, depth + 1)?)),
        Type::Option(t) => Type::Option(Box::new(substitute(t, args, budget, depth + 1)?)),
        Type::ArrayIter(t) => Type::ArrayIter(Box::new(substitute(t, args, budget, depth + 1)?)),
        Type::SliceIter(t) => Type::SliceIter(Box::new(substitute(t, args, budget, depth + 1)?)),
        Type::Meta(t) => Type::Meta(Box::new(substitute(t, args, budget, depth + 1)?)),
        Type::Result(a, b) => Type::Result(
            Box::new(substitute(a, args, budget, depth + 1)?),
            Box::new(substitute(b, args, budget, depth + 1)?),
        ),
        Type::Tuple(ts) => Type::Tuple(list(ts, args, budget, depth + 1)?),
        Type::Function(ps, r) => Type::Function(
            list(ps, args, budget, depth + 1)?,
            Box::new(substitute(r, args, budget, depth + 1)?),
        ),
        Type::Struct(n, ts) => Type::Struct(n.clone(), list(ts, args, budget, depth + 1)?),
        Type::Enum(n, ts) => Type::Enum(n.clone(), list(ts, args, budget, depth + 1)?),
        other => other.clone(),
    })
}

impl TypeContext {
    /// The actual qualified target of a certified closed iterator forwarding edge.
    pub fn borrowed_iterator_forward_target(&self, source: &str) -> Option<&str> {
        self.borrowed_iterator_forwarders
            .get(source)
            .map(String::as_str)
    }

    /// Instantiate the entire enum declaration with concrete semantic arguments.
    /// Charge all substitutions under the caller's cumulative proof budget.
    pub fn concrete_enum_variants_with_budget(
        &self,
        name: &str,
        args: &[Type],
        budget: &mut TypeExpansionBudget,
    ) -> Option<std::collections::BTreeMap<String, Vec<Type>>> {
        let info = self.enums.get(name)?;
        if info.generic_params.len() != args.len()
            || info.variants.is_empty()
            || name.is_empty()
            || name.starts_with('$')
            || matches!(name, "Option" | "Result")
        {
            return None;
        }
        for arg in args {
            budget.charge_type(arg)?;
        }
        let substitutions = info
            .generic_params
            .iter()
            .zip(args)
            .map(|(p, t)| (p.id, t))
            .collect();
        let mut variants = std::collections::BTreeMap::new();
        for (name, payloads) in &info.variants {
            budget.charge_node()?;
            variants.insert(name, payloads);
        }
        let mut result = std::collections::BTreeMap::new();
        for (variant, payloads) in variants {
            if variant.is_empty() || payloads.len() > u16::MAX as usize {
                return None;
            }
            let concrete = payloads
                .iter()
                .map(|payload| substitute(payload, &substitutions, budget, 0))
                .collect::<Option<Vec<_>>>()?;
            result.insert((*variant).clone(), concrete);
        }
        Some(result)
    }

    /// Instantiate fields of a concrete struct using its declared generic IDs.
    /// Unresolved projections and generic parameters are not ownership proofs.
    /// This read-only subset deliberately does not perform interface solving.
    pub fn concrete_struct_fields(
        &self,
        name: &str,
        args: &[Type],
    ) -> Option<std::collections::BTreeMap<String, Type>> {
        self.concrete_struct_fields_with_budget(name, args, &mut TypeExpansionBudget::default())
    }

    /// Instantiate fields within a caller's cumulative ownership-proof budget.
    /// The substitution map borrows arguments rather than cloning them eagerly.
    pub fn concrete_struct_fields_with_budget(
        &self,
        name: &str,
        args: &[Type],
        budget: &mut TypeExpansionBudget,
    ) -> Option<std::collections::BTreeMap<String, Type>> {
        let info = self.structs.get(name)?;
        if info.generic_params.len() != args.len() {
            return None;
        }
        for arg in args {
            budget.charge_type(arg)?;
        }
        let substitutions = info
            .generic_params
            .iter()
            .zip(args)
            .map(|(p, t)| (p.id, t))
            .collect();
        let mut fields = std::collections::BTreeMap::new();
        // Charge before collecting field references; sort by field name so
        // budget consumption and failure are independent of HashMap order.
        for (name, field) in &info.fields {
            budget.charge_node()?;
            fields.insert(name, field);
        }
        fields
            .into_iter()
            .map(|(field, info)| {
                Some((
                    (*field).clone(),
                    substitute(&info.ty, &substitutions, budget, 0)?,
                ))
            })
            .collect()
    }

    pub fn new() -> Self {
        let mut ctx = Self {
            functions: HashMap::new(),
            borrow_summaries: std::collections::BTreeMap::new(),
            callback_summaries: std::collections::BTreeMap::new(),
            slice_observers: std::collections::BTreeMap::new(),
            borrowed_iterator_observers: std::collections::BTreeMap::new(),
            borrowed_iterator_forwarders: std::collections::BTreeMap::new(),
            active_iterator_forward_target: None,
            structs: HashMap::new(),
            enums: HashMap::new(),
            interfaces: HashMap::new(),
            interface_order: Vec::new(),
            variant_to_enums: HashMap::new(),
            extends: HashMap::new(),
            scopes: ScopeStack::new(),
            errors: Vec::new(),
            current_return_type: None,
            current_is_fallible: false,
            current_interface: None,
            current_generic_params: Vec::new(),
            current_generic_params_info: Vec::new(),
            next_generic_param_id: 0,
            is_comptime: false,
            interpreter: None,
            specialization_log: SpecializationRegistry::default(),
            facts: crate::facts::TypecheckFacts::default(),
            struct_field_spans: HashMap::new(),
            enum_variant_spans: HashMap::new(),
            method_spans: HashMap::new(),
            function_spans: HashMap::new(),
            source_text: None,
            current_module: String::new(),
            imports: HashMap::new(),
            modules: HashSet::new(),
            is_single_file_fallback: false,
            module_facts: HashMap::new(),
        };

        ctx.register_builtins();
        ctx
    }

    pub fn is_module(&self, name: &str) -> bool {
        if self.modules.contains(name) || self.imports.contains_key(name) {
            return true;
        }
        let dot_prefix = format!("{}.", name);
        for m in &self.modules {
            if m.starts_with(&dot_prefix) {
                return true;
            }
        }
        for k in self.imports.keys() {
            if k.starts_with(&dot_prefix) {
                return true;
            }
        }
        false
    }

    pub fn find_name_span(&self, name: &str, span: Span) -> Span {
        if let Some(source) = &self.source_text {
            let start = span.start as usize;
            let end = span.end as usize;
            if start < source.len() && end <= source.len() {
                let sub = &source[start..end];
                if let Some(pos) = sub.find(name) {
                    let s = span.start + pos as u32;
                    return Span::new(s, s + name.len() as u32);
                }
            }
        }
        Span::new(span.start, span.start + name.len() as u32)
    }

    pub fn register_builtins(&mut self) {
        let mut collection = InterfaceInfo {
            name: "Collection".to_string(),
            visibility: Visibility::Public,
            methods: HashMap::new(),
            method_order: Vec::new(),
            associated_types: vec!["Item".to_string()],
        };
        collection.insert_method(
            "len".to_string(),
            InterfaceMethodRequirementInfo {
                name: "len".to_string(),
                params: vec![Type::SelfType],
                param_inout: vec![false],
                return_type: Type::Int,
            },
        );
        collection.insert_method(
            "is_empty".to_string(),
            InterfaceMethodRequirementInfo {
                name: "is_empty".to_string(),
                params: vec![Type::SelfType],
                param_inout: vec![false],
                return_type: Type::Bool,
            },
        );
        self.register_interface("Collection".to_string(), collection);

        let mut iterator = InterfaceInfo {
            name: "Iterator".to_string(),
            visibility: Visibility::Public,
            methods: HashMap::new(),
            method_order: Vec::new(),
            associated_types: vec!["Item".to_string()],
        };
        iterator.insert_method(
            "next".to_string(),
            InterfaceMethodRequirementInfo {
                name: "next".to_string(),
                params: vec![Type::SelfType],
                param_inout: vec![true],
                return_type: Type::Option(Box::new(Type::Associated(
                    "Iterator".to_string(),
                    "Item".to_string(),
                ))),
            },
        );
        self.register_interface("Iterator".to_string(), iterator);

        // Iterable: types that can produce an Iterator via iter()
        let mut iterable = InterfaceInfo {
            name: "Iterable".to_string(),
            visibility: Visibility::Public,
            methods: HashMap::new(),
            method_order: Vec::new(),
            associated_types: vec!["Item".to_string(), "Iter".to_string()],
        };
        iterable.insert_method(
            "iter".to_string(),
            InterfaceMethodRequirementInfo {
                name: "iter".to_string(),
                params: vec![Type::SelfType],
                param_inout: vec![false],
                return_type: Type::Associated("Iterable".to_string(), "Iter".to_string()),
            },
        );
        self.register_interface("Iterable".to_string(), iterable);
    }

    pub(crate) fn register_interface(&mut self, name: String, interface: InterfaceInfo) {
        if !self.interfaces.contains_key(&name) {
            self.interface_order.push(name.clone());
        }
        self.interfaces.insert(name, interface);
    }

    pub(crate) fn interface_names_in_declaration_order(&self) -> impl Iterator<Item = &str> {
        self.interface_order.iter().map(String::as_str)
    }

    pub fn error(&mut self, message: impl Into<String>, span: Span) {
        let mut err = TypeError::new(message, span);
        if !self.current_module.is_empty() {
            err.module_name = Some(self.current_module.clone());
        }
        self.errors.push(err);
    }

    /// Resolves a simple type name into a semantic Type, checking builtins then user types.
    pub fn resolve_type_name(&self, name: &str) -> Type {
        let base = resolve_named_type(name);
        if base != Type::Unknown {
            return base;
        }

        // Associated type lookup
        if let Some(itf_name) = &self.current_interface {
            if let Some(itf) = self.interfaces.get(itf_name) {
                if itf.associated_types.contains(&name.to_string()) {
                    return Type::Associated(itf_name.clone(), name.to_string());
                }
            }
        }
        if let Some(param) = self
            .current_generic_params_info
            .iter()
            .find(|p| p.name == name)
        {
            return Type::GenericParam {
                id: param.id,
                name: name.to_string(),
                constraint: param.constraint.clone(),
            };
        }

        if self.is_module(name) {
            return Type::Namespace(name.to_string());
        }

        if !self.current_module.is_empty() {
            let qualified = format!("{}.{}", self.current_module, name);
            if self.structs.contains_key(&qualified) {
                return Type::Struct(qualified, vec![]);
            }
            if self.enums.contains_key(&qualified) {
                return Type::Enum(qualified, vec![]);
            }
            if self.interfaces.contains_key(&qualified) {
                return Type::Interface(qualified);
            }
        }

        if self.structs.contains_key(name) {
            return Type::Struct(name.to_string(), vec![]);
        }
        if self.enums.contains_key(name) {
            return Type::Enum(name.to_string(), vec![]);
        }
        if self.interfaces.contains_key(name) {
            return Type::Interface(name.to_string());
        }
        Type::Unknown
    }

    /// Resolve an HIR type node into a semantic Type.
    pub fn resolve_hir_type(&mut self, hir_type: &HirType) -> Type {
        match hir_type {
            HirType::Named(_, name) => self.resolve_type_name(name),
            HirType::Array(_, inner) => Type::Array(Box::new(self.resolve_hir_type(inner))),
            HirType::Tuple(_, elems) => {
                let mut resolved = Vec::new();
                for e in elems {
                    resolved.push(self.resolve_hir_type(e));
                }
                Type::Tuple(resolved)
            }
            HirType::Apply(_, callee, args) => {
                let base = self.resolve_hir_type(callee);
                let mut arg_types = Vec::new();
                for a in args {
                    arg_types.push(self.resolve_hir_type(a));
                }

                match base {
                    Type::Struct(name, _) => Type::Struct(name, arg_types),
                    Type::Enum(name, _) => Type::Enum(name, arg_types),
                    Type::Option(_) => {
                        if arg_types.len() != 1 {
                            return Type::Error;
                        }
                        Type::Option(Box::new(arg_types[0].clone()))
                    }
                    Type::Array(_) => {
                        if arg_types.len() != 1 {
                            return Type::Error;
                        }
                        Type::Array(Box::new(arg_types[0].clone()))
                    }
                    Type::Slice(_) => {
                        if arg_types.len() != 1 {
                            return Type::Error;
                        }
                        Type::Slice(Box::new(arg_types[0].clone()))
                    }
                    Type::Result(_, _) => {
                        if arg_types.len() != 2 {
                            return Type::Error;
                        }
                        Type::Result(
                            Box::new(arg_types[0].clone()),
                            Box::new(arg_types[1].clone()),
                        )
                    }
                    _ => Type::Error,
                }
            }
            HirType::Optional(_, inner) => Type::Option(Box::new(self.resolve_hir_type(inner))),
            HirType::Result(_, ok, err) => {
                let ok_ty = self.resolve_hir_type(ok);
                let err_ty = self.resolve_hir_type(err);
                Type::Result(Box::new(ok_ty), Box::new(err_ty))
            }
            HirType::Function(_, params, ret) => {
                let mut p_types = Vec::new();
                for p in params {
                    p_types.push(self.resolve_hir_type(p));
                }
                let r_type = self.resolve_hir_type(ret);
                Type::Function(p_types, Box::new(r_type))
            }
            HirType::SelfType(_span) => Type::SelfType,
            HirType::Projection(span, base_hir, assoc) => {
                let base_ty = self.resolve_hir_type(base_hir);
                if let Type::Namespace(ns) = &base_ty {
                    let qualified = format!("{}.{}", ns, assoc);
                    if self.is_module(&qualified) {
                        return Type::Namespace(qualified);
                    }
                    if self.structs.contains_key(&qualified) {
                        let info = &self.structs[&qualified];
                        if info.visibility == Visibility::Private && self.current_module != *ns {
                            self.error(
                                format!(
                                    "cannot access private struct '{}' of module '{}'",
                                    assoc, ns
                                ),
                                *span,
                            );
                        }
                        if let Some(&def_span) = self.function_spans.get(&qualified) {
                            let assoc_span = self.find_name_span(assoc, *span);
                            self.facts
                                .cross_file_resolutions
                                .insert(assoc_span, (ns.clone(), def_span));
                            self.facts.resolved_symbols.insert(assoc_span, def_span);
                        }
                        return Type::Struct(qualified, vec![]);
                    }
                    if self.enums.contains_key(&qualified) {
                        let info = &self.enums[&qualified];
                        if info.visibility == Visibility::Private && self.current_module != *ns {
                            self.error(
                                format!(
                                    "cannot access private enum '{}' of module '{}'",
                                    assoc, ns
                                ),
                                *span,
                            );
                        }
                        if let Some(&def_span) = self.function_spans.get(&qualified) {
                            let assoc_span = self.find_name_span(assoc, *span);
                            self.facts
                                .cross_file_resolutions
                                .insert(assoc_span, (ns.clone(), def_span));
                            self.facts.resolved_symbols.insert(assoc_span, def_span);
                        }
                        return Type::Enum(qualified, vec![]);
                    }
                    if self.interfaces.contains_key(&qualified) {
                        let info = &self.interfaces[&qualified];
                        if info.visibility == Visibility::Private && self.current_module != *ns {
                            self.error(
                                format!(
                                    "cannot access private interface '{}' of module '{}'",
                                    assoc, ns
                                ),
                                *span,
                            );
                        }
                        if let Some(&def_span) = self.function_spans.get(&qualified) {
                            let assoc_span = self.find_name_span(assoc, *span);
                            self.facts
                                .cross_file_resolutions
                                .insert(assoc_span, (ns.clone(), def_span));
                            self.facts.resolved_symbols.insert(assoc_span, def_span);
                        }
                        return Type::Interface(qualified);
                    }
                    if self.is_single_file_fallback {
                        return Type::Unknown;
                    }
                    self.error(
                        format!("no type '{}' found in module '{}'", assoc, ns),
                        *span,
                    );
                    return Type::Error;
                }
                if let Type::GenericParam {
                    id,
                    name,
                    constraint,
                } = base_ty
                {
                    if let Some(itf_name) = constraint {
                        if let Some(itf) = self.interfaces.get(&itf_name) {
                            if itf.associated_types.contains(assoc) {
                                return Type::Projection {
                                    base: id,
                                    assoc: assoc.clone(),
                                };
                            } else {
                                self.error(format!("generic parameter {} has no interface constraint declaring associated type {}", name, assoc), *span);
                            }
                        }
                    } else {
                        self.error("associated type projection is only valid on constrained generic parameters".to_string(), *span);
                    }
                } else if base_ty != Type::Error {
                    self.error("associated type projection is only valid on constrained generic parameters".to_string(), *span);
                }
                Type::Error
            }
        }
    }
    /// Returns the list of enums that own a given variant name (for diagnostic use).
    pub fn variant_owners(&self, variant: &str) -> &[String] {
        self.variant_to_enums
            .get(variant)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Finds which enum owns a variant, using the expected type as a hint to resolve ambiguity.
    pub fn find_enum_for_variant(
        &self,
        variant: &str,
        expected: Option<&Type>,
    ) -> Result<String, String> {
        let candidates = match self.variant_to_enums.get(variant) {
            Some(c) => c,
            None => {
                return Err(format!(
                    "Unknown constructor '{}': no enum defines this variant",
                    variant
                ))
            }
        };

        if let Some(Type::Enum(expected_name, _)) = expected {
            if candidates.contains(expected_name) {
                return Ok(expected_name.clone());
            } else {
                return Err(format!(
                    "constructor '{}' does not belong to enum '{}'",
                    variant, expected_name
                ));
            }
        }

        if candidates.len() == 1 {
            let enum_name = candidates[0].clone();
            let info = &self.enums[&enum_name];
            if !info.generic_params.is_empty() && expected.is_none() {
                return Err(format!(
                    "cannot infer generic enum type for constructor '{}'; add a type annotation",
                    variant
                ));
            }
            Ok(enum_name)
        } else {
            let mut sorted = candidates.clone();
            sorted.sort();
            let list = sorted.join(", ");
            Err(format!(
                "ambiguous constructor '{}' — candidates: {}. Add a type annotation to disambiguate.",
                variant, list
            ))
        }
    }

    pub fn lookup_field(&self, struct_name: &str, field_name: &str) -> Option<Type> {
        self.structs
            .get(struct_name)
            .and_then(|info| info.fields.get(field_name))
            .map(|f| f.ty.clone())
    }

    /// Centralized method lookup for Phase 6.
    /// Returns the signature of a method if found on the type or in an 'extend' block.
    pub fn lookup_method_signature(
        &mut self,
        receiver_ty: &Type,
        method_name: &str,
    ) -> Option<FunctionSignature> {
        // 1. Check direct methods and explicitly registered 'extends'
        if let Some(sig) = self.lookup_direct_method_signature(receiver_ty, method_name) {
            return Some(sig);
        }

        // 2. Check interface constraints for generic parameters
        let mut generic_info = None;
        if let Type::GenericParam { id, .. } = receiver_ty {
            if let Some(constraint) = self
                .current_generic_params_info
                .iter()
                .find(|p| p.id == *id)
                .and_then(|p| p.constraint.clone())
            {
                generic_info = Some((*id, constraint));
            }
        }

        if let Some((id, itf_name)) = generic_info {
            if let Some(itf) = self.interfaces.get(&itf_name) {
                if let Some(req) = itf.methods.get(method_name) {
                    return Some(FunctionSignature {
                        visibility: itf.visibility,
                        generic_params: Vec::new(),
                        params: req
                            .params
                            .iter()
                            .enumerate()
                            .map(|(i, p_ty)| FunctionParam {
                                name: if i == 0 {
                                    "self".to_string()
                                } else {
                                    format!("p{}", i)
                                },
                                ty: self.resolve_associated_to_projections(
                                    &substitute_self(p_ty, receiver_ty),
                                    id,
                                ),
                                is_inout: req.param_inout[i],
                                kind: ParameterKind::Runtime,
                            })
                            .collect(),
                        return_type: self.resolve_associated_to_projections(
                            &substitute_self(&req.return_type, receiver_ty),
                            id,
                        ),
                        is_fallible: false,
                    });
                }
            }
        }

        // 3. Check if concrete type satisfies an interface with this method (Projection)
        let itf_names: Vec<String> = self
            .interface_names_in_declaration_order()
            .map(str::to_owned)
            .collect();
        for itf_name in itf_names {
            let (has_method, visibility) = {
                let itf = &self.interfaces[&itf_name];
                (itf.methods.contains_key(method_name), itf.visibility)
            };
            if has_method
                && crate::check_expr::satisfies_interface_no_errors(self, receiver_ty, &itf_name)
            {
                let req = self.interfaces[&itf_name]
                    .methods
                    .get(method_name)
                    .cloned()
                    .unwrap();
                if let Some(mappings) = self.infer_associated_types(receiver_ty, &itf_name) {
                    return Some(FunctionSignature {
                        visibility,
                        generic_params: Vec::new(),
                        params: req
                            .params
                            .iter()
                            .enumerate()
                            .map(|(i, p_ty)| FunctionParam {
                                name: if i == 0 {
                                    "self".to_string()
                                } else {
                                    format!("p{}", i)
                                },
                                ty: self.resolve_associated_types(
                                    &substitute_self(p_ty, receiver_ty),
                                    &mappings,
                                ),
                                is_inout: req.param_inout[i],
                                kind: ParameterKind::Runtime,
                            })
                            .collect(),
                        return_type: self.resolve_associated_types(
                            &substitute_self(&req.return_type, receiver_ty),
                            &mappings,
                        ),
                        is_fallible: false,
                    });
                }
            }
        }

        None
    }

    pub fn lookup_direct_method_signature(
        &self,
        receiver_ty: &Type,
        method_name: &str,
    ) -> Option<FunctionSignature> {
        // 1. Check direct methods
        let full_name = format!("{}.{}", receiver_ty.get_name(), method_name);
        if let Some(sig) = self.functions.get(&full_name) {
            let mut sig = sig.clone();
            for p in &mut sig.params {
                p.ty = substitute_self(&p.ty, receiver_ty);
            }
            sig.return_type = substitute_self(&sig.return_type, receiver_ty);
            return Some(sig);
        }

        // 2. Check extends
        if let Some(methods) = self.extends.get(receiver_ty) {
            for m_name in methods {
                if m_name.ends_with(&format!(".{}", method_name)) {
                    if let Some(sig) = self.functions.get(m_name) {
                        let mut sig = sig.clone();
                        for p in &mut sig.params {
                            p.ty = substitute_self(&p.ty, receiver_ty);
                        }
                        sig.return_type = substitute_self(&sig.return_type, receiver_ty);
                        return Some(sig);
                    }
                }
            }
        }
        None
    }

    pub fn infer_associated_types(
        &self,
        ty: &Type,
        interface_name: &str,
    ) -> Option<HashMap<String, Type>> {
        if interface_name == "Collection" {
            match ty {
                Type::Array(inner) | Type::Slice(inner) => {
                    let mut mappings = HashMap::new();
                    mappings.insert("Item".to_string(), (**inner).clone());
                    return Some(mappings);
                }
                _ => {}
            }
        }
        if interface_name == "Iterator" {
            match ty {
                Type::StringIter => {
                    return Some(HashMap::from([("Item".to_string(), Type::String)]));
                }
                Type::ArrayIter(inner) | Type::SliceIter(inner) => {
                    let mut mappings = HashMap::new();
                    mappings.insert("Item".to_string(), (**inner).clone());
                    return Some(mappings);
                }
                _ => {}
            }
        }
        if interface_name == "Iterable" {
            match ty {
                Type::Array(inner) => {
                    let mut mappings = HashMap::new();
                    mappings.insert("Item".to_string(), (**inner).clone());
                    mappings.insert("Iter".to_string(), Type::ArrayIter(inner.clone()));
                    return Some(mappings);
                }
                Type::Slice(inner) => {
                    let mut mappings = HashMap::new();
                    mappings.insert("Item".to_string(), (**inner).clone());
                    mappings.insert("Iter".to_string(), Type::SliceIter(inner.clone()));
                    return Some(mappings);
                }
                Type::String => {
                    let mut mappings = HashMap::new();
                    mappings.insert("Item".to_string(), Type::String);
                    mappings.insert("Iter".to_string(), Type::StringIter);
                    return Some(mappings);
                }
                _ => {}
            }
        }

        if let Type::GenericParam {
            id,
            constraint: Some(c),
            ..
        } = ty
        {
            if c == interface_name {
                let mut mappings = HashMap::new();
                if let Some(itf) = self.interfaces.get(c) {
                    for assoc in &itf.associated_types {
                        mappings.insert(
                            assoc.clone(),
                            Type::Projection {
                                base: *id,
                                assoc: assoc.clone(),
                            },
                        );
                    }
                }
                return Some(mappings);
            }
        }
        if let Type::Interface(name) = ty {
            if name == interface_name {
                let mut mappings = HashMap::new();
                if let Some(itf) = self.interfaces.get(name) {
                    for assoc in &itf.associated_types {
                        mappings
                            .insert(assoc.clone(), Type::Associated(name.clone(), assoc.clone()));
                    }
                }
                return Some(mappings);
            }
        }

        let interface = self.interfaces.get(interface_name)?.clone();
        let mut mappings = HashMap::new();
        for (method_name, req) in interface.methods_in_declaration_order() {
            let full_name = format!("{}.{}", ty.get_name(), method_name);
            if let Some(sig) = self.functions.get(&full_name) {
                let req_params: Vec<Type> =
                    req.params.iter().map(|p| substitute_self(p, ty)).collect();
                let req_ret = substitute_self(&req.return_type, ty);

                for (p_req, p_act) in req_params.iter().zip(sig.params.iter()) {
                    self.unify_associated_internal(p_req, &p_act.ty, interface_name, &mut mappings);
                }
                self.unify_associated_internal(
                    &req_ret,
                    &sig.return_type,
                    interface_name,
                    &mut mappings,
                );
            }
        }

        // Special case for Iterable: Item is often not directly in the iter() signature,
        // but it is the Item of the returned Iter (which must satisfy Iterator).
        if interface_name == "Iterable" && !mappings.contains_key("Item") {
            if let Some(iter_ty) = mappings.get("Iter") {
                if let Some(it_mappings) = self.infer_associated_types(iter_ty, "Iterator") {
                    if let Some(item_ty) = it_mappings.get("Item") {
                        mappings.insert("Item".to_string(), item_ty.clone());
                    }
                }
            }
        }

        if interface
            .associated_types
            .iter()
            .all(|name| mappings.contains_key(name))
        {
            Some(mappings)
        } else {
            None
        }
    }

    fn unify_associated_internal(
        &self,
        req: &Type,
        actual: &Type,
        interface_name: &str,
        mappings: &mut HashMap<String, Type>,
    ) {
        match req {
            Type::Associated(itf, name) if itf == interface_name => {
                mappings
                    .entry(name.clone())
                    .or_insert_with(|| actual.clone());
            }
            Type::Array(inner) => {
                if let Type::Array(act_inner) = actual {
                    self.unify_associated_internal(inner, act_inner, interface_name, mappings);
                }
            }
            Type::Slice(inner) => {
                if let Type::Slice(act_inner) = actual {
                    self.unify_associated_internal(inner, act_inner, interface_name, mappings);
                }
            }
            Type::Option(inner) => {
                if let Type::Option(act_inner) = actual {
                    self.unify_associated_internal(inner, act_inner, interface_name, mappings);
                }
            }
            Type::Result(ok, err) => {
                if let Type::Result(act_ok, act_err) = actual {
                    self.unify_associated_internal(ok, act_ok, interface_name, mappings);
                    self.unify_associated_internal(err, act_err, interface_name, mappings);
                }
            }
            Type::Tuple(elems) => {
                if let Type::Tuple(act_elems) = actual {
                    if elems.len() == act_elems.len() {
                        for (e, ae) in elems.iter().zip(act_elems.iter()) {
                            self.unify_associated_internal(e, ae, interface_name, mappings);
                        }
                    }
                }
            }
            Type::Function(params, ret) => {
                if let Type::Function(act_params, act_ret) = actual {
                    if params.len() == act_params.len() {
                        for (p, ap) in params.iter().zip(act_params.iter()) {
                            self.unify_associated_internal(p, ap, interface_name, mappings);
                        }
                        self.unify_associated_internal(ret, act_ret, interface_name, mappings);
                    }
                }
            }
            Type::Struct(name, args) => {
                if let Type::Struct(act_name, act_args) = actual {
                    if name == act_name && args.len() == act_args.len() {
                        for (a, aa) in args.iter().zip(act_args.iter()) {
                            self.unify_associated_internal(a, aa, interface_name, mappings);
                        }
                    }
                }
            }
            Type::Enum(name, args) => {
                if let Type::Enum(act_name, act_args) = actual {
                    if name == act_name && args.len() == act_args.len() {
                        for (a, aa) in args.iter().zip(act_args.iter()) {
                            self.unify_associated_internal(a, aa, interface_name, mappings);
                        }
                    }
                }
            }
            Type::Meta(inner) => {
                if let Type::Meta(act_inner) = actual {
                    self.unify_associated_internal(inner, act_inner, interface_name, mappings);
                }
            }
            _ => {}
        }
    }

    pub fn resolve_associated_types(&self, ty: &Type, mappings: &HashMap<String, Type>) -> Type {
        match ty {
            Type::Associated(_, name) => mappings.get(name).cloned().unwrap_or(ty.clone()),
            Type::Array(inner) => {
                Type::Array(Box::new(self.resolve_associated_types(inner, mappings)))
            }
            Type::Slice(inner) => {
                Type::Slice(Box::new(self.resolve_associated_types(inner, mappings)))
            }
            Type::Option(inner) => {
                Type::Option(Box::new(self.resolve_associated_types(inner, mappings)))
            }
            Type::Result(ok, err) => Type::Result(
                Box::new(self.resolve_associated_types(ok, mappings)),
                Box::new(self.resolve_associated_types(err, mappings)),
            ),
            Type::Tuple(elems) => Type::Tuple(
                elems
                    .iter()
                    .map(|e| self.resolve_associated_types(e, mappings))
                    .collect(),
            ),
            Type::Function(params, ret) => Type::Function(
                params
                    .iter()
                    .map(|p| self.resolve_associated_types(p, mappings))
                    .collect(),
                Box::new(self.resolve_associated_types(ret, mappings)),
            ),
            Type::Struct(name, args) => Type::Struct(
                name.clone(),
                args.iter()
                    .map(|a| self.resolve_associated_types(a, mappings))
                    .collect(),
            ),
            Type::Enum(name, args) => Type::Enum(
                name.clone(),
                args.iter()
                    .map(|a| self.resolve_associated_types(a, mappings))
                    .collect(),
            ),
            Type::Meta(inner) => {
                Type::Meta(Box::new(self.resolve_associated_types(inner, mappings)))
            }
            _ => ty.clone(),
        }
    }

    pub fn resolve_associated_to_projections(
        &self,
        ty: &Type,
        base_id: crate::types::GenericParamId,
    ) -> Type {
        match ty {
            Type::Associated(_, name) => Type::Projection {
                base: base_id,
                assoc: name.clone(),
            },
            Type::Array(inner) => Type::Array(Box::new(
                self.resolve_associated_to_projections(inner, base_id),
            )),
            Type::Slice(inner) => Type::Slice(Box::new(
                self.resolve_associated_to_projections(inner, base_id),
            )),
            Type::Option(inner) => Type::Option(Box::new(
                self.resolve_associated_to_projections(inner, base_id),
            )),
            Type::Result(ok, err) => Type::Result(
                Box::new(self.resolve_associated_to_projections(ok, base_id)),
                Box::new(self.resolve_associated_to_projections(err, base_id)),
            ),
            Type::Tuple(elems) => Type::Tuple(
                elems
                    .iter()
                    .map(|e| self.resolve_associated_to_projections(e, base_id))
                    .collect(),
            ),
            Type::Function(params, ret) => Type::Function(
                params
                    .iter()
                    .map(|p| self.resolve_associated_to_projections(p, base_id))
                    .collect(),
                Box::new(self.resolve_associated_to_projections(ret, base_id)),
            ),
            Type::Struct(name, args) => Type::Struct(
                name.clone(),
                args.iter()
                    .map(|a| self.resolve_associated_to_projections(a, base_id))
                    .collect(),
            ),
            Type::Enum(name, args) => Type::Enum(
                name.clone(),
                args.iter()
                    .map(|a| self.resolve_associated_to_projections(a, base_id))
                    .collect(),
            ),
            Type::Meta(inner) => Type::Meta(Box::new(
                self.resolve_associated_to_projections(inner, base_id),
            )),
            _ => ty.clone(),
        }
    }
}

#[cfg(test)]
mod specialization_registry_tests {
    use super::{SpecializationKey, SpecializationRegistry};
    use crate::types::Type;

    fn key(name: &str, ty: Type) -> SpecializationKey {
        SpecializationKey {
            function_name: name.to_string(),
            type_args: vec![ty],
            comptime_args: Vec::new(),
        }
    }

    #[test]
    fn preserves_first_request_order_while_deduplicating() {
        let a = key("a", Type::Int64);
        let b = key("b", Type::String);
        let c = key("c", Type::Bool);
        let mut registry = SpecializationRegistry::default();

        assert!(registry.insert(a.clone()));
        assert!(registry.insert(b.clone()));
        assert!(!registry.insert(a.clone()));
        assert!(registry.insert(c.clone()));

        assert_eq!(registry.iter().collect::<Vec<_>>(), vec![&a, &b, &c]);
        assert_eq!(registry.len(), 3);
        assert!(!registry.is_empty());
    }
}

#[cfg(test)]
mod declaration_order_tests {
    use super::{InterfaceInfo, InterfaceMethodRequirementInfo, TypeContext};
    use crate::types::Type;
    use std::collections::HashMap;
    use tempra_ast::Visibility;

    fn requirement(name: &str, return_type: Type) -> InterfaceMethodRequirementInfo {
        InterfaceMethodRequirementInfo {
            name: name.to_string(),
            params: vec![Type::SelfType],
            param_inout: vec![false],
            return_type,
        }
    }

    fn interface(name: &str) -> InterfaceInfo {
        InterfaceInfo {
            name: name.to_string(),
            visibility: Visibility::Public,
            methods: HashMap::new(),
            method_order: Vec::new(),
            associated_types: Vec::new(),
        }
    }

    #[test]
    fn interface_methods_keep_first_declaration_order_and_latest_lookup_value() {
        let mut interface = interface("Example");
        interface.insert_method("first".to_string(), requirement("first", Type::Int));
        interface.insert_method("second".to_string(), requirement("second", Type::Bool));
        interface.insert_method("first".to_string(), requirement("first", Type::String));

        assert_eq!(
            interface
                .methods_in_declaration_order()
                .map(|(name, _)| name)
                .collect::<Vec<_>>(),
            vec!["first", "second"]
        );
        assert_eq!(interface.methods["first"].return_type, Type::String);
    }

    #[test]
    fn interface_registry_keeps_builtin_then_first_registration_order() {
        let mut context = TypeContext::new();
        context.register_interface("Second".to_string(), interface("Second"));
        context.register_interface("First".to_string(), interface("First"));
        context.register_interface("Second".to_string(), interface("Second"));

        assert_eq!(
            context
                .interface_names_in_declaration_order()
                .collect::<Vec<_>>(),
            vec!["Collection", "Iterator", "Iterable", "Second", "First"]
        );
    }
}

impl TypeContext {
    pub fn verify_not_interface(&mut self, ty: &Type, span: tempra_span::Span) {
        if let Type::Struct(name, _) = ty {
            if self.interfaces.contains_key(name) {
                self.error(
                    "interfaces are static constraints and cannot be used as runtime types"
                        .to_string(),
                    span,
                );
            }
        } else if let Type::Interface(_) = ty {
            self.error(
                "interfaces are static constraints and cannot be used as runtime types".to_string(),
                span,
            );
        } else if let Type::Enum(name, _) = ty {
            if self.interfaces.contains_key(name) {
                self.error(
                    "interfaces are static constraints and cannot be used as runtime types"
                        .to_string(),
                    span,
                );
            }
        }
    }

    pub fn verify_no_self(&mut self, ty: &Type, span: tempra_span::Span) {
        if ty.contains_self() {
            self.error(
                "'Self' is only allowed within interface requirements".to_string(),
                span,
            );
        }
    }
}

#[cfg(test)]
pub(crate) mod concrete_expansion_tests {
    use super::*;

    pub(crate) fn parameter() -> Type {
        Type::GenericParam {
            id: GenericParamId(700),
            name: "T".into(),
            constraint: None,
        }
    }

    pub(crate) fn register(ctx: &mut TypeContext, name: &str, field: Type) {
        ctx.structs.insert(
            name.into(),
            StructInfo {
                visibility: Visibility::Private,
                generic_params: vec![GenericParam {
                    id: GenericParamId(700),
                    name: "T".into(),
                    constraint: None,
                }],
                fields: HashMap::from([(
                    "value".into(),
                    StructFieldInfo {
                        visibility: Visibility::Private,
                        ty: field,
                        is_mutable: false,
                        has_default: false,
                    },
                )]),
                field_order: vec!["value".into()],
            },
        );
    }

    #[test]
    fn a4_1a2b_f01_budget_charges_each_repeated_argument_before_copy() {
        let mut ctx = TypeContext::new();
        register(
            &mut ctx,
            "Pair",
            Type::Tuple(vec![parameter(), parameter()]),
        );
        let arg = Type::Tuple(vec![Type::Int, Type::Int]);
        let mut budget = TypeExpansionBudget {
            remaining_nodes: 12,
        };
        assert!(ctx
            .concrete_struct_fields_with_budget("Pair", std::slice::from_ref(&arg), &mut budget)
            .is_none());
        assert!(budget.charge_node().is_none());

        let mut budget = TypeExpansionBudget {
            remaining_nodes: 13,
        };
        let fields = ctx
            .concrete_struct_fields_with_budget("Pair", std::slice::from_ref(&arg), &mut budget)
            .unwrap();
        assert_eq!(fields["value"], Type::Tuple(vec![arg.clone(), arg.clone()]));
        assert!(ctx
            .concrete_struct_fields_with_budget("Pair", &[arg], &mut budget)
            .is_none());
    }

    #[test]
    fn a4_1a2b_f01_cumulative_budget_bounds_expanding_specializations() {
        let mut ctx = TypeContext::new();
        register(
            &mut ctx,
            "Grow",
            Type::Array(Box::new(Type::Struct(
                "Grow".into(),
                vec![Type::Tuple(vec![parameter(), parameter()])],
            ))),
        );
        let mut budget = TypeExpansionBudget::default();
        let mut args = vec![Type::Int];
        // The first small instance is valid, but the chain must exhaust
        // its shared budget well before the nominal depth limit of 64.
        for step in 0..16 {
            let Some(mut fields) =
                ctx.concrete_struct_fields_with_budget("Grow", &args, &mut budget)
            else {
                assert!(step > 0);
                assert!(budget.charge_node().is_none());
                return;
            };
            let Type::Array(inner) = fields.remove("value").unwrap() else {
                panic!("array field")
            };
            let Type::Struct(name, next) = *inner else {
                panic!("nominal element")
            };
            assert_eq!(name, "Grow");
            args = next;
        }
        panic!("expanding layout escaped its budget");
    }

    #[test]
    fn a4_1a2b_f01_rejects_unresolved_arguments_inside_iterators() {
        let mut ctx = TypeContext::new();
        register(&mut ctx, "Phantom", Type::Int);
        let arg = Type::ArrayIter(Box::new(parameter()));
        assert!(ctx.concrete_struct_fields("Phantom", &[arg]).is_none());
    }
}

use crate::error::TirLowerError;
use crate::nominal::{enum_key, enum_type, struct_key, struct_type};
use std::collections::HashMap;
use tempra_hir::Type;
use tempra_hir::*;
use tempra_span::Span;
use tempra_tir::builder::{FunctionBuilder, ModuleBuilder};
use tempra_tir::ir::*;
use tempra_typeck::context::{TypeContext, TypeExpansionBudget};

pub fn map_type(ty: &Type) -> Result<TirType, TirLowerError> {
    match ty {
        Type::Unit => Ok(TirType::Unit),
        Type::Bool => Ok(TirType::Bool),
        Type::Int | Type::Int8 | Type::Int16 | Type::Int32 | Type::Int64 => Ok(TirType::Int64),
        Type::UInt16 | Type::UInt32 | Type::UInt64 => Ok(TirType::UInt64),
        Type::UInt8 => Ok(TirType::UInt8),
        Type::Float32 | Type::Float64 => Ok(TirType::Float64),
        Type::String => Ok(TirType::String),
        Type::Never => Ok(TirType::Never),
        Type::Result(ok, err) => Ok(TirType::Result(
            Box::new(map_type(ok)?),
            Box::new(map_type(err)?),
        )),
        Type::Option(inner) => Ok(TirType::Option(Box::new(map_type(inner)?))),
        Type::Enum(name, args) => {
            if name == "Option" && args.len() == 1 {
                Ok(TirType::Option(Box::new(map_type(&args[0])?)))
            } else if name == "Result" && args.len() == 2 {
                Ok(TirType::Result(
                    Box::new(map_type(&args[0])?),
                    Box::new(map_type(&args[1])?),
                ))
            } else {
                enum_key(name, args).map(TirType::Enum).ok_or_else(|| {
                    TirLowerError::UnsupportedType(format!("non-concrete enum identity: {ty}"))
                })
            }
        }
        Type::Unknown => Err(TirLowerError::UnsupportedType("Unknown".to_string())),
        Type::Error => Err(TirLowerError::UnsupportedType("Error".to_string())),

        Type::Array(inner) => Ok(TirType::Array(Box::new(map_type(inner)?))),
        Type::Slice(inner) => Ok(TirType::Slice(Box::new(map_type(inner)?))),
        Type::Tuple(elems) => Ok(TirType::Tuple(
            elems.iter().map(map_type).collect::<Result<Vec<_>, _>>()?,
        )),
        Type::Struct(name, args) => struct_key(name, args).map(TirType::Struct).ok_or_else(|| {
            TirLowerError::UnsupportedType(format!("non-concrete struct identity: {ty}"))
        }),
        Type::Command => Err(TirLowerError::UnsupportedType("Command".to_string())),
        Type::CommandResult => Err(TirLowerError::UnsupportedType("CommandResult".to_string())),
        Type::Regex => Err(TirLowerError::UnsupportedType("Regex".to_string())),
        Type::SelfType => Err(TirLowerError::UnsupportedType("Self".to_string())),
        Type::Associated(_, _) => Err(TirLowerError::UnsupportedType("Associated".to_string())),
        Type::BuiltinError => Ok(TirType::String),
        Type::Namespace(_) => Err(TirLowerError::UnsupportedType("Namespace".to_string())),
        Type::Function(params, ret) => Ok(TirType::Function(
            params.iter().map(map_type).collect::<Result<Vec<_>, _>>()?,
            Box::new(map_type(ret)?),
        )),
        Type::GenericParam { .. } => {
            Err(TirLowerError::UnsupportedType("GenericParam".to_string()))
        }
        Type::Meta(_) => Err(TirLowerError::UnsupportedType("Meta".to_string())),
        Type::Projection { .. } => Err(TirLowerError::UnsupportedType("Projection".to_string())),
        Type::Interface(_) => Err(TirLowerError::UnsupportedType("Interface".to_string())),
        Type::ArrayIter(_) => Ok(TirType::Struct("$ArrayIter".to_string())),
        Type::SliceIter(_) => Ok(TirType::Struct("$SliceIter".to_string())),
        Type::StringIter => Ok(TirType::Struct("$StringIter".to_string())),
    }
}

// Checked source Int and Int64 are compatible; both lower to Int64. Do
// not compare arbitrary erased TIR types (notably nominal specializations).
fn match_arm_types_agree(expected: &Type, actual: &Type) -> bool {
    expected == actual
        || matches!(
            (expected, actual),
            (Type::Int, Type::Int64) | (Type::Int64, Type::Int)
        )
}

// Only the checked Int/Int64 alias may differ after local type reconstruction.
// Never compare erased iterator structs or arbitrary numeric TIR types: e.g.
// Int8 and Int64 share a physical representation but not a source contract.
fn borrowed_iterator_types_agree(checked: &Type, lowered: &Type) -> bool {
    match (checked, lowered) {
        (Type::SliceIter(expected), Type::SliceIter(actual)) => {
            BorrowedIteratorCall::supports_item(expected)
                && BorrowedIteratorCall::supports_item(actual)
                && match_arm_types_agree(expected, actual)
        }
        _ => false,
    }
}

// Nominal enum values still use an erased bytecode ABI. Do not extend the
// foreign-function ABI as part of source enum conformance.
fn contains_explicit_enum(ty: &TirType) -> bool {
    match ty {
        TirType::Enum(_) => true,
        TirType::Array(inner) | TirType::Slice(inner) | TirType::Option(inner) => {
            contains_explicit_enum(inner)
        }
        TirType::Tuple(items) => items.iter().any(contains_explicit_enum),
        TirType::Result(ok, err) => contains_explicit_enum(ok) || contains_explicit_enum(err),
        TirType::Function(params, ret) => {
            params.iter().any(contains_explicit_enum) || contains_explicit_enum(ret)
        }
        _ => false,
    }
}

#[derive(Default)]
struct NominalLayoutTraversal {
    active: std::collections::HashSet<String>,
    checked: HashMap<String, usize>,
}

/// Collect concrete layouts keyed by their complete nominal identity.
/// Failure leaves the caller's module unchanged.
fn collect_owned_nominal_layouts(
    ty: &TirType,
    ctx: &TypeContext,
    layouts: &mut OwnedStructLayouts,
    enums: &mut OwnedEnumLayouts,
    traversal: &mut NominalLayoutTraversal,
    budget: &mut TypeExpansionBudget,
    depth: usize,
) -> bool {
    if depth >= 64 || budget.charge_node().is_none() {
        return false;
    }
    match ty {
        TirType::Struct(name) | TirType::Enum(name) => {
            if name.is_empty()
                || name.starts_with('$')
                || (matches!(ty, TirType::Enum(_)) && layouts.contains_key(name))
                || (matches!(ty, TirType::Struct(_)) && enums.contains_key(name))
                || !traversal.active.insert(name.clone())
            {
                return false;
            }
            if traversal
                .checked
                .get(name)
                .is_some_and(|previous| *previous >= depth)
            {
                traversal.active.remove(name);
                return true;
            }
            let valid = (|| {
                if matches!(ty, TirType::Enum(_)) {
                    let Type::Enum(base, args) = enum_type(name)? else {
                        return None;
                    };
                    let concrete_variants =
                        ctx.concrete_enum_variants_with_budget(&base, &args, budget)?;
                    let mut variants = std::collections::BTreeMap::new();
                    for (variant, payloads) in concrete_variants {
                        let mut mapped = Vec::new();
                        for payload in payloads {
                            let payload_ty = map_type(&payload).ok()?;
                            if !collect_owned_nominal_layouts(
                                &payload_ty,
                                ctx,
                                layouts,
                                enums,
                                traversal,
                                budget,
                                depth + 1,
                            ) {
                                return None;
                            }
                            mapped.push(payload_ty);
                        }
                        variants.insert(variant, mapped);
                    }
                    enums.insert(name.clone(), variants);
                } else {
                    let Type::Struct(base, args) = struct_type(name)? else {
                        return None;
                    };
                    let concrete_fields =
                        ctx.concrete_struct_fields_with_budget(&base, &args, budget)?;
                    let mut fields = std::collections::BTreeMap::new();
                    for (field, field_ty) in concrete_fields {
                        let ty = map_type(&field_ty).ok()?;
                        if !collect_owned_nominal_layouts(
                            &ty,
                            ctx,
                            layouts,
                            enums,
                            traversal,
                            budget,
                            depth + 1,
                        ) {
                            return None;
                        }
                        fields.insert(field, ty);
                    }
                    layouts.insert(name.clone(), fields);
                }
                Some(())
            })()
            .is_some();
            traversal.active.remove(name);
            if valid {
                traversal.checked.insert(name.clone(), depth);
            }
            valid
        }
        TirType::Array(inner) | TirType::Option(inner) => {
            collect_owned_nominal_layouts(inner, ctx, layouts, enums, traversal, budget, depth + 1)
        }
        TirType::Tuple(elements) => elements.iter().all(|ty| {
            collect_owned_nominal_layouts(ty, ctx, layouts, enums, traversal, budget, depth + 1)
        }),
        TirType::Result(ok, err) => {
            collect_owned_nominal_layouts(ok, ctx, layouts, enums, traversal, budget, depth + 1)
                && collect_owned_nominal_layouts(
                    err,
                    ctx,
                    layouts,
                    enums,
                    traversal,
                    budget,
                    depth + 1,
                )
        }
        _ => ty.is_owned_read_element(),
    }
}

pub fn unmap_type(tir_ty: &TirType) -> Result<Type, TirLowerError> {
    match tir_ty {
        TirType::Unit => Ok(Type::Unit),
        TirType::Bool => Ok(Type::Bool),
        TirType::Int64 => Ok(Type::Int64),
        TirType::UInt64 => Ok(Type::UInt64),
        TirType::UInt8 => Ok(Type::UInt8),
        TirType::Float64 => Ok(Type::Float64),
        TirType::String => Ok(Type::String),
        TirType::Never => Ok(Type::Never),
        TirType::Option(inner) => Ok(Type::Option(Box::new(unmap_type(inner)?))),
        TirType::Result(ok, err) => Ok(Type::Result(
            Box::new(unmap_type(ok)?),
            Box::new(unmap_type(err)?),
        )),
        TirType::Tag => Ok(Type::String),
        TirType::Array(inner) => Ok(Type::Array(Box::new(unmap_type(inner)?))),
        TirType::Slice(inner) => Ok(Type::Slice(Box::new(unmap_type(inner)?))),
        TirType::Tuple(elems) => Ok(Type::Tuple(
            elems
                .iter()
                .map(unmap_type)
                .collect::<Result<Vec<_>, _>>()?,
        )),
        TirType::Enum(name) => enum_type(name).ok_or_else(|| {
            TirLowerError::UnsupportedType(format!("invalid enum identity: {name}"))
        }),
        TirType::Struct(name) if name == "$StringIter" => Ok(Type::StringIter),
        TirType::Struct(name) => struct_type(name).ok_or_else(|| {
            TirLowerError::UnsupportedType(format!("invalid nominal identity: {name}"))
        }),
        TirType::Function(params, ret) => Ok(Type::Function(
            params
                .iter()
                .map(unmap_type)
                .collect::<Result<Vec<_>, _>>()?,
            Box::new(unmap_type(ret)?),
        )),
    }
}

fn sanitize_specialization_part(part: &str) -> String {
    part.chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect()
}

pub fn specialized_function_name(base: &str, type_args: &[Type]) -> String {
    if type_args.is_empty() {
        return base.to_string();
    }

    let suffix = type_args
        .iter()
        .map(|ty| sanitize_specialization_part(&ty.to_string()))
        .collect::<Vec<_>>()
        .join("$");
    format!("{}${}", base, suffix)
}

fn infer_generic_type_args(
    pattern: &Type,
    actual: &Type,
    inferred: &mut HashMap<tempra_hir::types::GenericParamId, Type>,
) {
    match (pattern, actual) {
        (Type::GenericParam { id, .. }, ty) => {
            inferred.entry(*id).or_insert_with(|| ty.clone());
        }
        (Type::Array(p), Type::Array(a))
        | (Type::Slice(p), Type::Slice(a))
        | (Type::Option(p), Type::Option(a))
        | (Type::ArrayIter(p), Type::ArrayIter(a))
        | (Type::SliceIter(p), Type::SliceIter(a)) => infer_generic_type_args(p, a, inferred),
        (Type::Result(p_ok, p_err), Type::Result(a_ok, a_err)) => {
            infer_generic_type_args(p_ok, a_ok, inferred);
            infer_generic_type_args(p_err, a_err, inferred);
        }
        (Type::Tuple(p), Type::Tuple(a)) if p.len() == a.len() => {
            for (p_ty, a_ty) in p.iter().zip(a.iter()) {
                infer_generic_type_args(p_ty, a_ty, inferred);
            }
        }
        (Type::Struct(p_name, p_args), Type::Struct(a_name, a_args))
        | (Type::Enum(p_name, p_args), Type::Enum(a_name, a_args))
            if p_name == a_name && p_args.len() == a_args.len() =>
        {
            for (p_ty, a_ty) in p_args.iter().zip(a_args.iter()) {
                infer_generic_type_args(p_ty, a_ty, inferred);
            }
        }
        _ => {}
    }
}

/// Resolve an HirType to a semantic Type. Minimal — only handles what Phase 14.4 needs.
fn resolve_hir_type(
    hir_ty: &HirType,
    _type_ctx: &TypeContext,
    self_ty: Option<&Type>,
    generic_subs: &HashMap<String, Type>,
) -> Result<Type, TirLowerError> {
    match hir_ty {
        HirType::Named(_, name) => {
            if let Some(ty) = generic_subs.get(name) {
                return Ok(ty.clone());
            }
            let ty = tempra_typeck::types::resolve_named_type(name);
            if ty == Type::Unknown {
                if let Some(info) = _type_ctx.structs.get(name) {
                    Ok(Type::Struct(
                        name.clone(),
                        info.generic_params
                            .iter()
                            .map(|p| Type::GenericParam {
                                id: p.id,
                                name: p.name.clone(),
                                constraint: p.constraint.clone(),
                            })
                            .collect(),
                    ))
                } else if let Some(info) = _type_ctx.enums.get(name) {
                    Ok(Type::Enum(
                        name.clone(),
                        info.generic_params
                            .iter()
                            .map(|p| Type::GenericParam {
                                id: p.id,
                                name: p.name.clone(),
                                constraint: p.constraint.clone(),
                            })
                            .collect(),
                    ))
                } else {
                    Err(TirLowerError::UnsupportedType(format!(
                        "Unknown type name: {}",
                        name
                    )))
                }
            } else {
                Ok(ty)
            }
        }
        HirType::Result(_, ok_hir, err_hir) => {
            let ok_ty = resolve_hir_type(ok_hir, _type_ctx, self_ty, generic_subs)?;
            let err_ty = resolve_hir_type(err_hir, _type_ctx, self_ty, generic_subs)?;
            Ok(Type::Result(Box::new(ok_ty), Box::new(err_ty)))
        }
        HirType::Optional(_, inner_hir) => {
            let inner_ty = resolve_hir_type(inner_hir, _type_ctx, self_ty, generic_subs)?;
            Ok(Type::Option(Box::new(inner_ty)))
        }
        HirType::Array(_, inner_hir) => {
            let inner_ty = resolve_hir_type(inner_hir, _type_ctx, self_ty, generic_subs)?;
            Ok(Type::Array(Box::new(inner_ty)))
        }
        HirType::Tuple(_, elems) => Ok(Type::Tuple(
            elems
                .iter()
                .map(|elem| resolve_hir_type(elem, _type_ctx, self_ty, generic_subs))
                .collect::<Result<Vec<_>, _>>()?,
        )),
        HirType::Function(_, params, ret) => {
            let params = params
                .iter()
                .map(|p| resolve_hir_type(p, _type_ctx, self_ty, generic_subs))
                .collect::<Result<Vec<_>, _>>()?;
            let ret = resolve_hir_type(ret, _type_ctx, self_ty, generic_subs)?;
            Ok(Type::Function(params, Box::new(ret)))
        }
        HirType::Apply(_, callee, args) => {
            if let HirType::Named(_, name) = &**callee {
                if name == "Slice" && args.len() == 1 {
                    let inner_ty = resolve_hir_type(&args[0], _type_ctx, self_ty, generic_subs)?;
                    return Ok(Type::Slice(Box::new(inner_ty)));
                }
                if name == "Array" && args.len() == 1 {
                    let inner_ty = resolve_hir_type(&args[0], _type_ctx, self_ty, generic_subs)?;
                    return Ok(Type::Array(Box::new(inner_ty)));
                }
                if name == "Option" && args.len() == 1 {
                    let inner_ty = resolve_hir_type(&args[0], _type_ctx, self_ty, generic_subs)?;
                    return Ok(Type::Option(Box::new(inner_ty)));
                }
                if name == "Result" && args.len() == 2 {
                    let ok_ty = resolve_hir_type(&args[0], _type_ctx, self_ty, generic_subs)?;
                    let err_ty = resolve_hir_type(&args[1], _type_ctx, self_ty, generic_subs)?;
                    return Ok(Type::Result(Box::new(ok_ty), Box::new(err_ty)));
                }
                if let Some(info) = _type_ctx.structs.get(name) {
                    if info.generic_params.len() == args.len() && !args.is_empty() {
                        let args = args
                            .iter()
                            .map(|arg| resolve_hir_type(arg, _type_ctx, self_ty, generic_subs))
                            .collect::<Result<Vec<_>, _>>()?;
                        return Ok(Type::Struct(name.clone(), args));
                    }
                }
                if let Some(info) = _type_ctx.enums.get(name) {
                    if info.generic_params.len() == args.len() && !args.is_empty() {
                        let args = args
                            .iter()
                            .map(|arg| resolve_hir_type(arg, _type_ctx, self_ty, generic_subs))
                            .collect::<Result<Vec<_>, _>>()?;
                        return Ok(Type::Enum(name.clone(), args));
                    }
                }
            }
            Err(TirLowerError::UnsupportedType(format!(
                "Cannot resolve HirType::Apply: {:?}",
                hir_ty
            )))
        }
        HirType::Projection(_, base, member) if member == "Item" => {
            let base = resolve_hir_type(base, _type_ctx, self_ty, generic_subs)?;
            match base {
                Type::SliceIter(item) => Ok(*item),
                _ => Err(TirLowerError::UnsupportedType(
                    "unresolved iterator Item projection".into(),
                )),
            }
        }
        HirType::SelfType(_) => {
            if let Some(sty) = self_ty {
                Ok(sty.clone())
            } else {
                Err(TirLowerError::UnsupportedType(
                    "Self type used outside of method".to_string(),
                ))
            }
        }
        _ => Err(TirLowerError::UnsupportedType(format!(
            "Cannot resolve HirType: {:?}",
            hir_ty
        ))),
    }
}

/// Lowering-only loop state, never materialized as a runtime aggregate.
#[derive(Clone, Copy)]
struct CollectionCursor {
    data: TirValueId,
    index_slot: TirSlotId,
}

pub struct LowerContext<'a> {
    pub builder: FunctionBuilder,
    pub type_ctx: &'a TypeContext,
    pub module_builder: &'a mut ModuleBuilder,
    pub self_ty: Option<Type>,
    pub generic_subs: HashMap<String, Type>,
    /// Module prefix used to qualify top-level function lookups in the
    /// module-graph compilation path. `None` means the single-file path,
    /// where type checking registers unqualified function names.
    pub module_prefix: Option<String>,
    /// (SlotId, Type, is_mutable)
    pub locals: HashMap<String, (TirSlotId, TirType, bool)>,
    pub local_hir_types: HashMap<String, Type>,
    exclusive_slice_slots: HashMap<TirSlotId, usize>,
    // Keyed by unique data slot identity, not a potentially shadowed name.
    slice_iterator_cursors: HashMap<TirSlotId, TirSlotId>,
}

impl<'a> LowerContext<'a> {
    pub fn new(
        builder: FunctionBuilder,
        type_ctx: &'a TypeContext,
        module_builder: &'a mut ModuleBuilder,
        self_ty: Option<Type>,
        generic_subs: HashMap<String, Type>,
    ) -> Self {
        Self {
            builder,
            type_ctx,
            module_builder,
            self_ty,
            generic_subs,
            module_prefix: None,
            locals: HashMap::new(),
            local_hir_types: HashMap::new(),
            exclusive_slice_slots: HashMap::new(),
            slice_iterator_cursors: HashMap::new(),
        }
    }

    /// Acquire an owned root, then project its array fields and ordered
    /// dynamic indices without materializing intermediate values. The same
    /// path is used by read views and projected exclusive call operands.
    fn lower_owned_array_projection(
        &mut self,
        object: &HirExpression,
        element: &Type,
        exclusive: bool,
    ) -> Result<Option<(TirValueId, TirSlotId)>, TirLowerError> {
        self.lower_owned_view_projection(object, element, exclusive, false)
    }

    fn lower_owned_view_projection(
        &mut self,
        object: &HirExpression,
        element: &Type,
        exclusive: bool,
        bytes: bool,
    ) -> Result<Option<(TirValueId, TirSlotId)>, TirLowerError> {
        let mut current = object;
        let mut segments = Vec::new();
        let mut depth = 0;
        let prefix = loop {
            let mut fields = Vec::new();
            while let HirExpression::Member(member) = current {
                fields.push(member.field.clone());
                current = member.object.as_ref();
                depth += 1;
            }
            fields.reverse();
            if let HirExpression::Index(indexed) = current {
                depth += 1;
                segments.push((indexed, fields));
                current = indexed.object.as_ref();
            } else {
                break fields;
            }
        };
        if depth >= 64 {
            return Ok(None);
        }
        segments.reverse();
        let (slot, root_ty) = if let HirExpression::Name(_, root) = current {
            let Some((slot, root_ty, mutable)) = self.locals.get(root).cloned() else {
                return Ok(None);
            };
            if (exclusive && !mutable)
                || self
                    .builder
                    .func
                    .blocks
                    .iter()
                    .flat_map(|b| &b.instrs)
                    .any(|i| matches!(i, TirInstr::BindInout(bound, _) if *bound == slot))
            {
                return Ok(None);
            }
            (Some(slot), root_ty)
        } else {
            // Temporary storage is never an exclusive source. It belongs to
            // this lexical expression's frame, not to the borrowed descriptor.
            if exclusive {
                return Ok(None);
            }
            (None, map_type(&self.infer_expr_type(current)?)?)
        };
        if !self.register_owned_nominal_layouts(&root_ty) {
            return Ok(None);
        }
        let mut plan = Vec::with_capacity(segments.len());
        let final_element = map_type(element)?;
        for (i, (indexed, mut suffix)) in segments.iter().cloned().enumerate() {
            let Type::Array(selected) = self.infer_expr_type(&indexed.object)? else {
                return Ok(None);
            };
            let selected = map_type(&selected)?;
            if map_type(&self.infer_expr_type(&indexed.index)?)? != TirType::Int64 {
                return Ok(None);
            }
            let terminal_bytes = bytes && i + 1 == segments.len();
            let result_element = if let Some((next, _)) = segments.get(i + 1) {
                let Type::Array(inner) = self.infer_expr_type(&next.object)? else {
                    return Ok(None);
                };
                map_type(&inner)?
            } else {
                final_element.clone()
            };
            if suffix.is_empty() {
                let expected = if terminal_bytes {
                    TirType::String
                } else {
                    TirType::Array(Box::new(result_element.clone()))
                };
                if selected != expected {
                    return Ok(None);
                }
            } else if let TirType::Struct(name) = &selected {
                suffix.insert(0, name.clone());
            } else {
                return Ok(None);
            }
            plan.push((
                &indexed.index,
                selected,
                suffix,
                result_element,
                terminal_bytes,
            ));
        }
        let first = plan.first().map(|step| &step.1).unwrap_or(&final_element);
        if !matches!((&root_ty, prefix.is_empty()), (TirType::Array(inner), true) if inner.as_ref() == first)
            && !matches!((&root_ty, prefix.is_empty()), (TirType::Struct(_), false))
        {
            return Ok(None);
        }
        let slot = if let Some(slot) = slot {
            slot
        } else {
            let value = self.lower_expression(current)?;
            let slot = self
                .builder
                .build_slot(root_ty.clone(), Some("$projection_temporary"))?;
            self.builder.build_store(slot, value)?;
            slot
        };
        let mut parent = match &root_ty {
            TirType::Array(_) => self.builder.build_borrow_read_array(slot)?,
            TirType::Struct(name) if bytes && plan.is_empty() => self
                .builder
                .build_borrow_read_field_bytes(slot, name.clone(), prefix)?,
            TirType::Struct(name) => self.builder.build_borrow_read_field_path(
                slot,
                name.clone(),
                prefix,
                first.clone(),
            )?,
            _ => unreachable!("validated projection root"),
        };
        for (index, _, suffix, result_element, terminal_bytes) in plan {
            let index = self.lower_expression(index)?;
            parent = if terminal_bytes {
                self.builder
                    .build_project_read_index_bytes(parent, index, suffix)?
            } else {
                self.builder.build_project_read_index_array(
                    parent,
                    index,
                    suffix,
                    result_element,
                )?
            };
        }
        Ok(Some((parent, slot)))
    }

    /// Lower an explicit String.bytes() without copying the backing UTF-8 buffer.
    /// Projected String places use the certified root path; incoming whole-place
    /// inout aliases remain rejected rather than borrowing a hidden copy.
    fn lower_string_byte_view(
        &mut self,
        object: &HirExpression,
    ) -> Result<TirValueId, TirLowerError> {
        let slot = if let HirExpression::Name(_, name) = object {
            let Some((slot, TirType::String, _)) = self.locals.get(name).cloned() else {
                return Err(TirLowerError::UnsupportedExpr(
                    "byte view requires a local String owner".into(),
                    object.span(),
                ));
            };
            if self
                .builder
                .func
                .blocks
                .iter()
                .flat_map(|b| &b.instrs)
                .any(|i| matches!(i, TirInstr::BindInout(bound, _) if *bound == slot))
            {
                return Err(TirLowerError::UnsupportedExpr(
                    "byte view of an incoming inout String requires a provenance contract".into(),
                    object.span(),
                ));
            }
            slot
        } else {
            if matches!(object, HirExpression::Member(_) | HirExpression::Index(_)) {
                return self
                    .lower_owned_view_projection(object, &Type::UInt8, false, true)?
                    .map(|(value, _)| value)
                    .ok_or_else(|| {
                        TirLowerError::UnsupportedExpr(
                            "projected String byte views require a certified owner path".into(),
                            object.span(),
                        )
                    });
            }
            let value = self.lower_expression(object)?;
            let slot = self
                .builder
                .build_slot(TirType::String, Some("$bytes_temporary"))?;
            self.builder.build_store(slot, value)?;
            slot
        };
        Ok(self.builder.build_borrow_read_bytes(slot)?)
    }

    fn exclusive_slice_parameter(&self, expr: &HirExpression) -> Option<usize> {
        let HirExpression::Name(_, name) = expr else {
            return None;
        };
        let (slot, _, _) = self.locals.get(name)?;
        self.exclusive_slice_slots.get(slot).copied()
    }

    fn lower_exclusive_slice_argument(
        &mut self,
        expr: &HirExpression,
    ) -> Result<TirValueId, TirLowerError> {
        let (owner, bounds) = match expr {
            HirExpression::Slice(view) => (
                view.object.as_ref(),
                Some((view.start.as_ref(), view.end.as_ref())),
            ),
            HirExpression::Name(_, _) => (expr, None),
            _ => {
                return Err(TirLowerError::UnsupportedExpr(
                    "exclusive slice requires a direct owner or parameter".into(),
                    expr.span(),
                ))
            }
        };
        if !matches!(owner, HirExpression::Name(_, _)) {
            if let (Some((start, end)), Type::Array(element)) =
                (bounds, self.infer_expr_type(owner)?)
            {
                let element_ty = map_type(&element)?;
                if element_ty != TirType::Unit && self.register_owned_nominal_layouts(&element_ty) {
                    if let Some((parent, slot)) =
                        self.lower_owned_array_projection(owner, &element, true)?
                    {
                        let start = self.lower_expression(start)?;
                        let end = self.lower_expression(end)?;
                        return Ok(self
                            .builder
                            .build_borrow_projected_slice_inout(slot, parent, start, end)?);
                    }
                }
            }
            return Err(TirLowerError::UnsupportedExpr(
                "exclusive slice requires a certified mutable projected owner".into(),
                expr.span(),
            ));
        }
        let source = if let Some(parameter) = self.exclusive_slice_parameter(owner) {
            TirSliceSource::Parameter(parameter)
        } else {
            let HirExpression::Name(_, name) = owner else {
                return Err(TirLowerError::UnsupportedExpr(
                    "exclusive slice requires a direct owner".into(),
                    expr.span(),
                ));
            };
            let (slot, ty, mutable) = self
                .locals
                .get(name)
                .cloned()
                .ok_or_else(|| TirLowerError::UnknownLocal(name.clone(), expr.span()))?;
            let certified = match &ty {
                TirType::Array(inner) if **inner != TirType::Unit => {
                    self.register_owned_nominal_layouts(inner)
                }
                _ => false,
            };
            if !mutable || !certified || bounds.is_none() {
                return Err(TirLowerError::UnsupportedExpr(
                    "exclusive slice requires a mutable array of certified owned elements with explicit bounds".into(),
                    expr.span(),
                ));
            }
            TirSliceSource::Owner(slot)
        };
        let (start, end) = if let Some((start, end)) = bounds {
            (self.lower_expression(start)?, self.lower_expression(end)?)
        } else if let TirSliceSource::Parameter(parameter) = source {
            (
                self.builder.build_const(TirConst::Int64(0))?,
                self.builder.build_inout_slice_len(parameter)?,
            )
        } else {
            unreachable!()
        };
        Ok(self.builder.build_borrow_slice_inout(source, start, end)?)
    }

    /// Resolves a top-level function name using the module currently being
    /// lowered. The module-graph path registers functions as `module.function`,
    /// while single-file compilation registers them unqualified.
    fn lookup_function(
        &self,
        name: &str,
    ) -> Option<(String, tempra_typeck::context::FunctionSignature)> {
        if let Some(prefix) = self
            .module_prefix
            .as_deref()
            .filter(|prefix| !prefix.is_empty())
        {
            let qualified = format!("{}.{}", prefix, name);
            if let Some(sig) = self.type_ctx.functions.get(&qualified) {
                return Some((qualified, sig.clone()));
            }
        }

        self.type_ctx
            .functions
            .get(name)
            .map(|sig| (name.to_string(), sig.clone()))
    }

    fn collect_locals_from_statement(&mut self, stmt: &HirStatement) -> Result<(), TirLowerError> {
        match stmt {
            HirStatement::Let(l) => {
                let ty = if let Some(ht) = &l.ty {
                    resolve_hir_type(ht, self.type_ctx, self.self_ty.as_ref(), &self.generic_subs)?
                } else {
                    self.infer_expr_type(&l.value)?
                };
                let tir_ty = map_type(&ty)?;
                self.locals
                    .insert(l.name.clone(), (TirSlotId(0), tir_ty, false));
                self.local_hir_types.insert(l.name.clone(), ty);
            }
            HirStatement::Var(v) => {
                let ty = if let Some(ht) = &v.ty {
                    resolve_hir_type(ht, self.type_ctx, self.self_ty.as_ref(), &self.generic_subs)?
                } else {
                    self.infer_expr_type(&v.value)?
                };
                let tir_ty = map_type(&ty)?;
                self.locals
                    .insert(v.name.clone(), (TirSlotId(0), tir_ty, true));
                self.local_hir_types.insert(v.name.clone(), ty);
            }
            _ => {}
        }
        Ok(())
    }

    fn infer_block_type(&mut self, block: &HirBlock) -> Result<Type, TirLowerError> {
        let old_locals = self.locals.clone();
        let old_hir_types = self.local_hir_types.clone();
        for stmt in &block.statements {
            self.collect_locals_from_statement(stmt)?;
        }

        let res = if let Some(HirStatement::Expr(expr)) = block.statements.last() {
            self.infer_expr_type(expr)
        } else {
            Ok(Type::Unit)
        };

        self.locals = old_locals;
        self.local_hir_types = old_hir_types;
        res
    }

    // Register the full owned nominal closure, or leave module metadata unchanged.
    fn register_owned_nominal_layouts(&mut self, ty: &TirType) -> bool {
        let mut structs = OwnedStructLayouts::new();
        let mut enums = OwnedEnumLayouts::new();
        if !collect_owned_nominal_layouts(
            ty,
            self.type_ctx,
            &mut structs,
            &mut enums,
            &mut NominalLayoutTraversal::default(),
            &mut TypeExpansionBudget::default(),
            0,
        ) || !ty.is_owned_read_element_with_nominal_layouts(&structs, &enums)
        {
            return false;
        }
        let module = &mut self.module_builder.module;
        if structs.iter().any(|(name, fields)| {
            module.owned_enum_layouts.contains_key(name)
                || module
                    .owned_struct_layouts
                    .get(name)
                    .is_some_and(|old| old != fields)
        }) || enums.iter().any(|(name, variants)| {
            module.owned_struct_layouts.contains_key(name)
                || module
                    .owned_enum_layouts
                    .get(name)
                    .is_some_and(|old| old != variants)
        }) {
            return false;
        }
        module.owned_struct_layouts.extend(structs);
        module.owned_enum_layouts.extend(enums);
        true
    }

    fn require_owned_enum_layout(&mut self, ty: &TirType, span: Span) -> Result<(), TirLowerError> {
        match ty {
            TirType::Enum(name) => {
                if !self.register_owned_nominal_layouts(ty) {
                    return Err(TirLowerError::UnsupportedExpr(
                        format!("enum {name} has no certified concrete owned layout"),
                        span,
                    ));
                }
            }
            TirType::Array(inner) | TirType::Slice(inner) | TirType::Option(inner) => {
                self.require_owned_enum_layout(inner, span)?;
            }
            TirType::Tuple(items) => {
                for item in items {
                    self.require_owned_enum_layout(item, span)?;
                }
            }
            TirType::Result(ok, err) => {
                self.require_owned_enum_layout(ok, span)?;
                self.require_owned_enum_layout(err, span)?;
            }
            TirType::Function(params, ret) => {
                for param in params {
                    self.require_owned_enum_layout(param, span)?;
                }
                self.require_owned_enum_layout(ret, span)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn infer_enum_constructor_type(
        &self,
        ctor: &HirEnumConstructor,
    ) -> Result<Type, TirLowerError> {
        let mut budget = TypeExpansionBudget::default();
        if !ctor
            .type_args
            .iter()
            .all(|arg| budget.charge_type(arg).is_some())
        {
            return Err(TirLowerError::UnsupportedExpr(
                "unresolved or oversized enum constructor specialization".into(),
                ctor.span,
            ));
        }
        if self
            .type_ctx
            .enums
            .get(&ctor.enum_name)
            .is_some_and(|info| {
                info.generic_params.len() == ctor.type_args.len()
                    && info.variants.contains_key(&ctor.variant_name)
            })
        {
            Ok(Type::Enum(ctor.enum_name.clone(), ctor.type_args.clone()))
        } else {
            Err(TirLowerError::UnsupportedExpr(
                format!(
                    "unsupported concrete enum constructor {}::{}",
                    ctor.enum_name, ctor.variant_name
                ),
                ctor.span,
            ))
        }
    }

    fn infer_expr_type(&mut self, expr: &HirExpression) -> Result<Type, TirLowerError> {
        match expr {
            HirExpression::Integer(_, _) => Ok(Type::Int64),
            HirExpression::Float(_, _) => Ok(Type::Float64),
            HirExpression::Bool(_, _) => Ok(Type::Bool),
            HirExpression::String(_, _) => Ok(Type::String),
            HirExpression::Name(span, name) => {
                if name == "None" {
                    return Ok(Type::Option(Box::new(Type::Unknown)));
                }
                if let Some(hir_ty) = self.local_hir_types.get(name) {
                    Ok(hir_ty.clone())
                } else if let Some((_, tir_ty, _)) = self.locals.get(name) {
                    unmap_type(tir_ty)
                } else if let Some(info) = self.type_ctx.scopes.lookup(name) {
                    Ok(info.ty.clone())
                } else if self.type_ctx.is_module(name) {
                    Ok(Type::Namespace(name.clone()))
                } else {
                    Err(TirLowerError::UnknownLocal(name.clone(), *span))
                }
            }
            HirExpression::EnumConstructor(ctor) => self.infer_enum_constructor_type(ctor),
            HirExpression::Closure(closure) => self.infer_closure_type(closure),
            HirExpression::Binary(b) => match b.op {
                HirBinaryOp::Add | HirBinaryOp::Sub | HirBinaryOp::Mul | HirBinaryOp::Div => {
                    self.infer_expr_type(&b.left)
                }
                HirBinaryOp::Eq
                | HirBinaryOp::NotEq
                | HirBinaryOp::Less
                | HirBinaryOp::LessEq
                | HirBinaryOp::Greater
                | HirBinaryOp::GreaterEq
                | HirBinaryOp::And
                | HirBinaryOp::Or => Ok(Type::Bool),
                _ => Err(TirLowerError::UnsupportedExpr(
                    "binary op type".into(),
                    b.span,
                )),
            },
            HirExpression::Unary(u) => {
                if u.op == HirUnaryOp::Not {
                    Ok(Type::Bool)
                } else {
                    self.infer_expr_type(&u.expr)
                }
            }
            HirExpression::Array(_, elements) => {
                if let Some(first) = elements.first() {
                    let inner = self.infer_expr_type(first)?;
                    Ok(Type::Array(Box::new(inner)))
                } else {
                    Ok(Type::Array(Box::new(Type::Unknown)))
                }
            }
            HirExpression::Tuple(_, elements) => {
                let mut types = Vec::with_capacity(elements.len());
                for element in elements {
                    types.push(self.infer_expr_type(element)?);
                }
                Ok(Type::Tuple(types))
            }
            HirExpression::Index(i) => {
                let obj_ty = self.infer_expr_type(&i.object)?;
                match obj_ty {
                    Type::Array(inner) | Type::Slice(inner) => Ok(*inner),
                    _ => Err(TirLowerError::UnsupportedExpr(
                        "Indexing non-array/slice".into(),
                        i.span,
                    )),
                }
            }
            HirExpression::Slice(s) => {
                let obj_ty = self.infer_expr_type(&s.object)?;
                match obj_ty {
                    Type::Array(inner) | Type::Slice(inner) => Ok(Type::Slice(inner)),
                    _ => Err(TirLowerError::UnsupportedExpr(
                        "Slicing non-array/slice".into(),
                        s.span,
                    )),
                }
            }
            HirExpression::Member(m) => {
                let obj_ty = self.infer_expr_type(&m.object)?;
                if let Type::Namespace(ns) = &obj_ty {
                    let qualified = format!("{}.{}", ns, m.field);
                    if self.type_ctx.is_module(&qualified) {
                        return Ok(Type::Namespace(qualified));
                    }
                }
                if m.field == "len"
                    && matches!(obj_ty, Type::Array(_) | Type::Slice(_) | Type::String)
                {
                    return Ok(Type::Int64);
                } else if m.field == "bytes" && matches!(obj_ty, Type::String) {
                    return Ok(Type::Slice(Box::new(Type::UInt8)));
                }

                // If it's a struct field access
                if let Type::Struct(name, args) = &obj_ty {
                    if args.is_empty() {
                        if let Some(info) = self.type_ctx.structs.get(name) {
                            if let Some(field_info) = info.fields.get(&m.field) {
                                return Ok(field_info.ty.clone());
                            }
                        }
                    } else if let Some(fields) = self.type_ctx.concrete_struct_fields(name, args) {
                        if let Some(ty) = fields.get(&m.field) {
                            return Ok(ty.clone());
                        }
                    }
                }
                Err(TirLowerError::UnsupportedExpr(
                    format!("Member access: {}", m.field),
                    m.span,
                ))
            }
            HirExpression::StructLiteral(s) => {
                let ty = resolve_hir_type(
                    &s.ty,
                    self.type_ctx,
                    self.self_ty.as_ref(),
                    &self.generic_subs,
                )?;
                Ok(ty)
            }
            HirExpression::Call(c) => {
                if let Some(contract) = &c.borrowed_iterator {
                    if let Type::SliceIter(item) = &contract.iterator_type {
                        return Ok(Type::Option(item.clone()));
                    }
                    return Err(TirLowerError::UnsupportedExpr(
                        "invalid borrowed iterator contract".into(),
                        c.span,
                    ));
                }
                if let HirExpression::Member(m) = &*c.callee {
                    if m.field == "len" || m.field == "size" {
                        return Ok(Type::Int64);
                    }
                    if m.field == "count" {
                        return Ok(Type::Int);
                    }
                    if m.field == "bytes" {
                        return Ok(Type::Slice(Box::new(Type::UInt8)));
                    }
                    if m.field == "is_empty" {
                        return Ok(Type::Bool);
                    }

                    let obj_ty = self.infer_expr_type(&m.object)?;
                    if m.field == "first" || m.field == "last" {
                        if let Type::Array(inner) | Type::Slice(inner) = &obj_ty {
                            return Ok(Type::Option(inner.clone()));
                        }
                    }
                    if m.field == "iter" {
                        if let Type::Array(inner) = &obj_ty {
                            return Ok(Type::ArrayIter(inner.clone()));
                        } else if let Type::Slice(inner) = &obj_ty {
                            return Ok(Type::SliceIter(inner.clone()));
                        } else if let Type::String = &obj_ty {
                            return Ok(Type::StringIter);
                        }
                    }
                    if m.field == "next" {
                        if obj_ty == Type::StringIter {
                            return Ok(Type::Option(Box::new(Type::String)));
                        }
                        if let Type::ArrayIter(inner) | Type::SliceIter(inner) = &obj_ty {
                            return Ok(Type::Option(inner.clone()));
                        }
                    }
                    if let Some(elem_ty) = self.collection_element_type(&obj_ty) {
                        match m.field.as_str() {
                            "map" => {
                                let callback_name = self.resolve_collection_callback(
                                    &m.field,
                                    &c.args,
                                    c.span,
                                    0,
                                    std::slice::from_ref(&elem_ty),
                                )?;
                                let sig = self.type_ctx.functions.get(&callback_name).ok_or_else(
                                    || {
                                        TirLowerError::UnknownFunction(
                                            callback_name.clone(),
                                            c.span,
                                        )
                                    },
                                )?;
                                return Ok(Type::Array(Box::new(sig.return_type.clone())));
                            }
                            "filter" => return Ok(Type::Array(Box::new(elem_ty))),
                            "find" => return Ok(Type::Option(Box::new(elem_ty))),
                            "any" | "all" => return Ok(Type::Bool),
                            "for_each" => return Ok(Type::Unit),
                            "enumerate" => {
                                return Ok(Type::Array(Box::new(Type::Tuple(vec![
                                    Type::Int64,
                                    elem_ty,
                                ]))));
                            }
                            "zip" => {
                                if let Some(HirCallArgument::Positional(other)) = c.args.first() {
                                    let other_ty = self.infer_expr_type(other)?;
                                    if let Some(other_elem_ty) =
                                        self.collection_element_type(&other_ty)
                                    {
                                        return Ok(Type::Array(Box::new(Type::Tuple(vec![
                                            elem_ty,
                                            other_elem_ty,
                                        ]))));
                                    }
                                }
                            }
                            "take" | "skip" => return Ok(Type::Array(Box::new(elem_ty))),
                            "chain" => {
                                if let Some(HirCallArgument::Positional(other)) = c.args.first() {
                                    let other_ty = self.infer_expr_type(other)?;
                                    if let Some(other_elem_ty) =
                                        self.collection_element_type(&other_ty)
                                    {
                                        if elem_ty == other_elem_ty {
                                            return Ok(Type::Array(Box::new(elem_ty)));
                                        }
                                    }
                                }
                            }
                            "reduce" => return Ok(Type::Option(Box::new(elem_ty))),
                            "fold" => {
                                if let Some(HirCallArgument::Positional(init)) = c.args.first() {
                                    return self.infer_expr_type(init);
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Type::Namespace(ns) = &obj_ty {
                        let qualified = format!("{}.{}", ns, m.field);
                        if let Some(sig) = self.type_ctx.functions.get(&qualified) {
                            return Ok(sig.return_type.clone());
                        }
                    }
                    if let Some(sig) = self
                        .type_ctx
                        .lookup_direct_method_signature(&obj_ty, &m.field)
                    {
                        return Ok(sig.return_type.clone());
                    }
                    Err(TirLowerError::UnsupportedExpr(
                        format!("Cannot infer call type for method: {}", m.field),
                        c.span,
                    ))
                } else if let HirExpression::Name(_, name) = &*c.callee {
                    match name.as_str() {
                        "Some" => {
                            if let Some(arg) = c.args.first() {
                                let arg_expr = match arg {
                                    HirCallArgument::Positional(e) => e,
                                    HirCallArgument::Named(n) => &n.value,
                                };
                                let inner = self.infer_expr_type(arg_expr)?;
                                return Ok(Type::Option(Box::new(inner)));
                            }
                            Ok(Type::Unknown)
                        }
                        "Ok" | "Err" => Ok(Type::Unknown),
                        _ => {
                            if let Some(Type::Function(_, ret)) = self.local_hir_types.get(name) {
                                Ok((**ret).clone())
                            } else if let Some((_, sig)) = self.lookup_function(name) {
                                Ok(sig.return_type.clone())
                            } else {
                                Err(TirLowerError::UnsupportedExpr(
                                    format!("Cannot infer call type for {}", name),
                                    c.span,
                                ))
                            }
                        }
                    }
                } else {
                    Err(TirLowerError::UnsupportedExpr(
                        format!("Cannot infer call type for complex callee: {:?}", c.callee),
                        c.span,
                    ))
                }
            }
            HirExpression::Try(e) => {
                let inner_ty = self.infer_expr_type(&e.expr)?;
                match inner_ty {
                    Type::Result(ok, _) => Ok(*ok),
                    _ => Err(TirLowerError::UnsupportedExpr(
                        "'?' operator expects a Result type".into(),
                        e.span,
                    )),
                }
            }
            HirExpression::IsPattern(_) => Ok(Type::Bool),
            HirExpression::Block(b) => self.infer_block_type(b),
            HirExpression::Match(m) => self.infer_match_type(m),
            HirExpression::For(f) => {
                let iterable_ty = self.infer_expr_type(&f.iterable)?;
                let element_ty = match iterable_ty {
                    Type::Array(inner) | Type::Slice(inner) => *inner,
                    Type::String => Type::String,
                    _ => Type::Unknown,
                };
                let tir_element_ty = map_type(&element_ty)?;
                let old_locals = self.locals.clone();
                self.locals
                    .insert(f.binding.clone(), (TirSlotId(0), tir_element_ty, false));
                let body_ty = self.infer_block_type(&f.body)?;
                self.locals = old_locals;
                Ok(Type::Array(Box::new(body_ty)))
            }

            _ => Err(TirLowerError::UnsupportedExpr(
                format!("{:?}", expr),
                expr.span(),
            )),
        }
    }

    fn infer_match_type(&mut self, m: &HirMatch) -> Result<Type, TirLowerError> {
        let scrutinee_ty = self.infer_expr_type(&m.value)?;
        let mut match_ty = Type::Unknown;

        for arm in &m.arms {
            let old_locals = self.locals.clone();
            let old_hir_types = self.local_hir_types.clone();
            self.bind_pattern_for_inference(&arm.pattern, &scrutinee_ty)?;
            let arm_ty = self.infer_expr_type(&arm.value)?;
            self.locals = old_locals;
            self.local_hir_types = old_hir_types;

            if match_ty == Type::Unknown {
                match_ty = arm_ty;
            } else if !match_arm_types_agree(&match_ty, &arm_ty)
                && arm_ty != Type::Never
                && match_ty != Type::Never
            {
                return Err(TirLowerError::TypeMismatch {
                    expected: match_ty.to_string(),
                    found: arm_ty.to_string(),
                    span: arm.value.span(),
                });
            } else if match_ty == Type::Never && arm_ty != Type::Never {
                match_ty = arm_ty;
            }
        }

        if match_ty == Type::Unknown {
            Err(TirLowerError::UnsupportedExpr(
                "Match must have at least one arm".into(),
                m.span,
            ))
        } else {
            Ok(match_ty)
        }
    }

    /// Whether control can continue past the block currently being lowered.
    ///
    /// A block that is not terminated may still be unreachable: the existing
    /// lowering strategy creates an empty join block after an `if` whose
    /// branches all terminate, so that unreachable statements can still be
    /// lowered. Such a join must not be mistaken for a live fallthrough by an
    /// enclosing `if`.
    fn block_falls_through(&self, block_id: TirBlockId) -> bool {
        !self.builder.is_terminated() && self.builder.is_block_reachable_from_entry(block_id)
    }

    fn lower_borrowed_iterator_call(
        &mut self,
        call: &HirCall,
        contract: &BorrowedIteratorCall,
    ) -> Result<TirValueId, TirLowerError> {
        let unsupported = || {
            TirLowerError::UnsupportedExpr(
                "invalid borrowed iterator call contract".into(),
                call.span,
            )
        };
        let HirExpression::Name(_, name) = call.callee.as_ref() else {
            return Err(unsupported());
        };
        if self.locals.contains_key(name) {
            return Err(unsupported());
        }
        let (target, sig) = self.lookup_function(name).ok_or_else(unsupported)?;
        let param = sig
            .params
            .get(contract.parameter_index)
            .ok_or_else(unsupported)?;
        let [argument] = call.args.as_slice() else {
            return Err(unsupported());
        };
        let expr = match argument {
            HirCallArgument::Positional(expr) => expr,
            HirCallArgument::Named(named) if named.name == param.name => &named.value,
            _ => return Err(unsupported()),
        };
        if target != contract.target
            || param.is_inout != contract.inout
            || call.inout_arguments.first().copied().unwrap_or(false) != contract.inout
        {
            return Err(unsupported());
        }
        let lowered_type = self.infer_expr_type(expr)?;
        if !borrowed_iterator_types_agree(&contract.iterator_type, &lowered_type) {
            return Err(TirLowerError::UnsupportedExpr(
                format!(
                    "invalid borrowed iterator item contract: checked {}, lowered {}",
                    contract.iterator_type, lowered_type
                ),
                expr.span(),
            ));
        }
        let (data, cursor) = if contract.inout {
            let HirExpression::Name(_, binding) = expr else {
                return Err(unsupported());
            };
            let (data, _, true) = self.locals.get(binding).cloned().ok_or_else(unsupported)? else {
                return Err(unsupported());
            };
            let cursor = self
                .slice_iterator_cursors
                .get(&data)
                .copied()
                .ok_or_else(unsupported)?;
            (
                self.builder.build_load(data)?,
                self.builder.build_borrow_inout(cursor)?,
            )
        } else {
            self.lower_slice_iterator_value(expr)?
        };
        // The type checker owns specialization identity. The reconstructed
        // local type is used only for the compatibility check above.
        let specialized =
            specialized_function_name(&target, std::slice::from_ref(&contract.iterator_type));
        let function = self.module_builder.declare_function(&specialized);
        Ok(self.builder.build_call(function, vec![data, cursor])?)
    }

    fn lower_slice_iterator_value(
        &mut self,
        expr: &HirExpression,
    ) -> Result<(TirValueId, TirValueId), TirLowerError> {
        let pair = match expr {
            HirExpression::Call(call) if call.args.is_empty() => {
                let HirExpression::Member(member) = call.callee.as_ref() else {
                    return Err(TirLowerError::UnsupportedExpr(
                        "slice iterator requires local construction or copy".into(),
                        expr.span(),
                    ));
                };
                if member.field != "iter"
                    || !matches!(self.infer_expr_type(&member.object)?, Type::Slice(_))
                {
                    return Err(TirLowerError::UnsupportedExpr(
                        "slice iterator requires a read view".into(),
                        expr.span(),
                    ));
                }
                let data = self.lower_expression(&member.object)?;
                let cursor = self.builder.build_const(TirConst::Int64(0))?;
                (data, cursor)
            }
            HirExpression::Name(_, source) => {
                let Some((data_slot, _, _)) = self.locals.get(source).cloned() else {
                    return Err(TirLowerError::UnknownLocal(source.clone(), expr.span()));
                };
                let Some(cursor_slot) = self.slice_iterator_cursors.get(&data_slot).copied() else {
                    return Err(TirLowerError::UnsupportedExpr(
                        "slice iterator copy requires a certified local cursor".into(),
                        expr.span(),
                    ));
                };
                (
                    self.builder.build_load(data_slot)?,
                    self.builder.build_load(cursor_slot)?,
                )
            }
            _ => {
                return Err(TirLowerError::UnsupportedExpr(
                    "slice iterator requires local construction or copy".into(),
                    expr.span(),
                ))
            }
        };
        Ok(pair)
    }

    fn lower_local_slice_iterator(
        &mut self,
        name: &str,
        inner: &Type,
        expr: &HirExpression,
        mutable: bool,
    ) -> Result<(), TirLowerError> {
        let (data, cursor) = self.lower_slice_iterator_value(expr)?;
        let slice_ty = TirType::Slice(Box::new(map_type(inner)?));
        let data_slot = self.builder.build_slot(slice_ty.clone(), Some(name))?;
        let cursor_slot = self
            .builder
            .build_slot(TirType::Int64, Some("$slice_cursor"))?;
        self.builder.build_store(data_slot, data)?;
        self.builder.build_store(cursor_slot, cursor)?;
        self.locals
            .insert(name.to_string(), (data_slot, slice_ty, mutable));
        self.local_hir_types
            .insert(name.to_string(), Type::SliceIter(Box::new(inner.clone())));
        self.slice_iterator_cursors.insert(data_slot, cursor_slot);
        Ok(())
    }

    pub fn lower_statement(&mut self, stmt: &HirStatement) -> Result<(), TirLowerError> {
        match stmt {
            HirStatement::Expr(expr) => {
                self.lower_expression(expr)?;
                Ok(())
            }
            HirStatement::Let(l) => {
                // Use explicit type if available, otherwise infer
                let val_ty = if let Some(hir_ty) = &l.ty {
                    resolve_hir_type(
                        hir_ty,
                        self.type_ctx,
                        self.self_ty.as_ref(),
                        &self.generic_subs,
                    )?
                } else {
                    self.infer_expr_type(&l.value)?
                };
                if let Type::SliceIter(inner) = &val_ty {
                    return self.lower_local_slice_iterator(&l.name, inner, &l.value, false);
                }
                let tir_ty = map_type(&val_ty)?;
                let slot = self.builder.build_slot(tir_ty.clone(), Some(&l.name))?;
                self.locals
                    .insert(l.name.clone(), (slot, tir_ty.clone(), false));
                self.local_hir_types.insert(l.name.clone(), val_ty);

                let val = match &l.value {
                    HirExpression::Name(_, name) if name == "None" => {
                        self.builder
                            .build_make(tir_ty.clone(), Some("None".to_string()), vec![])?
                    }
                    HirExpression::Array(_, elements) if elements.is_empty() => {
                        self.builder.build_make(tir_ty.clone(), None, vec![])?
                    }
                    _ => self.lower_expression_with_expected_type(&l.value, &tir_ty)?,
                };
                self.builder.build_store(slot, val)?;
                Ok(())
            }
            HirStatement::Var(v) => {
                let val_ty = if let Some(hir_ty) = &v.ty {
                    resolve_hir_type(
                        hir_ty,
                        self.type_ctx,
                        self.self_ty.as_ref(),
                        &self.generic_subs,
                    )?
                } else {
                    self.infer_expr_type(&v.value)?
                };
                if let Type::SliceIter(inner) = &val_ty {
                    return self.lower_local_slice_iterator(&v.name, inner, &v.value, true);
                }
                let tir_ty = map_type(&val_ty)?;
                let slot = self.builder.build_slot(tir_ty.clone(), Some(&v.name))?;
                self.locals
                    .insert(v.name.clone(), (slot, tir_ty.clone(), true));
                self.local_hir_types.insert(v.name.clone(), val_ty);

                let val = match &v.value {
                    HirExpression::Name(_, name) if name == "None" => {
                        self.builder
                            .build_make(tir_ty.clone(), Some("None".to_string()), vec![])?
                    }
                    HirExpression::Array(_, elements) if elements.is_empty() => {
                        self.builder.build_make(tir_ty.clone(), None, vec![])?
                    }
                    _ => self.lower_expression_with_expected_type(&v.value, &tir_ty)?,
                };
                self.builder.build_store(slot, val)?;
                Ok(())
            }
            HirStatement::Return(Some(expr)) => {
                let return_type = self.builder.func.return_type.clone();
                let val = self.lower_expression_with_expected_type(expr, &return_type)?;
                self.builder.build_ret(Some(val))?;
                Ok(())
            }
            HirStatement::Return(None) => {
                self.builder.build_ret(None)?;
                Ok(())
            }
            HirStatement::For(f) => self.lower_for(f),
            _ => Err(TirLowerError::UnsupportedStmt(
                format!("{:?}", stmt),
                stmt.span(),
            )),
        }
    }

    fn lower_for(&mut self, f: &HirFor) -> Result<(), TirLowerError> {
        let iterable_ty = self.infer_expr_type(&f.iterable)?;
        if !matches!(iterable_ty, Type::Array(_) | Type::Slice(_) | Type::String) {
            return Err(TirLowerError::UnsupportedExpr(
                "for-in currently only supports Array/Slice/String in experimental VM".into(),
                f.iterable.span(),
            ));
        }

        let element_ty = match &iterable_ty {
            Type::Array(inner) | Type::Slice(inner) => inner.as_ref().clone(),
            Type::String => Type::String,
            _ => {
                return Err(TirLowerError::UnsupportedExpr(
                    format!(
                        "for-in currently only supports Array/Slice/String in experimental VM, found {}",
                        iterable_ty
                    ),
                    f.iterable.span(),
                ))
            }
        };

        // 1. Lower iterable and create iterator struct { data, idx: 0 }
        let iter_val = self.lower_expression(&f.iterable)?;
        let data_val = iter_val;
        let string_iteration = matches!(iterable_ty, Type::String);
        let zero = self.builder.build_const(TirConst::Int64(0))?;
        // Slice iteration retains the typed data SSA value and a separate
        // index slot, rather than laundering a read loan through a struct.
        let direct_cursor = string_iteration || matches!(iterable_ty, Type::Slice(_));
        let iter_slot = if direct_cursor {
            let slot = self
                .builder
                .build_slot(TirType::Int64, Some("$slice_idx"))?;
            self.builder.build_store(slot, zero)?;
            slot
        } else {
            let struct_name = if matches!(iterable_ty, Type::Array(_)) {
                "$ArrayIter"
            } else {
                "$SliceIter"
            };
            let iter_struct = self.builder.build_make_struct(
                struct_name.to_string(),
                vec![("data".to_string(), data_val), ("idx".to_string(), zero)],
            )?;
            let slot = self.builder.build_slot(
                TirType::Struct(struct_name.to_string()),
                Some(&format!("$it_{}", f.span.start)),
            )?;
            self.builder.build_store(slot, iter_struct)?;
            slot
        };

        // 2. Create blocks
        let cond_block = self.builder.new_block();
        let body_block = self.builder.new_block();
        let exit_block = self.builder.new_block();

        self.builder.build_br(cond_block)?;

        // 3. Condition block — inline next() logic
        self.builder.set_current_block(cond_block);
        let loaded_it = self.builder.build_load(iter_slot)?;
        let (data_val, idx_val) = if direct_cursor {
            (data_val, loaded_it)
        } else {
            let data = self
                .builder
                .build_get(loaded_it, tempra_tir::ir::TirKey::Field("data".to_string()))?;
            let index = self
                .builder
                .build_get(loaded_it, tempra_tir::ir::TirKey::Field("idx".to_string()))?;
            (data, index)
        };
        let len_val = if string_iteration {
            self.builder.build_size(data_val)?
        } else {
            self.builder.build_len(data_val)?
        };
        let is_less = self.builder.build_lt(idx_val, len_val)?;
        self.builder.build_condbr(is_less, body_block, exit_block)?;

        // 4. Body block
        self.builder.set_current_block(body_block);

        // Extract element at current idx
        let element_val = if string_iteration {
            self.builder.build_string_scalar_at(data_val, idx_val)?
        } else {
            self.builder.build_get_index(data_val, idx_val)?
        };

        // Scope for loop variable
        let old_locals = self.locals.clone();

        let tir_element_ty = map_type(&element_ty)?;
        let x_slot = self
            .builder
            .build_slot(tir_element_ty.clone(), Some(&f.binding))?;
        self.builder.build_store(x_slot, element_val)?;
        self.locals
            .insert(f.binding.clone(), (x_slot, tir_element_ty, false));

        // Lower body statements
        for stmt in &f.body.statements {
            self.lower_statement(stmt)?;
        }

        // Restore locals scope
        self.locals = old_locals;

        // Increment idx and store back updated iterator
        if !self.builder.is_terminated() {
            let width = if string_iteration {
                self.builder.build_size(element_val)?
            } else {
                self.builder.build_const(TirConst::Int64(1))?
            };
            let next_idx = self.builder.build_add(idx_val, width)?;
            let updated_it = if direct_cursor {
                next_idx
            } else {
                self.builder.build_set(
                    loaded_it,
                    tempra_tir::ir::TirKey::Field("idx".to_string()),
                    next_idx,
                )?
            };
            self.builder.build_store(iter_slot, updated_it)?;
            self.builder.build_br(cond_block)?;
        }

        // 5. Exit block
        self.builder.set_current_block(exit_block);

        Ok(())
    }

    /// Lower a function or closure body, preserving the value of its final
    /// expression. A tail expression is consumed by the enclosing return; an
    /// ordinary expression statement still discards its result.
    fn lower_body_with_implicit_return(
        &mut self,
        block: &HirBlock,
        return_type: &TirType,
    ) -> Result<(), TirLowerError> {
        for (index, stmt) in block.statements.iter().enumerate() {
            if self.builder.is_terminated() {
                break;
            }
            let is_tail = index + 1 == block.statements.len();
            if is_tail && *return_type != TirType::Unit {
                if let HirStatement::Expr(expr) = stmt {
                    self.lower_implicit_return_expression(expr, return_type)?;
                    continue;
                }
            }
            self.lower_statement(stmt)?;
        }
        Ok(())
    }

    /// Lower the value position of a function/closure tail directly into Ret.
    /// Branches are handled per CFG path rather than turning an entire `if`
    /// into an unconditional Ret after a join, which would lose the value.
    fn lower_implicit_return_expression(
        &mut self,
        expr: &HirExpression,
        return_type: &TirType,
    ) -> Result<(), TirLowerError> {
        match expr {
            HirExpression::If(if_expr) => {
                self.lower_if_expression(if_expr, Some(return_type))?;
            }
            HirExpression::Block(block) => {
                let saved_locals = self.locals.clone();
                let saved_types = self.local_hir_types.clone();
                let result = self.lower_body_with_implicit_return(block, return_type);
                self.locals = saved_locals;
                self.local_hir_types = saved_types;
                result?;
            }
            _ => {
                let value = self.lower_expression_with_expected_type(expr, return_type)?;
                if let Some(current) = self.builder.get_current_block() {
                    if self.block_falls_through(current) {
                        self.builder.build_ret(Some(value))?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Preserve existing statement-position `if` semantics, but when an `if`
    /// itself is the final expression of a non-Unit function, make each live
    /// branch return its own tail. A missing else remains a live fallthrough
    /// and is rejected by the enclosing MissingReturn check.
    fn lower_if_expression(
        &mut self,
        i: &HirIf,
        return_type: Option<&TirType>,
    ) -> Result<TirValueId, TirLowerError> {
        if let HirExpression::IsPattern(is_pat) = &*i.condition {
            return self.lower_narrowing_if(i, is_pat, return_type);
        }
        let cond = self.lower_expression(&i.condition)?;
        let then_entry = self.builder.new_block();
        let else_entry = self.builder.new_block();
        self.builder.build_condbr(cond, then_entry, else_entry)?;

        let saved_locals = self.locals.clone();
        let saved_types = self.local_hir_types.clone();

        self.builder.set_current_block(then_entry);
        let then_result = if let Some(ty) = return_type {
            self.lower_body_with_implicit_return(&i.then_block, ty)
        } else {
            self.lower_block_statements(&i.then_block)
        };
        self.locals = saved_locals.clone();
        self.local_hir_types = saved_types.clone();
        then_result?;
        let then_exit = self.builder.get_current_block().unwrap();
        let then_falls_through = self.block_falls_through(then_exit);

        self.builder.set_current_block(else_entry);
        let else_result = if let Some(else_expr) = &i.else_branch {
            match &**else_expr {
                HirExpression::Block(block) => {
                    if let Some(ty) = return_type {
                        self.lower_body_with_implicit_return(block, ty)
                    } else {
                        self.lower_block_statements(block)
                    }
                }
                HirExpression::If(_) => {
                    if let Some(ty) = return_type {
                        self.lower_implicit_return_expression(else_expr, ty)
                    } else {
                        self.lower_expression(else_expr).map(|_| ())
                    }
                }
                _ => Err(TirLowerError::UnsupportedExpr(
                    "Else is not a block or if".into(),
                    else_expr.span(),
                )),
            }
        } else {
            Ok(())
        };
        self.locals = saved_locals;
        self.local_hir_types = saved_types;
        else_result?;
        let else_exit = self.builder.get_current_block().unwrap();
        let else_falls_through = self.block_falls_through(else_exit);

        let join = self.builder.new_block();
        if then_falls_through {
            self.builder.set_current_block(then_exit);
            self.builder.build_br(join)?;
        }
        if else_falls_through {
            self.builder.set_current_block(else_exit);
            self.builder.build_br(join)?;
        }
        self.builder.set_current_block(join);

        if !then_falls_through && !else_falls_through {
            // Dead continuation: callers must not emit another return here.
            Ok(TirValueId(0))
        } else {
            self.builder.build_const(TirConst::Unit).map_err(Into::into)
        }
    }

    fn lower_block_statements(&mut self, block: &HirBlock) -> Result<(), TirLowerError> {
        for stmt in &block.statements {
            if self.builder.is_terminated() {
                break;
            }
            self.lower_statement(stmt)?;
        }
        Ok(())
    }

    fn lower_block_expr(&mut self, block: &HirBlock) -> Result<TirValueId, TirLowerError> {
        let old_locals = self.locals.clone();
        let old_hir_types = self.local_hir_types.clone();
        let mut last_val = None;
        for (i, stmt) in block.statements.iter().enumerate() {
            if i == block.statements.len() - 1 {
                if let HirStatement::Expr(expr) = stmt {
                    last_val = Some(self.lower_expression(expr)?);
                } else {
                    self.lower_statement(stmt)?;
                }
            } else {
                self.lower_statement(stmt)?;
            }
        }
        self.locals = old_locals;
        self.local_hir_types = old_hir_types;
        if let Some(v) = last_val {
            Ok(v)
        } else {
            self.builder
                .build_const(TirConst::Unit)
                .map_err(|e| e.into())
        }
    }

    fn lower_for_expr(&mut self, f: &HirForExpr) -> Result<TirValueId, TirLowerError> {
        let iterable_ty = self.infer_expr_type(&f.iterable)?;
        if !matches!(iterable_ty, Type::Array(_) | Type::Slice(_) | Type::String) {
            return Err(TirLowerError::UnsupportedExpr(
                "for-expr currently only supports Array/Slice/String in experimental VM".into(),
                f.iterable.span(),
            ));
        }

        let element_ty = match &iterable_ty {
            Type::Array(inner) | Type::Slice(inner) => inner.as_ref().clone(),
            Type::String => Type::String,
            _ => {
                return Err(TirLowerError::UnsupportedExpr(
                    format!(
                        "for-expr currently only supports Array/Slice/String in experimental VM, found {}",
                        iterable_ty
                    ),
                    f.iterable.span(),
                ))
            }
        };

        let tir_element_ty = map_type(&element_ty)?;

        // 1. Temporarily insert binding for inference of result array type
        let old_locals_for_inf = self.locals.clone();
        // Use a dummy TirValueId(0) as it's not used during inference
        self.locals.insert(
            f.binding.clone(),
            (TirSlotId(0), tir_element_ty.clone(), false),
        );
        let body_ty = self.infer_block_type(&f.body)?;
        self.locals = old_locals_for_inf;

        let tir_body_ty = map_type(&body_ty)?;
        let result_array_ty = TirType::Array(Box::new(tir_body_ty));

        // 2. Initialize result accumulator slot with empty array
        let empty_arr = self
            .builder
            .build_make(result_array_ty.clone(), None, vec![])?;
        let res_slot = self
            .builder
            .build_slot(result_array_ty, Some(&format!("$for_res_{}", f.span.start)))?;
        self.builder.build_store(res_slot, empty_arr)?;

        // 3. Lower iterable and create iterator struct { data, idx: 0 }
        let iter_val = self.lower_expression(&f.iterable)?;
        let data_val = iter_val;
        let string_iteration = matches!(iterable_ty, Type::String);
        let zero = self.builder.build_const(TirConst::Int64(0))?;
        // Slice iteration retains the typed data SSA value and a separate
        // index slot, rather than laundering a read loan through a struct.
        let direct_cursor = string_iteration || matches!(iterable_ty, Type::Slice(_));
        let iter_slot = if direct_cursor {
            let slot = self
                .builder
                .build_slot(TirType::Int64, Some("$slice_idx"))?;
            self.builder.build_store(slot, zero)?;
            slot
        } else {
            let struct_name = if matches!(iterable_ty, Type::Array(_)) {
                "$ArrayIter"
            } else {
                "$SliceIter"
            };
            let iter_struct = self.builder.build_make_struct(
                struct_name.to_string(),
                vec![("data".to_string(), data_val), ("idx".to_string(), zero)],
            )?;
            let slot = self.builder.build_slot(
                TirType::Struct(struct_name.to_string()),
                Some(&format!("$it_{}", f.span.start)),
            )?;
            self.builder.build_store(slot, iter_struct)?;
            slot
        };

        // 4. Create blocks
        let cond_block = self.builder.new_block();
        let body_block = self.builder.new_block();
        let exit_block = self.builder.new_block();

        self.builder.build_br(cond_block)?;

        // 5. Condition block — inline next() logic
        self.builder.set_current_block(cond_block);
        let loaded_it = self.builder.build_load(iter_slot)?;
        let (data_val, idx_val) = if direct_cursor {
            (data_val, loaded_it)
        } else {
            let data = self
                .builder
                .build_get(loaded_it, tempra_tir::ir::TirKey::Field("data".to_string()))?;
            let index = self
                .builder
                .build_get(loaded_it, tempra_tir::ir::TirKey::Field("idx".to_string()))?;
            (data, index)
        };
        let len_val = if string_iteration {
            self.builder.build_size(data_val)?
        } else {
            self.builder.build_len(data_val)?
        };
        let is_less = self.builder.build_lt(idx_val, len_val)?;
        self.builder.build_condbr(is_less, body_block, exit_block)?;

        // 6. Body block
        self.builder.set_current_block(body_block);

        // Extract element at current idx
        let element_val = if string_iteration {
            self.builder.build_string_scalar_at(data_val, idx_val)?
        } else {
            self.builder.build_get_index(data_val, idx_val)?
        };

        // Scope for loop variable
        let old_locals = self.locals.clone();

        let x_slot = self
            .builder
            .build_slot(tir_element_ty.clone(), Some(&f.binding))?;
        self.builder.build_store(x_slot, element_val)?;
        self.locals
            .insert(f.binding.clone(), (x_slot, tir_element_ty, false));

        // Lower body statements
        let mut last_val = None;
        for (i, stmt) in f.body.statements.iter().enumerate() {
            if i == f.body.statements.len() - 1 {
                if let HirStatement::Expr(expr) = stmt {
                    last_val = Some(self.lower_expression(expr)?);
                } else {
                    self.lower_statement(stmt)?;
                }
            } else {
                self.lower_statement(stmt)?;
            }
        }

        let body_val = if let Some(v) = last_val {
            v
        } else {
            self.builder
                .build_const(TirConst::Unit)
                .map_err(TirLowerError::from)?
        };

        // Push result to accumulator
        let cur_res = self.builder.build_load(res_slot)?;
        let next_res = self.builder.build_array_push(cur_res, body_val)?;
        self.builder.build_store(res_slot, next_res)?;

        // Restore locals scope
        self.locals = old_locals;

        // Increment idx and store back updated iterator
        if !self.builder.is_terminated() {
            let width = if string_iteration {
                self.builder.build_size(element_val)?
            } else {
                self.builder.build_const(TirConst::Int64(1))?
            };
            let next_idx = self.builder.build_add(idx_val, width)?;
            let updated_it = if direct_cursor {
                next_idx
            } else {
                self.builder.build_set(
                    loaded_it,
                    tempra_tir::ir::TirKey::Field("idx".to_string()),
                    next_idx,
                )?
            };
            self.builder.build_store(iter_slot, updated_it)?;
            self.builder.build_br(cond_block)?;
        }

        // 7. Exit block
        self.builder.set_current_block(exit_block);

        self.builder
            .build_load(res_slot)
            .map_err(TirLowerError::from)
    }

    fn collection_element_type(&self, ty: &Type) -> Option<Type> {
        match ty {
            Type::Array(inner) | Type::Slice(inner) => Some(*inner.clone()),
            _ => None,
        }
    }

    fn lookup_direct_callback_signature(
        &self,
        name: &str,
    ) -> Option<(String, tempra_typeck::context::FunctionSignature)> {
        self.lookup_function(name)
    }

    fn resolve_collection_callback(
        &self,
        method: &str,
        args: &[HirCallArgument],
        span: Span,
        callback_arg_index: usize,
        expected_params: &[Type],
    ) -> Result<String, TirLowerError> {
        if args.len() != callback_arg_index + 1 {
            return Err(TirLowerError::UnsupportedExpr(
                format!("'{}' expects {} arguments", method, callback_arg_index + 1),
                span,
            ));
        }

        let expr = match &args[callback_arg_index] {
            HirCallArgument::Positional(expr) => expr,
            HirCallArgument::Named(named) => {
                return Err(TirLowerError::UnsupportedExpr(
                    format!(
                        "'{}' expects a positional direct function callback, found '{}'",
                        method, named.name
                    ),
                    named.value.span(),
                ))
            }
        };

        let HirExpression::Name(name_span, name) = expr else {
            return Err(TirLowerError::UnsupportedExpr(
                format!("'{}' expects a direct top-level function reference", method),
                expr.span(),
            ));
        };

        let Some((qualified_name, sig)) = self.lookup_direct_callback_signature(name) else {
            return Err(TirLowerError::UnsupportedExpr(
                format!(
                    "'{}' expects a direct top-level function reference, found '{}'",
                    method, name
                ),
                *name_span,
            ));
        };

        let runtime_params: Vec<_> = sig
            .params
            .iter()
            .filter(|param| param.kind == tempra_ast::ParameterKind::Runtime)
            .collect();

        if runtime_params.len() != expected_params.len() {
            return Err(TirLowerError::UnsupportedExpr(
                format!(
                    "'{}' callback '{}' must be a function with exactly {} runtime parameters",
                    method,
                    name,
                    expected_params.len()
                ),
                *name_span,
            ));
        }

        if !sig.generic_params.is_empty() {
            let mut inferred = HashMap::new();
            for (param, expected) in runtime_params.iter().zip(expected_params.iter()) {
                infer_generic_type_args(&param.ty, expected, &mut inferred);
            }

            let mut type_args = Vec::new();
            for generic in &sig.generic_params {
                let Some(ty) = inferred.get(&generic.id) else {
                    return Err(TirLowerError::UnsupportedExpr(
                        format!(
                            "'{}' callback '{}' generic parameter '{}' could not be inferred",
                            method, name, generic.name
                        ),
                        *name_span,
                    ));
                };
                type_args.push(ty.clone());
            }

            return Ok(specialized_function_name(&qualified_name, &type_args));
        }

        Ok(qualified_name)
    }

    /// Evaluate the collection once. Keep its typed SSA value visible to the
    /// loan verifier; only the index needs mutable storage across iterations.
    fn build_collection_cursor(
        &mut self,
        object: &HirExpression,
        obj_ty: &Type,
        span: Span,
    ) -> Result<CollectionCursor, TirLowerError> {
        if !matches!(obj_ty, Type::Array(_) | Type::Slice(_)) {
            return Err(TirLowerError::UnsupportedExpr(
                format!("collection helper requires Array/Slice, found {}", obj_ty),
                span,
            ));
        }
        let data = self.lower_expression(object)?;
        let zero = self.builder.build_const(TirConst::Int64(0))?;
        let index_slot = self.builder.build_slot(
            TirType::Int64,
            Some(&format!("$functional_idx_{}", span.start)),
        )?;
        self.builder.build_store(index_slot, zero)?;
        Ok(CollectionCursor { data, index_slot })
    }

    fn build_collection_loop_cond(
        &mut self,
        cursor: CollectionCursor,
        body_block: TirBlockId,
        exit_block: TirBlockId,
    ) -> Result<(TirValueId, TirValueId), TirLowerError> {
        let idx_val = self.builder.build_load(cursor.index_slot)?;
        let len_val = self.builder.build_len(cursor.data)?;
        let is_less = self.builder.build_lt(idx_val, len_val)?;
        self.builder.build_condbr(is_less, body_block, exit_block)?;
        Ok((cursor.data, idx_val))
    }

    fn advance_collection_cursor(
        &mut self,
        cursor: CollectionCursor,
        idx_val: TirValueId,
    ) -> Result<(), TirLowerError> {
        let one = self.builder.build_const(TirConst::Int64(1))?;
        let next_idx = self.builder.build_add(idx_val, one)?;
        self.builder.build_store(cursor.index_slot, next_idx)?;
        Ok(())
    }

    fn build_collection_loop_continue(
        &mut self,
        cursor: CollectionCursor,
        idx_val: TirValueId,
        cond_block: TirBlockId,
    ) -> Result<(), TirLowerError> {
        self.advance_collection_cursor(cursor, idx_val)?;
        self.builder.build_br(cond_block)?;
        Ok(())
    }

    fn lower_collection_helper_call(
        &mut self,
        method: &str,
        object: &HirExpression,
        args: &[HirCallArgument],
        span: Span,
        obj_ty: &Type,
    ) -> Result<Option<TirValueId>, TirLowerError> {
        let Some(elem_ty) = self.collection_element_type(obj_ty) else {
            return Ok(None);
        };

        match method {
            "count" => {
                if !args.is_empty() {
                    return Err(TirLowerError::UnsupportedExpr(
                        "'count' expects 0 arguments".into(),
                        span,
                    ));
                }

                let cursor = self.build_collection_cursor(object, obj_ty, span)?;
                let zero = self.builder.build_const(TirConst::Int64(0))?;
                let count_slot = self
                    .builder
                    .build_slot(TirType::Int64, Some(&format!("$count_{}", span.start)))?;
                self.builder.build_store(count_slot, zero)?;

                let cond_block = self.builder.new_block();
                let body_block = self.builder.new_block();
                let exit_block = self.builder.new_block();
                self.builder.build_br(cond_block)?;

                self.builder.set_current_block(cond_block);
                let (_data_val, idx_val) =
                    self.build_collection_loop_cond(cursor, body_block, exit_block)?;

                self.builder.set_current_block(body_block);
                let current = self.builder.build_load(count_slot)?;
                let one = self.builder.build_const(TirConst::Int64(1))?;
                let next = self.builder.build_add(current, one)?;
                self.builder.build_store(count_slot, next)?;
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;

                self.builder.set_current_block(exit_block);
                return self
                    .builder
                    .build_load(count_slot)
                    .map(Some)
                    .map_err(TirLowerError::from);
            }
            "enumerate" => {
                if !args.is_empty() {
                    return Err(TirLowerError::UnsupportedExpr(
                        "'enumerate' expects 0 arguments".into(),
                        span,
                    ));
                }

                let elem_tir_ty = map_type(&elem_ty)?;
                let tuple_ty = TirType::Tuple(vec![TirType::Int64, elem_tir_ty]);
                let arr_ty = TirType::Array(Box::new(tuple_ty.clone()));
                let empty = self.builder.build_make(arr_ty.clone(), None, vec![])?;
                let result_slot = self
                    .builder
                    .build_slot(arr_ty, Some(&format!("$enumerate_res_{}", span.start)))?;
                self.builder.build_store(result_slot, empty)?;

                let zero = self.builder.build_const(TirConst::Int64(0))?;
                let index_slot = self.builder.build_slot(
                    TirType::Int64,
                    Some(&format!("$enumerate_idx_{}", span.start)),
                )?;
                self.builder.build_store(index_slot, zero)?;

                let cursor = self.build_collection_cursor(object, obj_ty, span)?;
                let cond_block = self.builder.new_block();
                let body_block = self.builder.new_block();
                let exit_block = self.builder.new_block();
                self.builder.build_br(cond_block)?;

                self.builder.set_current_block(cond_block);
                let (data_val, idx_val) =
                    self.build_collection_loop_cond(cursor, body_block, exit_block)?;

                self.builder.set_current_block(body_block);
                let item_val = self.builder.build_get_index(data_val, idx_val)?;
                let index_val = self.builder.build_load(index_slot)?;
                let tuple_val =
                    self.builder
                        .build_make(tuple_ty, None, vec![index_val, item_val])?;
                let current = self.builder.build_load(result_slot)?;
                let next = self.builder.build_array_push(current, tuple_val)?;
                self.builder.build_store(result_slot, next)?;

                let one = self.builder.build_const(TirConst::Int64(1))?;
                let next_index = self.builder.build_add(index_val, one)?;
                self.builder.build_store(index_slot, next_index)?;
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;

                self.builder.set_current_block(exit_block);
                return self
                    .builder
                    .build_load(result_slot)
                    .map(Some)
                    .map_err(TirLowerError::from);
            }
            "zip" => {
                if args.len() != 1 {
                    return Err(TirLowerError::UnsupportedExpr(
                        "'zip' expects 1 argument".into(),
                        span,
                    ));
                }

                let other_expr = match &args[0] {
                    HirCallArgument::Positional(expr) => expr,
                    HirCallArgument::Named(named) => {
                        return Err(TirLowerError::UnsupportedExpr(
                            format!(
                                "'zip' expects a positional collection argument, found '{}'",
                                named.name
                            ),
                            named.value.span(),
                        ))
                    }
                };
                let other_ty = self.infer_expr_type(other_expr)?;
                let Some(other_elem_ty) = self.collection_element_type(&other_ty) else {
                    return Err(TirLowerError::UnsupportedExpr(
                        format!("'zip' argument must be Array or Slice, found {}", other_ty),
                        other_expr.span(),
                    ));
                };

                let left_elem_tir_ty = map_type(&elem_ty)?;
                let right_elem_tir_ty = map_type(&other_elem_ty)?;
                let tuple_ty = TirType::Tuple(vec![left_elem_tir_ty, right_elem_tir_ty]);
                let arr_ty = TirType::Array(Box::new(tuple_ty.clone()));
                let empty = self.builder.build_make(arr_ty.clone(), None, vec![])?;
                let result_slot = self
                    .builder
                    .build_slot(arr_ty, Some(&format!("$zip_res_{}", span.start)))?;
                self.builder.build_store(result_slot, empty)?;

                let left_cursor = self.build_collection_cursor(object, obj_ty, span)?;
                let right_cursor = self.build_collection_cursor(other_expr, &other_ty, span)?;
                let cond_block = self.builder.new_block();
                let body_block = self.builder.new_block();
                let exit_block = self.builder.new_block();
                self.builder.build_br(cond_block)?;

                self.builder.set_current_block(cond_block);
                let left_data = left_cursor.data;
                let left_idx = self.builder.build_load(left_cursor.index_slot)?;
                let left_len = self.builder.build_len(left_data)?;
                let left_has = self.builder.build_lt(left_idx, left_len)?;

                let right_data = right_cursor.data;
                let right_idx = self.builder.build_load(right_cursor.index_slot)?;
                let right_len = self.builder.build_len(right_data)?;
                let right_has = self.builder.build_lt(right_idx, right_len)?;
                let both_have = self.builder.build_and(left_has, right_has)?;
                self.builder
                    .build_condbr(both_have, body_block, exit_block)?;

                self.builder.set_current_block(body_block);
                let left_item = self.builder.build_get_index(left_data, left_idx)?;
                let right_item = self.builder.build_get_index(right_data, right_idx)?;
                let tuple_val =
                    self.builder
                        .build_make(tuple_ty, None, vec![left_item, right_item])?;
                let current = self.builder.build_load(result_slot)?;
                let next = self.builder.build_array_push(current, tuple_val)?;
                self.builder.build_store(result_slot, next)?;

                self.advance_collection_cursor(left_cursor, left_idx)?;

                self.advance_collection_cursor(right_cursor, right_idx)?;
                self.builder.build_br(cond_block)?;

                self.builder.set_current_block(exit_block);
                return self
                    .builder
                    .build_load(result_slot)
                    .map(Some)
                    .map_err(TirLowerError::from);
            }
            "take" => {
                if args.len() != 1 {
                    return Err(TirLowerError::UnsupportedExpr(
                        "'take' expects 1 argument".into(),
                        span,
                    ));
                }

                let count_expr = match &args[0] {
                    HirCallArgument::Positional(expr) => expr,
                    HirCallArgument::Named(named) => {
                        return Err(TirLowerError::UnsupportedExpr(
                            format!(
                                "'take' expects a positional Int64 argument, found '{}'",
                                named.name
                            ),
                            named.value.span(),
                        ))
                    }
                };

                let elem_tir_ty = map_type(&elem_ty)?;
                let arr_ty = TirType::Array(Box::new(elem_tir_ty));
                let empty = self.builder.build_make(arr_ty.clone(), None, vec![])?;
                let result_slot = self
                    .builder
                    .build_slot(arr_ty, Some(&format!("$take_res_{}", span.start)))?;
                self.builder.build_store(result_slot, empty)?;

                let remaining = self.lower_expression(count_expr)?;
                let remaining_slot = self.builder.build_slot(
                    TirType::Int64,
                    Some(&format!("$take_remaining_{}", span.start)),
                )?;
                self.builder.build_store(remaining_slot, remaining)?;

                let cursor = self.build_collection_cursor(object, obj_ty, span)?;
                let cond_block = self.builder.new_block();
                let body_block = self.builder.new_block();
                let exit_block = self.builder.new_block();
                self.builder.build_br(cond_block)?;

                self.builder.set_current_block(cond_block);
                let data_val = cursor.data;
                let idx_val = self.builder.build_load(cursor.index_slot)?;
                let len_val = self.builder.build_len(data_val)?;
                let has_item = self.builder.build_lt(idx_val, len_val)?;
                let remaining_val = self.builder.build_load(remaining_slot)?;
                let zero = self.builder.build_const(TirConst::Int64(0))?;
                let has_remaining = self.builder.build_gt(remaining_val, zero)?;
                let should_continue = self.builder.build_and(has_item, has_remaining)?;
                self.builder
                    .build_condbr(should_continue, body_block, exit_block)?;

                self.builder.set_current_block(body_block);
                let item_val = self.builder.build_get_index(data_val, idx_val)?;
                let current = self.builder.build_load(result_slot)?;
                let next = self.builder.build_array_push(current, item_val)?;
                self.builder.build_store(result_slot, next)?;

                let one = self.builder.build_const(TirConst::Int64(1))?;
                let next_remaining = self.builder.build_sub(remaining_val, one)?;
                self.builder.build_store(remaining_slot, next_remaining)?;
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;

                self.builder.set_current_block(exit_block);
                return self
                    .builder
                    .build_load(result_slot)
                    .map(Some)
                    .map_err(TirLowerError::from);
            }
            "skip" => {
                if args.len() != 1 {
                    return Err(TirLowerError::UnsupportedExpr(
                        "'skip' expects 1 argument".into(),
                        span,
                    ));
                }

                let count_expr = match &args[0] {
                    HirCallArgument::Positional(expr) => expr,
                    HirCallArgument::Named(named) => {
                        return Err(TirLowerError::UnsupportedExpr(
                            format!(
                                "'skip' expects a positional Int64 argument, found '{}'",
                                named.name
                            ),
                            named.value.span(),
                        ))
                    }
                };

                let elem_tir_ty = map_type(&elem_ty)?;
                let arr_ty = TirType::Array(Box::new(elem_tir_ty));
                let empty = self.builder.build_make(arr_ty.clone(), None, vec![])?;
                let result_slot = self
                    .builder
                    .build_slot(arr_ty, Some(&format!("$skip_res_{}", span.start)))?;
                self.builder.build_store(result_slot, empty)?;

                let remaining = self.lower_expression(count_expr)?;
                let remaining_slot = self.builder.build_slot(
                    TirType::Int64,
                    Some(&format!("$skip_remaining_{}", span.start)),
                )?;
                self.builder.build_store(remaining_slot, remaining)?;

                let cursor = self.build_collection_cursor(object, obj_ty, span)?;
                let skip_cond_block = self.builder.new_block();
                let skip_body_block = self.builder.new_block();
                let collect_cond_block = self.builder.new_block();
                let collect_body_block = self.builder.new_block();
                let exit_block = self.builder.new_block();
                self.builder.build_br(skip_cond_block)?;

                self.builder.set_current_block(skip_cond_block);
                let skip_data_val = cursor.data;
                let skip_idx_val = self.builder.build_load(cursor.index_slot)?;
                let skip_len_val = self.builder.build_len(skip_data_val)?;
                let has_item = self.builder.build_lt(skip_idx_val, skip_len_val)?;
                let remaining_val = self.builder.build_load(remaining_slot)?;
                let zero = self.builder.build_const(TirConst::Int64(0))?;
                let has_remaining = self.builder.build_gt(remaining_val, zero)?;
                let should_skip = self.builder.build_and(has_item, has_remaining)?;
                self.builder
                    .build_condbr(should_skip, skip_body_block, collect_cond_block)?;

                self.builder.set_current_block(skip_body_block);
                let one = self.builder.build_const(TirConst::Int64(1))?;
                let next_remaining = self.builder.build_sub(remaining_val, one)?;
                self.builder.build_store(remaining_slot, next_remaining)?;
                self.build_collection_loop_continue(cursor, skip_idx_val, skip_cond_block)?;

                self.builder.set_current_block(collect_cond_block);
                let (collect_data_val, collect_idx_val) =
                    self.build_collection_loop_cond(cursor, collect_body_block, exit_block)?;

                self.builder.set_current_block(collect_body_block);
                let item_val = self
                    .builder
                    .build_get_index(collect_data_val, collect_idx_val)?;
                let current = self.builder.build_load(result_slot)?;
                let next = self.builder.build_array_push(current, item_val)?;
                self.builder.build_store(result_slot, next)?;
                self.build_collection_loop_continue(cursor, collect_idx_val, collect_cond_block)?;

                self.builder.set_current_block(exit_block);
                return self
                    .builder
                    .build_load(result_slot)
                    .map(Some)
                    .map_err(TirLowerError::from);
            }
            "chain" => {
                if args.len() != 1 {
                    return Err(TirLowerError::UnsupportedExpr(
                        "'chain' expects 1 argument".into(),
                        span,
                    ));
                }

                let other_expr = match &args[0] {
                    HirCallArgument::Positional(expr) => expr,
                    HirCallArgument::Named(named) => {
                        return Err(TirLowerError::UnsupportedExpr(
                            format!(
                                "'chain' expects a positional collection argument, found '{}'",
                                named.name
                            ),
                            named.value.span(),
                        ))
                    }
                };
                let other_ty = self.infer_expr_type(other_expr)?;
                let Some(other_elem_ty) = self.collection_element_type(&other_ty) else {
                    return Err(TirLowerError::UnsupportedExpr(
                        format!(
                            "'chain' argument must be Array or Slice, found {}",
                            other_ty
                        ),
                        other_expr.span(),
                    ));
                };
                if elem_ty != other_elem_ty {
                    return Err(TirLowerError::UnsupportedExpr(
                        format!(
                            "'chain' element type mismatch: expected {}, found {}",
                            elem_ty, other_elem_ty
                        ),
                        other_expr.span(),
                    ));
                }

                let elem_tir_ty = map_type(&elem_ty)?;
                let arr_ty = TirType::Array(Box::new(elem_tir_ty));
                let empty = self.builder.build_make(arr_ty.clone(), None, vec![])?;
                let result_slot = self
                    .builder
                    .build_slot(arr_ty, Some(&format!("$chain_res_{}", span.start)))?;
                self.builder.build_store(result_slot, empty)?;

                let left_cursor = self.build_collection_cursor(object, obj_ty, span)?;
                let right_cursor = self.build_collection_cursor(other_expr, &other_ty, span)?;

                let left_cond_block = self.builder.new_block();
                let left_body_block = self.builder.new_block();
                let right_cond_block = self.builder.new_block();
                let right_body_block = self.builder.new_block();
                let exit_block = self.builder.new_block();
                self.builder.build_br(left_cond_block)?;

                self.builder.set_current_block(left_cond_block);
                let (left_data, left_idx) = self.build_collection_loop_cond(
                    left_cursor,
                    left_body_block,
                    right_cond_block,
                )?;

                self.builder.set_current_block(left_body_block);
                let left_item = self.builder.build_get_index(left_data, left_idx)?;
                let current = self.builder.build_load(result_slot)?;
                let next = self.builder.build_array_push(current, left_item)?;
                self.builder.build_store(result_slot, next)?;
                self.build_collection_loop_continue(left_cursor, left_idx, left_cond_block)?;

                self.builder.set_current_block(right_cond_block);
                let (right_data, right_idx) =
                    self.build_collection_loop_cond(right_cursor, right_body_block, exit_block)?;

                self.builder.set_current_block(right_body_block);
                let right_item = self.builder.build_get_index(right_data, right_idx)?;
                let current = self.builder.build_load(result_slot)?;
                let next = self.builder.build_array_push(current, right_item)?;
                self.builder.build_store(result_slot, next)?;
                self.build_collection_loop_continue(right_cursor, right_idx, right_cond_block)?;

                self.builder.set_current_block(exit_block);
                return self
                    .builder
                    .build_load(result_slot)
                    .map(Some)
                    .map_err(TirLowerError::from);
            }
            "fold" => {
                if args.len() != 2 {
                    return Err(TirLowerError::UnsupportedExpr(
                        "'fold' expects 2 arguments".into(),
                        span,
                    ));
                }

                let init_expr = match &args[0] {
                    HirCallArgument::Positional(expr) => expr,
                    HirCallArgument::Named(named) => {
                        return Err(TirLowerError::UnsupportedExpr(
                            format!(
                                "'fold' expects positional arguments, found '{}'",
                                named.name
                            ),
                            named.value.span(),
                        ))
                    }
                };
                let init_ty = self.infer_expr_type(init_expr)?;
                let callback_name = self.resolve_collection_callback(
                    method,
                    args,
                    span,
                    1,
                    &[init_ty.clone(), elem_ty.clone()],
                )?;
                let callback_id = self.module_builder.declare_function(&callback_name);
                let init_val = self.lower_expression(init_expr)?;
                let acc_ty = map_type(&init_ty)?;
                let acc_slot = self
                    .builder
                    .build_slot(acc_ty.clone(), Some(&format!("$fold_acc_{}", span.start)))?;
                self.builder.build_store(acc_slot, init_val)?;

                let cursor = self.build_collection_cursor(object, obj_ty, span)?;
                let cond_block = self.builder.new_block();
                let body_block = self.builder.new_block();
                let exit_block = self.builder.new_block();
                self.builder.build_br(cond_block)?;

                self.builder.set_current_block(cond_block);
                let (data_val, idx_val) =
                    self.build_collection_loop_cond(cursor, body_block, exit_block)?;

                self.builder.set_current_block(body_block);
                let item_val = self.builder.build_get_index(data_val, idx_val)?;
                let acc_val = self.builder.build_load(acc_slot)?;
                let next_acc = self
                    .builder
                    .build_call(callback_id, vec![acc_val, item_val])?;
                self.builder.build_store(acc_slot, next_acc)?;
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;

                self.builder.set_current_block(exit_block);
                return self
                    .builder
                    .build_load(acc_slot)
                    .map(Some)
                    .map_err(TirLowerError::from);
            }
            "reduce" => {
                let callback_name = self.resolve_collection_callback(
                    method,
                    args,
                    span,
                    0,
                    &[elem_ty.clone(), elem_ty.clone()],
                )?;
                let callback_id = self.module_builder.declare_function(&callback_name);
                let elem_tir_ty = map_type(&elem_ty)?;
                let opt_ty = TirType::Option(Box::new(elem_tir_ty.clone()));
                let none =
                    self.builder
                        .build_make(opt_ty.clone(), Some("None".to_string()), vec![])?;
                let res_slot = self
                    .builder
                    .build_slot(opt_ty.clone(), Some(&format!("$reduce_res_{}", span.start)))?;
                self.builder.build_store(res_slot, none)?;
                let acc_slot = self.builder.build_slot(
                    elem_tir_ty.clone(),
                    Some(&format!("$reduce_acc_{}", span.start)),
                )?;

                let cursor = self.build_collection_cursor(object, obj_ty, span)?;
                let first_cond_block = self.builder.new_block();
                let first_body_block = self.builder.new_block();
                let cond_block = self.builder.new_block();
                let body_block = self.builder.new_block();
                let done_block = self.builder.new_block();
                let exit_block = self.builder.new_block();
                self.builder.build_br(first_cond_block)?;

                self.builder.set_current_block(first_cond_block);
                let (data_val, idx_val) =
                    self.build_collection_loop_cond(cursor, first_body_block, exit_block)?;

                self.builder.set_current_block(first_body_block);
                let first_val = self.builder.build_get_index(data_val, idx_val)?;
                self.builder.build_store(acc_slot, first_val)?;
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;

                self.builder.set_current_block(cond_block);
                let (data_val, idx_val) =
                    self.build_collection_loop_cond(cursor, body_block, done_block)?;

                self.builder.set_current_block(body_block);
                let item_val = self.builder.build_get_index(data_val, idx_val)?;
                let acc_val = self.builder.build_load(acc_slot)?;
                let next_acc = self
                    .builder
                    .build_call(callback_id, vec![acc_val, item_val])?;
                self.builder.build_store(acc_slot, next_acc)?;
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;

                self.builder.set_current_block(done_block);
                let final_acc = self.builder.build_load(acc_slot)?;
                let some =
                    self.builder
                        .build_make(opt_ty, Some("Some".to_string()), vec![final_acc])?;
                self.builder.build_store(res_slot, some)?;
                self.builder.build_br(exit_block)?;

                self.builder.set_current_block(exit_block);
                return self
                    .builder
                    .build_load(res_slot)
                    .map(Some)
                    .map_err(TirLowerError::from);
            }
            "map" | "filter" | "find" | "any" | "all" | "for_each" => {}
            _ => return Ok(None),
        }

        let callback_name = self.resolve_collection_callback(
            method,
            args,
            span,
            0,
            std::slice::from_ref(&elem_ty),
        )?;
        let callback_sig = self
            .type_ctx
            .functions
            .get(&callback_name)
            .ok_or_else(|| TirLowerError::UnknownFunction(callback_name.clone(), span))?
            .clone();
        let callback_id = self.module_builder.declare_function(&callback_name);
        let elem_tir_ty = map_type(&elem_ty)?;

        let cursor = self.build_collection_cursor(object, obj_ty, span)?;
        let result_slot = match method {
            "map" => {
                let out_ty = map_type(&callback_sig.return_type)?;
                let arr_ty = TirType::Array(Box::new(out_ty));
                let empty = self.builder.build_make(arr_ty.clone(), None, vec![])?;
                let slot = self
                    .builder
                    .build_slot(arr_ty, Some(&format!("$map_res_{}", span.start)))?;
                self.builder.build_store(slot, empty)?;
                Some(slot)
            }
            "filter" => {
                let arr_ty = TirType::Array(Box::new(elem_tir_ty.clone()));
                let empty = self.builder.build_make(arr_ty.clone(), None, vec![])?;
                let slot = self
                    .builder
                    .build_slot(arr_ty, Some(&format!("$filter_res_{}", span.start)))?;
                self.builder.build_store(slot, empty)?;
                Some(slot)
            }
            "find" => {
                let opt_ty = TirType::Option(Box::new(elem_tir_ty.clone()));
                let none =
                    self.builder
                        .build_make(opt_ty.clone(), Some("None".to_string()), vec![])?;
                let slot = self
                    .builder
                    .build_slot(opt_ty, Some(&format!("$find_res_{}", span.start)))?;
                self.builder.build_store(slot, none)?;
                Some(slot)
            }
            "any" => {
                let init = self.builder.build_const(TirConst::Bool(false))?;
                let slot = self
                    .builder
                    .build_slot(TirType::Bool, Some(&format!("$any_res_{}", span.start)))?;
                self.builder.build_store(slot, init)?;
                Some(slot)
            }
            "all" => {
                let init = self.builder.build_const(TirConst::Bool(true))?;
                let slot = self
                    .builder
                    .build_slot(TirType::Bool, Some(&format!("$all_res_{}", span.start)))?;
                self.builder.build_store(slot, init)?;
                Some(slot)
            }
            "for_each" => None,
            _ => unreachable!(),
        };

        let cond_block = self.builder.new_block();
        let body_block = self.builder.new_block();
        let exit_block = self.builder.new_block();
        self.builder.build_br(cond_block)?;

        self.builder.set_current_block(cond_block);
        let (data_val, idx_val) =
            self.build_collection_loop_cond(cursor, body_block, exit_block)?;

        self.builder.set_current_block(body_block);
        let item_val = self.builder.build_get_index(data_val, idx_val)?;
        let callback_val = self.builder.build_call(callback_id, vec![item_val])?;

        match method {
            "map" => {
                let slot = result_slot.unwrap();
                let cur = self.builder.build_load(slot)?;
                let next = self.builder.build_array_push(cur, callback_val)?;
                self.builder.build_store(slot, next)?;
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;
            }
            "filter" => {
                let push_block = self.builder.new_block();
                let skip_block = self.builder.new_block();
                let cont_block = self.builder.new_block();
                self.builder
                    .build_condbr(callback_val, push_block, skip_block)?;

                self.builder.set_current_block(push_block);
                let slot = result_slot.unwrap();
                let cur = self.builder.build_load(slot)?;
                let next = self.builder.build_array_push(cur, item_val)?;
                self.builder.build_store(slot, next)?;
                self.builder.build_br(cont_block)?;

                self.builder.set_current_block(skip_block);
                self.builder.build_br(cont_block)?;

                self.builder.set_current_block(cont_block);
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;
            }
            "find" => {
                let found_block = self.builder.new_block();
                let next_block = self.builder.new_block();
                self.builder
                    .build_condbr(callback_val, found_block, next_block)?;

                self.builder.set_current_block(found_block);
                let slot = result_slot.unwrap();
                let opt_ty = TirType::Option(Box::new(elem_tir_ty));
                let some =
                    self.builder
                        .build_make(opt_ty, Some("Some".to_string()), vec![item_val])?;
                self.builder.build_store(slot, some)?;
                self.builder.build_br(exit_block)?;

                self.builder.set_current_block(next_block);
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;
            }
            "any" => {
                let true_block = self.builder.new_block();
                let false_block = self.builder.new_block();
                self.builder
                    .build_condbr(callback_val, true_block, false_block)?;

                self.builder.set_current_block(true_block);
                let slot = result_slot.unwrap();
                let true_val = self.builder.build_const(TirConst::Bool(true))?;
                self.builder.build_store(slot, true_val)?;
                self.builder.build_br(exit_block)?;

                self.builder.set_current_block(false_block);
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;
            }
            "all" => {
                let true_block = self.builder.new_block();
                let false_block = self.builder.new_block();
                self.builder
                    .build_condbr(callback_val, true_block, false_block)?;

                self.builder.set_current_block(true_block);
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;

                self.builder.set_current_block(false_block);
                let slot = result_slot.unwrap();
                let false_val = self.builder.build_const(TirConst::Bool(false))?;
                self.builder.build_store(slot, false_val)?;
                self.builder.build_br(exit_block)?;
            }
            "for_each" => {
                self.build_collection_loop_continue(cursor, idx_val, cond_block)?;
            }
            _ => unreachable!(),
        }

        self.builder.set_current_block(exit_block);
        if let Some(slot) = result_slot {
            self.builder
                .build_load(slot)
                .map(Some)
                .map_err(TirLowerError::from)
        } else {
            self.builder
                .build_const(TirConst::Unit)
                .map(Some)
                .map_err(TirLowerError::from)
        }
    }

    // Constructors need the complete contextual type, including the unselected
    // Result payload. This is lowering of an already checked type, not inference.
    fn lower_expression_with_expected_type(
        &mut self,
        expr: &HirExpression,
        expected: &TirType,
    ) -> Result<TirValueId, TirLowerError> {
        if let HirExpression::Name(_, name) = expr {
            if name == "None" && matches!(expected, TirType::Option(_)) {
                return self
                    .builder
                    .build_make(expected.clone(), Some(name.clone()), vec![])
                    .map_err(Into::into);
            }
        }
        if let HirExpression::Call(call) = expr {
            if let HirExpression::Name(_, name) = &*call.callee {
                if matches!(name.as_str(), "Some" | "Ok" | "Err") {
                    let payload_type = match (name.as_str(), expected) {
                        ("Some", TirType::Option(inner)) => inner,
                        ("Ok", TirType::Result(ok, _)) => ok,
                        ("Err", TirType::Result(_, err)) => err,
                        _ => {
                            return Err(TirLowerError::UnsupportedExpr(
                                format!(
                                    "constructor {name} does not match expected type {expected:?}"
                                ),
                                call.span,
                            ))
                        }
                    };
                    if call.args.len() != 1 {
                        return Err(TirLowerError::UnsupportedExpr(
                            format!("wrong arity for {name}"),
                            call.span,
                        ));
                    }
                    let payload = match &call.args[0] {
                        HirCallArgument::Positional(expr) => expr,
                        HirCallArgument::Named(named) => &named.value,
                    };
                    let value = self.lower_expression_with_expected_type(payload, payload_type)?;
                    return self
                        .builder
                        .build_make(expected.clone(), Some(name.clone()), vec![value])
                        .map_err(Into::into);
                }
            }
        }
        self.lower_expression(expr)
    }

    /// Lowers `&&` and `||` without evaluating the RHS when the LHS decides
    /// the result. The temporary slot carries the selected Bool result across
    /// the merge block; no new instruction forms are introduced.
    fn lower_logical_binary(
        &mut self,
        left: TirValueId,
        right: &HirExpression,
        short_on_true: bool,
    ) -> Result<TirValueId, TirLowerError> {
        let slot = self.builder.build_slot(
            TirType::Bool,
            Some(if short_on_true { "$or_tmp" } else { "$and_tmp" }),
        )?;
        self.builder.build_store(slot, left)?;

        let rhs_block = self.builder.new_block();
        let short_block = self.builder.new_block();
        let end_block = self.builder.new_block();

        if short_on_true {
            self.builder.build_condbr(left, short_block, rhs_block)?;
        } else {
            self.builder.build_condbr(left, rhs_block, short_block)?;
        }

        self.builder.set_current_block(short_block);
        self.builder.build_br(end_block)?;

        self.builder.set_current_block(rhs_block);
        let right = self.lower_expression(right)?;
        self.builder.build_store(slot, right)?;
        self.builder.build_br(end_block)?;

        self.builder.set_current_block(end_block);
        self.builder.build_load(slot).map_err(Into::into)
    }

    /// Infer the *public* closure signature, excluding hidden captured slots.
    /// VM Parity 2B.1c: immutable ref capture lowering (TIR only).
    fn infer_closure_type(&self, closure: &HirClosure) -> Result<Type, TirLowerError> {
        for capture in &closure.captures {
            let HirCapture::Named(named) = capture else {
                return Err(TirLowerError::UnsupportedExpr(
                    "recursive self captures require a separate borrow/lifetime gate".into(),
                    closure.span,
                ));
            };
            let Some((_, _, is_mutable)) = self.locals.get(&named.name) else {
                return Err(TirLowerError::UnknownLocal(named.name.clone(), named.span));
            };
            match named.mode {
                HirCaptureMode::Ref if !*is_mutable => {}
                HirCaptureMode::Ref => {
                    return Err(TirLowerError::UnsupportedExpr(
                        format!(
                            "ref capture '{}' must originate from immutable let",
                            named.name
                        ),
                        named.span,
                    ));
                }
                HirCaptureMode::Inout if *is_mutable => {}
                HirCaptureMode::Inout => {
                    return Err(TirLowerError::UnsupportedExpr(
                        format!(
                            "inout capture '{}' must originate from mutable var",
                            named.name
                        ),
                        named.span,
                    ));
                }
                _ => {
                    return Err(TirLowerError::UnsupportedExpr(
                        "VM borrowed captures require ref of immutable or inout of mutable storage"
                            .into(),
                        named.span,
                    ));
                }
            }
        }
        let mut params = Vec::with_capacity(closure.parameters.len());
        for param in &closure.parameters {
            if param.kind != tempra_ast::ParameterKind::Runtime || param.is_inout {
                return Err(TirLowerError::UnsupportedExpr(
                    "non-runtime/inout closure parameters are not supported in VM Parity 2A".into(),
                    param.span,
                ));
            }
            params.push(resolve_hir_type(
                &param.ty,
                self.type_ctx,
                self.self_ty.as_ref(),
                &self.generic_subs,
            )?);
        }
        let ret = match &closure.return_type {
            Some(ret) => resolve_hir_type(
                ret,
                self.type_ctx,
                self.self_ty.as_ref(),
                &self.generic_subs,
            )?,
            None => Type::Unit,
        };
        Ok(Type::Function(params, Box::new(ret)))
    }

    /// Lift capture-free HIR closures into deterministic, module-local functions.
    /// Their body is isolated from the parent function's locals. The return
    /// expression is materialized explicitly, preserving Tempra expression blocks.
    fn lower_closure(&mut self, closure: &HirClosure) -> Result<TirValueId, TirLowerError> {
        let Type::Function(params, ret) = self.infer_closure_type(closure)? else {
            unreachable!("closure inference always returns a function type")
        };
        // Preserve source declaration order: hidden arguments and borrow slots
        // must use the same order. These are slot identities, never SSA copies.
        let mut ref_captures = Vec::with_capacity(closure.captures.len());
        let mut exclusive_capture = None;
        let mut seen = std::collections::HashSet::new();
        for capture in &closure.captures {
            let HirCapture::Named(named) = capture else {
                unreachable!("infer_closure_type rejected recursive capture")
            };
            let (slot, ty, is_mutable) = self
                .locals
                .get(&named.name)
                .ok_or_else(|| TirLowerError::UnknownLocal(named.name.clone(), named.span))?;
            match named.mode {
                HirCaptureMode::Ref if !*is_mutable => {}
                HirCaptureMode::Inout if *is_mutable => {}
                _ => {
                    return Err(TirLowerError::UnsupportedExpr(
                        "VM borrowed captures require ref of immutable or inout of mutable storage"
                            .into(),
                        named.span,
                    ));
                }
            }
            if let Some(previous) = exclusive_capture {
                if previous != (named.mode == HirCaptureMode::Inout) {
                    return Err(TirLowerError::UnsupportedExpr(
                        "mixed ref/inout captures are not supported by VM Parity 2B.5".into(),
                        named.span,
                    ));
                }
            } else {
                exclusive_capture = Some(named.mode == HirCaptureMode::Inout);
            }
            if !seen.insert(named.name.clone()) {
                return Err(TirLowerError::UnsupportedExpr(
                    format!("duplicate ref capture '{}'", named.name),
                    named.span,
                ));
            }
            let hir_ty = match self.local_hir_types.get(&named.name) {
                Some(ty) => ty.clone(),
                None => unmap_type(ty)?,
            };
            ref_captures.push((named.name.clone(), *slot, ty.clone(), hir_ty));
        }
        let synthetic_name = format!(
            "{}$closure${}${}",
            self.builder.func.name, closure.span.start, closure.span.end
        );
        let return_type = map_type(&ret)?;

        {
            let child_builder = self
                .module_builder
                .new_function(&synthetic_name, return_type.clone());
            let mut child = LowerContext::new(
                child_builder,
                self.type_ctx,
                self.module_builder,
                self.self_ty.clone(),
                self.generic_subs.clone(),
            );
            child.module_prefix = self.module_prefix.clone();
            let entry = child.builder.new_block();
            child.builder.set_current_block(entry);

            // Hidden capture parameters precede user-visible call arguments.
            for (name, _, tir_ty, hir_ty) in &ref_captures {
                let exclusive = exclusive_capture == Some(true);
                if exclusive
                    && (*tir_ty == TirType::Unit || !child.register_owned_nominal_layouts(tir_ty))
                {
                    return Err(TirLowerError::UnsupportedType(
                        "exclusive capture requires a certified owned type".into(),
                    ));
                }
                let value = if exclusive {
                    child.builder.add_inout_param(tir_ty.clone())
                } else {
                    child.builder.add_param(tir_ty.clone())
                };
                let slot = child.builder.build_slot(tir_ty.clone(), Some(name))?;
                if exclusive {
                    let parameter = child.builder.func.params.len() - 1;
                    child.builder.build_bind_inout(slot, parameter)?;
                } else {
                    child.builder.build_store(slot, value)?;
                }
                child.locals.insert(
                    name.clone(),
                    (slot, tir_ty.clone(), exclusive_capture == Some(true)),
                );
                child.local_hir_types.insert(name.clone(), hir_ty.clone());
            }

            for (parameter, parameter_type) in closure.parameters.iter().zip(params.iter()) {
                let tir_type = map_type(parameter_type)?;
                let parameter_id = child.builder.add_param(tir_type.clone());
                let slot = child
                    .builder
                    .build_slot(tir_type.clone(), Some(&parameter.name))?;
                child.builder.build_store(slot, parameter_id)?;
                child
                    .locals
                    .insert(parameter.name.clone(), (slot, tir_type, false));
                child
                    .local_hir_types
                    .insert(parameter.name.clone(), parameter_type.clone());
            }

            child.lower_body_with_implicit_return(&closure.body, &return_type)?;

            if !child.builder.is_terminated() {
                if return_type == TirType::Unit {
                    child.builder.build_ret(None)?;
                } else {
                    let current = child.builder.get_current_block().unwrap();
                    if child.builder.is_block_reachable_from_entry(current) {
                        return Err(TirLowerError::MissingReturn(closure.body.span));
                    }
                }
            }

            child.builder.prune_unreachable_blocks();
            let synthesized = child.builder.build();
            child.module_builder.add_function(synthesized);
        }

        let function_id = self.module_builder.declare_function(&synthetic_name);
        if ref_captures.is_empty() {
            self.builder
                .build_make_closure(function_id, vec![])
                .map_err(Into::into)
        } else {
            let borrowed_slots = ref_captures.iter().map(|(_, slot, _, _)| *slot).collect();
            if exclusive_capture == Some(true) {
                self.builder
                    .build_make_closure_inout(function_id, borrowed_slots)
                    .map_err(Into::into)
            } else {
                self.builder
                    .build_make_closure_ref(function_id, borrowed_slots)
                    .map_err(Into::into)
            }
        }
    }

    pub fn lower_expression(&mut self, expr: &HirExpression) -> Result<TirValueId, TirLowerError> {
        match expr {
            HirExpression::EnumConstructor(ctor) => {
                let ty = self.infer_enum_constructor_type(ctor)?;
                let tir_ty = map_type(&ty)?;
                self.require_owned_enum_layout(&tir_ty, ctor.span)?;
                let TirType::Enum(ref key) = tir_ty else {
                    return Err(TirLowerError::UnsupportedExpr(
                        "expected nominal enum".into(),
                        ctor.span,
                    ));
                };
                let payload_types = self
                    .module_builder
                    .module
                    .owned_enum_layouts
                    .get(key)
                    .and_then(|variants| variants.get(&ctor.variant_name))
                    .cloned()
                    .ok_or_else(|| {
                        TirLowerError::UnsupportedExpr(
                            "missing certified variant layout".into(),
                            ctor.span,
                        )
                    })?;
                if payload_types.len() != ctor.payloads.len() {
                    return Err(TirLowerError::UnsupportedExpr(
                        "enum constructor payload arity mismatch".into(),
                        ctor.span,
                    ));
                }
                let mut payloads = Vec::new();
                for (payload, expected) in ctor.payloads.iter().zip(&payload_types) {
                    payloads.push(self.lower_expression_with_expected_type(payload, expected)?);
                }
                self.builder
                    .build_make(tir_ty, Some(ctor.variant_name.clone()), payloads)
                    .map_err(Into::into)
            }
            HirExpression::Closure(closure) => self.lower_closure(closure),
            HirExpression::Integer(span, s) => {
                let val = s.parse::<i64>().map_err(|_| {
                    TirLowerError::UnsupportedExpr("Invalid Int64 literal".into(), *span)
                })?;
                self.builder
                    .build_const(TirConst::Int64(val))
                    .map_err(|e| e.into())
            }
            HirExpression::Float(span, s) => {
                let val = s.parse::<f64>().map_err(|_| {
                    TirLowerError::UnsupportedExpr("Invalid Float64 literal".into(), *span)
                })?;
                self.builder
                    .build_const(TirConst::Float64(val))
                    .map_err(|e| e.into())
            }
            HirExpression::Bool(_, b) => self
                .builder
                .build_const(TirConst::Bool(*b))
                .map_err(|e| e.into()),
            HirExpression::String(_, s) => {
                let unquoted = if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
                    &s[1..s.len() - 1]
                } else {
                    s.as_str()
                };
                self.builder
                    .build_const(TirConst::String(unquoted.to_string()))
                    .map_err(|e| e.into())
            }
            HirExpression::Name(span, name) => {
                if name == "None" {
                    let ty = self.infer_expr_type(expr)?;
                    let tir_ty = map_type(&ty)?;
                    return self
                        .builder
                        .build_make(tir_ty, Some("None".to_string()), vec![])
                        .map_err(|e| e.into());
                }
                if let Some((slot, _ty, _)) = self.locals.get(name) {
                    if self.slice_iterator_cursors.contains_key(slot) {
                        return Err(TirLowerError::UnsupportedExpr(
                            "borrowed slice iterator cannot be materialized as an ordinary value"
                                .into(),
                            *span,
                        ));
                    }
                    if self.exclusive_slice_slots.contains_key(slot) {
                        return Err(TirLowerError::UnsupportedExpr(
                            "exclusive slice descriptor cannot be materialized as a value".into(),
                            *span,
                        ));
                    }
                    self.builder.build_load(*slot).map_err(|e| e.into())
                } else {
                    let keys: Vec<_> = self.locals.keys().cloned().collect();
                    Err(TirLowerError::UnsupportedExpr(
                        format!("Unknown local: {}. Available: {:?}", name, keys),
                        *span,
                    ))
                }
            }
            HirExpression::Binary(b) => {
                if b.op == HirBinaryOp::Assign {
                    if let HirExpression::Index(index) = &*b.left {
                        if let Some(parameter) = self.exclusive_slice_parameter(&index.object) {
                            let value = self.lower_expression(&b.right)?;
                            let index = self.lower_expression(&index.index)?;
                            self.builder
                                .build_inout_slice_set(parameter, index, value)?;
                            return Ok(self.builder.build_const(TirConst::Unit)?);
                        }
                    }
                    if let HirExpression::Name(span, name) = &*b.left {
                        let (slot, _ty, mutable) = if let Some(info) = self.locals.get(name) {
                            info.clone()
                        } else {
                            return Err(TirLowerError::UnknownLocal(name.clone(), *span));
                        };

                        if self.exclusive_slice_slots.contains_key(&slot) {
                            return Err(TirLowerError::UnsupportedStmt(
                                "cannot rebind an exclusive slice parameter".into(),
                                *span,
                            ));
                        }
                        if !mutable {
                            return Err(TirLowerError::UnsupportedStmt(
                                "cannot assign to let binding".into(),
                                *span,
                            ));
                        }

                        if let Some(cursor_slot) = self.slice_iterator_cursors.get(&slot).copied() {
                            // Read both RHS components before overwriting either
                            // destination slot (including self-assignment).
                            let (data, cursor) = self.lower_slice_iterator_value(&b.right)?;
                            self.builder.build_store(slot, data)?;
                            self.builder.build_store(cursor_slot, cursor)?;
                            return Ok(self.builder.build_const(TirConst::Unit)?);
                        }
                        let val = self.lower_expression(&b.right)?;
                        self.builder.build_store(slot, val)?;
                        return self
                            .builder
                            .build_const(TirConst::Unit)
                            .map_err(|e| e.into());
                    } else if let HirExpression::Member(m) = &*b.left {
                        if let HirExpression::Name(span, name) = &*m.object {
                            let (slot, _ty, mutable) = if let Some(info) = self.locals.get(name) {
                                info.clone()
                            } else {
                                return Err(TirLowerError::UnknownLocal(name.clone(), *span));
                            };
                            if !mutable {
                                return Err(TirLowerError::UnsupportedStmt(
                                    "cannot assign to let binding".into(),
                                    *span,
                                ));
                            }
                            let val = self.lower_expression(&b.right)?;
                            let obj = self.lower_expression(&m.object)?;
                            let new_obj = self.builder.build_set(
                                obj,
                                tempra_tir::ir::TirKey::Field(m.field.clone()),
                                val,
                            )?;
                            self.builder.build_store(slot, new_obj)?;
                            return self
                                .builder
                                .build_const(TirConst::Unit)
                                .map_err(|e| e.into());
                        } else {
                            return Err(TirLowerError::UnsupportedStmt(
                                "nested struct assignment not supported in v0".into(),
                                b.span,
                            ));
                        }
                    } else {
                        return Err(TirLowerError::UnsupportedStmt(
                            "non-local/non-member assignment not supported".into(),
                            b.span,
                        ));
                    }
                }

                let left = self.lower_expression(&b.left)?;

                match b.op {
                    HirBinaryOp::And => self.lower_logical_binary(left, &b.right, false),
                    HirBinaryOp::Or => self.lower_logical_binary(left, &b.right, true),
                    _ => {
                        let right = self.lower_expression(&b.right)?;
                        match b.op {
                            HirBinaryOp::Add => {
                                self.builder.build_add(left, right).map_err(|e| e.into())
                            }
                            HirBinaryOp::Sub => {
                                self.builder.build_sub(left, right).map_err(|e| e.into())
                            }
                            HirBinaryOp::Mul => {
                                self.builder.build_mul(left, right).map_err(|e| e.into())
                            }
                            HirBinaryOp::Div => {
                                self.builder.build_div(left, right).map_err(|e| e.into())
                            }
                            HirBinaryOp::Eq => {
                                self.builder.build_eq(left, right).map_err(|e| e.into())
                            }
                            HirBinaryOp::NotEq => {
                                let eq = self.builder.build_eq(left, right)?;
                                self.builder.build_not(eq).map_err(|e| e.into())
                            }
                            HirBinaryOp::Less => {
                                self.builder.build_lt(left, right).map_err(|e| e.into())
                            }
                            HirBinaryOp::Greater => {
                                self.builder.build_gt(left, right).map_err(|e| e.into())
                            }
                            HirBinaryOp::LessEq => {
                                // `!(a > b)` is wrong for IEEE-754 NaN. Use
                                // `a < b || a == b`, which is false when either
                                // operand is NaN and true for signed-zero pairs.
                                let lt = self.builder.build_lt(left, right)?;
                                let eq = self.builder.build_eq(left, right)?;
                                self.builder.build_or(lt, eq).map_err(|e| e.into())
                            }
                            HirBinaryOp::GreaterEq => {
                                let gt = self.builder.build_gt(left, right)?;
                                let eq = self.builder.build_eq(left, right)?;
                                self.builder.build_or(gt, eq).map_err(|e| e.into())
                            }
                            _ => Err(TirLowerError::UnsupportedExpr(
                                format!("Binary {:?}", b.op),
                                b.span,
                            )),
                        }
                    }
                }
            }
            HirExpression::Unary(u) => {
                match u.op {
                    HirUnaryOp::Not => {
                        let inner = self.lower_expression(&u.expr)?;
                        self.builder.build_not(inner).map_err(|e| e.into())
                    }
                    HirUnaryOp::Negate => {
                        let operand_ty = self.infer_expr_type(&u.expr)?;
                        let inner = self.lower_expression(&u.expr)?;
                        match map_type(&operand_ty)? {
                            TirType::Int64 => {
                                let zero = self.builder.build_const(TirConst::Int64(0))?;
                                self.builder.build_sub(zero, inner).map_err(|e| e.into())
                            }
                            TirType::Float64 => {
                                // Multiplying by -1.0 preserves IEEE-754 signed
                                // zero and infinity. Subtracting from 0.0 would
                                // not preserve the sign of +0.0.
                                let minus_one =
                                    self.builder.build_const(TirConst::Float64(-1.0))?;
                                self.builder
                                    .build_mul(minus_one, inner)
                                    .map_err(|e| e.into())
                            }
                            TirType::UInt64 => Err(TirLowerError::UnsupportedExpr(
                                "unary '-' is not supported for UInt64".into(),
                                u.span,
                            )),
                            other => Err(TirLowerError::UnsupportedExpr(
                                format!("unary '-' does not support {:?}", other),
                                u.span,
                            )),
                        }
                    }
                }
            }
            HirExpression::If(i) => self.lower_if_expression(i, None),
            HirExpression::Call(c) => {
                if let Some(contract) = &c.borrowed_iterator {
                    return self.lower_borrowed_iterator_call(c, contract);
                }
                if c.inout_arguments.iter().any(|value| *value)
                    && !matches!(c.callee.as_ref(), HirExpression::Name(_, _))
                {
                    return Err(TirLowerError::UnsupportedExpr(
                        "inout VM calls require a direct named function".into(),
                        c.span,
                    ));
                }
                // Scalar inout arguments are lowered below, at the direct-call site.
                // Slice views remain unsupported until buffer-level borrow execution exists.
                // Handle .len() method call
                if let HirExpression::Member(m) = &*c.callee {
                    let obj_ty = self.infer_expr_type(&m.object)?;
                    if c.args.is_empty() {
                        if m.field == "len" {
                            if let Some(parameter) = self.exclusive_slice_parameter(&m.object) {
                                return Ok(self.builder.build_inout_slice_len(parameter)?);
                            }
                            if matches!(obj_ty, Type::Array(_) | Type::Slice(_) | Type::String) {
                                let obj = self.lower_expression(&m.object)?;
                                return self.builder.build_len(obj).map_err(|e| e.into());
                            }
                        } else if m.field == "size" {
                            if matches!(obj_ty, Type::String) {
                                let obj = self.lower_expression(&m.object)?;
                                return self.builder.build_size(obj).map_err(|e| e.into());
                            }
                        } else if m.field == "bytes" {
                            if matches!(obj_ty, Type::String) {
                                return self.lower_string_byte_view(&m.object);
                            }
                        } else if m.field == "is_empty" {
                            if matches!(obj_ty, Type::Array(_) | Type::Slice(_) | Type::String) {
                                let obj = self.lower_expression(&m.object)?;
                                let len_val = self.builder.build_len(obj)?;
                                let zero_val = self.builder.build_const(TirConst::Int64(0))?;
                                return self
                                    .builder
                                    .build_eq(len_val, zero_val)
                                    .map_err(|e| e.into());
                            }
                        } else if m.field == "first" {
                            if matches!(obj_ty, Type::Array(_) | Type::Slice(_)) {
                                let inner_ty = match &obj_ty {
                                    Type::Array(t) | Type::Slice(t) => map_type(t.as_ref())?,
                                    _ => unreachable!(),
                                };
                                let opt_ty = TirType::Option(Box::new(inner_ty));

                                let obj = self.lower_expression(&m.object)?;
                                let len_val = self.builder.build_len(obj)?;
                                let zero_val = self.builder.build_const(TirConst::Int64(0))?;
                                let is_empty = self.builder.build_eq(len_val, zero_val)?;

                                let tmp_slot = self
                                    .builder
                                    .build_slot(opt_ty.clone(), Some("$first_tmp"))?;
                                let init_none = self.builder.build_make(
                                    opt_ty.clone(),
                                    Some("None".to_string()),
                                    vec![],
                                )?;
                                self.builder.build_store(tmp_slot, init_none)?;

                                let empty_block = self.builder.new_block();
                                let non_empty_block = self.builder.new_block();
                                let end_block = self.builder.new_block();

                                self.builder.build_condbr(
                                    is_empty,
                                    empty_block,
                                    non_empty_block,
                                )?;

                                // empty_block
                                self.builder.set_current_block(empty_block);
                                let none_val = self.builder.build_make(
                                    opt_ty.clone(),
                                    Some("None".to_string()),
                                    vec![],
                                )?;
                                self.builder.build_store(tmp_slot, none_val)?;
                                self.builder.build_br(end_block)?;

                                // non_empty_block
                                self.builder.set_current_block(non_empty_block);
                                let first_val = self.builder.build_get_index(obj, zero_val)?;
                                let some_val = self.builder.build_make(
                                    opt_ty,
                                    Some("Some".to_string()),
                                    vec![first_val],
                                )?;
                                self.builder.build_store(tmp_slot, some_val)?;
                                self.builder.build_br(end_block)?;

                                // end_block
                                self.builder.set_current_block(end_block);
                                return self.builder.build_load(tmp_slot).map_err(|e| e.into());
                            }
                        } else if m.field == "last" {
                            if matches!(obj_ty, Type::Array(_) | Type::Slice(_)) {
                                let inner_ty = match &obj_ty {
                                    Type::Array(t) | Type::Slice(t) => map_type(t.as_ref())?,
                                    _ => unreachable!(),
                                };
                                let opt_ty = TirType::Option(Box::new(inner_ty));

                                let obj = self.lower_expression(&m.object)?;
                                let len_val = self.builder.build_len(obj)?;
                                let zero_val = self.builder.build_const(TirConst::Int64(0))?;
                                let is_empty = self.builder.build_eq(len_val, zero_val)?;

                                let tmp_slot =
                                    self.builder.build_slot(opt_ty.clone(), Some("$last_tmp"))?;
                                let init_none = self.builder.build_make(
                                    opt_ty.clone(),
                                    Some("None".to_string()),
                                    vec![],
                                )?;
                                self.builder.build_store(tmp_slot, init_none)?;

                                let empty_block = self.builder.new_block();
                                let non_empty_block = self.builder.new_block();
                                let end_block = self.builder.new_block();

                                self.builder.build_condbr(
                                    is_empty,
                                    empty_block,
                                    non_empty_block,
                                )?;

                                // empty_block
                                self.builder.set_current_block(empty_block);
                                let none_val = self.builder.build_make(
                                    opt_ty.clone(),
                                    Some("None".to_string()),
                                    vec![],
                                )?;
                                self.builder.build_store(tmp_slot, none_val)?;
                                self.builder.build_br(end_block)?;

                                // non_empty_block
                                self.builder.set_current_block(non_empty_block);
                                let one_val = self.builder.build_const(TirConst::Int64(1))?;
                                let last_idx = self.builder.build_sub(len_val, one_val)?;
                                let last_val = self.builder.build_get_index(obj, last_idx)?;
                                let some_val = self.builder.build_make(
                                    opt_ty,
                                    Some("Some".to_string()),
                                    vec![last_val],
                                )?;
                                self.builder.build_store(tmp_slot, some_val)?;
                                self.builder.build_br(end_block)?;

                                // end_block
                                self.builder.set_current_block(end_block);
                                return self.builder.build_load(tmp_slot).map_err(|e| e.into());
                            }
                        } else if m.field == "iter" {
                            if matches!(obj_ty, Type::Slice(_)) {
                                return Err(TirLowerError::UnsupportedExpr(
                                    "borrowed slice iterator requires a local binding".into(),
                                    c.span,
                                ));
                            }
                            if matches!(obj_ty, Type::Array(_)) {
                                let obj = self.lower_expression(&m.object)?;
                                let zero_val = self.builder.build_const(TirConst::Int64(0))?;
                                let struct_name = "$ArrayIter";
                                return self
                                    .builder
                                    .build_make_struct(
                                        struct_name.to_string(),
                                        vec![
                                            ("data".to_string(), obj),
                                            ("idx".to_string(), zero_val),
                                        ],
                                    )
                                    .map_err(|e| e.into());
                            } else if matches!(obj_ty, Type::String) {
                                // The iterator owns a String value, not a byte slice.
                                let obj = self.lower_expression(&m.object)?;
                                let zero_val = self.builder.build_const(TirConst::Int64(0))?;
                                return self
                                    .builder
                                    .build_make_struct(
                                        "$StringIter".to_string(),
                                        vec![
                                            ("data".to_string(), obj),
                                            ("idx".to_string(), zero_val),
                                        ],
                                    )
                                    .map_err(|e| e.into());
                            }
                        } else if m.field == "next" {
                            let string_iteration = obj_ty == Type::StringIter;
                            let slice_iteration = matches!(obj_ty, Type::SliceIter(_));
                            let local_slice_cursor = if slice_iteration {
                                let HirExpression::Name(_, name) = m.object.as_ref() else {
                                    return Err(TirLowerError::UnsupportedExpr(
                                        "slice iterator next() requires a local receiver".into(),
                                        c.span,
                                    ));
                                };
                                let Some((data, _, true)) = self.locals.get(name).cloned() else {
                                    return Err(TirLowerError::UnsupportedExpr(
                                        "slice iterator next() requires a mutable local receiver"
                                            .into(),
                                        c.span,
                                    ));
                                };
                                let Some(cursor) = self.slice_iterator_cursors.get(&data).copied()
                                else {
                                    return Err(TirLowerError::UnsupportedExpr(
                                        "slice iterator requires a certified local cursor".into(),
                                        c.span,
                                    ));
                                };
                                Some((data, cursor))
                            } else {
                                None
                            };
                            if string_iteration
                                && !matches!(m.object.as_ref(), HirExpression::Name(_, _))
                            {
                                return Err(TirLowerError::UnsupportedExpr(
                                    "String iterator next() requires a local receiver".into(),
                                    c.span,
                                ));
                            }
                            let item_ty = match &obj_ty {
                                Type::ArrayIter(inner) | Type::SliceIter(inner) => {
                                    Some(inner.as_ref().clone())
                                }
                                Type::StringIter => Some(Type::String),
                                _ => None,
                            };
                            if let Some(item_ty) = item_ty {
                                let opt_ty = TirType::Option(Box::new(map_type(&item_ty)?));

                                // Borrowed iterators never become an opaque aggregate.
                                let (obj, data_val, idx_val) =
                                    if let Some((data, cursor)) = local_slice_cursor {
                                        (
                                            None,
                                            self.builder.build_load(data)?,
                                            self.builder.build_load(cursor)?,
                                        )
                                    } else {
                                        let obj = self.lower_expression(&m.object)?;
                                        let data = self.builder.build_get(
                                            obj,
                                            tempra_tir::ir::TirKey::Field("data".to_string()),
                                        )?;
                                        let cursor = self.builder.build_get(
                                            obj,
                                            tempra_tir::ir::TirKey::Field("idx".to_string()),
                                        )?;
                                        (Some(obj), data, cursor)
                                    };
                                let len_val = if string_iteration {
                                    self.builder.build_size(data_val)?
                                } else {
                                    self.builder.build_len(data_val)?
                                };

                                let is_less = self.builder.build_lt(idx_val, len_val)?;

                                let tmp_slot =
                                    self.builder.build_slot(opt_ty.clone(), Some("$next_tmp"))?;

                                let empty_block = self.builder.new_block();
                                let non_empty_block = self.builder.new_block();
                                let end_block = self.builder.new_block();

                                self.builder
                                    .build_condbr(is_less, non_empty_block, empty_block)?;

                                // empty_block
                                self.builder.set_current_block(empty_block);
                                let none_val = self.builder.build_make(
                                    opt_ty.clone(),
                                    Some("None".to_string()),
                                    vec![],
                                )?;
                                self.builder.build_store(tmp_slot, none_val)?;
                                self.builder.build_br(end_block)?;

                                // non_empty_block
                                self.builder.set_current_block(non_empty_block);
                                let item_val = if string_iteration {
                                    self.builder.build_string_scalar_at(data_val, idx_val)?
                                } else {
                                    self.builder.build_get_index(data_val, idx_val)?
                                };
                                let some_val = self.builder.build_make(
                                    opt_ty.clone(),
                                    Some("Some".to_string()),
                                    vec![item_val],
                                )?;
                                self.builder.build_store(tmp_slot, some_val)?;

                                // Increment and update
                                let width = if string_iteration {
                                    self.builder.build_size(item_val)?
                                } else {
                                    self.builder.build_const(TirConst::Int64(1))?
                                };
                                let next_idx = self.builder.build_add(idx_val, width)?;
                                if let Some((_, cursor)) = local_slice_cursor {
                                    self.builder.build_store(cursor, next_idx)?;
                                } else if let Some(obj) = obj {
                                    let new_obj = self.builder.build_set(
                                        obj,
                                        tempra_tir::ir::TirKey::Field("idx".to_string()),
                                        next_idx,
                                    )?;
                                    if let HirExpression::Name(_, ref name) = *m.object {
                                        if let Some((slot, _, _)) = self.locals.get(name) {
                                            self.builder.build_store(*slot, new_obj)?;
                                        }
                                    }
                                }

                                self.builder.build_br(end_block)?;

                                // end_block
                                self.builder.set_current_block(end_block);
                                return self.builder.build_load(tmp_slot).map_err(|e| e.into());
                            }
                        }
                    }

                    if let Some(value) = self.lower_collection_helper_call(
                        &m.field, &m.object, &c.args, c.span, &obj_ty,
                    )? {
                        return Ok(value);
                    }

                    if let Type::Namespace(ns) = &obj_ty {
                        let full_name = format!("{}.{}", ns, m.field);
                        if let Some(sig) = self.type_ctx.functions.get(&full_name) {
                            if sig.params.len() != c.args.len() {
                                return Err(TirLowerError::UnsupportedExpr(
                                    format!(
                                        "wrong arity for call to {}: expected {}, found {}",
                                        full_name,
                                        sig.params.len(),
                                        c.args.len()
                                    ),
                                    c.span,
                                ));
                            }

                            let mut arg_values = Vec::new();
                            for arg in &c.args {
                                let arg_expr = match arg {
                                    HirCallArgument::Positional(e) => e,
                                    HirCallArgument::Named(n) => &n.value,
                                };
                                arg_values.push(self.lower_expression(arg_expr)?);
                            }

                            let func_id = self.module_builder.declare_function(&full_name);
                            return self
                                .builder
                                .build_call(func_id, arg_values)
                                .map_err(|e| e.into());
                        }
                    }

                    // Static method call resolution
                    if let Some(sig) = self
                        .type_ctx
                        .lookup_direct_method_signature(&obj_ty, &m.field)
                    {
                        let full_name = format!("{}.{}", obj_ty.get_name(), m.field);
                        let mut arg_values = Vec::new();

                        // 1. First argument is the receiver
                        arg_values.push(self.lower_expression(&m.object)?);

                        // 2. Following arguments
                        for arg in &c.args {
                            let arg_expr = match arg {
                                HirCallArgument::Positional(e) => e,
                                HirCallArgument::Named(n) => &n.value,
                            };
                            arg_values.push(self.lower_expression(arg_expr)?);
                        }

                        if sig.params.len() != arg_values.len() {
                            return Err(TirLowerError::UnsupportedExpr(
                                format!(
                                    "wrong arity for method {}: expected {}, found {}",
                                    full_name,
                                    sig.params.len(),
                                    arg_values.len()
                                ),
                                c.span,
                            ));
                        }

                        let func_id = self.module_builder.declare_function(&full_name);
                        return self
                            .builder
                            .build_call(func_id, arg_values)
                            .map_err(|e| e.into());
                    }
                }

                if let HirExpression::Name(span, name) = &*c.callee {
                    if matches!(name.as_str(), "Ok" | "Err") {
                        return Err(TirLowerError::UnsupportedExpr(
                            format!("constructor {name} requires a complete expected Result type"),
                            c.span,
                        ));
                    }
                    if name == "Some" {
                        if c.args.len() != 1 {
                            return Err(TirLowerError::UnsupportedExpr(
                                format!("wrong arity for {}", name),
                                *span,
                            ));
                        }
                        let arg_expr = match &c.args[0] {
                            HirCallArgument::Positional(e) => e,
                            HirCallArgument::Named(n) => &n.value,
                        };
                        let arg_val = self.lower_expression(arg_expr)?;
                        let arg_hir_ty = self.infer_expr_type(arg_expr)?;
                        let arg_tir_ty = map_type(&arg_hir_ty)?;
                        let ty = TirType::Option(Box::new(arg_tir_ty));
                        return self
                            .builder
                            .build_make(ty, Some(name.clone()), vec![arg_val])
                            .map_err(|e| e.into());
                    }

                    if let Some((slot, TirType::Function(params, _), _)) = self.locals.get(name) {
                        let slot = *slot;
                        let params = params.clone();
                        if params.len() != c.args.len() {
                            return Err(TirLowerError::UnsupportedExpr(
                                format!(
                                    "closure call arity mismatch: expected {}, found {}",
                                    params.len(),
                                    c.args.len()
                                ),
                                c.span,
                            ));
                        }
                        if c.inout_arguments.iter().any(|value| *value) {
                            return Err(TirLowerError::UnsupportedExpr(
                                "exclusive indirect callback call requires a verified contract"
                                    .into(),
                                c.span,
                            ));
                        }
                        let callee = self.builder.build_load(slot)?;
                        let mut args = Vec::with_capacity(c.args.len());
                        for (argument, expected_type) in c.args.iter().zip(params.iter()) {
                            let expr = match argument {
                                HirCallArgument::Positional(expr) => expr,
                                HirCallArgument::Named(named) => &named.value,
                            };
                            args.push(
                                self.lower_expression_with_expected_type(expr, expected_type)?,
                            );
                        }
                        return self
                            .builder
                            .build_call_closure(callee, args)
                            .map_err(Into::into);
                    }

                    if let Some((resolved_name, sig)) = self.lookup_function(name) {
                        if sig.params.len() != c.args.len() {
                            return Err(TirLowerError::UnsupportedExpr(
                                format!(
                                    "wrong arity for call to {}: expected {}, found {}",
                                    name,
                                    sig.params.len(),
                                    c.args.len()
                                ),
                                c.span,
                            ));
                        }

                        // Evaluate arguments in *source* order, then arrange SSA
                        // values by parameter position for the direct call.
                        // Reordering evaluation of named arguments would change
                        // observable effects and is not allowed.
                        let mut ordered: Vec<Option<TirValueId>> = vec![None; sig.params.len()];
                        let mut next_pos = 0usize;
                        for (source_index, argument) in c.args.iter().enumerate() {
                            let (parameter_index, expr) = match argument {
                                HirCallArgument::Positional(expr) => {
                                    let index = next_pos;
                                    next_pos += 1;
                                    (index, expr)
                                }
                                HirCallArgument::Named(named) => {
                                    let Some(index) =
                                        sig.params.iter().position(|p| p.name == named.name)
                                    else {
                                        return Err(TirLowerError::UnsupportedExpr(
                                            "unknown named inout call parameter".into(),
                                            c.span,
                                        ));
                                    };
                                    (index, &named.value)
                                }
                            };
                            if parameter_index >= ordered.len()
                                || ordered[parameter_index].is_some()
                            {
                                return Err(TirLowerError::UnsupportedExpr(
                                    "duplicate or invalid direct-call argument".into(),
                                    c.span,
                                ));
                            }
                            let required_inout = sig.params[parameter_index].is_inout;
                            let explicit_inout = c
                                .inout_arguments
                                .get(source_index)
                                .copied()
                                .unwrap_or(false);
                            if required_inout != explicit_inout {
                                return Err(TirLowerError::UnsupportedExpr(
                                    "inout call marker does not match the parameter contract"
                                        .into(),
                                    c.span,
                                ));
                            }
                            let value = if required_inout
                                && matches!(&sig.params[parameter_index].ty, Type::Slice(_))
                            {
                                self.lower_exclusive_slice_argument(expr)?
                            } else if required_inout {
                                let HirExpression::Name(_, owner) = expr else {
                                    return Err(TirLowerError::UnsupportedExpr(
                                        "VM inout Slice views require exclusive buffer lowering"
                                            .into(),
                                        c.span,
                                    ));
                                };
                                let (slot, slot_type, mutable) =
                                    self.locals.get(owner).cloned().ok_or_else(|| {
                                        TirLowerError::UnknownLocal(owner.clone(), c.span)
                                    })?;
                                let supported = slot_type != TirType::Unit
                                    && self.register_owned_nominal_layouts(&slot_type);
                                if !mutable || !supported {
                                    return Err(TirLowerError::UnsupportedExpr(
                                        "VM inout calls require a mutable certified owned place"
                                            .into(),
                                        c.span,
                                    ));
                                }
                                self.builder.build_borrow_inout(slot)?
                            } else {
                                self.lower_expression(expr)?
                            };
                            ordered[parameter_index] = Some(value);
                        }
                        let arg_values = ordered
                            .into_iter()
                            .map(|item| {
                                item.ok_or_else(|| {
                                    TirLowerError::UnsupportedExpr(
                                        "missing direct-call argument".into(),
                                        c.span,
                                    )
                                })
                            })
                            .collect::<Result<Vec<_>, _>>()?;

                        let func_id = self.module_builder.declare_function(&resolved_name);
                        return self
                            .builder
                            .build_call(func_id, arg_values)
                            .map_err(|e| e.into());
                    } else {
                        return Err(TirLowerError::UnknownFunction(name.clone(), *span));
                    }
                }
                Err(TirLowerError::UnsupportedExpr(
                    "Complex call resolution not supported in Phase 12.2".into(),
                    c.span,
                ))
            }
            HirExpression::Try(e) => {
                // Desugar expr? into: tag/eq/condbr/unwrap/make/ret
                // Step 1: Lower the inner expression
                let operand_type = self.infer_expr_type(&e.expr)?;
                if !matches!(operand_type, Type::Result(_, _)) {
                    return Err(TirLowerError::UnsupportedExpr(
                        "'?' operator expects a Result type".into(),
                        e.span,
                    ));
                }
                let result_type = map_type(&operand_type)?;
                let r_val = self.lower_expression_with_expected_type(&e.expr, &result_type)?;

                // Step 2: Store in a slot so both branches can access it
                let tmp_slot = self.builder.build_slot(result_type, Some("__try_tmp"))?;
                self.builder.build_store(tmp_slot, r_val)?;

                // Step 3: Tag the result and compare to "Err"
                let r_for_tag = self.builder.build_load(tmp_slot)?;
                let tag_val = self.builder.build_tag(r_for_tag)?;
                let err_str = self
                    .builder
                    .build_const(TirConst::String("Err".to_string()))?;
                let is_err = self.builder.build_eq(tag_val, err_str)?;

                // Step 4: Create err_block and ok_block
                let err_block = self.builder.new_block();
                let ok_block = self.builder.new_block();
                self.builder.build_condbr(is_err, err_block, ok_block)?;

                // Step 5: err_block — unwrap Err payload, wrap in Result::Err, return early
                self.builder.set_current_block(err_block);
                let r_err = self.builder.build_load(tmp_slot)?;
                let err_payload = self.builder.build_unwrap(r_err, "Err".to_string(), 0)?;
                // Use the enclosing function's return type for the Make
                let fn_ret_ty = self.builder.func.return_type.clone();
                let err_out = self.builder.build_make(
                    fn_ret_ty,
                    Some("Err".to_string()),
                    vec![err_payload],
                )?;
                self.builder.build_ret(Some(err_out))?;

                // Step 6: ok_block — unwrap Ok payload, continue
                self.builder.set_current_block(ok_block);
                let r_ok = self.builder.build_load(tmp_slot)?;
                let ok_val = self.builder.build_unwrap(r_ok, "Ok".to_string(), 0)?;

                // ok_val is the result of the ? expression; ok_block is now current
                Ok(ok_val)
            }
            HirExpression::StructLiteral(s) => {
                let semantic_ty = self.infer_expr_type(expr)?;
                let TirType::Struct(struct_name) = map_type(&semantic_ty)? else {
                    return Err(TirLowerError::UnsupportedExpr(
                        "StructLiteral with non-struct type".into(),
                        s.span,
                    ));
                };
                let concrete_fields = match &semantic_ty {
                    Type::Struct(name, args) if !args.is_empty() => {
                        self.type_ctx.concrete_struct_fields(name, args)
                    }
                    _ => None,
                };
                let mut field_vals = Vec::new();
                for (name, expr) in &s.fields {
                    let val = if let Some(ty) =
                        concrete_fields.as_ref().and_then(|fields| fields.get(name))
                    {
                        let expected = map_type(ty)?;
                        self.lower_expression_with_expected_type(expr, &expected)?
                    } else {
                        self.lower_expression(expr)?
                    };
                    field_vals.push((name.clone(), val));
                }
                self.builder
                    .build_make_struct(struct_name, field_vals)
                    .map_err(Into::into)
            }
            HirExpression::IsPattern(i) => self.lower_is_pattern(i),
            HirExpression::Array(_, elements) => {
                let mut vals = Vec::new();
                for e in elements {
                    vals.push(self.lower_expression(e)?);
                }
                let hir_ty = self.infer_expr_type(expr)?;
                let tir_ty = map_type(&hir_ty)?;
                self.builder
                    .build_make(tir_ty, None, vals)
                    .map_err(|e| e.into())
            }
            HirExpression::Tuple(_, elements) => {
                let mut vals = Vec::new();
                for e in elements {
                    vals.push(self.lower_expression(e)?);
                }
                let hir_ty = self.infer_expr_type(expr)?;
                let tir_ty = map_type(&hir_ty)?;
                self.builder
                    .build_make(tir_ty, None, vals)
                    .map_err(|e| e.into())
            }
            HirExpression::Index(i) => {
                if let Some(parameter) = self.exclusive_slice_parameter(&i.object) {
                    let index = self.lower_expression(&i.index)?;
                    return Ok(self.builder.build_inout_slice_get(parameter, index)?);
                }
                let obj_ty = self.infer_expr_type(&i.object)?;
                if matches!(obj_ty, Type::String) {
                    return Err(TirLowerError::UnsupportedExpr(
                        "String indexing is not supported in the experimental VM".into(),
                        i.span,
                    ));
                }
                let obj = self.lower_expression(&i.object)?;
                let idx = self.lower_expression(&i.index)?;
                self.builder.build_get_index(obj, idx).map_err(|e| e.into())
            }
            HirExpression::Slice(s) => {
                if let Some(parameter) = self.exclusive_slice_parameter(&s.object) {
                    let start = self.lower_expression(&s.start)?;
                    let end = self.lower_expression(&s.end)?;
                    return Ok(self.builder.build_read_inout_slice(parameter, start, end)?);
                }
                let obj_ty = self.infer_expr_type(&s.object)?;
                if matches!(obj_ty, Type::String) {
                    return Err(TirLowerError::UnsupportedExpr(
                        "String slicing is not supported in the experimental VM".into(),
                        s.span,
                    ));
                }
                // The full read loan is acquired before evaluating the bounds.
                // A temporary SSA copy of the array is not the borrowed owner.
                let direct_owner = match s.object.as_ref() {
                    HirExpression::Name(_, name) => {
                        let candidate = self.locals.get(name).and_then(|(slot, ty, _)| match ty {
                            TirType::Array(inner) => Some((*slot, inner.clone())),
                            _ => None,
                        });
                        candidate.and_then(|(slot, inner)| {
                            if inner.is_owned_read_element() {
                                return Some(slot);
                            }
                            if !self.register_owned_nominal_layouts(&inner) {
                                return None;
                            }
                            Some(slot)
                        })
                    }
                    _ => None,
                };
                let obj = if let Some(slot) = direct_owner {
                    self.builder.build_borrow_read_array(slot)?
                } else if let Type::Array(element) = &obj_ty {
                    if let Some((projected, _)) =
                        self.lower_owned_array_projection(&s.object, element, false)?
                    {
                        projected
                    } else {
                        self.lower_expression(&s.object)?
                    }
                } else {
                    self.lower_expression(&s.object)?
                };
                let start = self.lower_expression(&s.start)?;
                let end = self.lower_expression(&s.end)?;
                self.builder
                    .build_slice(obj, start, end)
                    .map_err(|e| e.into())
            }
            HirExpression::Member(m) => {
                if m.field == "len" {
                    if let Some(parameter) = self.exclusive_slice_parameter(&m.object) {
                        return Ok(self.builder.build_inout_slice_len(parameter)?);
                    }
                }
                let obj_ty = self.infer_expr_type(&m.object)?;
                if m.field == "len"
                    && matches!(obj_ty, Type::Array(_) | Type::Slice(_) | Type::String)
                {
                    let obj = self.lower_expression(&m.object)?;
                    return self.builder.build_len(obj).map_err(|e| e.into());
                } else if m.field == "size" && matches!(obj_ty, Type::String) {
                    let obj = self.lower_expression(&m.object)?;
                    return self.builder.build_size(obj).map_err(|e| e.into());
                }

                // If it's a struct field access
                if let tempra_hir::types::Type::Struct(_, _) = obj_ty {
                    let obj = self.lower_expression(&m.object)?;
                    return self
                        .builder
                        .build_get(obj, tempra_tir::ir::TirKey::Field(m.field.clone()))
                        .map_err(|e| e.into());
                }

                Err(TirLowerError::UnsupportedExpr(
                    format!("Member access: {}", m.field),
                    m.span,
                ))
            }
            HirExpression::Block(b) => self.lower_block_expr(b),
            HirExpression::For(f) => self.lower_for_expr(f),
            HirExpression::Match(m) => self.lower_match(m),
            _ => Err(TirLowerError::UnsupportedExpr(
                format!(
                    "Expression of type {:?} is not yet supported in experimental VM lowering",
                    expr
                ),
                expr.span(),
            )),
        }
    }

    fn lower_is_pattern(&mut self, i: &HirIsPatternExpr) -> Result<TirValueId, TirLowerError> {
        let (variant_name, binding_name) = self.extract_simple_pattern(&i.pattern)?;
        if binding_name.is_some() {
            return Err(TirLowerError::UnsupportedPattern(
                "bindings in `is` are only supported in if conditions".into(),
                i.span,
            ));
        }

        let subject_ty = self.infer_expr_type(&i.value)?;
        self.require_owned_enum_layout(&map_type(&subject_ty)?, i.span)?;
        let subject_val = self.lower_expression(&i.value)?;
        let tag_val = self.builder.build_tag(subject_val)?;
        let wanted_tag = self.builder.build_const(TirConst::String(variant_name))?;
        self.builder
            .build_eq(tag_val, wanted_tag)
            .map_err(|e| e.into())
    }

    fn lower_narrowing_if(
        &mut self,
        i: &HirIf,
        is_pat: &HirIsPatternExpr,
        return_type: Option<&TirType>,
    ) -> Result<TirValueId, TirLowerError> {
        let (variant_name, binding_name) = self.extract_simple_pattern(&is_pat.pattern)?;

        // Subject must be a name for narrowing in this smoke phase
        if !matches!(&*is_pat.value, HirExpression::Name(_, _)) {
            return Err(TirLowerError::UnsupportedExpr(
                "is narrowing subject must be a variable in this phase".into(),
                is_pat.value.span(),
            ));
        };

        let subject_ty = self.infer_expr_type(&is_pat.value)?;
        self.require_owned_enum_layout(&map_type(&subject_ty)?, is_pat.span)?;
        let subject_val = self.lower_expression(&is_pat.value)?;
        let tag_val = self.builder.build_tag(subject_val)?;
        let wanted_tag = self
            .builder
            .build_const(TirConst::String(variant_name.clone()))?;
        let is_match = self.builder.build_eq(tag_val, wanted_tag)?;

        let mut t_block = self.builder.new_block();
        let mut f_block = self.builder.new_block();
        self.builder.build_condbr(is_match, t_block, f_block)?;

        // Save locals for scoping
        let old_locals = self.locals.clone();
        let old_hir_types = self.local_hir_types.clone();

        // Then block
        self.builder.set_current_block(t_block);
        if let Some(binding) = binding_name {
            let payload = self
                .builder
                .build_unwrap(subject_val, variant_name.clone(), 0)?;

            let payload_ty = self.infer_payload_type(&subject_ty, &variant_name, 0)?;
            let tir_payload_ty = map_type(&payload_ty)?;

            let slot = self
                .builder
                .build_slot(tir_payload_ty.clone(), Some(&binding))?;
            self.builder.build_store(slot, payload)?;
            self.local_hir_types.insert(binding.clone(), payload_ty);
            self.locals.insert(binding, (slot, tir_payload_ty, false));
        }

        if let Some(ty) = return_type {
            self.lower_body_with_implicit_return(&i.then_block, ty)?;
        } else {
            self.lower_block_statements(&i.then_block)?;
        }
        t_block = self.builder.get_current_block().unwrap();
        let t_falls_through = self.block_falls_through(t_block);

        // Restore locals after then block (bindings should not leak)
        self.locals = old_locals;
        self.local_hir_types = old_hir_types;

        // Else block
        self.builder.set_current_block(f_block);
        if let Some(else_expr) = &i.else_branch {
            if let HirExpression::Block(b) = &**else_expr {
                if let Some(ty) = return_type {
                    self.lower_body_with_implicit_return(b, ty)?;
                } else {
                    self.lower_block_statements(b)?;
                }
            } else {
                return Err(TirLowerError::UnsupportedExpr(
                    "Else is not a block".into(),
                    else_expr.span(),
                ));
            }
        }
        f_block = self.builder.get_current_block().unwrap();
        let f_falls_through = self.block_falls_through(f_block);

        if !t_falls_through && !f_falls_through {
            // Neither branch can reach the join. We still create a block so
            // that subsequent instructions (which are unreachable) can be
            // appended without causing a "block already terminated" error.
            // The block has no incoming edges and is therefore unreachable.
            let end_block = self.builder.new_block();
            self.builder.set_current_block(end_block);
            Ok(TirValueId(0))
        } else {
            let end_block = self.builder.new_block();

            if t_falls_through {
                self.builder.set_current_block(t_block);
                self.builder.build_br(end_block)?;
            }
            if f_falls_through {
                self.builder.set_current_block(f_block);
                self.builder.build_br(end_block)?;
            }

            self.builder.set_current_block(end_block);
            self.builder
                .build_const(TirConst::Unit)
                .map_err(|e| e.into())
        }
    }

    fn extract_simple_pattern(
        &self,
        pattern: &HirPattern,
    ) -> Result<(String, Option<String>), TirLowerError> {
        match pattern {
            HirPattern::EnumCase(_, name, args) => {
                if args.is_empty() {
                    Ok((name.clone(), None))
                } else if args.len() == 1 {
                    if let HirPattern::Identifier(_, binding) = &args[0] {
                        Ok((name.clone(), Some(binding.clone())))
                    } else {
                        Err(TirLowerError::UnsupportedPattern(
                            "only identifier bindings are supported in this phase".into(),
                            pattern.span(),
                        ))
                    }
                } else {
                    Err(TirLowerError::UnsupportedPattern(
                        "multi-payload patterns not supported in this phase".into(),
                        pattern.span(),
                    ))
                }
            }
            HirPattern::EnumConstructor(e) => {
                if e.payloads.is_empty() {
                    Ok((e.variant_name.clone(), None))
                } else if e.payloads.len() == 1 {
                    if let HirPattern::Identifier(_, binding) = &e.payloads[0] {
                        Ok((e.variant_name.clone(), Some(binding.clone())))
                    } else {
                        Err(TirLowerError::UnsupportedPattern(
                            "only identifier bindings are supported in this phase".into(),
                            pattern.span(),
                        ))
                    }
                } else {
                    Err(TirLowerError::UnsupportedPattern(
                        "multi-payload patterns not supported in this phase".into(),
                        pattern.span(),
                    ))
                }
            }
            _ => Err(TirLowerError::UnsupportedPattern(
                format!("Pattern type {:?} not supported", pattern),
                pattern.span(),
            )),
        }
    }

    pub fn lower_expression_base(
        &mut self,
        expr: &HirExpression,
    ) -> Result<TirValueId, TirLowerError> {
        // This is just a marker for where the original code ended
        self.lower_expression(expr)
    }

    fn lower_match(&mut self, m: &HirMatch) -> Result<TirValueId, TirLowerError> {
        let scrutinee_val = self.lower_expression(&m.value)?;
        let scrutinee_ty = self.infer_expr_type(&m.value)?;
        self.require_owned_enum_layout(&map_type(&scrutinee_ty)?, m.span)?;

        // 1. Infer and verify result type from arms
        let mut match_ty = Type::Unknown;
        for arm in &m.arms {
            if arm.guard.is_some() {
                return Err(TirLowerError::UnsupportedExpr(
                    "match guards are not yet supported in experimental VM".into(),
                    arm.value.span(),
                ));
            }

            // Temporary bindings for inference
            let old_locals_inf = self.locals.clone();
            let old_hir_types_inf = self.local_hir_types.clone();
            self.bind_pattern_for_inference(&arm.pattern, &scrutinee_ty)?;

            let arm_body_ty = self.infer_expr_type(&arm.value)?;
            self.locals = old_locals_inf;
            self.local_hir_types = old_hir_types_inf;

            if match_ty == Type::Unknown {
                match_ty = arm_body_ty;
            } else if !match_arm_types_agree(&match_ty, &arm_body_ty)
                && arm_body_ty != Type::Never
                && match_ty != Type::Never
            {
                return Err(TirLowerError::TypeMismatch {
                    expected: match_ty.to_string(),
                    found: arm_body_ty.to_string(),
                    span: arm.value.span(),
                });
            } else if match_ty == Type::Never && arm_body_ty != Type::Never {
                match_ty = arm_body_ty;
            }
        }

        if match_ty == Type::Unknown {
            return Err(TirLowerError::UnsupportedExpr(
                "Match must have at least one arm".into(),
                m.span,
            ));
        }

        let tir_match_ty = map_type(&match_ty)?;
        let res_slot = self
            .builder
            .build_slot(tir_match_ty.clone(), Some("__match_result"))?;
        let exit_block = self.builder.new_block();

        // 2. Track exhaustiveness
        let mut seen_variants = std::collections::HashSet::new();
        let mut has_wildcard = false;

        // 3. Sequential checks
        for arm in &m.arms {
            if has_wildcard {
                break;
            }

            let then_block = self.builder.new_block();
            let next_arm_block = self.builder.new_block();

            match &arm.pattern {
                HirPattern::Wildcard(_) => {
                    has_wildcard = true;
                    self.builder.build_br(then_block)?;
                }
                HirPattern::Identifier(_span, _name) => {
                    has_wildcard = true;
                    self.builder.build_br(then_block)?;
                }
                HirPattern::Literal(_, lit_expr) => {
                    let lit_val = self.lower_expression(lit_expr)?;
                    let cond = self.builder.build_eq(scrutinee_val, lit_val)?;
                    self.builder
                        .build_condbr(cond, then_block, next_arm_block)?;

                    if let HirExpression::Bool(_, b) = &**lit_expr {
                        seen_variants.insert(b.to_string());
                    }
                }
                HirPattern::EnumConstructor(e) => {
                    let tag = self.builder.build_tag(scrutinee_val)?;
                    let wanted = self
                        .builder
                        .build_const(TirConst::String(e.variant_name.clone()))?;
                    let cond = self.builder.build_eq(tag, wanted)?;
                    self.builder
                        .build_condbr(cond, then_block, next_arm_block)?;
                    seen_variants.insert(e.variant_name.clone());
                }
                HirPattern::EnumCase(_, name, _) => {
                    let tag = self.builder.build_tag(scrutinee_val)?;
                    let wanted = self.builder.build_const(TirConst::String(name.clone()))?;
                    let cond = self.builder.build_eq(tag, wanted)?;
                    self.builder
                        .build_condbr(cond, then_block, next_arm_block)?;
                    seen_variants.insert(name.clone());
                }
                HirPattern::Tuple(_, _) => {
                    self.ensure_supported_tuple_pattern(&arm.pattern)?;
                    has_wildcard = true;
                    self.builder.build_br(then_block)?;
                }
                _ => {
                    return Err(TirLowerError::UnsupportedPattern(
                        format!(
                            "Pattern {:?} is not yet supported in experimental VM",
                            arm.pattern
                        ),
                        arm.pattern.span(),
                    ))
                }
            }

            // Body
            self.builder.set_current_block(then_block);
            let old_locals = self.locals.clone();

            let old_hir_types = self.local_hir_types.clone();
            // Bindings
            match &arm.pattern {
                HirPattern::Identifier(_span, name) => {
                    let tir_scrutinee_ty = map_type(&scrutinee_ty)?;
                    let slot = self
                        .builder
                        .build_slot(tir_scrutinee_ty.clone(), Some(name))?;
                    self.builder.build_store(slot, scrutinee_val)?;
                    self.local_hir_types
                        .insert(name.clone(), scrutinee_ty.clone());
                    self.locals
                        .insert(name.clone(), (slot, tir_scrutinee_ty, false));
                }
                HirPattern::EnumConstructor(e) => {
                    for (i, payload_pat) in e.payloads.iter().enumerate() {
                        match payload_pat {
                            HirPattern::Identifier(_span, name) => {
                                let payload_val = self.builder.build_unwrap(scrutinee_val, e.variant_name.clone(), i as u16)?;
                                let payload_ty = self.infer_payload_type(&scrutinee_ty, &e.variant_name, i)?;
                                let tir_payload_ty = map_type(&payload_ty)?;
                                let slot = self.builder.build_slot(tir_payload_ty.clone(), Some(name))?;
                                self.builder.build_store(slot, payload_val)?;
                                self.local_hir_types.insert(name.clone(), payload_ty);
                                self.locals.insert(name.clone(), (slot, tir_payload_ty, false));
                            }
                            HirPattern::Wildcard(_) => {}
                            _ => return Err(TirLowerError::UnsupportedPattern(format!("Only simple bindings are supported in enum patterns for now, found {:?}", payload_pat), payload_pat.span())),
                        }
                    }
                }
                HirPattern::EnumCase(_, variant_name, payloads) => {
                    for (i, payload_pat) in payloads.iter().enumerate() {
                        match payload_pat {
                            HirPattern::Identifier(_span, name) => {
                                let payload_val = self.builder.build_unwrap(scrutinee_val, variant_name.clone(), i as u16)?;
                                let payload_ty = self.infer_payload_type(&scrutinee_ty, variant_name, i)?;
                                let tir_payload_ty = map_type(&payload_ty)?;
                                let slot = self.builder.build_slot(tir_payload_ty.clone(), Some(name))?;
                                self.builder.build_store(slot, payload_val)?;
                                self.local_hir_types.insert(name.clone(), payload_ty);
                                self.locals.insert(name.clone(), (slot, tir_payload_ty, false));
                            }
                            HirPattern::Wildcard(_) => {}
                            _ => return Err(TirLowerError::UnsupportedPattern(format!("Only simple bindings are supported in enum patterns for now, found {:?}", payload_pat), payload_pat.span())),
                        }
                    }
                }
                HirPattern::Tuple(_, _) => {
                    self.bind_tuple_pattern(&arm.pattern, scrutinee_val, &scrutinee_ty)?;
                }
                _ => {}
            }

            let arm_val = self.lower_expression(&arm.value)?;
            if !self.builder.is_terminated() {
                if match_ty != Type::Never {
                    self.builder.build_store(res_slot, arm_val)?;
                }
                self.builder.build_br(exit_block)?;
            }
            self.locals = old_locals;
            self.local_hir_types = old_hir_types;

            self.builder.set_current_block(next_arm_block);
        }

        // 4. Exhaustiveness check
        self.check_match_exhaustiveness(&scrutinee_ty, &seen_variants, has_wildcard, m.span)?;

        if !self.builder.is_terminated() {
            self.builder.build_unreachable()?;
        }

        self.builder.set_current_block(exit_block);
        self.builder.build_load(res_slot).map_err(|e| e.into())
    }

    fn infer_payload_type(
        &self,
        enum_ty: &Type,
        variant_name: &str,
        index: usize,
    ) -> Result<Type, TirLowerError> {
        match enum_ty {
            Type::Option(inner) => {
                if variant_name == "Some" && index == 0 {
                    return Ok(inner.as_ref().clone());
                }
            }
            Type::Result(ok, err) => {
                if variant_name == "Ok" && index == 0 {
                    return Ok(ok.as_ref().clone());
                }
                if variant_name == "Err" && index == 0 {
                    return Ok(err.as_ref().clone());
                }
            }
            Type::Enum(name, args) => {
                if name == "Option" && args.len() == 1 {
                    if variant_name == "Some" && index == 0 {
                        return Ok(args[0].clone());
                    }
                    if variant_name == "None" {
                        return Ok(Type::Unit);
                    }
                }
                if name == "Result" && args.len() == 2 {
                    if variant_name == "Ok" && index == 0 {
                        return Ok(args[0].clone());
                    }
                    if variant_name == "Err" && index == 0 {
                        return Ok(args[1].clone());
                    }
                }

                if let Some(mut variants) = self.type_ctx.concrete_enum_variants_with_budget(
                    name,
                    args,
                    &mut TypeExpansionBudget::default(),
                ) {
                    if let Some(payloads) = variants.remove(variant_name) {
                        if let Some(payload) = payloads.into_iter().nth(index) {
                            return Ok(payload);
                        }
                    }
                }
            }
            _ => {}
        }
        Err(TirLowerError::UnsupportedType(format!(
            "cannot infer payload type for {}::{} at index {}",
            enum_ty, variant_name, index
        )))
    }

    fn ensure_supported_tuple_pattern(&self, pattern: &HirPattern) -> Result<(), TirLowerError> {
        match pattern {
            HirPattern::Identifier(_, _) | HirPattern::Wildcard(_) => Ok(()),
            HirPattern::Tuple(_, items) => {
                for item in items {
                    self.ensure_supported_tuple_pattern(item)?;
                }
                Ok(())
            }
            _ => Err(TirLowerError::UnsupportedPattern(
                format!(
                    "Only identifiers, wildcards, and nested tuples are supported in tuple patterns for now, found {:?}",
                    pattern
                ),
                pattern.span(),
            )),
        }
    }

    fn bind_tuple_pattern(
        &mut self,
        pattern: &HirPattern,
        value: TirValueId,
        value_ty: &Type,
    ) -> Result<(), TirLowerError> {
        match pattern {
            HirPattern::Identifier(_, name) => {
                let tir_ty = map_type(value_ty)?;
                let slot = self.builder.build_slot(tir_ty.clone(), Some(name))?;
                self.builder.build_store(slot, value)?;
                self.locals.insert(name.clone(), (slot, tir_ty, false));
                self.local_hir_types.insert(name.clone(), value_ty.clone());
                Ok(())
            }
            HirPattern::Wildcard(_) => Ok(()),
            HirPattern::Tuple(_, items) => {
                let Type::Tuple(element_tys) = value_ty else {
                    return Err(TirLowerError::UnsupportedPattern(
                        format!("tuple pattern cannot bind non-tuple type {}", value_ty),
                        pattern.span(),
                    ));
                };
                if items.len() != element_tys.len() {
                    return Err(TirLowerError::UnsupportedPattern(
                        format!(
                            "tuple pattern arity mismatch: expected {}, found {}",
                            element_tys.len(),
                            items.len()
                        ),
                        pattern.span(),
                    ));
                }

                for (idx, (item_pat, item_ty)) in items.iter().zip(element_tys.iter()).enumerate() {
                    let item_val = self
                        .builder
                        .build_get(value, tempra_tir::ir::TirKey::Index(idx))?;
                    self.bind_tuple_pattern(item_pat, item_val, item_ty)?;
                }
                Ok(())
            }
            _ => Err(TirLowerError::UnsupportedPattern(
                format!(
                    "Only identifiers, wildcards, and nested tuples are supported in tuple patterns for now, found {:?}",
                    pattern
                ),
                pattern.span(),
            )),
        }
    }

    fn check_match_exhaustiveness(
        &self,
        ty: &Type,
        seen: &std::collections::HashSet<String>,
        has_wildcard: bool,
        span: tempra_span::Span,
    ) -> Result<(), TirLowerError> {
        if has_wildcard {
            return Ok(());
        }

        match ty {
            Type::Bool => {
                if seen.contains("true") && seen.contains("false") {
                    return Ok(());
                }
                Err(TirLowerError::UnsupportedExpr(
                    "Match on Bool must be exhaustive (true AND false, or wildcard)".into(),
                    span,
                ))
            }
            Type::Option(_) => {
                if seen.contains("Some") && seen.contains("None") {
                    return Ok(());
                }
                Err(TirLowerError::UnsupportedExpr(
                    "Match on Option must be exhaustive (Some AND None, or wildcard)".into(),
                    span,
                ))
            }
            Type::Result(_, _) => {
                if seen.contains("Ok") && seen.contains("Err") {
                    return Ok(());
                }
                Err(TirLowerError::UnsupportedExpr(
                    "Match on Result must be exhaustive (Ok AND Err, or wildcard)".into(),
                    span,
                ))
            }
            Type::Enum(name, args) => {
                if self.type_ctx.enums.get(name).is_some_and(|info| {
                    info.generic_params.len() == args.len()
                        && !info.variants.is_empty()
                        && info.variants.keys().all(|variant| seen.contains(variant))
                }) {
                    Ok(())
                } else {
                    Err(TirLowerError::UnsupportedExpr(
                        format!("Non-exhaustive match for enum {name}"),
                        span,
                    ))
                }
            }
            _ => Err(TirLowerError::UnsupportedExpr(
                format!(
                    "Non-exhaustive match for type {}; wildcard '_' is required",
                    ty
                ),
                span,
            )),
        }
    }

    fn bind_pattern_for_inference(
        &mut self,
        pattern: &HirPattern,
        scrutinee_ty: &Type,
    ) -> Result<(), TirLowerError> {
        match pattern {
            HirPattern::Identifier(_, name) => {
                let tir_ty = map_type(scrutinee_ty)?;
                self.local_hir_types
                    .insert(name.clone(), scrutinee_ty.clone());
                self.locals
                    .insert(name.clone(), (TirSlotId(0), tir_ty, false));
            }
            HirPattern::EnumConstructor(e) => {
                for (i, payload_pat) in e.payloads.iter().enumerate() {
                    match payload_pat {
                        HirPattern::Identifier(_, name) => {
                            let payload_ty =
                                self.infer_payload_type(scrutinee_ty, &e.variant_name, i)?;
                            let tir_payload_ty = map_type(&payload_ty)?;
                            self.local_hir_types.insert(name.clone(), payload_ty);
                            self.locals
                                .insert(name.clone(), (TirSlotId(0), tir_payload_ty, false));
                        }
                        HirPattern::Wildcard(_) => {}
                        _ => {
                            return Err(TirLowerError::UnsupportedPattern(
                                "Nested patterns are not yet supported in experimental VM".into(),
                                payload_pat.span(),
                            ))
                        }
                    }
                }
            }
            HirPattern::EnumCase(_, variant_name, payloads) => {
                for (i, payload_pat) in payloads.iter().enumerate() {
                    match payload_pat {
                        HirPattern::Identifier(_, name) => {
                            let payload_ty =
                                self.infer_payload_type(scrutinee_ty, variant_name, i)?;
                            let tir_payload_ty = map_type(&payload_ty)?;
                            self.local_hir_types.insert(name.clone(), payload_ty);
                            self.locals
                                .insert(name.clone(), (TirSlotId(0), tir_payload_ty, false));
                        }
                        HirPattern::Wildcard(_) => {}
                        _ => {
                            return Err(TirLowerError::UnsupportedPattern(
                                "Nested patterns are not yet supported in experimental VM".into(),
                                payload_pat.span(),
                            ))
                        }
                    }
                }
            }
            HirPattern::Tuple(_, items) => {
                let Type::Tuple(element_tys) = scrutinee_ty else {
                    return Err(TirLowerError::UnsupportedPattern(
                        format!("tuple pattern cannot bind non-tuple type {}", scrutinee_ty),
                        pattern.span(),
                    ));
                };
                if items.len() != element_tys.len() {
                    return Err(TirLowerError::UnsupportedPattern(
                        format!(
                            "tuple pattern arity mismatch: expected {}, found {}",
                            element_tys.len(),
                            items.len()
                        ),
                        pattern.span(),
                    ));
                }
                for (item_pat, item_ty) in items.iter().zip(element_tys.iter()) {
                    self.bind_pattern_for_inference(item_pat, item_ty)?;
                }
            }
            _ => return Ok(()),
        }
        Ok(())
    }
}

pub fn lower_function(
    func: &HirFunction,
    type_ctx: &TypeContext,
    module_builder: &mut ModuleBuilder,
    self_ty: Option<Type>,
    module_prefix: Option<&str>,
) -> Result<TirFunction, TirLowerError> {
    lower_function_inner(
        func,
        type_ctx,
        module_builder,
        self_ty,
        module_prefix,
        None,
        HashMap::new(),
    )
}

pub fn lower_function_specialization(
    func: &HirFunction,
    type_ctx: &TypeContext,
    module_builder: &mut ModuleBuilder,
    self_ty: Option<Type>,
    module_prefix: Option<&str>,
    type_args: &[Type],
) -> Result<TirFunction, TirLowerError> {
    let mut generic_subs = HashMap::new();
    for (generic, ty) in func.generic_parameters.iter().zip(type_args.iter()) {
        generic_subs.insert(generic.name.clone(), ty.clone());
    }

    let base_name = if let Some(p) = module_prefix {
        if p.is_empty() {
            func.name.clone()
        } else {
            format!("{}.{}", p, func.name)
        }
    } else {
        func.name.clone()
    };
    let specialized_name = specialized_function_name(&base_name, type_args);

    lower_function_inner(
        func,
        type_ctx,
        module_builder,
        self_ty,
        module_prefix,
        Some(specialized_name),
        generic_subs,
    )
}

fn lower_function_inner(
    func: &HirFunction,
    type_ctx: &TypeContext,
    module_builder: &mut ModuleBuilder,
    self_ty: Option<Type>,
    module_prefix: Option<&str>,
    override_name: Option<String>,
    generic_subs: HashMap<String, Type>,
) -> Result<TirFunction, TirLowerError> {
    let ret_ty = if let Some(rt) = &func.return_type {
        let ty = resolve_hir_type(rt, type_ctx, self_ty.as_ref(), &generic_subs)?;
        map_type(&ty)?
    } else {
        TirType::Unit
    };

    let qual_name = if let Some(name) = override_name {
        name
    } else if let Some(p) = module_prefix {
        if p.is_empty() {
            func.name.clone()
        } else {
            format!("{}.{}", p, func.name)
        }
    } else {
        func.name.clone()
    };

    let source_name = match module_prefix.filter(|prefix| !prefix.is_empty()) {
        Some(prefix) => format!("{prefix}.{}", func.name),
        None => func.name.clone(),
    };
    let forward_target = type_ctx.borrowed_iterator_forward_target(&source_name);
    let certified_iterator = func.borrowed_iterator_observer().is_some()
        || (forward_target.is_some() && func.borrowed_iterator_forward_call().is_some());
    if generic_subs
        .values()
        .any(|ty| matches!(ty, Type::SliceIter(_)))
        && !certified_iterator
    {
        return Err(TirLowerError::UnsupportedType(
            "borrowed iterator specialization requires a closed observer contract".into(),
        ));
    }
    let mut builder = module_builder.new_function(&qual_name, ret_ty);
    builder.func.is_extern = func.is_extern;

    // BorrowSummary indexes the complete source parameter list. TIR omits
    // compile-time type parameters; translate rather than copying the index.
    if matches!(&builder.func.return_type, TirType::Slice(_)) && self_ty.is_none() {
        let source_name = match module_prefix {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}.{}", func.name),
            _ => func.name.clone(),
        };
        if let Some(summary) = type_ctx.borrow_summaries.get(&source_name) {
            let source_index = summary.return_borrow.parameter_index;
            if func
                .parameters
                .get(source_index)
                .is_some_and(|p| p.kind != tempra_ast::ParameterKind::Type)
            {
                builder.func.return_provenance = TirReturnProvenance::Borrowed(
                    func.parameters[..source_index]
                        .iter()
                        .filter(|p| p.kind != tempra_ast::ParameterKind::Type)
                        .count(),
                );
            }
        }
    }

    // Extern functions: emit params + empty entry block with Ret
    if func.is_extern {
        if contains_explicit_enum(&builder.func.return_type) {
            return Err(TirLowerError::UnsupportedType(
                "extern nominal enum return".into(),
            ));
        }
        let entry_block = builder.new_block();
        builder.set_current_block(entry_block);
        for p in &func.parameters {
            if p.kind == tempra_ast::ParameterKind::Type {
                continue;
            }
            let ty = resolve_hir_type(&p.ty, type_ctx, self_ty.as_ref(), &generic_subs)?;
            let tir_ty = map_type(&ty)?;
            if contains_explicit_enum(&tir_ty) {
                return Err(TirLowerError::UnsupportedType(
                    "extern nominal enum parameter".into(),
                ));
            }
            if p.is_inout {
                builder.add_inout_param(tir_ty);
            } else {
                builder.add_param(tir_ty);
            }
        }
        if builder.func.return_type == TirType::Unit {
            builder.build_ret(None)?;
        } else {
            builder.build_unreachable()?;
        }
        return Ok(builder.build());
    }

    let mut ctx = LowerContext::new(
        builder,
        type_ctx,
        module_builder,
        self_ty.clone(),
        generic_subs.clone(),
    );
    ctx.module_prefix = module_prefix.map(str::to_string);
    let return_type = ctx.builder.func.return_type.clone();
    ctx.require_owned_enum_layout(&return_type, func.span)?;

    // Create entry block
    let entry_block = ctx.builder.new_block();
    ctx.builder.set_current_block(entry_block);

    for p in &func.parameters {
        if p.kind == tempra_ast::ParameterKind::Type {
            continue;
        }
        let ty = resolve_hir_type(&p.ty, type_ctx, self_ty.as_ref(), &generic_subs)?;
        if let Type::SliceIter(item) = &ty {
            if !certified_iterator || !BorrowedIteratorCall::supports_item(item) {
                return Err(TirLowerError::UnsupportedType(
                    "uncertified borrowed iterator parameter".into(),
                ));
            }
            let slice_ty = TirType::Slice(Box::new(map_type(item)?));
            let data = ctx.builder.add_param(slice_ty.clone());
            let cursor = if p.is_inout {
                ctx.builder.add_inout_param(TirType::Int64)
            } else {
                ctx.builder.add_param(TirType::Int64)
            };
            let cursor_parameter = ctx.builder.func.params.len() - 1;
            let data_slot = ctx.builder.build_slot(slice_ty.clone(), Some(&p.name))?;
            ctx.builder.build_store(data_slot, data)?;
            let cursor_slot = ctx
                .builder
                .build_slot(TirType::Int64, Some("$slice_cursor"))?;
            if p.is_inout {
                ctx.builder
                    .build_bind_inout(cursor_slot, cursor_parameter)?;
            } else {
                ctx.builder.build_store(cursor_slot, cursor)?;
            }
            ctx.locals
                .insert(p.name.clone(), (data_slot, slice_ty, p.is_inout));
            ctx.local_hir_types.insert(p.name.clone(), ty);
            ctx.slice_iterator_cursors.insert(data_slot, cursor_slot);
            continue;
        }
        let tir_ty = map_type(&ty)?;
        ctx.require_owned_enum_layout(&tir_ty, p.span)?;
        if p.is_inout
            && !matches!(&tir_ty, TirType::Slice(_))
            && (tir_ty == TirType::Unit || !ctx.register_owned_nominal_layouts(&tir_ty))
        {
            return Err(TirLowerError::UnsupportedType(
                "whole-place inout requires a certified owned type".into(),
            ));
        }
        let val_id = if p.is_inout {
            ctx.builder.add_inout_param(tir_ty.clone())
        } else {
            ctx.builder.add_param(tir_ty.clone())
        };

        let slot = ctx.builder.build_slot(tir_ty.clone(), Some(&p.name))?;
        if p.is_inout && matches!(&tir_ty, TirType::Slice(_)) {
            ctx.exclusive_slice_slots
                .insert(slot, ctx.builder.func.params.len() - 1);
        } else if p.is_inout {
            let parameter = ctx.builder.func.params.len() - 1;
            ctx.builder.build_bind_inout(slot, parameter)?;
        } else {
            ctx.builder.build_store(slot, val_id)?;
        }
        // Parameters are immutable by default in Phase 12.2 lowering
        if contains_explicit_enum(&tir_ty) {
            ctx.local_hir_types.insert(p.name.clone(), ty);
        }
        ctx.locals
            .insert(p.name.clone(), (slot, tir_ty, p.is_inout));
    }

    if !ctx.exclusive_slice_slots.is_empty() {
        let mut signature_types: Vec<_> = ctx
            .builder
            .func
            .params
            .iter()
            .map(|(_, ty)| ty.clone())
            .collect();
        signature_types.push(ctx.builder.func.return_type.clone());
        for ty in signature_types {
            let owned = match &ty {
                TirType::Slice(inner) => inner.as_ref(),
                _ => &ty,
            };
            if !ctx.register_owned_nominal_layouts(owned) {
                return Err(TirLowerError::UnsupportedType(
                    "exclusive slice signature requires certified owned elements".into(),
                ));
            }
        }
    }
    if let (Some(target), Some(iterator_type)) = (
        forward_target,
        generic_subs
            .values()
            .find(|ty| matches!(ty, Type::SliceIter(_))),
    ) {
        // Recheck the exact syntax and concrete signature before lowering the
        // checked symbolic edge through the existing split ABI. Keep a real
        // direct call (and hence the target's effect/contract identity).
        let call = func.borrowed_iterator_forward_call().ok_or_else(|| {
            TirLowerError::UnsupportedType("invalid borrowed iterator forwarding body".into())
        })?;
        if call.borrowed_iterator_forward_target.as_deref() != Some(target) {
            return Err(TirLowerError::UnsupportedType(
                "missing checked borrowed iterator forwarding edge".into(),
            ));
        }
        let contract = BorrowedIteratorCall {
            target: target.to_owned(),
            parameter_index: 1,
            iterator_type: iterator_type.clone(),
            inout: func.parameters[1].is_inout,
        };
        let result = ctx.lower_borrowed_iterator_call(call, &contract)?;
        ctx.builder.build_ret(Some(result))?;
    } else if let Some(body) = &func.body {
        let return_type = ctx.builder.func.return_type.clone();
        ctx.lower_body_with_implicit_return(body, &return_type)?;
    }

    if !ctx.builder.is_terminated() {
        if ctx.builder.func.return_type == TirType::Unit {
            ctx.builder.build_ret(None)?;
        } else {
            // A block can have predecessors and still be unreachable when those
            // predecessors are themselves unreachable (e.g. a join nested inside
            // an `if` whose branches all return). Only a block reachable from the
            // entry can represent a genuinely missing return path.
            let current_block_id = ctx.builder.get_current_block().unwrap();
            if ctx.builder.is_block_reachable_from_entry(current_block_id) {
                let body_span = func.body.as_ref().map_or(func.span, |b| b.span);
                return Err(TirLowerError::MissingReturn(body_span));
            }
            // Otherwise the continuation is dead. Leave it unterminated; it is
            // pruned below.
        }
    }

    // Abandoned continuation blocks cannot affect execution, and the verifier
    // must not see them as missing returns. Remove them from the final CFG.
    ctx.builder.prune_unreachable_blocks();

    Ok(ctx.builder.build())
}

#[cfg(test)]
mod generic_expansion_tests {
    use super::*;
    use tempra_ast::Visibility;
    use tempra_typeck::context::{GenericParam, StructFieldInfo, StructInfo};

    fn parameter() -> Type {
        Type::GenericParam {
            id: GenericParamId(701),
            name: "T".into(),
            constraint: None,
        }
    }

    fn instance(name: &str, arg: Type) -> Type {
        Type::Struct(name.into(), vec![arg])
    }

    fn register(ctx: &mut TypeContext, name: &str, field: Type) {
        ctx.structs.insert(
            name.into(),
            StructInfo {
                visibility: Visibility::Private,
                generic_params: vec![GenericParam {
                    id: GenericParamId(701),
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
    fn a4_1a2c2_mixed_nominal_cycle_is_not_certified() {
        use tempra_typeck::context::EnumInfo;
        let mut ctx = TypeContext::new();
        register(&mut ctx, "Box", parameter());
        let cycle = Type::Enum("Cycle".into(), vec![]);
        ctx.enums.insert(
            "Cycle".into(),
            EnumInfo {
                visibility: Visibility::Private,
                generic_params: vec![],
                variants: HashMap::from([
                    ("Done".into(), vec![]),
                    ("Next".into(), vec![instance("Box", cycle.clone())]),
                ]),
            },
        );
        let mut layouts = OwnedStructLayouts::new();
        let mut enums = OwnedEnumLayouts::new();
        assert!(!collect_owned_nominal_layouts(
            &map_type(&cycle).unwrap(),
            &ctx,
            &mut layouts,
            &mut enums,
            &mut NominalLayoutTraversal::default(),
            &mut TypeExpansionBudget::default(),
            0,
        ));
        assert!(layouts.is_empty());
        assert!(enums.is_empty());
    }

    #[test]
    fn a4_1a2c3_generic_enum_is_not_enabled_by_empty_argument_list() {
        use tempra_typeck::context::EnumInfo;
        let mut ctx = TypeContext::new();
        ctx.enums.insert(
            "Phantom".into(),
            EnumInfo {
                visibility: Visibility::Private,
                generic_params: vec![GenericParam {
                    id: GenericParamId(701),
                    name: "T".into(),
                    constraint: None,
                }],
                variants: HashMap::from([("Done".into(), vec![])]),
            },
        );
        assert!(!collect_owned_nominal_layouts(
            &TirType::Enum("Phantom".into()),
            &ctx,
            &mut OwnedStructLayouts::new(),
            &mut OwnedEnumLayouts::new(),
            &mut NominalLayoutTraversal::default(),
            &mut TypeExpansionBudget::default(),
            0,
        ));
        let concrete = Type::Enum("Phantom".into(), vec![Type::Int]);
        assert_eq!(unmap_type(&map_type(&concrete).unwrap()).unwrap(), concrete);
    }

    #[test]
    fn a4_1a2c3_expanding_enum_layout_is_bounded() {
        use tempra_typeck::context::EnumInfo;
        let mut ctx = TypeContext::new();
        ctx.enums.insert(
            "Grow".into(),
            EnumInfo {
                visibility: Visibility::Private,
                generic_params: vec![GenericParam {
                    id: GenericParamId(701),
                    name: "T".into(),
                    constraint: None,
                }],
                variants: HashMap::from([
                    ("Done".into(), vec![]),
                    (
                        "Next".into(),
                        vec![Type::Array(Box::new(Type::Enum(
                            "Grow".into(),
                            vec![Type::Tuple(vec![parameter(), parameter()])],
                        )))],
                    ),
                ]),
            },
        );
        let ty = Type::Enum("Grow".into(), vec![Type::Int]);
        let mut structs = OwnedStructLayouts::new();
        let mut enums = OwnedEnumLayouts::new();
        assert!(!collect_owned_nominal_layouts(
            &map_type(&ty).unwrap(),
            &ctx,
            &mut structs,
            &mut enums,
            &mut NominalLayoutTraversal::default(),
            &mut TypeExpansionBudget::default(),
            0,
        ));
        assert!(structs.is_empty());
        assert!(enums.is_empty());
    }

    #[test]
    fn a4_1a2b_f01_lowering_bounds_expanding_layout_collection() {
        let mut ctx = TypeContext::new();
        register(
            &mut ctx,
            "Grow",
            Type::Array(Box::new(instance(
                "Grow",
                Type::Tuple(vec![parameter(), parameter()]),
            ))),
        );
        let ty = map_type(&instance("Grow", Type::Int)).unwrap();
        let mut layouts = OwnedStructLayouts::new();
        let mut budget = TypeExpansionBudget::default();
        assert!(!collect_owned_nominal_layouts(
            &ty,
            &ctx,
            &mut layouts,
            &mut OwnedEnumLayouts::new(),
            &mut NominalLayoutTraversal::default(),
            &mut budget,
            0
        ));
        assert!(budget.charge_node().is_none());
        assert!(layouts.is_empty());
    }

    #[test]
    fn a4_1a2b_f01_lowering_preserves_nested_finite_specializations() {
        let mut ctx = TypeContext::new();
        register(&mut ctx, "Box", parameter());
        let ty = map_type(&instance("Box", instance("Box", Type::Int))).unwrap();
        let mut layouts = OwnedStructLayouts::new();
        assert!(collect_owned_nominal_layouts(
            &ty,
            &ctx,
            &mut layouts,
            &mut OwnedEnumLayouts::new(),
            &mut NominalLayoutTraversal::default(),
            &mut TypeExpansionBudget::default(),
            0
        ));
        assert_eq!(layouts.len(), 2);
        assert!(ty.is_owned_read_element_with_layouts(&layouts));
    }
}

#[cfg(test)]
mod borrowed_iterator_contract_tests {
    use super::*;

    #[test]
    fn a4_1df_abi_alias_compatibility_is_not_erased_type_equality() {
        let iter = |item| Type::SliceIter(Box::new(item));
        let types = [
            Type::Int,
            Type::Int64,
            Type::Int8,
            Type::Int16,
            Type::Int32,
            Type::UInt8,
            Type::UInt16,
            Type::UInt32,
            Type::UInt64,
            Type::Float32,
            Type::Float64,
            Type::Bool,
            Type::String,
            Type::Unknown,
            Type::Never,
            Type::Struct("Opaque".into(), vec![]),
        ];
        for checked in &types {
            for lowered in &types {
                let expected = BorrowedIteratorCall::supports_item(checked)
                    && (checked == lowered
                        || matches!(
                            (checked, lowered),
                            (Type::Int, Type::Int64) | (Type::Int64, Type::Int)
                        ));
                assert_eq!(
                    borrowed_iterator_types_agree(&iter(checked.clone()), &iter(lowered.clone())),
                    expected,
                    "checked {checked}, lowered {lowered}"
                );
            }
        }
        assert!(!borrowed_iterator_types_agree(
            &iter(Type::Int),
            &Type::ArrayIter(Box::new(Type::Int))
        ));
        assert!(!borrowed_iterator_types_agree(
            &iter(Type::Int),
            &Type::Slice(Box::new(Type::Int64))
        ));
        assert!(!borrowed_iterator_types_agree(
            &iter(Type::Int),
            &Type::StringIter
        ));
        assert_ne!(
            specialized_function_name("observe", &[iter(Type::Int)]),
            specialized_function_name("observe", &[iter(Type::Int64)])
        );
    }
}

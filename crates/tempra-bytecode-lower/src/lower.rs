use crate::error::BytecodeLowerError;
use std::collections::HashMap;
use tempra_bytecode::constant::{BytecodeConstant, BytecodeStaticArray};
use tempra_bytecode::function::{BytecodeSignature, SignatureId};
use tempra_bytecode::opcode::stack_effect;
use tempra_bytecode::*;
use tempra_tir::ir::*;

fn map_return_provenance(
    provenance: TirReturnProvenance,
) -> Result<tempra_bytecode::function::BytecodeReturnProvenance, BytecodeLowerError> {
    use tempra_bytecode::function::BytecodeReturnProvenance as Wire;
    Ok(match provenance {
        TirReturnProvenance::Owned => Wire::Owned,
        TirReturnProvenance::Static => Wire::Static,
        TirReturnProvenance::Borrowed(index) => {
            Wire::Borrowed(u32::try_from(index).map_err(|_| {
                BytecodeLowerError::UnsupportedType(
                    "return borrow parameter index exceeds u32".into(),
                )
            })?)
        }
    })
}

pub fn lower_tir_module(module: &TirModule) -> Result<BytecodeModule, BytecodeLowerError> {
    let verified = tempra_tir::verifier::verify_module_with_types(module)
        .map_err(|errors| BytecodeLowerError::TirVerification(format!("{:?}", errors)))?;

    let mut bc_module = BytecodeModule::new();
    for (name, fields) in &module.owned_struct_layouts {
        let fields = fields
            .iter()
            .map(|(field, ty)| Ok((field.clone(), map_owned_shape(ty)?)))
            .collect::<Result<_, BytecodeLowerError>>()?;
        bc_module.owned_struct_layouts.insert(name.clone(), fields);
    }
    for (name, variants) in &module.owned_enum_layouts {
        let variants = variants
            .iter()
            .map(|(variant, payloads)| {
                let shapes = payloads
                    .iter()
                    .map(map_owned_shape)
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((variant.clone(), shapes))
            })
            .collect::<Result<_, BytecodeLowerError>>()?;
        bc_module.owned_enum_layouts.insert(name.clone(), variants);
    }
    let mut ordered_functions: Vec<_> = module.functions.iter().collect();
    ordered_functions.sort_by_key(|function| function.id.0);

    // VM Parity 2A.5b: canonical pre-interning of callable signatures.
    // Signatures are interned in sorted function / SSA value order, NEVER in
    // HashMap iteration order. This preserves K2 reproducibility guarantees.
    for tir_func in &ordered_functions {
        for (_, ty) in &tir_func.params {
            intern_tir_type(ty, &mut bc_module)?;
        }
        intern_tir_type(&tir_func.return_type, &mut bc_module)?;
        for block in &tir_func.blocks {
            for instr in &block.instrs {
                match instr {
                    TirInstr::Slot(_, ty) | TirInstr::Make(_, ty, _, _) => {
                        intern_tir_type(ty, &mut bc_module)?;
                    }
                    _ => {}
                }
            }
        }
        if let Some(types) = verified.functions.get(&tir_func.id) {
            let mut values: Vec<_> = types.iter().collect();
            values.sort_by_key(|(id, _)| id.0);
            for (_, ty) in values {
                intern_tir_type(ty, &mut bc_module)?;
            }
        }
    }

    let mut function_ids = HashMap::with_capacity(ordered_functions.len());

    // First pass: assign bytecode identities in canonical TIR identity order.
    for tir_func in &ordered_functions {
        let params = tir_func
            .params
            .iter()
            .enumerate()
            .map(|(index, (_, ty))| map_parameter_type(tir_func, index, ty, &bc_module))
            .collect::<Result<Vec<_>, _>>()?;
        let ret = map_type(&tir_func.return_type, &bc_module)?;
        let mut bc_func = BytecodeFunction::new(tir_func.name.clone(), params, ret);
        bc_func.is_extern = tir_func.is_extern;
        bc_func.exclusive_slice_elements = map_exclusive_slice_elements(tir_func)?;
        bc_func.whole_place_contracts = map_whole_place_contracts(tir_func)?;
        bc_func.return_provenance = map_return_provenance(tir_func.return_provenance)?;
        bc_func.inout_params = if tir_func.inout_params.is_empty() {
            vec![false; tir_func.params.len()]
        } else {
            tir_func.inout_params.clone()
        };
        let bytecode_id = bc_module.add_function(bc_func);
        if function_ids.insert(tir_func.id, bytecode_id).is_some() {
            return Err(BytecodeLowerError::DuplicateTirFunctionId {
                function: tir_func.id,
            });
        }
    }

    // Second pass: lower function bodies
    for tir_func in ordered_functions {
        let bytecode_id = function_ids.get(&tir_func.id).copied().ok_or(
            BytecodeLowerError::MissingFunctionMapping {
                caller: tir_func.id,
                target: tir_func.id,
            },
        )?;
        let bc_func = lower_function(tir_func, &mut bc_module, &function_ids, &verified)?;
        let target = bc_module.functions.get_mut(bytecode_id.0 as usize).ok_or(
            BytecodeLowerError::MissingFunctionMapping {
                caller: tir_func.id,
                target: tir_func.id,
            },
        )?;
        *target = bc_func;
    }

    Ok(bc_module)
}

fn map_owned_shape(
    ty: &TirType,
) -> Result<tempra_bytecode::owned_layout::OwnedReadShape, BytecodeLowerError> {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    Ok(match ty {
        TirType::Unit => Shape::Unit,
        TirType::Bool => Shape::Bool,
        TirType::Int64 => Shape::Int64,
        TirType::UInt64 => Shape::UInt64,
        TirType::UInt8 => Shape::UInt8,
        TirType::Float64 => Shape::Float64,
        TirType::String => Shape::String,
        TirType::Array(inner) => Shape::Array(Box::new(map_owned_shape(inner)?)),
        TirType::Tuple(elements) => Shape::Tuple(
            elements
                .iter()
                .map(map_owned_shape)
                .collect::<Result<_, _>>()?,
        ),
        TirType::Option(inner) => Shape::Option(Box::new(map_owned_shape(inner)?)),
        TirType::Result(ok, err) => Shape::Result(
            Box::new(map_owned_shape(ok)?),
            Box::new(map_owned_shape(err)?),
        ),
        TirType::Struct(name) => Shape::Struct(name.clone()),
        TirType::Enum(name) => Shape::Enum(name.clone()),
        _ => {
            return Err(BytecodeLowerError::UnsupportedType(
                "uncertified owned read shape".into(),
            ))
        }
    })
}

fn lower_function(
    tir_func: &TirFunction,
    bc_module: &mut BytecodeModule,
    function_ids: &HashMap<TirFunctionId, FunctionId>,
    verified: &tempra_tir::verifier::VerifiedTypes,
) -> Result<BytecodeFunction, BytecodeLowerError> {
    let params = tir_func
        .params
        .iter()
        .enumerate()
        .map(|(index, (_, ty))| map_parameter_type(tir_func, index, ty, bc_module))
        .collect::<Result<Vec<_>, _>>()?;
    let ret = map_type(&tir_func.return_type, bc_module)?;

    let mut bc_func = BytecodeFunction::new(tir_func.name.clone(), params, ret);
    bc_func.is_extern = tir_func.is_extern;
    bc_func.exclusive_slice_elements = map_exclusive_slice_elements(tir_func)?;
    bc_func.whole_place_contracts = map_whole_place_contracts(tir_func)?;
    bc_func.return_provenance = map_return_provenance(tir_func.return_provenance)?;
    bc_func.inout_params = if tir_func.inout_params.is_empty() {
        vec![false; tir_func.params.len()]
    } else {
        tir_func.inout_params.clone()
    };

    let mut lowerer = FunctionLowerer {
        tir_func,
        bc_module,
        bc_func,
        value_to_local: HashMap::new(),
        inout_sources: HashMap::new(),
        slice_sources: HashMap::new(),
        projected_slice_sources: HashMap::new(),
        slot_to_local: HashMap::new(),
        slot_types: HashMap::new(),
        value_types: HashMap::new(),
        verified_value_types: verified.functions.get(&tir_func.id),
        block_to_offset: HashMap::new(),
        jump_fixups: Vec::new(),
        current_stack: 0,
        max_stack: 0,
        first_temp_local: 0,
        function_ids,
    };

    lowerer.lower()?;
    let first_temp_local = lowerer.first_temp_local;

    let mut bc_func = lowerer.bc_func;
    // Call peephole optimizer
    crate::peephole::optimize_function(&mut bc_func, bc_module, first_temp_local);

    Ok(bc_func)
}

struct FunctionLowerer<'a> {
    tir_func: &'a TirFunction,
    bc_module: &'a mut BytecodeModule,
    bc_func: BytecodeFunction,
    value_to_local: HashMap<TirValueId, LocalId>,
    inout_sources: HashMap<TirValueId, TirSlotId>,
    slice_sources: HashMap<TirValueId, (TirSliceSource, TirValueId, TirValueId)>,
    projected_slice_sources: HashMap<TirValueId, (TirSlotId, TirValueId, TirValueId, TirValueId)>,
    slot_to_local: HashMap<TirSlotId, LocalId>,
    slot_types: HashMap<TirSlotId, BytecodeType>,
    value_types: HashMap<TirValueId, BytecodeType>,
    verified_value_types: Option<&'a HashMap<TirValueId, TirType>>,
    block_to_offset: HashMap<TirBlockId, usize>,
    jump_fixups: Vec<(usize, TirBlockId)>,
    current_stack: u32,
    max_stack: u32,
    first_temp_local: u32,
    function_ids: &'a HashMap<TirFunctionId, FunctionId>,
}

impl<'a> FunctionLowerer<'a> {
    fn lower(&mut self) -> Result<(), BytecodeLowerError> {
        // 1. Map parameters to locals (0..N)
        for (i, (val_id, ty)) in self.tir_func.params.iter().enumerate() {
            self.value_to_local.insert(*val_id, LocalId(i as u32));
            self.value_types
                .insert(*val_id, map_type(ty, self.bc_module)?);
        }
        let mut next_local = self.tir_func.params.len() as u32;

        // 2. Map TIR slots to locals and collect their types
        for block in &self.tir_func.blocks {
            for instr in &block.instrs {
                if let TirInstr::Slot(id, ty) = instr {
                    self.slot_to_local.insert(*id, LocalId(next_local));
                    self.slot_types.insert(*id, map_type(ty, self.bc_module)?);
                    next_local += 1;
                }
            }
        }

        // Verified BindInout aliases the slot to the parameter's original local.
        // LoadLocal and StoreLocal can now have ordinary value semantics without
        // an implicit raw-handle copy in the function prologue.
        for block in &self.tir_func.blocks {
            for instr in &block.instrs {
                if let TirInstr::BindInout(slot, parameter) = instr {
                    self.slot_to_local.insert(*slot, LocalId(*parameter as u32));
                }
            }
        }

        // Record exclusive source identities; never materialize their handles
        // into SSA temporary locals. Emission happens at the direct call only.
        for block in &self.tir_func.blocks {
            for instr in &block.instrs {
                if let TirInstr::BorrowInout(value, slot) = instr {
                    self.inout_sources.insert(*value, *slot);
                } else if let TirInstr::BorrowSliceInout(value, source, start, end) = instr {
                    self.slice_sources.insert(*value, (*source, *start, *end));
                } else if let TirInstr::BorrowProjectedSliceInout(value, slot, parent, start, end) =
                    instr
                {
                    self.projected_slice_sources
                        .insert(*value, (*slot, *parent, *start, *end));
                }
            }
        }

        // 3. Map all other TirValueId to temporary locals
        self.first_temp_local = next_local;
        for block in &self.tir_func.blocks {
            for instr in &block.instrs {
                if let Some(id) = get_instr_res_id(instr) {
                    self.value_to_local.entry(id).or_insert_with(|| {
                        let local = LocalId(next_local);
                        next_local += 1;
                        local
                    });
                }
            }
        }

        let mut local_types = vec![BytecodeType::Unit; next_local as usize];

        // Map params types
        for (val_id, _) in &self.tir_func.params {
            if let Some(local) = self.value_to_local.get(val_id) {
                local_types[local.0 as usize] = self.bc_func.params[local.0 as usize];
            }
        }

        // Map slot types
        for (slot_id, local) in &self.slot_to_local {
            let ty = self
                .slot_types
                .get(slot_id)
                .ok_or_else(|| BytecodeLowerError::UnknownSlot(format!("${}", slot_id.0)))?;
            local_types[local.0 as usize] = *ty;
        }

        // Map SSA values types. The verifier's typed result is authoritative;
        // lowering only falls back to local inference for constructs whose
        // static type is intentionally absent (for example a dynamic tuple
        // index).
        for block in &self.tir_func.blocks {
            for instr in &block.instrs {
                if let Some(id) = get_instr_res_id(instr) {
                    let inferred = match self.verified_value_types.and_then(|types| types.get(&id))
                    {
                        Some(ty) => map_type(ty, self.bc_module)?,
                        None => self.infer_instr_res_type(instr)?,
                    };
                    self.value_types.insert(id, inferred);
                    if let Some(local) = self.value_to_local.get(&id) {
                        local_types[local.0 as usize] = inferred;
                    }
                }
            }
        }

        self.bc_func.locals = local_types;

        // 4. Lower blocks
        for block in &self.tir_func.blocks {
            self.block_to_offset
                .insert(block.id, self.bc_func.code.len());

            for instr in &block.instrs {
                self.lower_instr(instr)?;
            }

            if let Some(term) = &block.terminator {
                self.lower_terminator(term)?;
            }
        }

        // 5. Patch jumps
        for (instr_idx, target_block) in &self.jump_fixups {
            let target_offset = self.block_to_offset.get(target_block).ok_or_else(|| {
                BytecodeLowerError::InvalidBlock(format!("^block{}", target_block.0))
            })?;

            match &mut self.bc_func.code[*instr_idx] {
                BytecodeInstr::Jump(off) => off.0 = *target_offset,
                BytecodeInstr::JumpIfFalse(off) => off.0 = *target_offset,
                _ => unreachable!(),
            }
        }

        self.bc_func.max_stack = self.max_stack;
        Ok(())
    }

    fn lower_instr(&mut self, instr: &TirInstr) -> Result<(), BytecodeLowerError> {
        match instr {
            TirInstr::Const(res, val) => {
                match val {
                    TirConst::Unit => self.emit(BytecodeInstr::ConstUnit),
                    TirConst::Bool(b) => self.emit(BytecodeInstr::ConstBool(*b)),
                    TirConst::Int64(i) => {
                        let id = self.bc_module.add_constant(BytecodeConstant::Int64(*i));
                        self.emit(BytecodeInstr::ConstI64(id));
                    }
                    TirConst::UInt64(u) => {
                        let id = self.bc_module.add_constant(BytecodeConstant::UInt64(*u));
                        self.emit(BytecodeInstr::ConstU64(id));
                    }
                    TirConst::Float64(f) => {
                        let id = self.bc_module.add_constant(BytecodeConstant::Float64(*f));
                        self.emit(BytecodeInstr::ConstF64(id));
                    }
                    TirConst::StaticArray(a) => {
                        let storage = match a {
                            TirStaticArray::Bool(v) => BytecodeStaticArray::Bool(v.clone()),
                            TirStaticArray::Int64(v) => BytecodeStaticArray::Int64(v.clone()),
                            TirStaticArray::UInt64(v) => BytecodeStaticArray::UInt64(v.clone()),
                            TirStaticArray::UInt8(v) => BytecodeStaticArray::UInt8(v.clone()),
                            TirStaticArray::Float64(v) => BytecodeStaticArray::Float64(v.clone()),
                        };
                        let id = self
                            .bc_module
                            .add_constant(BytecodeConstant::StaticArray(storage));
                        self.emit(BytecodeInstr::ConstStaticArray(id));
                    }
                    TirConst::StaticBytes(s) => {
                        let id = self
                            .bc_module
                            .add_constant(BytecodeConstant::StaticBytes(s.clone()));
                        self.emit(BytecodeInstr::ConstStaticBytes(id));
                    }
                    TirConst::String(s) => {
                        let id = self
                            .bc_module
                            .add_constant(BytecodeConstant::String(s.clone()));
                        self.emit(BytecodeInstr::ConstString(id));
                    }
                }
                self.store_res(*res)?;
            }
            TirInstr::BorrowInout(_, _)
            | TirInstr::BorrowSliceInout(_, _, _, _)
            | TirInstr::BorrowProjectedSliceInout(_, _, _, _, _) => {
                // Emitted at the callsite by load_val, not stored into a local.
            }
            TirInstr::InoutSliceGet(res, parameter, index) => {
                self.load_val(*index)?;
                self.emit(BytecodeInstr::InoutSliceGet(LocalId(*parameter as u32)));
                self.store_res(*res)?;
            }
            TirInstr::InoutSliceSet(parameter, index, value) => {
                self.load_val(*index)?;
                self.load_val(*value)?;
                self.emit(BytecodeInstr::InoutSliceSet(LocalId(*parameter as u32)));
            }
            TirInstr::BorrowReadArray(res, slot) | TirInstr::BorrowReadBytes(res, slot) => {
                let local = *self
                    .slot_to_local
                    .get(slot)
                    .ok_or_else(|| BytecodeLowerError::UnknownSlot(format!("${}", slot.0)))?;
                self.emit(if matches!(instr, TirInstr::BorrowReadBytes(_, _)) {
                    BytecodeInstr::BorrowReadBytes(local)
                } else {
                    BytecodeInstr::BorrowReadArray(local)
                });
                self.store_res(*res)?;
            }
            TirInstr::BorrowReadFieldArray(res, slot, owner, field, _)
            | TirInstr::BorrowReadFieldBytes(res, slot, owner, field, _) => {
                let local = *self
                    .slot_to_local
                    .get(slot)
                    .ok_or_else(|| BytecodeLowerError::UnknownSlot(format!("${}", slot.0)))?;
                let owner = self
                    .bc_module
                    .add_constant(BytecodeConstant::String(owner.clone()));
                let path = match field.as_slice() {
                    [name] => BytecodeConstant::String(name.clone()),
                    _ => BytecodeConstant::FieldList(field.clone()),
                };
                let field = self.bc_module.add_constant(path);
                self.emit(if matches!(instr, TirInstr::BorrowReadFieldBytes(..)) {
                    BytecodeInstr::BorrowReadFieldBytes(local, owner, field)
                } else {
                    BytecodeInstr::BorrowReadFieldArray(local, owner, field)
                });
                self.store_res(*res)?;
            }
            TirInstr::ProjectReadIndexArray(res, parent, index, suffix, _)
            | TirInstr::ProjectReadIndexBytes(res, parent, index, suffix, _) => {
                self.load_val(*parent)?;
                self.load_val(*index)?;
                let suffix = self
                    .bc_module
                    .add_constant(BytecodeConstant::FieldList(suffix.clone()));
                self.emit(if matches!(instr, TirInstr::ProjectReadIndexBytes(..)) {
                    BytecodeInstr::ProjectReadIndexBytes(suffix)
                } else {
                    BytecodeInstr::ProjectReadIndexArray(suffix)
                });
                self.store_res(*res)?;
            }
            TirInstr::ReadInoutSlice(res, parameter, start, end) => {
                self.load_val(*start)?;
                self.load_val(*end)?;
                self.emit(BytecodeInstr::ReadInoutSlice(LocalId(*parameter as u32)));
                self.store_res(*res)?;
            }
            TirInstr::InoutSliceLen(res, parameter) => {
                self.emit(BytecodeInstr::InoutSliceLen(LocalId(*parameter as u32)));
                self.store_res(*res)?;
            }
            TirInstr::Load(res, slot) => {
                let local = self
                    .slot_to_local
                    .get(slot)
                    .ok_or_else(|| BytecodeLowerError::UnknownSlot(format!("${}", slot.0)))?;
                self.emit(BytecodeInstr::LoadLocal(*local));
                self.store_res(*res)?;
            }
            TirInstr::Store(slot, val) => {
                self.load_val(*val)?;
                let local = self
                    .slot_to_local
                    .get(slot)
                    .ok_or_else(|| BytecodeLowerError::UnknownSlot(format!("${}", slot.0)))?;
                self.emit(BytecodeInstr::StoreLocal(*local));
            }
            TirInstr::Add(res, a, b) => {
                let ty = self.numeric_operand_type(*a, *b, "add")?;
                self.load_val(*a)?;
                self.load_val(*b)?;
                self.emit(match ty {
                    BytecodeType::Int64 => BytecodeInstr::AddI64,
                    BytecodeType::UInt64 => BytecodeInstr::AddU64,
                    BytecodeType::Float64 => BytecodeInstr::AddF64,
                    _ => unreachable!("numeric_operand_type only returns numeric types"),
                });
                self.store_res(*res)?;
            }
            TirInstr::Sub(res, a, b) => {
                let ty = self.numeric_operand_type(*a, *b, "sub")?;
                self.load_val(*a)?;
                self.load_val(*b)?;
                self.emit(match ty {
                    BytecodeType::Int64 => BytecodeInstr::SubI64,
                    BytecodeType::UInt64 => BytecodeInstr::SubU64,
                    BytecodeType::Float64 => BytecodeInstr::SubF64,
                    _ => unreachable!("numeric_operand_type only returns numeric types"),
                });
                self.store_res(*res)?;
            }
            TirInstr::Mul(res, a, b) => {
                let ty = self.numeric_operand_type(*a, *b, "mul")?;
                self.load_val(*a)?;
                self.load_val(*b)?;
                self.emit(match ty {
                    BytecodeType::Int64 => BytecodeInstr::MulI64,
                    BytecodeType::UInt64 => BytecodeInstr::MulU64,
                    BytecodeType::Float64 => BytecodeInstr::MulF64,
                    _ => unreachable!("numeric_operand_type only returns numeric types"),
                });
                self.store_res(*res)?;
            }
            TirInstr::Div(res, a, b) => {
                let ty = self.numeric_operand_type(*a, *b, "div")?;
                self.load_val(*a)?;
                self.load_val(*b)?;
                self.emit(match ty {
                    BytecodeType::Int64 => BytecodeInstr::DivI64,
                    BytecodeType::UInt64 => BytecodeInstr::DivU64,
                    BytecodeType::Float64 => BytecodeInstr::DivF64,
                    _ => unreachable!("numeric_operand_type only returns numeric types"),
                });
                self.store_res(*res)?;
            }
            TirInstr::Eq(res, a, b) => {
                self.load_val(*a)?;
                self.load_val(*b)?;
                self.emit(BytecodeInstr::Eq);
                self.store_res(*res)?;
            }
            TirInstr::Lt(res, a, b) => {
                let ty = self.numeric_operand_type(*a, *b, "lt")?;
                self.load_val(*a)?;
                self.load_val(*b)?;
                self.emit(match ty {
                    BytecodeType::Int64 => BytecodeInstr::LtI64,
                    BytecodeType::UInt64 => BytecodeInstr::LtU64,
                    BytecodeType::Float64 => BytecodeInstr::LtF64,
                    _ => unreachable!("numeric_operand_type only returns numeric types"),
                });
                self.store_res(*res)?;
            }
            TirInstr::Gt(res, a, b) => {
                let ty = self.numeric_operand_type(*a, *b, "gt")?;
                self.load_val(*a)?;
                self.load_val(*b)?;
                self.emit(match ty {
                    BytecodeType::Int64 => BytecodeInstr::GtI64,
                    BytecodeType::UInt64 => BytecodeInstr::GtU64,
                    BytecodeType::Float64 => BytecodeInstr::GtF64,
                    _ => unreachable!("numeric_operand_type only returns numeric types"),
                });
                self.store_res(*res)?;
            }
            TirInstr::And(res, a, b) => {
                self.load_val(*a)?;
                self.load_val(*b)?;
                self.emit(BytecodeInstr::And);
                self.store_res(*res)?;
            }
            TirInstr::Or(res, a, b) => {
                self.load_val(*a)?;
                self.load_val(*b)?;
                self.emit(BytecodeInstr::Or);
                self.store_res(*res)?;
            }
            TirInstr::Not(res, a) => {
                self.load_val(*a)?;
                self.emit(BytecodeInstr::Not);
                self.store_res(*res)?;
            }
            TirInstr::Call(res, func_id, args) => {
                for arg in args {
                    self.load_val(*arg)?;
                }

                let bytecode_func_id = self.function_ids.get(func_id).copied().ok_or(
                    BytecodeLowerError::MissingFunctionMapping {
                        caller: self.tir_func.id,
                        target: *func_id,
                    },
                )?;

                self.emit(BytecodeInstr::Call(bytecode_func_id, args.len() as u16));

                let target_ret = self
                    .bc_module
                    .functions
                    .get(bytecode_func_id.0 as usize)
                    .ok_or(BytecodeLowerError::MissingFunctionMapping {
                        caller: self.tir_func.id,
                        target: *func_id,
                    })?
                    .ret;

                if target_ret != BytecodeType::Unit {
                    self.store_res(*res)?;
                } else {
                    self.emit(BytecodeInstr::ConstUnit);
                    self.store_res(*res)?;
                }
            }
            TirInstr::Slot(_, _) | TirInstr::BindInout(_, _) => {}
            TirInstr::MakeClosureRef(res, func_id, captured_slots) => {
                let target = self.function_ids.get(func_id).copied().ok_or(
                    BytecodeLowerError::MissingFunctionMapping {
                        caller: self.tir_func.id,
                        target: *func_id,
                    },
                )?;
                let count = u16::try_from(captured_slots.len()).map_err(|_| {
                    BytecodeLowerError::UnsupportedInstr(
                        "borrowed closure capture count exceeds u16".into(),
                    )
                })?;
                for slot in captured_slots {
                    let local =
                        self.slot_to_local.get(slot).copied().ok_or_else(|| {
                            BytecodeLowerError::UnknownSlot(format!("${}", slot.0))
                        })?;
                    // A borrow handle is not a copied local value.
                    self.emit(BytecodeInstr::BorrowLocal(local));
                }
                self.emit(BytecodeInstr::MakeClosureRef(target, count));
                self.store_res(*res)?;
            }
            TirInstr::MakeClosureInout(res, func_id, captured_slots) => {
                let target = self.function_ids.get(func_id).copied().ok_or(
                    BytecodeLowerError::MissingFunctionMapping {
                        caller: self.tir_func.id,
                        target: *func_id,
                    },
                )?;
                let count = u16::try_from(captured_slots.len()).map_err(|_| {
                    BytecodeLowerError::UnsupportedInstr(
                        "borrowed closure capture count exceeds u16".into(),
                    )
                })?;
                for slot in captured_slots {
                    let local =
                        self.slot_to_local.get(slot).copied().ok_or_else(|| {
                            BytecodeLowerError::UnknownSlot(format!("${}", slot.0))
                        })?;
                    // A borrow handle is not a copied local value.
                    self.emit(BytecodeInstr::BorrowLocalMut(local));
                }
                self.emit(BytecodeInstr::MakeClosureInout(target, count));
                self.store_res(*res)?;
            }
            TirInstr::MakeClosure(res, func_id, captures) => {
                let target = self.function_ids.get(func_id).copied().ok_or(
                    BytecodeLowerError::MissingFunctionMapping {
                        caller: self.tir_func.id,
                        target: *func_id,
                    },
                )?;
                let count = u16::try_from(captures.len()).map_err(|_| {
                    BytecodeLowerError::UnsupportedInstr("closure capture count exceeds u16".into())
                })?;
                for capture in captures {
                    self.load_val(*capture)?;
                }
                self.emit(BytecodeInstr::MakeClosure(target, count));
                self.store_res(*res)?;
            }
            TirInstr::CallClosure(res, callee, args) => {
                let signature_id = match self.value_types.get(callee).copied() {
                    Some(BytecodeType::Callable(id)) => id,
                    Some(other) => {
                        return Err(BytecodeLowerError::UnsupportedInstr(format!(
                            "indirect call requires a typed callable, found {:?}",
                            other
                        )));
                    }
                    None => {
                        return Err(BytecodeLowerError::UnknownValue(format!("%{}", callee.0)));
                    }
                };
                let signature = self
                    .bc_module
                    .signatures
                    .get(signature_id.0 as usize)
                    .ok_or_else(|| {
                        BytecodeLowerError::UnsupportedInstr(format!(
                            "missing callable signature #{}",
                            signature_id.0
                        ))
                    })?;
                if args.len() != signature.params.len() {
                    return Err(BytecodeLowerError::UnsupportedInstr(format!(
                        "indirect call arity mismatch: expected {}, found {}",
                        signature.params.len(),
                        args.len()
                    )));
                }
                let returns_value = signature.ret != BytecodeType::Unit;
                let argc = u16::try_from(args.len()).map_err(|_| {
                    BytecodeLowerError::UnsupportedInstr(
                        "closure argument count exceeds u16".into(),
                    )
                })?;
                // Stack contract: callable first, then arguments left-to-right.
                self.load_val(*callee)?;
                for arg in args {
                    self.load_val(*arg)?;
                }
                self.emit(BytecodeInstr::CallClosure(signature_id, argc));
                if !returns_value {
                    // Like static Call, TIR always defines a result, even for Unit.
                    self.emit(BytecodeInstr::ConstUnit);
                }
                self.store_res(*res)?;
            }
            TirInstr::Make(res, ty, variant, args) => {
                for arg in args {
                    self.load_val(*arg)?;
                }
                match ty {
                    TirType::Array(_) => {
                        self.emit(BytecodeInstr::MakeArray(args.len() as u16));
                    }
                    TirType::Tuple(_) => {
                        self.emit(BytecodeInstr::MakeTuple(args.len() as u16));
                    }
                    _ => {
                        let enum_name = match ty {
                            tempra_tir::ir::TirType::Option(_) => "Option",
                            tempra_tir::ir::TirType::Result(_, _) => "Result",
                            TirType::Enum(name) => name.as_str(),
                            _ => "Enum",
                        };
                        let enum_id = self
                            .bc_module
                            .add_constant(BytecodeConstant::String(enum_name.to_string()));
                        let variant_id = self.bc_module.add_constant(BytecodeConstant::String(
                            variant.clone().unwrap_or_else(|| "Unknown".to_string()),
                        ));
                        self.emit(BytecodeInstr::MakeEnum(
                            enum_id,
                            variant_id,
                            args.len() as u16,
                        ));
                    }
                }
                self.store_res(*res)?;
            }
            TirInstr::MakeStruct(res, name, fields) => {
                let name_id = self
                    .bc_module
                    .add_constant(BytecodeConstant::String(name.clone()));
                let mut field_names = Vec::new();
                for (fname, val) in fields {
                    self.load_val(*val)?;
                    field_names.push(fname.clone());
                }
                let fields_id = self
                    .bc_module
                    .add_constant(BytecodeConstant::FieldList(field_names));
                self.emit(BytecodeInstr::MakeStruct(
                    name_id,
                    fields_id,
                    fields.len() as u16,
                ));
                self.store_res(*res)?;
            }
            TirInstr::Get(res, target, key) => {
                self.load_val(*target)?;
                match key {
                    tempra_tir::ir::TirKey::Field(f) => {
                        let field_id = self
                            .bc_module
                            .add_constant(BytecodeConstant::String(f.clone()));
                        self.emit(BytecodeInstr::GetField(field_id));
                    }
                    tempra_tir::ir::TirKey::Index(idx) => {
                        let idx_id = self
                            .bc_module
                            .add_constant(BytecodeConstant::Int64(*idx as i64));
                        self.emit(BytecodeInstr::ConstI64(idx_id));
                        self.emit(BytecodeInstr::GetIndex);
                    }
                }
                self.store_res(*res)?;
            }
            TirInstr::Set(res, target, key, val) => {
                self.load_val(*target)?;
                self.load_val(*val)?;
                if let tempra_tir::ir::TirKey::Field(f) = key {
                    let field_id = self
                        .bc_module
                        .add_constant(BytecodeConstant::String(f.clone()));
                    self.emit(BytecodeInstr::SetField(field_id));
                } else {
                    return Err(BytecodeLowerError::UnsupportedInstr(
                        "Set with non-field key".into(),
                    ));
                }
                self.store_res(*res)?;
            }
            TirInstr::Tag(res, target) => {
                self.load_val(*target)?;
                self.emit(BytecodeInstr::Tag);
                self.store_res(*res)?;
            }
            TirInstr::Unwrap(res, target, variant, idx) => {
                self.load_val(*target)?;
                let variant_id = self
                    .bc_module
                    .add_constant(BytecodeConstant::String(variant.clone()));
                self.emit(BytecodeInstr::Unwrap(variant_id, *idx));
                self.store_res(*res)?;
            }
            TirInstr::StringScalarAt(res, obj, idx) => {
                self.load_val(*obj)?;
                self.load_val(*idx)?;
                self.emit(BytecodeInstr::StringScalarAt);
                self.store_res(*res)?;
            }
            TirInstr::GetIndex(res, obj, idx) => {
                self.load_val(*obj)?;
                self.load_val(*idx)?;
                self.emit(BytecodeInstr::GetIndex);
                self.store_res(*res)?;
            }
            TirInstr::Slice(res, obj, start, end) => {
                self.load_val(*obj)?;
                self.load_val(*start)?;
                self.load_val(*end)?;
                self.emit(BytecodeInstr::Slice);
                self.store_res(*res)?;
            }
            TirInstr::Len(res, obj) => {
                self.load_val(*obj)?;
                self.emit(BytecodeInstr::Len);
                self.store_res(*res)?;
            }
            TirInstr::Size(res, obj) => {
                self.load_val(*obj)?;
                self.emit(BytecodeInstr::Size);
                self.store_res(*res)?;
            }
            TirInstr::Bytes(res, obj) => {
                self.load_val(*obj)?;
                self.emit(BytecodeInstr::Bytes);
                self.store_res(*res)?;
            }
            TirInstr::ArrayPush(res, arr, val) => {
                self.load_val(*arr)?;
                self.load_val(*val)?;
                self.emit(BytecodeInstr::ArrayPush);
                self.store_res(*res)?;
            }
        }

        Ok(())
    }

    fn lower_terminator(&mut self, term: &TirTerminator) -> Result<(), BytecodeLowerError> {
        match term {
            TirTerminator::Ret(val) => {
                if let Some(id) = val {
                    self.load_val(*id)?;
                }
                self.emit(BytecodeInstr::Return);
            }
            TirTerminator::Br(target) => {
                let idx = self.bc_func.code.len();
                self.emit(BytecodeInstr::Jump(InstrOffset(0)));
                self.jump_fixups.push((idx, *target));
            }
            TirTerminator::CondBr(cond, t_target, f_target) => {
                self.load_val(*cond)?;
                let jf_idx = self.bc_func.code.len();
                self.emit(BytecodeInstr::JumpIfFalse(InstrOffset(0)));
                self.jump_fixups.push((jf_idx, *f_target));

                let j_idx = self.bc_func.code.len();
                self.emit(BytecodeInstr::Jump(InstrOffset(0)));
                self.jump_fixups.push((j_idx, *t_target));
            }
            TirTerminator::Unreachable => {
                self.emit(BytecodeInstr::Unreachable);
            }
        }
        Ok(())
    }

    fn load_val(&mut self, id: TirValueId) -> Result<(), BytecodeLowerError> {
        if let Some((slot, parent, start, end)) = self.projected_slice_sources.get(&id).copied() {
            let local = *self
                .slot_to_local
                .get(&slot)
                .ok_or_else(|| BytecodeLowerError::UnknownSlot(format!("${}", slot.0)))?;
            self.load_val(parent)?;
            self.load_val(start)?;
            self.load_val(end)?;
            self.emit(BytecodeInstr::BorrowProjectedSliceMut(local));
            return Ok(());
        }
        if let Some((source, start, end)) = self.slice_sources.get(&id).copied() {
            let local = match source {
                TirSliceSource::Owner(slot) => *self
                    .slot_to_local
                    .get(&slot)
                    .ok_or_else(|| BytecodeLowerError::UnknownSlot(format!("${}", slot.0)))?,
                TirSliceSource::Parameter(index) => LocalId(index as u32),
                TirSliceSource::Static => {
                    return Err(BytecodeLowerError::UnsupportedInstr(
                        "static storage cannot be exclusively borrowed".into(),
                    ))
                }
            };
            self.load_val(start)?;
            self.load_val(end)?;
            self.emit(BytecodeInstr::BorrowSliceMut(local));
            return Ok(());
        }
        if let Some(slot) = self.inout_sources.get(&id) {
            let local = *self
                .slot_to_local
                .get(slot)
                .ok_or_else(|| BytecodeLowerError::UnknownSlot(format!("${}", slot.0)))?;
            self.emit(BytecodeInstr::BorrowLocalMut(local));
            return Ok(());
        }
        let local = self
            .value_to_local
            .get(&id)
            .ok_or_else(|| BytecodeLowerError::UnknownValue(format!("%{}", id.0)))?;
        self.emit(BytecodeInstr::LoadLocal(*local));
        Ok(())
    }

    fn store_res(&mut self, id: TirValueId) -> Result<(), BytecodeLowerError> {
        let local = self
            .value_to_local
            .get(&id)
            .ok_or_else(|| BytecodeLowerError::UnknownValue(format!("%{}", id.0)))?;
        self.emit(BytecodeInstr::StoreLocal(*local));
        Ok(())
    }

    fn emit(&mut self, instr: BytecodeInstr) {
        if let Ok(effect) = stack_effect(&instr, self.bc_module, &self.bc_func) {
            self.current_stack =
                (self.current_stack as i32 - effect.pops as i32 + effect.pushes as i32) as u32;
        }
        if self.current_stack > self.max_stack {
            self.max_stack = self.current_stack;
        }
        self.bc_func.code.push(instr);
    }

    fn numeric_operand_type(
        &self,
        left: TirValueId,
        right: TirValueId,
        operation: &'static str,
    ) -> Result<BytecodeType, BytecodeLowerError> {
        let left_ty = self
            .value_types
            .get(&left)
            .copied()
            .ok_or_else(|| BytecodeLowerError::UnknownValue(format!("%{}", left.0)))?;
        let right_ty = self
            .value_types
            .get(&right)
            .copied()
            .ok_or_else(|| BytecodeLowerError::UnknownValue(format!("%{}", right.0)))?;
        if left_ty != right_ty {
            return Err(BytecodeLowerError::NumericTypeMismatch {
                operation,
                left: left_ty,
                right: right_ty,
            });
        }
        match left_ty {
            BytecodeType::Int64 | BytecodeType::UInt64 | BytecodeType::Float64 => Ok(left_ty),
            other => Err(BytecodeLowerError::UnsupportedNumericType {
                operation,
                actual: other,
            }),
        }
    }

    fn infer_instr_res_type(&self, instr: &TirInstr) -> Result<BytecodeType, BytecodeLowerError> {
        match instr {
            TirInstr::Const(_, val) => match val {
                TirConst::Unit => Ok(BytecodeType::Unit),
                TirConst::Bool(_) => Ok(BytecodeType::Bool),
                TirConst::Int64(_) => Ok(BytecodeType::Int64),
                TirConst::UInt64(_) => Ok(BytecodeType::UInt64),
                TirConst::Float64(_) => Ok(BytecodeType::Float64),
                TirConst::String(_) => Ok(BytecodeType::String),
                TirConst::StaticBytes(_) | TirConst::StaticArray(_) => Ok(BytecodeType::ReadSlice),
            },
            TirInstr::Load(_, slot_id) | TirInstr::BorrowInout(_, slot_id) => self
                .slot_types
                .get(slot_id)
                .cloned()
                .ok_or_else(|| BytecodeLowerError::UnknownSlot(format!("${}", slot_id.0))),
            TirInstr::Add(_, left, right)
            | TirInstr::Sub(_, left, right)
            | TirInstr::Mul(_, left, right)
            | TirInstr::Div(_, left, right) => {
                self.numeric_operand_type(*left, *right, "arithmetic")
            }
            TirInstr::Eq(_, _, _)
            | TirInstr::Lt(_, _, _)
            | TirInstr::Gt(_, _, _)
            | TirInstr::And(_, _, _)
            | TirInstr::Or(_, _, _)
            | TirInstr::Not(_, _) => Ok(BytecodeType::Bool),
            TirInstr::Call(_, func_id, _) => {
                let bytecode_id = self.function_ids.get(func_id).copied().ok_or(
                    BytecodeLowerError::MissingFunctionMapping {
                        caller: self.tir_func.id,
                        target: *func_id,
                    },
                )?;
                let target = self.bc_module.functions.get(bytecode_id.0 as usize).ok_or(
                    BytecodeLowerError::MissingFunctionMapping {
                        caller: self.tir_func.id,
                        target: *func_id,
                    },
                )?;
                Ok(target.ret)
            }
            TirInstr::Make(_, _, _, _) => Ok(BytecodeType::Any),
            TirInstr::MakeStruct(_, _, _) => Ok(BytecodeType::Any),
            TirInstr::Get(_, _, _) => Ok(BytecodeType::Any),
            TirInstr::Set(_, _, _, _) => Ok(BytecodeType::Any),
            TirInstr::Tag(_, _) => Ok(BytecodeType::String),
            TirInstr::Unwrap(_, _, _, _) => Ok(BytecodeType::Any),
            TirInstr::GetIndex(_, _, _) => Ok(BytecodeType::Any),
            TirInstr::StringScalarAt(_, _, _) => Ok(BytecodeType::String),
            TirInstr::Slice(_, _, _, _)
            | TirInstr::ReadInoutSlice(_, _, _, _)
            | TirInstr::BorrowReadArray(_, _)
            | TirInstr::BorrowReadBytes(_, _)
            | TirInstr::BorrowReadFieldArray(_, _, _, _, _)
            | TirInstr::BorrowReadFieldBytes(_, _, _, _, _)
            | TirInstr::ProjectReadIndexArray(_, _, _, _, _)
            | TirInstr::ProjectReadIndexBytes(_, _, _, _, _) => Ok(BytecodeType::ReadSlice),
            TirInstr::Len(_, _) => Ok(BytecodeType::Int64),
            TirInstr::Size(_, _) => Ok(BytecodeType::Int64),
            TirInstr::Bytes(_, _) => Ok(BytecodeType::ReadSlice),
            TirInstr::ArrayPush(_, _, _) => Ok(BytecodeType::Any),
            _ => Err(BytecodeLowerError::UnsupportedInstr(format!(
                "Cannot infer type for {:?}",
                instr
            ))),
        }
    }
}

fn get_instr_res_id(instr: &TirInstr) -> Option<TirValueId> {
    match instr {
        TirInstr::Const(id, _) => Some(*id),
        TirInstr::Load(id, _)
        | TirInstr::BorrowInout(id, _)
        | TirInstr::BorrowSliceInout(id, _, _, _)
        | TirInstr::BorrowProjectedSliceInout(id, _, _, _, _)
        | TirInstr::InoutSliceGet(id, _, _)
        | TirInstr::InoutSliceLen(id, _) => Some(*id),
        TirInstr::Add(id, _, _)
        | TirInstr::Sub(id, _, _)
        | TirInstr::Mul(id, _, _)
        | TirInstr::Div(id, _, _)
        | TirInstr::Eq(id, _, _)
        | TirInstr::Lt(id, _, _)
        | TirInstr::Gt(id, _, _)
        | TirInstr::And(id, _, _)
        | TirInstr::Or(id, _, _)
        | TirInstr::Not(id, _)
        | TirInstr::Call(id, _, _)
        | TirInstr::MakeClosure(id, _, _)
        | TirInstr::MakeClosureRef(id, _, _)
        | TirInstr::MakeClosureInout(id, _, _)
        | TirInstr::CallClosure(id, _, _) => Some(*id),
        TirInstr::Make(id, _, _, _)
        | TirInstr::MakeStruct(id, _, _)
        | TirInstr::Get(id, _, _)
        | TirInstr::Set(id, _, _, _)
        | TirInstr::Tag(id, _)
        | TirInstr::Unwrap(id, _, _, _)
        | TirInstr::GetIndex(id, _, _)
        | TirInstr::StringScalarAt(id, _, _)
        | TirInstr::ReadInoutSlice(id, _, _, _)
        | TirInstr::BorrowReadArray(id, _)
        | TirInstr::BorrowReadBytes(id, _)
        | TirInstr::BorrowReadFieldArray(id, _, _, _, _)
        | TirInstr::BorrowReadFieldBytes(id, _, _, _, _)
        | TirInstr::ProjectReadIndexArray(id, _, _, _, _)
        | TirInstr::ProjectReadIndexBytes(id, _, _, _, _)
        | TirInstr::Slice(id, _, _, _)
        | TirInstr::Len(id, _)
        | TirInstr::Size(id, _)
        | TirInstr::Bytes(id, _)
        | TirInstr::ArrayPush(id, _, _) => Some(*id),
        _ => None,
    }
}

/// Intern a TIR type using stable, structural first-use order.
fn intern_tir_type(
    ty: &TirType,
    module: &mut BytecodeModule,
) -> Result<BytecodeType, BytecodeLowerError> {
    if let TirType::Function(params, ret) = ty {
        let params = params
            .iter()
            .map(|param| intern_tir_type(param, module))
            .collect::<Result<Vec<_>, _>>()?;
        let ret = intern_tir_type(ret, module)?;
        return Ok(BytecodeType::Callable(
            module.intern_signature(BytecodeSignature { params, ret }),
        ));
    }
    map_type(ty, module)
}

/// Preserve the verified element type independently of the descriptor stack type.
fn map_exclusive_slice_elements(
    function: &TirFunction,
) -> Result<
    std::collections::BTreeMap<u32, tempra_bytecode::owned_layout::OwnedReadShape>,
    BytecodeLowerError,
> {
    let mut elements = std::collections::BTreeMap::new();
    for (index, (_, ty)) in function.params.iter().enumerate() {
        if function.inout_params.get(index).copied().unwrap_or(false) {
            if let TirType::Slice(inner) = ty {
                let element = map_owned_shape(inner)?;
                if element.exclusive_element_type().is_none() {
                    return Err(BytecodeLowerError::UnsupportedType(
                        "uncertified exclusive slice element".into(),
                    ));
                }
                elements.insert(index as u32, element);
            }
        }
    }
    Ok(elements)
}

/// Preserve full contracts for erased, owned whole-place parameters.
fn map_whole_place_contracts(
    function: &TirFunction,
) -> Result<
    std::collections::BTreeMap<u32, tempra_bytecode::owned_layout::OwnedReadShape>,
    BytecodeLowerError,
> {
    let mut contracts = std::collections::BTreeMap::new();
    for (index, (_, ty)) in function.params.iter().enumerate() {
        if function.inout_params.get(index).copied().unwrap_or(false)
            && matches!(
                ty,
                TirType::Array(_)
                    | TirType::Tuple(_)
                    | TirType::Option(_)
                    | TirType::Result(_, _)
                    | TirType::Struct(_)
                    | TirType::Enum(_)
            )
        {
            contracts.insert(index as u32, map_owned_shape(ty)?);
        }
    }
    Ok(contracts)
}

/// Map only previously interned callable signatures; never assign an ID here.
fn map_parameter_type(
    function: &TirFunction,
    index: usize,
    ty: &TirType,
    module: &BytecodeModule,
) -> Result<BytecodeType, BytecodeLowerError> {
    if function.inout_params.get(index).copied().unwrap_or(false) && matches!(ty, TirType::Slice(_))
    {
        Ok(BytecodeType::ExclusiveSlice)
    } else {
        map_type(ty, module)
    }
}

fn map_type(ty: &TirType, module: &BytecodeModule) -> Result<BytecodeType, BytecodeLowerError> {
    match ty {
        TirType::Unit => Ok(BytecodeType::Unit),
        TirType::Bool => Ok(BytecodeType::Bool),
        TirType::Int64 => Ok(BytecodeType::Int64),
        TirType::UInt64 => Ok(BytecodeType::UInt64),
        TirType::Float64 => Ok(BytecodeType::Float64),
        TirType::String => Ok(BytecodeType::String),
        TirType::Result(_, _) => Ok(BytecodeType::Any),
        TirType::Option(_) => Ok(BytecodeType::Any),
        TirType::Array(_) => Ok(BytecodeType::Any),
        TirType::Slice(_) => Ok(BytecodeType::ReadSlice),
        TirType::Tuple(_) => Ok(BytecodeType::Any),
        TirType::Struct(_) => Ok(BytecodeType::Any),
        TirType::Enum(_) => Ok(BytecodeType::Any),
        TirType::UInt8 => Ok(BytecodeType::UInt8),
        TirType::Function(params, ret) => {
            let mapped_params = params
                .iter()
                .map(|param| map_type(param, module))
                .collect::<Result<Vec<_>, _>>()?;
            let mapped_ret = map_type(ret, module)?;
            let signature = BytecodeSignature {
                params: mapped_params,
                ret: mapped_ret,
            };
            let index = module
                .signatures
                .iter()
                .position(|known| known == &signature)
                .ok_or_else(|| {
                    BytecodeLowerError::UnsupportedType(format!(
                        "callable signature was not interned: {:?}",
                        ty
                    ))
                })?;
            let id = u32::try_from(index).map_err(|_| {
                BytecodeLowerError::UnsupportedType("too many callable signatures".into())
            })?;
            Ok(BytecodeType::Callable(SignatureId(id)))
        }
        _ => Err(BytecodeLowerError::UnsupportedType(format!("{:?}", ty))),
    }
}

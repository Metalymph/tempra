use crate::lower::lower_tir_module;
use tempra_bytecode::disasm::disassemble_module;
use tempra_bytecode::verify::verify_module;
use tempra_tir::ir::*;

#[test]
fn test_lower_const_return_i64() {
    let mut module = TirModule::default();
    let mut func = TirFunction {
        id: TirFunctionId(0),
        name: "main".into(),
        params: vec![],
        return_type: TirType::Int64,
        blocks: vec![],
        next_value_id: 0,
        next_block_id: 0,
        next_slot_id: 0,
        debug_slots: Default::default(),
        is_extern: false,
        inout_params: Vec::new(),
        return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
    };

    let b0 = TirBlockId(0);
    let v0 = TirValueId(0);
    let block = TirBlock {
        id: b0,
        instrs: vec![TirInstr::Const(v0, TirConst::Int64(42))],
        terminator: Some(TirTerminator::Ret(Some(v0))),
    };
    func.blocks.push(block);
    module.functions.push(func);

    let bc_module = lower_tir_module(&module).unwrap();
    verify_module(&bc_module).unwrap();
    let disasm = disassemble_module(&bc_module);

    assert!(disasm.contains("ConstI64 #0"));
    assert!(!disasm.contains("StoreLocal $0")); // Optimized away
    assert!(!disasm.contains("LoadLocal $0")); // Optimized away
    assert!(disasm.contains("Return"));
}

#[test]
fn test_lower_add_i64() {
    let mut module = TirModule::default();
    let mut func = TirFunction {
        id: TirFunctionId(0),
        name: "add".into(),
        params: vec![
            (TirValueId(0), TirType::Int64),
            (TirValueId(1), TirType::Int64),
        ],
        return_type: TirType::Int64,
        blocks: vec![],
        next_value_id: 3,
        next_block_id: 0,
        next_slot_id: 0,
        debug_slots: Default::default(),
        is_extern: false,
        inout_params: Vec::new(),
        return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
    };

    let b0 = TirBlockId(0);
    let v2 = TirValueId(2);
    let block = TirBlock {
        id: b0,
        instrs: vec![TirInstr::Add(v2, TirValueId(0), TirValueId(1))],
        terminator: Some(TirTerminator::Ret(Some(v2))),
    };
    func.blocks.push(block);
    module.functions.push(func);
    let bc_module = lower_tir_module(&module).unwrap();
    verify_module(&bc_module).unwrap();
    let disasm = disassemble_module(&bc_module);

    assert!(disasm.contains("AddI64LL $0 $1"));
    assert!(!disasm.contains("StoreLocal $2")); // Optimized away
    assert!(!disasm.contains("LoadLocal $2")); // Optimized away
    assert!(disasm.contains("Return"));
}

#[test]
fn test_lower_if_condbr() {
    let mut module = TirModule::default();
    let mut func = TirFunction {
        id: TirFunctionId(0),
        name: "test_if".into(),
        params: vec![(TirValueId(0), TirType::Bool)],
        return_type: TirType::Int64,
        blocks: vec![],
        next_value_id: 3,
        next_block_id: 3,
        next_slot_id: 0,
        debug_slots: Default::default(),
        is_extern: false,
        inout_params: Vec::new(),
        return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
    };

    // Block 0: CondBr %0, B1, B2
    func.blocks.push(TirBlock {
        id: TirBlockId(0),
        instrs: vec![],
        terminator: Some(TirTerminator::CondBr(
            TirValueId(0),
            TirBlockId(1),
            TirBlockId(2),
        )),
    });

    // Block 1: Ret 1
    let v1 = TirValueId(1);
    func.blocks.push(TirBlock {
        id: TirBlockId(1),
        instrs: vec![TirInstr::Const(v1, TirConst::Int64(1))],
        terminator: Some(TirTerminator::Ret(Some(v1))),
    });

    // Block 2: Ret 2
    let v2 = TirValueId(2);
    func.blocks.push(TirBlock {
        id: TirBlockId(2),
        instrs: vec![TirInstr::Const(v2, TirConst::Int64(2))],
        terminator: Some(TirTerminator::Ret(Some(v2))),
    });

    module.functions.push(func);
    let bc_module = lower_tir_module(&module).unwrap();
    verify_module(&bc_module).unwrap();
    let disasm = disassemble_module(&bc_module);

    // Verify jumps are patched
    assert!(disasm.contains("JumpIfFalse"));
    assert!(disasm.contains("Jump"));
    // Block 1 starts at some offset, Block 2 at another.
    // JumpIfFalse should point to Block 2.
}

#[test]
fn test_unsupported_make_error() {
    let mut module = TirModule::default();
    module
        .owned_enum_layouts
        .insert("Foo".into(), [("Bar".into(), vec![])].into());
    let mut func = TirFunction {
        id: TirFunctionId(0),
        name: "bad".into(),
        params: vec![],
        return_type: TirType::Unit,
        blocks: vec![],
        next_value_id: 2,
        next_block_id: 1,
        next_slot_id: 0,
        debug_slots: Default::default(),
        is_extern: false,
        inout_params: Vec::new(),
        return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
    };

    // Non-field Set remains unsupported; tuple/index reads lower through GetIndex.
    func.blocks.push(TirBlock {
        id: TirBlockId(0),
        instrs: vec![
            TirInstr::Make(
                TirValueId(0),
                TirType::Enum("Foo".into()),
                Some("Bar".into()),
                vec![],
            ),
            TirInstr::Set(
                TirValueId(1),
                TirValueId(0),
                TirKey::Index(0),
                TirValueId(0),
            ),
        ],
        terminator: Some(TirTerminator::Ret(None)),
    });
    module.functions.push(func);

    tempra_tir::verifier::verify_module(&module).unwrap();
    let result = lower_tir_module(&module);
    assert!(matches!(
        result,
        Err(crate::error::BytecodeLowerError::UnsupportedInstr(message))
            if message == "Set with non-field key"
    ));
}

#[test]
fn test_lower_make_tuple() {
    let mut module = TirModule::default();
    let mut func = TirFunction {
        id: TirFunctionId(0),
        name: "tuple".into(),
        params: vec![],
        return_type: TirType::Tuple(vec![TirType::Int64, TirType::Int64]),
        blocks: vec![],
        next_value_id: 3,
        next_block_id: 1,
        next_slot_id: 0,
        debug_slots: Default::default(),
        is_extern: false,
        inout_params: Vec::new(),
        return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
    };

    func.blocks.push(TirBlock {
        id: TirBlockId(0),
        instrs: vec![
            TirInstr::Const(TirValueId(0), TirConst::Int64(1)),
            TirInstr::Const(TirValueId(1), TirConst::Int64(2)),
            TirInstr::Make(
                TirValueId(2),
                TirType::Tuple(vec![TirType::Int64, TirType::Int64]),
                None,
                vec![TirValueId(0), TirValueId(1)],
            ),
        ],
        terminator: Some(TirTerminator::Ret(Some(TirValueId(2)))),
    });
    module.functions.push(func);

    let bc_module = lower_tir_module(&module).unwrap();
    verify_module(&bc_module).unwrap();
    let disasm = disassemble_module(&bc_module);
    assert!(disasm.contains("MakeTuple 2"));
}

#[test]
fn test_peephole_preserves_user_slots() {
    let mut module = TirModule::default();
    let mut func = TirFunction {
        id: TirFunctionId(0),
        name: "test".into(),
        params: vec![],
        return_type: TirType::Unit,
        blocks: vec![],
        next_value_id: 3,
        next_block_id: 1,
        next_slot_id: 1,
        debug_slots: Default::default(),
        is_extern: false,
        inout_params: Vec::new(),
        return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
    };

    let s0 = TirSlotId(0);
    let v0 = TirValueId(0);
    let v1 = TirValueId(1);

    func.blocks.push(TirBlock {
        id: TirBlockId(0),
        instrs: vec![
            TirInstr::Slot(s0, TirType::Int64),
            TirInstr::Const(v0, TirConst::Int64(10)),
            TirInstr::Store(s0, v0),
            TirInstr::Load(v1, s0),
        ],
        terminator: Some(TirTerminator::Ret(None)),
    });
    module.functions.push(func);

    let bc_module = lower_tir_module(&module).unwrap();
    let disasm = disassemble_module(&bc_module);

    // Slots are NOT optimized away because they are user-visible
    assert!(disasm.contains("StoreLocal $0"));
    assert!(disasm.contains("LoadLocal $0"));
}

#[test]
fn test_peephole_fuses_superinstructions() {
    use crate::lower_tir_module;
    use tempra_bytecode::disasm::disassemble_module;
    use tempra_bytecode::verify::verify_module;

    let mut module = TirModule::default();
    let mut func = TirFunction {
        id: TirFunctionId(0),
        name: "test_fusion".into(),
        params: vec![
            (TirValueId(0), TirType::Int64),
            (TirValueId(1), TirType::Int64),
        ],
        return_type: TirType::Int64,
        blocks: vec![],
        next_value_id: 3,
        next_block_id: 1,
        next_slot_id: 0,
        debug_slots: Default::default(),
        is_extern: false,
        inout_params: Vec::new(),
        return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
    };

    // v2 = v0 + v1
    // v3 = 10
    // v4 = v2 + v3
    let v0 = TirValueId(0);
    let v1 = TirValueId(1);
    let v2 = TirValueId(2);
    let v3 = TirValueId(3);
    let v4 = TirValueId(4);

    func.blocks.push(TirBlock {
        id: TirBlockId(0),
        instrs: vec![
            TirInstr::Add(v2, v0, v1),
            TirInstr::Const(v3, TirConst::Int64(10)),
            TirInstr::Add(v4, v2, v3),
        ],
        terminator: Some(TirTerminator::Ret(Some(v4))),
    });
    func.next_value_id = 5;

    module.functions.push(func);
    let bc_module = lower_tir_module(&module).unwrap();
    verify_module(&bc_module).unwrap();
    let disasm = disassemble_module(&bc_module);

    println!("{}", disasm);

    // Should contain superinstructions
    assert!(disasm.contains("AddI64LL"));
    assert!(disasm.contains("AddI64LC"));
}

fn returning_i64_function(id: usize, name: &str, value: i64) -> TirFunction {
    TirFunction {
        id: TirFunctionId(id),
        name: name.to_string(),
        params: vec![],
        return_type: TirType::Int64,
        blocks: vec![TirBlock {
            id: TirBlockId(0),
            instrs: vec![TirInstr::Const(TirValueId(0), TirConst::Int64(value))],
            terminator: Some(TirTerminator::Ret(Some(TirValueId(0)))),
        }],
        next_value_id: 1,
        next_block_id: 1,
        next_slot_id: 0,
        debug_slots: Default::default(),
        is_extern: false,
        inout_params: Vec::new(),
        return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
    }
}

fn calling_function(id: usize, name: &str, target: usize) -> TirFunction {
    TirFunction {
        id: TirFunctionId(id),
        name: name.to_string(),
        params: vec![],
        return_type: TirType::Int64,
        blocks: vec![TirBlock {
            id: TirBlockId(0),
            instrs: vec![TirInstr::Call(TirValueId(0), TirFunctionId(target), vec![])],
            terminator: Some(TirTerminator::Ret(Some(TirValueId(0)))),
        }],
        next_value_id: 1,
        next_block_id: 1,
        next_slot_id: 0,
        debug_slots: Default::default(),
        is_extern: false,
        inout_params: Vec::new(),
        return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
    }
}

#[test]
fn call_mapping_is_independent_of_physical_tir_order() {
    let module = TirModule {
        owned_struct_layouts: Default::default(),
        owned_enum_layouts: Default::default(),
        functions: vec![
            calling_function(0, "main", 1),
            returning_i64_function(2, "wrong", 0),
            returning_i64_function(1, "target", 41),
        ],
    };

    let bytecode = lower_tir_module(&module).unwrap();
    verify_module(&bytecode).unwrap();

    assert_eq!(
        bytecode
            .functions
            .iter()
            .map(|function| function.name.as_str())
            .collect::<Vec<_>>(),
        vec!["main", "target", "wrong"]
    );
    assert!(bytecode.functions[0].code.iter().any(|instruction| {
        matches!(
            instruction,
            tempra_bytecode::BytecodeInstr::Call(tempra_bytecode::function::FunctionId(1), 0)
        )
    }));
}

#[test]
fn duplicate_tir_function_id_is_rejected() {
    let module = TirModule {
        owned_struct_layouts: Default::default(),
        owned_enum_layouts: Default::default(),
        functions: vec![
            returning_i64_function(1, "first", 1),
            returning_i64_function(1, "second", 2),
        ],
    };

    assert!(matches!(
        lower_tir_module(&module),
        Err(crate::error::BytecodeLowerError::DuplicateTirFunctionId {
            function: TirFunctionId(1)
        })
    ));
}

#[test]
fn missing_tir_function_mapping_is_rejected_before_emission() {
    let module = TirModule {
        owned_struct_layouts: Default::default(),
        owned_enum_layouts: Default::default(),
        functions: vec![calling_function(3, "caller", 99)],
    };

    match lower_tir_module(&module) {
        Err(crate::error::BytecodeLowerError::TirVerification(message)) => {
            assert!(
                message.contains("FunctionNotFound"),
                "expected verifier function error, got {message}"
            );
        }
        other => panic!("expected TIR verification failure, got {other:?}"),
    }
}

fn lower_numeric_binary(
    operand_type: TirType,
    result_type: TirType,
    instruction: fn(TirValueId, TirValueId, TirValueId) -> TirInstr,
) -> tempra_bytecode::bytecode::BytecodeModule {
    let module = TirModule {
        owned_struct_layouts: Default::default(),
        owned_enum_layouts: Default::default(),
        functions: vec![TirFunction {
            id: TirFunctionId(0),
            name: "numeric".into(),
            params: vec![
                (TirValueId(0), operand_type.clone()),
                (TirValueId(1), operand_type),
            ],
            return_type: result_type,
            blocks: vec![TirBlock {
                id: TirBlockId(0),
                instrs: vec![instruction(TirValueId(2), TirValueId(0), TirValueId(1))],
                terminator: Some(TirTerminator::Ret(Some(TirValueId(2)))),
            }],
            next_value_id: 3,
            next_block_id: 1,
            next_slot_id: 0,
            debug_slots: Default::default(),
            is_extern: false,
            inout_params: Vec::new(),
            return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
        }],
    };
    let bytecode = lower_tir_module(&module).unwrap();
    verify_module(&bytecode).unwrap();
    bytecode
}

fn assert_numeric_opcode(
    operand_type: TirType,
    result_type: TirType,
    instruction: fn(TirValueId, TirValueId, TirValueId) -> TirInstr,
    expected: tempra_bytecode::opcode::BytecodeInstr,
    forbidden: &[tempra_bytecode::opcode::BytecodeInstr],
) {
    let bytecode = lower_numeric_binary(operand_type, result_type, instruction);
    let code = &bytecode.functions[0].code;
    // The peephole pass may fuse `LoadLocal a; LoadLocal b; AddI64` into the
    // `AddI64LL` superinstruction, which still proves the Int64 opcode was
    // selected. No fused variants exist for the other numeric opcodes.
    let present = code.iter().any(|instr| match (instr, &expected) {
        (
            tempra_bytecode::opcode::BytecodeInstr::AddI64LL(..),
            tempra_bytecode::opcode::BytecodeInstr::AddI64,
        ) => true,
        (instr, expected) => instr == expected,
    });
    assert!(
        present,
        "expected {expected:?} in lowered code, got {code:?}"
    );
    for instr in forbidden {
        assert!(
            !code.contains(instr),
            "numeric lowering must not contain {instr:?}: {code:?}"
        );
    }
}

#[test]
fn numeric_bytecode_opcodes_are_selected_from_verified_operand_types() {
    use tempra_bytecode::opcode::BytecodeInstr;

    for (operand_type, result_type, add, sub, mul, div) in [
        (
            TirType::Int64,
            TirType::Int64,
            BytecodeInstr::AddI64,
            BytecodeInstr::SubI64,
            BytecodeInstr::MulI64,
            BytecodeInstr::DivI64,
        ),
        (
            TirType::UInt64,
            TirType::UInt64,
            BytecodeInstr::AddU64,
            BytecodeInstr::SubU64,
            BytecodeInstr::MulU64,
            BytecodeInstr::DivU64,
        ),
        (
            TirType::Float64,
            TirType::Float64,
            BytecodeInstr::AddF64,
            BytecodeInstr::SubF64,
            BytecodeInstr::MulF64,
            BytecodeInstr::DivF64,
        ),
    ] {
        let arithmetic: [(
            fn(TirValueId, TirValueId, TirValueId) -> TirInstr,
            BytecodeInstr,
            BytecodeInstr,
        ); 4] = [
            (TirInstr::Add, add, BytecodeInstr::AddI64),
            (TirInstr::Sub, sub, BytecodeInstr::SubI64),
            (TirInstr::Mul, mul, BytecodeInstr::MulI64),
            (TirInstr::Div, div, BytecodeInstr::DivI64),
        ];
        for (instruction, expected, int64_opcode) in arithmetic {
            let forbidden: &[BytecodeInstr] = if expected == int64_opcode {
                &[]
            } else {
                std::slice::from_ref(&int64_opcode)
            };
            assert_numeric_opcode(
                operand_type.clone(),
                result_type.clone(),
                instruction,
                expected,
                forbidden,
            );
        }
    }

    for (operand_type, lt, gt) in [
        (TirType::Int64, BytecodeInstr::LtI64, BytecodeInstr::GtI64),
        (TirType::UInt64, BytecodeInstr::LtU64, BytecodeInstr::GtU64),
        (TirType::Float64, BytecodeInstr::LtF64, BytecodeInstr::GtF64),
    ] {
        let comparisons: [(
            fn(TirValueId, TirValueId, TirValueId) -> TirInstr,
            BytecodeInstr,
            BytecodeInstr,
        ); 2] = [
            (TirInstr::Lt, lt, BytecodeInstr::LtI64),
            (TirInstr::Gt, gt, BytecodeInstr::GtI64),
        ];
        for (instruction, expected, int64_opcode) in comparisons {
            let forbidden: &[BytecodeInstr] = if expected == int64_opcode {
                &[]
            } else {
                std::slice::from_ref(&int64_opcode)
            };
            assert_numeric_opcode(
                operand_type.clone(),
                TirType::Bool,
                instruction,
                expected,
                forbidden,
            );
        }
        assert_numeric_opcode(
            operand_type,
            TirType::Bool,
            TirInstr::Eq,
            BytecodeInstr::Eq,
            &[
                BytecodeInstr::LtI64,
                BytecodeInstr::GtI64,
                BytecodeInstr::LtU64,
                BytecodeInstr::GtU64,
                BytecodeInstr::LtF64,
                BytecodeInstr::GtF64,
            ],
        );
    }
}

#[test]
fn invalid_numeric_tir_is_rejected_before_bytecode_emission() {
    let module = TirModule {
        owned_struct_layouts: Default::default(),
        owned_enum_layouts: Default::default(),
        functions: vec![TirFunction {
            id: TirFunctionId(0),
            name: "invalid_add".into(),
            params: vec![
                (TirValueId(0), TirType::String),
                (TirValueId(1), TirType::String),
            ],
            return_type: TirType::String,
            blocks: vec![TirBlock {
                id: TirBlockId(0),
                instrs: vec![TirInstr::Add(TirValueId(2), TirValueId(0), TirValueId(1))],
                terminator: Some(TirTerminator::Ret(Some(TirValueId(2)))),
            }],
            next_value_id: 3,
            next_block_id: 1,
            next_slot_id: 0,
            debug_slots: Default::default(),
            is_extern: false,
            inout_params: Vec::new(),
            return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
        }],
    };

    match lower_tir_module(&module) {
        Err(crate::error::BytecodeLowerError::TirVerification(message)) => {
            assert!(
                message.contains("InvalidArithmeticType"),
                "expected typed TIR rejection, got {message}"
            );
        }
        other => panic!("expected TIR verification failure, got {other:?}"),
    }
}

#[test]
fn conflicting_struct_field_types_are_rejected_before_bytecode_emission() {
    // Two constructions disagree on Counter.value. The numeric use is written
    // against Float64, which is the last construction's type. Before the fix
    // the verifier retained Float64, accepted the module, and emitted AddF64.
    let module = TirModule {
        owned_struct_layouts: Default::default(),
        owned_enum_layouts: Default::default(),
        functions: vec![
            TirFunction {
                id: TirFunctionId(0),
                name: "make_i64".into(),
                params: vec![],
                return_type: TirType::Struct("Counter".into()),
                blocks: vec![TirBlock {
                    id: TirBlockId(0),
                    instrs: vec![
                        TirInstr::Const(TirValueId(0), TirConst::Int64(7)),
                        TirInstr::MakeStruct(
                            TirValueId(1),
                            "Counter".into(),
                            vec![("value".into(), TirValueId(0))],
                        ),
                    ],
                    terminator: Some(TirTerminator::Ret(Some(TirValueId(1)))),
                }],
                next_value_id: 2,
                next_block_id: 1,
                next_slot_id: 0,
                debug_slots: Default::default(),
                is_extern: false,
                inout_params: Vec::new(),
                return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
            },
            TirFunction {
                id: TirFunctionId(1),
                name: "make_f64".into(),
                params: vec![],
                return_type: TirType::Struct("Counter".into()),
                blocks: vec![TirBlock {
                    id: TirBlockId(0),
                    instrs: vec![
                        TirInstr::Const(TirValueId(0), TirConst::Float64(1.5)),
                        TirInstr::MakeStruct(
                            TirValueId(1),
                            "Counter".into(),
                            vec![("value".into(), TirValueId(0))],
                        ),
                    ],
                    terminator: Some(TirTerminator::Ret(Some(TirValueId(1)))),
                }],
                next_value_id: 2,
                next_block_id: 1,
                next_slot_id: 0,
                debug_slots: Default::default(),
                is_extern: false,
                inout_params: Vec::new(),
                return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
            },
            TirFunction {
                id: TirFunctionId(2),
                name: "use".into(),
                params: vec![(TirValueId(0), TirType::Struct("Counter".into()))],
                return_type: TirType::Float64,
                blocks: vec![TirBlock {
                    id: TirBlockId(0),
                    instrs: vec![
                        TirInstr::Get(TirValueId(1), TirValueId(0), TirKey::Field("value".into())),
                        TirInstr::Const(TirValueId(2), TirConst::Float64(2.5)),
                        TirInstr::Add(TirValueId(3), TirValueId(1), TirValueId(2)),
                    ],
                    terminator: Some(TirTerminator::Ret(Some(TirValueId(3)))),
                }],
                next_value_id: 4,
                next_block_id: 1,
                next_slot_id: 0,
                debug_slots: Default::default(),
                is_extern: false,
                inout_params: Vec::new(),
                return_provenance: tempra_tir::ir::TirReturnProvenance::Owned,
            },
        ],
    };

    match lower_tir_module(&module) {
        Err(crate::error::BytecodeLowerError::TirVerification(message)) => {
            assert!(
                message.contains("StructFieldTypeConflict"),
                "expected struct field conflict rejection, got {message}"
            );
        }
        other => panic!("expected TIR verification failure, got {other:?}"),
    }
}

// VM Parity 2A.5b: TIR -> bytecode callable lowering.
#[test]
fn lower_tir_capture_free_closure_and_indirect_call() {
    use tempra_bytecode::opcode::BytecodeInstr;
    use tempra_bytecode::serialize::encode_module;
    use tempra_bytecode::verify::verify_module;
    use tempra_tir::builder::ModuleBuilder;

    let mut module = ModuleBuilder::new();
    let mut lambda = module.new_function("lambda", TirType::Int64);
    let entry = lambda.new_block();
    lambda.set_current_block(entry);
    let x = lambda.add_param(TirType::Int64);
    let one = lambda.build_const(TirConst::Int64(1)).unwrap();
    let added = lambda.build_add(x, one).unwrap();
    lambda.build_ret(Some(added)).unwrap();
    let lambda_id = lambda.func.id;
    module.add_function(lambda.build());

    let mut main = module.new_function("main", TirType::Int64);
    let entry = main.new_block();
    main.set_current_block(entry);
    let closure = main.build_make_closure(lambda_id, vec![]).unwrap();
    let ten = main.build_const(TirConst::Int64(10)).unwrap();
    let result = main.build_call_closure(closure, vec![ten]).unwrap();
    main.build_ret(Some(result)).unwrap();
    module.add_function(main.build());

    let bc = lower_tir_module(&module.module).unwrap();
    verify_module(&bc).unwrap();
    assert!(bc
        .functions
        .iter()
        .flat_map(|f| &f.code)
        .any(|instr| matches!(instr, BytecodeInstr::MakeClosure(_, 0))));
    assert!(bc
        .functions
        .iter()
        .flat_map(|f| &f.code)
        .any(|instr| matches!(instr, BytecodeInstr::CallClosure(_, 1))));
    assert_eq!(encode_module(&bc).unwrap(), encode_module(&bc).unwrap());
}

#[test]
fn lower_tir_captured_closure_signature_and_higher_order_call() {
    use tempra_bytecode::verify::verify_module;
    use tempra_tir::builder::ModuleBuilder;

    let fn_type = TirType::Function(vec![TirType::Int64], Box::new(TirType::Int64));
    let mut module = ModuleBuilder::new();

    let mut lambda = module.new_function("lambda", TirType::Int64);
    let entry = lambda.new_block();
    lambda.set_current_block(entry);
    let base = lambda.add_param(TirType::Int64);
    let x = lambda.add_param(TirType::Int64);
    let sum = lambda.build_add(base, x).unwrap();
    lambda.build_ret(Some(sum)).unwrap();
    let lambda_id = lambda.func.id;
    module.add_function(lambda.build());

    let mut apply = module.new_function("apply", TirType::Int64);
    let entry = apply.new_block();
    apply.set_current_block(entry);
    let callable = apply.add_param(fn_type);
    let arg = apply.add_param(TirType::Int64);
    let result = apply.build_call_closure(callable, vec![arg]).unwrap();
    apply.build_ret(Some(result)).unwrap();
    let apply_id = apply.func.id;
    module.add_function(apply.build());

    let mut main = module.new_function("main", TirType::Int64);
    let entry = main.new_block();
    main.set_current_block(entry);
    let seven = main.build_const(TirConst::Int64(7)).unwrap();
    let captured = main.build_make_closure(lambda_id, vec![seven]).unwrap();
    let ten = main.build_const(TirConst::Int64(10)).unwrap();
    let result = main.build_call(apply_id, vec![captured, ten]).unwrap();
    main.build_ret(Some(result)).unwrap();
    module.add_function(main.build());

    let bc = lower_tir_module(&module.module).unwrap();
    verify_module(&bc).unwrap();
    assert_eq!(bc.signatures.len(), 1);
    assert_eq!(
        bc.signatures[0].params,
        vec![tempra_bytecode::function::BytecodeType::Int64]
    );
}

#[test]
fn lower_tir_callable_signatures_are_reproducible() {
    use tempra_bytecode::serialize::encode_module;
    use tempra_tir::builder::ModuleBuilder;

    fn make() -> Vec<u8> {
        let mut module = ModuleBuilder::new();
        let mut lambda = module.new_function("lambda", TirType::Int64);
        let entry = lambda.new_block();
        lambda.set_current_block(entry);
        let x = lambda.add_param(TirType::Int64);
        lambda.build_ret(Some(x)).unwrap();
        let lambda_id = lambda.func.id;
        module.add_function(lambda.build());

        let mut main = module.new_function("main", TirType::Int64);
        let entry = main.new_block();
        main.set_current_block(entry);
        let callable = main.build_make_closure(lambda_id, vec![]).unwrap();
        let arg = main.build_const(TirConst::Int64(5)).unwrap();
        let result = main.build_call_closure(callable, vec![arg]).unwrap();
        main.build_ret(Some(result)).unwrap();
        module.add_function(main.build());
        encode_module(&lower_tir_module(&module.module).unwrap()).unwrap()
    }

    assert_eq!(make(), make());
}

// VM Parity 2B.1e.1: distinct borrowed-local bytecode, not value captures.
#[test]
fn borrowed_closure_bytecode_lowering_keeps_slot_identity() {
    use tempra_bytecode::opcode::BytecodeInstr;
    use tempra_bytecode::verify::verify_module;
    use tempra_tir::builder::ModuleBuilder;

    let mut builder = ModuleBuilder::new();
    let mut lambda = builder.new_function("lambda", TirType::Int64);
    let entry = lambda.new_block();
    lambda.set_current_block(entry);
    let hidden = lambda.add_param(TirType::Int64);
    let arg = lambda.add_param(TirType::Int64);
    let sum = lambda.build_add(hidden, arg).unwrap();
    lambda.build_ret(Some(sum)).unwrap();
    let target = lambda.func.id;
    builder.add_function(lambda.build());

    let mut main = builder.new_function("main", TirType::Int64);
    let entry = main.new_block();
    main.set_current_block(entry);
    let slot = main.build_slot(TirType::Int64, Some("base")).unwrap();
    let ten = main.build_const(TirConst::Int64(10)).unwrap();
    main.build_store(slot, ten).unwrap();
    let closure = main.build_make_closure_ref(target, vec![slot]).unwrap();
    let five = main.build_const(TirConst::Int64(5)).unwrap();
    let called = main.build_call_closure(closure, vec![five]).unwrap();
    main.build_ret(Some(called)).unwrap();
    builder.add_function(main.build());

    let bc = lower_tir_module(&builder.module).unwrap();
    let main = bc.functions.iter().find(|f| f.name == "main").unwrap();
    assert!(main
        .code
        .iter()
        .any(|instr| matches!(instr, BytecodeInstr::BorrowLocal(_))));
    assert!(main
        .code
        .iter()
        .any(|instr| matches!(instr, BytecodeInstr::MakeClosureRef(_, 1))));
    verify_module(&bc).unwrap();
}

#[test]
fn a1_inout_binding_uses_parameter_storage_not_a_value_copy() {
    use tempra_bytecode::function::LocalId;
    use tempra_bytecode::opcode::BytecodeInstr;
    use tempra_tir::builder::ModuleBuilder;

    let mut module = ModuleBuilder::new();
    let mut update = module.new_function("update", TirType::Unit);
    let block = update.new_block();
    update.set_current_block(block);
    update.add_inout_param(TirType::Int64);
    let slot = update.build_slot(TirType::Int64, Some("owner")).unwrap();
    update.build_bind_inout(slot, 0).unwrap();
    let value = update.build_const(TirConst::Int64(42)).unwrap();
    update.build_store(slot, value).unwrap();
    update.build_ret(None).unwrap();
    module.add_function(update.build());

    let bytecode = lower_tir_module(&module.module).unwrap();
    verify_module(&bytecode).unwrap();
    let update = &bytecode.functions[0];
    assert_eq!(update.inout_params, vec![true]);
    assert_eq!(
        update.code,
        vec![
            BytecodeInstr::ConstI64(tempra_bytecode::constant::ConstId(0)),
            BytecodeInstr::StoreLocal(LocalId(0)),
            BytecodeInstr::Return,
        ]
    );
}

#[test]
fn a4_1a2c_lower_enum_preserves_nominal_identity() {
    use tempra_bytecode::constant::BytecodeConstant;
    use tempra_bytecode::owned_layout::OwnedReadShape;
    use tempra_tir::builder::ModuleBuilder;
    let mut builder = ModuleBuilder::new();
    builder.module.owned_enum_layouts.insert(
        "Choice".into(),
        [("Value".into(), vec![TirType::Int64])].into(),
    );
    let mut f = builder.new_function("main", TirType::Int64);
    let block = f.new_block();
    f.set_current_block(block);
    let value = f.build_const(TirConst::Int64(42)).unwrap();
    let tagged = f
        .build_make(
            TirType::Enum("Choice".into()),
            Some("Value".into()),
            vec![value],
        )
        .unwrap();
    let result = f.build_unwrap(tagged, "Value".into(), 0).unwrap();
    f.build_ret(Some(result)).unwrap();
    builder.add_function(f.build());
    let module = lower_tir_module(&builder.module).unwrap();
    verify_module(&module).unwrap();
    assert_eq!(
        module.owned_enum_layouts["Choice"]["Value"],
        vec![OwnedReadShape::Int64]
    );
    assert!(module
        .constants
        .contains(&BytecodeConstant::String("Choice".into())));
    assert!(!module
        .constants
        .contains(&BytecodeConstant::String("Enum".into())));
}

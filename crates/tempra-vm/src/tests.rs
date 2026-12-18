use super::*;
use tempra_bytecode::bytecode::BytecodeModule;
use tempra_bytecode::constant::BytecodeConstant;
use tempra_bytecode::function::{BytecodeFunction, BytecodeType, FunctionId, LocalId};
use tempra_bytecode::opcode::{BytecodeInstr, BYTECODE_OPCODE_COUNT};

#[test]
fn vm_const_return_i64() {
    let mut module = BytecodeModule::new();
    let c_id = module.add_constant(BytecodeConstant::Int64(42));

    let mut func = BytecodeFunction::new("test".into(), vec![], BytecodeType::Int64);
    func.code.push(BytecodeInstr::ConstI64(c_id));
    func.code.push(BytecodeInstr::Return);
    func.max_stack = 1;
    module.add_function(func);

    let result = run_function(&module, "test", vec![]).unwrap();
    assert_eq!(result, VmValue::Int64(42));
}

#[test]
fn vm_add_i64() {
    let mut module = BytecodeModule::new();
    let mut func = BytecodeFunction::new(
        "add".into(),
        vec![BytecodeType::Int64, BytecodeType::Int64],
        BytecodeType::Int64,
    );
    func.locals = vec![BytecodeType::Int64, BytecodeType::Int64];
    func.code.push(BytecodeInstr::LoadLocal(LocalId(0)));
    func.code.push(BytecodeInstr::LoadLocal(LocalId(1)));
    func.code.push(BytecodeInstr::AddI64);
    func.code.push(BytecodeInstr::Return);
    func.max_stack = 2;
    module.add_function(func);

    let args = vec![VmValue::Int64(10), VmValue::Int64(20)];
    let result = run_function(&module, "add", args).unwrap();
    assert_eq!(result, VmValue::Int64(30));
}

#[test]
fn vm_bool_and() {
    let mut module = BytecodeModule::new();
    let mut func = BytecodeFunction::new(
        "and".into(),
        vec![BytecodeType::Bool, BytecodeType::Bool],
        BytecodeType::Bool,
    );
    func.locals = vec![BytecodeType::Bool, BytecodeType::Bool];
    func.code.push(BytecodeInstr::LoadLocal(LocalId(0)));
    func.code.push(BytecodeInstr::LoadLocal(LocalId(1)));
    func.code.push(BytecodeInstr::And);
    func.code.push(BytecodeInstr::Return);
    func.max_stack = 2;
    module.add_function(func);

    let result = run_function(
        &module,
        "and",
        vec![VmValue::Bool(true), VmValue::Bool(false)],
    )
    .unwrap();
    assert_eq!(result, VmValue::Bool(false));
}

#[test]
fn vm_if_condbr() {
    let mut module = BytecodeModule::new();
    let c1 = module.add_constant(BytecodeConstant::Int64(1));
    let c2 = module.add_constant(BytecodeConstant::Int64(2));

    let mut func =
        BytecodeFunction::new("test".into(), vec![BytecodeType::Bool], BytecodeType::Int64);
    func.locals = vec![BytecodeType::Bool];
    // 0: LoadLocal 0
    func.code.push(BytecodeInstr::LoadLocal(LocalId(0)));
    // 1: JumpIfFalse 4
    func.code.push(BytecodeInstr::JumpIfFalse(
        tempra_bytecode::opcode::InstrOffset(4),
    ));
    // 2: Const 1, Return
    func.code.push(BytecodeInstr::ConstI64(c1));
    func.code.push(BytecodeInstr::Return);
    // 4: Const 2, Return
    func.code.push(BytecodeInstr::ConstI64(c2));
    func.code.push(BytecodeInstr::Return);
    func.max_stack = 1;
    module.add_function(func);

    assert_eq!(
        run_function(&module, "test", vec![VmValue::Bool(true)]).unwrap(),
        VmValue::Int64(1)
    );
    assert_eq!(
        run_function(&module, "test", vec![VmValue::Bool(false)]).unwrap(),
        VmValue::Int64(2)
    );
}

#[test]
fn vm_slot_load_store() {
    let mut module = BytecodeModule::new();
    let mut func = BytecodeFunction::new(
        "test".into(),
        vec![BytecodeType::Int64],
        BytecodeType::Int64,
    );
    func.locals.push(BytecodeType::Int64); // param at 0
    func.locals.push(BytecodeType::Int64); // temp slot at 1

    func.code.push(BytecodeInstr::LoadLocal(LocalId(0)));
    func.code.push(BytecodeInstr::StoreLocal(LocalId(1)));
    func.code.push(BytecodeInstr::LoadLocal(LocalId(1)));
    func.code.push(BytecodeInstr::Return);
    func.max_stack = 1;
    module.add_function(func);

    assert_eq!(
        run_function(&module, "test", vec![VmValue::Int64(99)]).unwrap(),
        VmValue::Int64(99)
    );
}

#[test]
fn vm_call_simple() {
    let mut module = BytecodeModule::new();

    // fn double(x: Int64) -> Int64 { x + x }
    let mut double = BytecodeFunction::new(
        "double".into(),
        vec![BytecodeType::Int64],
        BytecodeType::Int64,
    );
    double.locals = vec![BytecodeType::Int64];
    double.code.push(BytecodeInstr::LoadLocal(LocalId(0)));
    double.code.push(BytecodeInstr::LoadLocal(LocalId(0)));
    double.code.push(BytecodeInstr::AddI64);
    double.code.push(BytecodeInstr::Return);
    double.max_stack = 2;
    let double_id = module.add_function(double);

    // fn main() -> Int64 { double(21) }
    let mut main = BytecodeFunction::new("main".into(), vec![], BytecodeType::Int64);
    let c_21 = module.add_constant(BytecodeConstant::Int64(21));
    main.code.push(BytecodeInstr::ConstI64(c_21));
    main.code.push(BytecodeInstr::Call(double_id, 1));
    main.code.push(BytecodeInstr::Return);
    main.max_stack = 1;
    module.add_function(main);

    assert_eq!(
        run_function(&module, "main", vec![]).unwrap(),
        VmValue::Int64(42)
    );
}

#[test]
fn vm_division_by_zero_error() {
    let mut module = BytecodeModule::new();
    let mut func = BytecodeFunction::new("test".into(), vec![], BytecodeType::Int64);
    let c0 = module.add_constant(BytecodeConstant::Int64(0));
    let c1 = module.add_constant(BytecodeConstant::Int64(1));
    func.code.push(BytecodeInstr::ConstI64(c1));
    func.code.push(BytecodeInstr::ConstI64(c0));
    func.code.push(BytecodeInstr::DivI64);
    func.code.push(BytecodeInstr::Return);
    func.max_stack = 2;
    module.add_function(func);

    let result = run_function(&module, "test", vec![]);
    assert_eq!(
        result,
        Err(VmError::Int64Arithmetic(
            tempra_runtime::Int64ArithmeticError::DivisionByZero
        ))
    );
}

#[test]
fn vm_int64_arithmetic_failures_are_checked() {
    for (instruction, left, right, expected) in [
        (
            BytecodeInstr::AddI64,
            i64::MAX,
            1,
            tempra_runtime::Int64ArithmeticError::Overflow,
        ),
        (
            BytecodeInstr::SubI64,
            i64::MIN,
            1,
            tempra_runtime::Int64ArithmeticError::Overflow,
        ),
        (
            BytecodeInstr::SubI64,
            0,
            i64::MIN,
            tempra_runtime::Int64ArithmeticError::Overflow,
        ),
        (
            BytecodeInstr::MulI64,
            i64::MAX,
            2,
            tempra_runtime::Int64ArithmeticError::Overflow,
        ),
        (
            BytecodeInstr::DivI64,
            i64::MIN,
            -1,
            tempra_runtime::Int64ArithmeticError::Overflow,
        ),
        (
            BytecodeInstr::DivI64,
            1,
            0,
            tempra_runtime::Int64ArithmeticError::DivisionByZero,
        ),
    ] {
        let mut module = BytecodeModule::new();
        let left = module.add_constant(BytecodeConstant::Int64(left));
        let right = module.add_constant(BytecodeConstant::Int64(right));
        let mut function = BytecodeFunction::new("test".into(), vec![], BytecodeType::Int64);
        function.code.extend([
            BytecodeInstr::ConstI64(left),
            BytecodeInstr::ConstI64(right),
            instruction,
            BytecodeInstr::Return,
        ]);
        function.max_stack = 2;
        module.add_function(function);

        assert_eq!(
            run_function(&module, "test", vec![]),
            Err(VmError::Int64Arithmetic(expected))
        );
    }
}

#[test]
fn vm_int64_add_superinstructions_are_checked() {
    let mut module = BytecodeModule::new();
    let one = module.add_constant(BytecodeConstant::Int64(1));

    let mut local_local = BytecodeFunction::new(
        "local_local".into(),
        vec![BytecodeType::Int64, BytecodeType::Int64],
        BytecodeType::Int64,
    );
    local_local.locals = vec![BytecodeType::Int64, BytecodeType::Int64];
    local_local
        .code
        .push(BytecodeInstr::AddI64LL(LocalId(0), LocalId(1)));
    local_local.code.push(BytecodeInstr::Return);
    local_local.max_stack = 1;
    module.add_function(local_local);

    let mut local_constant = BytecodeFunction::new(
        "local_constant".into(),
        vec![BytecodeType::Int64],
        BytecodeType::Int64,
    );
    local_constant.locals = vec![BytecodeType::Int64];
    local_constant
        .code
        .push(BytecodeInstr::AddI64LC(LocalId(0), one));
    local_constant.code.push(BytecodeInstr::Return);
    local_constant.max_stack = 1;
    module.add_function(local_constant);

    let expected = Err(VmError::Int64Arithmetic(
        tempra_runtime::Int64ArithmeticError::Overflow,
    ));
    assert_eq!(
        run_function(
            &module,
            "local_local",
            vec![VmValue::Int64(i64::MAX), VmValue::Int64(1)]
        ),
        expected
    );
    assert_eq!(
        run_function(&module, "local_constant", vec![VmValue::Int64(i64::MAX)]),
        expected
    );
}

#[test]
fn vm_unreachable_error() {
    let mut module = BytecodeModule::new();
    let mut func = BytecodeFunction::new("test".into(), vec![], BytecodeType::Unit);
    func.code.push(BytecodeInstr::Unreachable);
    module.add_function(func);

    let result = run_function(&module, "test", vec![]);
    assert_eq!(result, Err(VmError::UnreachableExecuted));
}

#[test]
fn profile_counts_function_call() {
    let mut module = BytecodeModule::new();
    let mut func = BytecodeFunction::new("test".into(), vec![], BytecodeType::Unit);
    func.code.push(BytecodeInstr::Return);
    module.add_function(func);

    let options = VmOptions {
        profiling: true,
        ..Default::default()
    };
    let (_, profile) = run_function_profiled(&module, "test", vec![], options).unwrap();

    let stats = profile
        .function_stats
        .iter()
        .find(|s| s.function_name == "test")
        .unwrap();
    assert_eq!(stats.call_count, 1);
    assert_eq!(stats.instruction_count, 1);
}

#[test]
fn profile_counts_loop_backedge() {
    let mut module = BytecodeModule::new();
    let mut func = BytecodeFunction::new("loop".into(), vec![], BytecodeType::Unit);

    // 0: ConstUnit
    // 1: Jump 0 (Backedge)
    // 2: Return
    func.code.push(BytecodeInstr::ConstUnit);
    func.code
        .push(BytecodeInstr::Jump(tempra_bytecode::opcode::InstrOffset(0)));
    func.code.push(BytecodeInstr::Return);
    func.max_stack = 1;
    module.add_function(func);

    // We only run a few iterations to verify the counter
    // But how to stop? We can't easily stop a VM loop in a test without a condition.
    // Let's use a condition.
}

#[test]
fn profile_counts_loop_with_cond() {
    let mut module = BytecodeModule::new();
    let c0 = module.add_constant(BytecodeConstant::Int64(0));
    let c1 = module.add_constant(BytecodeConstant::Int64(1));
    let c5 = module.add_constant(BytecodeConstant::Int64(5));

    let mut func = BytecodeFunction::new("loop".into(), vec![], BytecodeType::Int64);
    func.locals = vec![BytecodeType::Int64]; // i

    // 0: Const 0, Store 0
    func.code.push(BytecodeInstr::ConstI64(c0));
    func.code.push(BytecodeInstr::StoreLocal(LocalId(0)));
    // 2: Load 0, Const 5, Lt, JumpIfFalse 10
    func.code.push(BytecodeInstr::LoadLocal(LocalId(0)));
    func.code.push(BytecodeInstr::ConstI64(c5));
    func.code.push(BytecodeInstr::LtI64);
    func.code.push(BytecodeInstr::JumpIfFalse(
        tempra_bytecode::opcode::InstrOffset(11),
    ));
    // 6: Load 0, Const 1, Add, Store 0
    func.code.push(BytecodeInstr::LoadLocal(LocalId(0)));
    func.code.push(BytecodeInstr::ConstI64(c1));
    func.code.push(BytecodeInstr::AddI64);
    func.code.push(BytecodeInstr::StoreLocal(LocalId(0)));
    // 10: Jump 2 (Backedge)
    func.code
        .push(BytecodeInstr::Jump(tempra_bytecode::opcode::InstrOffset(2)));
    // 11: Load 0, Return
    func.code.push(BytecodeInstr::LoadLocal(LocalId(0)));
    func.code.push(BytecodeInstr::Return);
    func.max_stack = 2;
    module.add_function(func);

    let options = VmOptions {
        profiling: true,
        ..Default::default()
    };
    let (res, profile) = run_function_profiled(&module, "loop", vec![], options).unwrap();
    assert_eq!(res, VmValue::Int64(5));

    let stats = profile
        .function_stats
        .iter()
        .find(|s| s.function_name == "loop")
        .unwrap();
    assert_eq!(stats.call_count, 1);
    assert_eq!(stats.backedge_count, 5);
}

#[test]
fn profile_marks_hot_function() {
    let mut module = BytecodeModule::new();
    let mut func = BytecodeFunction::new("hot".into(), vec![], BytecodeType::Unit);
    func.code.push(BytecodeInstr::Return);
    module.add_function(func);

    let options = VmOptions {
        profiling: true,
        hot_call_threshold: 1,
        ..Default::default()
    };
    let (_, profile) = run_function_profiled(&module, "hot", vec![], options).unwrap();

    let stats = profile
        .function_stats
        .iter()
        .find(|s| s.function_name == "hot")
        .unwrap();
    assert!(stats.is_hot);
}

#[test]
fn profile_disabled_default_behavior() {
    let mut module = BytecodeModule::new();
    let mut func = BytecodeFunction::new("test".into(), vec![], BytecodeType::Unit);
    func.code.push(BytecodeInstr::Return);
    module.add_function(func);

    let options = VmOptions {
        profiling: false,
        ..Default::default()
    };
    let (_, profile) = run_function_profiled(&module, "test", vec![], options).unwrap();

    assert!(profile.function_stats.is_empty());
}

#[test]
fn opcode_counter_increments() {
    let mut module = BytecodeModule::new();
    let c1 = module.add_constant(BytecodeConstant::Int64(1));
    let mut func = BytecodeFunction::new("test".into(), vec![], BytecodeType::Int64);
    func.code.push(BytecodeInstr::ConstI64(c1));
    func.code.push(BytecodeInstr::Return);
    func.max_stack = 1;
    module.add_function(func);

    let options = VmOptions {
        profiling: true,
        ..Default::default()
    };
    let (_, profile) = run_function_profiled(&module, "test", vec![], options).unwrap();

    let stats = profile
        .function_stats
        .iter()
        .find(|s| s.function_name == "test")
        .unwrap();
    assert_eq!(stats.instruction_count, 2);

    // ConstI64 id is 2
    assert_eq!(profile.global_opcode_counts[2], 1);
    // Return id is 34
    assert_eq!(profile.global_opcode_counts[34], 1);
}

#[test]
fn superinstruction_counter_visible() {
    let mut module = BytecodeModule::new();
    let mut func = BytecodeFunction::new(
        "test".into(),
        vec![BytecodeType::Int64, BytecodeType::Int64],
        BytecodeType::Int64,
    );
    func.locals = vec![BytecodeType::Int64, BytecodeType::Int64];
    // AddI64LL(0, 1)
    func.code
        .push(BytecodeInstr::AddI64LL(LocalId(0), LocalId(1)));
    func.code.push(BytecodeInstr::Return);
    func.max_stack = 1;
    module.add_function(func);

    let options = VmOptions {
        profiling: true,
        ..Default::default()
    };
    let args = vec![VmValue::Int64(10), VmValue::Int64(20)];
    let (_, profile) = run_function_profiled(&module, "test", args, options).unwrap();

    let add_i64_ll_id = BytecodeInstr::AddI64LL(LocalId(0), LocalId(1)).opcode_id();
    assert_eq!(profile.global_opcode_counts[add_i64_ll_id], 1);
}

#[test]
fn profile_summary_contains_hot_function() {
    let mut module = BytecodeModule::new();
    let mut func = BytecodeFunction::new("hot_loop".into(), vec![], BytecodeType::Unit);
    func.code
        .push(BytecodeInstr::Jump(tempra_bytecode::opcode::InstrOffset(0)));
    module.add_function(func);

    // Manual profile construction to test summary()
    let profile = VmProfile {
        function_stats: vec![FunctionProfile {
            function_id: FunctionId(0),
            function_name: "hot_loop".to_string(),
            call_count: 1,
            instruction_count: 10000,
            backedge_count: 9999,
            is_hot: true,
            top_opcodes: vec![("Jump", 9999)],
        }],
        global_opcode_counts: vec![0; BYTECODE_OPCODE_COUNT],
    };

    let summary = profile.summary();
    assert!(summary.contains("hot_loop"));
    assert!(summary.contains("calls=1 instrs=10000 backedges=9999 hot=true"));
}

#[test]
fn opcode_ids_are_unique_and_within_bounds() {
    use std::collections::HashSet;
    let mut ids = HashSet::new();

    // We manually list a representative instance of each opcode
    // to verify that opcode_id() and BYTECODE_OPCODE_COUNT are in sync.
    let samples = vec![
        BytecodeInstr::ConstUnit,
        BytecodeInstr::ConstBool(true),
        BytecodeInstr::ConstI64(tempra_bytecode::constant::ConstId(0)),
        BytecodeInstr::ConstU64(tempra_bytecode::constant::ConstId(0)),
        BytecodeInstr::ConstF64(tempra_bytecode::constant::ConstId(0)),
        BytecodeInstr::ConstString(tempra_bytecode::constant::ConstId(0)),
        BytecodeInstr::LoadLocal(tempra_bytecode::function::LocalId(0)),
        BytecodeInstr::StoreLocal(tempra_bytecode::function::LocalId(0)),
        BytecodeInstr::Pop,
        BytecodeInstr::Dup,
        BytecodeInstr::AddI64,
        BytecodeInstr::SubI64,
        BytecodeInstr::MulI64,
        BytecodeInstr::DivI64,
        BytecodeInstr::AddU64,
        BytecodeInstr::SubU64,
        BytecodeInstr::MulU64,
        BytecodeInstr::DivU64,
        BytecodeInstr::AddF64,
        BytecodeInstr::SubF64,
        BytecodeInstr::MulF64,
        BytecodeInstr::DivF64,
        BytecodeInstr::Eq,
        BytecodeInstr::LtI64,
        BytecodeInstr::GtI64,
        BytecodeInstr::LtU64,
        BytecodeInstr::GtU64,
        BytecodeInstr::LtF64,
        BytecodeInstr::GtF64,
        BytecodeInstr::Not,
        BytecodeInstr::And,
        BytecodeInstr::Or,
        BytecodeInstr::Jump(tempra_bytecode::opcode::InstrOffset(0)),
        BytecodeInstr::JumpIfFalse(tempra_bytecode::opcode::InstrOffset(0)),
        BytecodeInstr::Return,
        BytecodeInstr::Unreachable,
        BytecodeInstr::Call(tempra_bytecode::function::FunctionId(0), 0),
        BytecodeInstr::MakeEnum(
            tempra_bytecode::constant::ConstId(0),
            tempra_bytecode::constant::ConstId(0),
            0,
        ),
        BytecodeInstr::Tag,
        BytecodeInstr::Unwrap(tempra_bytecode::constant::ConstId(0), 0),
        BytecodeInstr::MakeArray(0),
        BytecodeInstr::MakeTuple(0),
        BytecodeInstr::GetIndex,
        BytecodeInstr::StringScalarAt,
        BytecodeInstr::Slice,
        BytecodeInstr::Len,
        BytecodeInstr::Size,
        BytecodeInstr::Bytes,
        BytecodeInstr::MakeStruct(
            tempra_bytecode::constant::ConstId(0),
            tempra_bytecode::constant::ConstId(0),
            0,
        ),
        BytecodeInstr::GetField(tempra_bytecode::constant::ConstId(0)),
        BytecodeInstr::SetField(tempra_bytecode::constant::ConstId(0)),
        BytecodeInstr::ArrayPush,
        BytecodeInstr::BorrowLocal(LocalId(0)),
        BytecodeInstr::MakeClosureRef(FunctionId(0), 0),
        BytecodeInstr::BorrowLocalMut(LocalId(0)),
        BytecodeInstr::MakeClosureInout(FunctionId(0), 0),
        BytecodeInstr::BorrowSliceMut(LocalId(0)),
        BytecodeInstr::InoutSliceGet(LocalId(0)),
        BytecodeInstr::InoutSliceSet(LocalId(0)),
        BytecodeInstr::InoutSliceLen(LocalId(0)),
        BytecodeInstr::ReadInoutSlice(LocalId(0)),
        BytecodeInstr::BorrowReadArray(LocalId(0)),
        BytecodeInstr::BorrowReadBytes(LocalId(0)),
        BytecodeInstr::ProjectReadIndexArray(tempra_bytecode::constant::ConstId(0)),
        BytecodeInstr::ProjectReadIndexBytes(tempra_bytecode::constant::ConstId(0)),
        BytecodeInstr::ConstStaticBytes(tempra_bytecode::constant::ConstId(0)),
        BytecodeInstr::ConstStaticArray(tempra_bytecode::constant::ConstId(0)),
        BytecodeInstr::BorrowReadFieldBytes(
            LocalId(0),
            tempra_bytecode::constant::ConstId(0),
            tempra_bytecode::constant::ConstId(0),
        ),
        BytecodeInstr::BorrowProjectedSliceMut(LocalId(0)),
        BytecodeInstr::BorrowReadFieldArray(
            LocalId(0),
            tempra_bytecode::constant::ConstId(0),
            tempra_bytecode::constant::ConstId(0),
        ),
        BytecodeInstr::AddI64LL(
            tempra_bytecode::function::LocalId(0),
            tempra_bytecode::function::LocalId(0),
        ),
        BytecodeInstr::AddI64LC(
            tempra_bytecode::function::LocalId(0),
            tempra_bytecode::constant::ConstId(0),
        ),
        BytecodeInstr::MakeClosure(FunctionId(0), 0),
        BytecodeInstr::CallClosure(tempra_bytecode::function::SignatureId(0), 0),
    ];

    for instr in samples {
        let id = instr.opcode_id();
        assert!(
            id < BYTECODE_OPCODE_COUNT,
            "Opcode {:?} id {} out of bounds (max {})",
            instr,
            id,
            BYTECODE_OPCODE_COUNT
        );
        assert!(ids.insert(id), "Duplicate opcode id {} for {:?}", id, instr);
    }

    assert_eq!(
        ids.len(),
        BYTECODE_OPCODE_COUNT,
        "HashSet size mismatch with BYTECODE_OPCODE_COUNT"
    );
}

fn binary_module(
    name: &str,
    operand_type: BytecodeType,
    result_type: BytecodeType,
    op: BytecodeInstr,
) -> BytecodeModule {
    let mut module = BytecodeModule::new();
    let mut func =
        BytecodeFunction::new(name.into(), vec![operand_type, operand_type], result_type);
    func.locals = vec![operand_type, operand_type];
    func.code.push(BytecodeInstr::LoadLocal(LocalId(0)));
    func.code.push(BytecodeInstr::LoadLocal(LocalId(1)));
    func.code.push(op);
    func.code.push(BytecodeInstr::Return);
    func.max_stack = 2;
    module.add_function(func);
    module
}

fn run_binary(
    module: &BytecodeModule,
    name: &str,
    left: VmValue,
    right: VmValue,
) -> Result<VmValue, VmError> {
    run_function(module, name, vec![left, right])
}

#[test]
fn vm_uint64_arithmetic_uses_checked_runtime_kernel() {
    let cases = [
        (BytecodeInstr::AddU64, 10u64, 20u64, 30u64),
        (BytecodeInstr::SubU64, 30, 20, 10),
        (BytecodeInstr::MulU64, 6, 7, 42),
        (BytecodeInstr::DivU64, 21, 7, 3),
    ];

    for (op, left, right, expected) in cases {
        let module = binary_module("op", BytecodeType::UInt64, BytecodeType::UInt64, op);
        let result =
            run_binary(&module, "op", VmValue::UInt64(left), VmValue::UInt64(right)).unwrap();
        assert_eq!(result, VmValue::UInt64(expected), "opcode {op:?}");
    }
}

#[test]
fn vm_uint64_arithmetic_reports_controlled_failures() {
    let add = binary_module(
        "add",
        BytecodeType::UInt64,
        BytecodeType::UInt64,
        BytecodeInstr::AddU64,
    );
    assert_eq!(
        run_binary(&add, "add", VmValue::UInt64(u64::MAX), VmValue::UInt64(1)),
        Err(VmError::UInt64Arithmetic(
            tempra_runtime::UInt64ArithmeticError::Overflow
        ))
    );

    let sub = binary_module(
        "sub",
        BytecodeType::UInt64,
        BytecodeType::UInt64,
        BytecodeInstr::SubU64,
    );
    assert_eq!(
        run_binary(&sub, "sub", VmValue::UInt64(0), VmValue::UInt64(1)),
        Err(VmError::UInt64Arithmetic(
            tempra_runtime::UInt64ArithmeticError::Underflow
        ))
    );

    let mul = binary_module(
        "mul",
        BytecodeType::UInt64,
        BytecodeType::UInt64,
        BytecodeInstr::MulU64,
    );
    assert_eq!(
        run_binary(&mul, "mul", VmValue::UInt64(u64::MAX), VmValue::UInt64(2)),
        Err(VmError::UInt64Arithmetic(
            tempra_runtime::UInt64ArithmeticError::Overflow
        ))
    );

    let div = binary_module(
        "div",
        BytecodeType::UInt64,
        BytecodeType::UInt64,
        BytecodeInstr::DivU64,
    );
    assert_eq!(
        run_binary(&div, "div", VmValue::UInt64(1), VmValue::UInt64(0)),
        Err(VmError::UInt64Arithmetic(
            tempra_runtime::UInt64ArithmeticError::DivisionByZero
        ))
    );
}

#[test]
fn vm_uint64_comparisons_are_unsigned() {
    let lt = binary_module(
        "lt",
        BytecodeType::UInt64,
        BytecodeType::Bool,
        BytecodeInstr::LtU64,
    );
    // `1` must compare below `u64::MAX`, unlike the signed reinterpretation.
    assert_eq!(
        run_binary(&lt, "lt", VmValue::UInt64(1), VmValue::UInt64(u64::MAX)).unwrap(),
        VmValue::Bool(true)
    );

    let gt = binary_module(
        "gt",
        BytecodeType::UInt64,
        BytecodeType::Bool,
        BytecodeInstr::GtU64,
    );
    assert_eq!(
        run_binary(&gt, "gt", VmValue::UInt64(u64::MAX), VmValue::UInt64(1)).unwrap(),
        VmValue::Bool(true)
    );
}

#[test]
fn vm_float64_division_follows_ieee_754() {
    let div = binary_module(
        "div",
        BytecodeType::Float64,
        BytecodeType::Float64,
        BytecodeInstr::DivF64,
    );

    assert_eq!(
        run_binary(&div, "div", VmValue::Float64(1.0), VmValue::Float64(0.0)).unwrap(),
        VmValue::Float64(f64::INFINITY)
    );
    assert_eq!(
        run_binary(&div, "div", VmValue::Float64(-1.0), VmValue::Float64(0.0)).unwrap(),
        VmValue::Float64(f64::NEG_INFINITY)
    );
    assert_eq!(
        run_binary(&div, "div", VmValue::Float64(1.0), VmValue::Float64(-0.0)).unwrap(),
        VmValue::Float64(f64::NEG_INFINITY)
    );

    match run_binary(&div, "div", VmValue::Float64(0.0), VmValue::Float64(0.0)).unwrap() {
        VmValue::Float64(value) => assert!(value.is_nan(), "0.0 / 0.0 must be NaN, got {value}"),
        other => panic!("expected Float64 NaN, got {other:?}"),
    }
}

#[test]
fn vm_float64_comparisons_and_negation_preserve_ieee_754() {
    let lt = binary_module(
        "lt",
        BytecodeType::Float64,
        BytecodeType::Bool,
        BytecodeInstr::LtF64,
    );
    let gt = binary_module(
        "gt",
        BytecodeType::Float64,
        BytecodeType::Bool,
        BytecodeInstr::GtF64,
    );

    // NaN is unordered: neither `<` nor `>` may hold.
    assert_eq!(
        run_binary(&lt, "lt", VmValue::Float64(f64::NAN), VmValue::Float64(1.0)).unwrap(),
        VmValue::Bool(false)
    );
    assert_eq!(
        run_binary(&gt, "gt", VmValue::Float64(f64::NAN), VmValue::Float64(1.0)).unwrap(),
        VmValue::Bool(false)
    );
    assert_eq!(
        run_binary(&lt, "lt", VmValue::Float64(0.0), VmValue::Float64(-0.0)).unwrap(),
        VmValue::Bool(false)
    );

    // Guideline lowering expresses unary negation as multiplication by -1.0.
    let neg = binary_module(
        "neg",
        BytecodeType::Float64,
        BytecodeType::Float64,
        BytecodeInstr::MulF64,
    );
    let negated = run_binary(&neg, "neg", VmValue::Float64(0.0), VmValue::Float64(-1.0)).unwrap();
    match negated {
        VmValue::Float64(value) => {
            assert_eq!(value, 0.0);
            assert!(
                value.is_sign_negative(),
                "negation must preserve signed -0.0"
            );
        }
        other => panic!("expected Float64, got {other:?}"),
    }
}

#[test]
fn vm_closure_no_captures_dispatches_and_returns() {
    use tempra_bytecode::function::BytecodeSignature;

    let mut module = BytecodeModule::new();
    let signature = module.intern_signature(BytecodeSignature {
        params: vec![BytecodeType::Int64],
        ret: BytecodeType::Int64,
    });
    let one = module.add_constant(BytecodeConstant::Int64(1));
    let ten = module.add_constant(BytecodeConstant::Int64(10));

    let mut lambda = BytecodeFunction::new(
        "lambda".into(),
        vec![BytecodeType::Int64],
        BytecodeType::Int64,
    );
    lambda.locals = lambda.params.clone();
    lambda.max_stack = 2;
    lambda.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::AddI64,
        BytecodeInstr::Return,
    ];
    let target = module.add_function(lambda);

    let mut main = BytecodeFunction::new("main".into(), vec![], BytecodeType::Int64);
    main.max_stack = 2;
    main.code = vec![
        BytecodeInstr::MakeClosure(target, 0),
        BytecodeInstr::ConstI64(ten),
        BytecodeInstr::CallClosure(signature, 1),
        BytecodeInstr::Return,
    ];
    module.add_function(main);

    assert_eq!(
        run_function(&module, "main", vec![]).unwrap(),
        VmValue::Int64(11)
    );
}

#[test]
fn vm_closure_capture_order_and_repeat_calls() {
    use tempra_bytecode::function::BytecodeSignature;

    let mut module = BytecodeModule::new();
    let signature = module.intern_signature(BytecodeSignature {
        params: vec![BytecodeType::Int64],
        ret: BytecodeType::Int64,
    });
    let seven = module.add_constant(BytecodeConstant::Int64(7));
    let ten = module.add_constant(BytecodeConstant::Int64(10));

    let mut lambda = BytecodeFunction::new(
        "lambda".into(),
        vec![BytecodeType::Int64, BytecodeType::Int64],
        BytecodeType::Int64,
    );
    lambda.locals = lambda.params.clone();
    lambda.max_stack = 2;
    lambda.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::AddI64,
        BytecodeInstr::Return,
    ];
    let target = module.add_function(lambda);

    let mut main = BytecodeFunction::new("main".into(), vec![], BytecodeType::Int64);
    main.locals = vec![BytecodeType::Callable(signature)];
    main.max_stack = 3;
    main.code = vec![
        BytecodeInstr::ConstI64(seven),
        BytecodeInstr::MakeClosure(target, 1),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::ConstI64(ten),
        BytecodeInstr::CallClosure(signature, 1),
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::ConstI64(ten),
        BytecodeInstr::CallClosure(signature, 1),
        BytecodeInstr::AddI64,
        BytecodeInstr::Return,
    ];
    module.add_function(main);

    assert_eq!(
        run_function(&module, "main", vec![]).unwrap(),
        VmValue::Int64(34)
    );
}

#[test]
fn vm_closure_as_function_parameter() {
    use tempra_bytecode::function::BytecodeSignature;

    let mut module = BytecodeModule::new();
    let signature = module.intern_signature(BytecodeSignature {
        params: vec![BytecodeType::Int64],
        ret: BytecodeType::Int64,
    });
    let one = module.add_constant(BytecodeConstant::Int64(1));
    let ten = module.add_constant(BytecodeConstant::Int64(10));

    let mut lambda = BytecodeFunction::new(
        "lambda".into(),
        vec![BytecodeType::Int64],
        BytecodeType::Int64,
    );
    lambda.locals = lambda.params.clone();
    lambda.max_stack = 2;
    lambda.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::AddI64,
        BytecodeInstr::Return,
    ];
    let lambda_id = module.add_function(lambda);

    let mut apply = BytecodeFunction::new(
        "apply".into(),
        vec![BytecodeType::Callable(signature), BytecodeType::Int64],
        BytecodeType::Int64,
    );
    apply.locals = apply.params.clone();
    apply.max_stack = 2;
    apply.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::CallClosure(signature, 1),
        BytecodeInstr::Return,
    ];
    let apply_id = module.add_function(apply);

    let mut main = BytecodeFunction::new("main".into(), vec![], BytecodeType::Int64);
    main.max_stack = 2;
    main.code = vec![
        BytecodeInstr::MakeClosure(lambda_id, 0),
        BytecodeInstr::ConstI64(ten),
        BytecodeInstr::Call(apply_id, 2),
        BytecodeInstr::Return,
    ];
    module.add_function(main);

    assert_eq!(
        run_function(&module, "main", vec![]).unwrap(),
        VmValue::Int64(11)
    );
}

// VM Parity 2B.1e.2: MakeClosureRef retains a frame-local handle, not a
// captured copy. Loading the hidden capture materializes its current value.
#[test]
fn vm_ref_borrow_slot_identity_and_late_dereference() {
    use tempra_bytecode::function::BytecodeSignature;
    let mut module = BytecodeModule::new();
    let signature = module.intern_signature(BytecodeSignature {
        params: vec![BytecodeType::Int64],
        ret: BytecodeType::Int64,
    });
    let ten = module.add_constant(BytecodeConstant::Int64(10));
    let five = module.add_constant(BytecodeConstant::Int64(5));

    let mut lambda = BytecodeFunction::new(
        "lambda".into(),
        vec![BytecodeType::Int64, BytecodeType::Int64],
        BytecodeType::Int64,
    );
    lambda.locals = vec![BytecodeType::Int64; 3];
    lambda.max_stack = 2;
    lambda.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(2)),
        BytecodeInstr::LoadLocal(LocalId(2)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::AddI64,
        BytecodeInstr::Return,
    ];
    let target = module.add_function(lambda);

    let mut main = BytecodeFunction::new("main".into(), vec![], BytecodeType::Int64);
    main.locals = vec![BytecodeType::Int64, BytecodeType::Callable(signature)];
    main.max_stack = 2;
    main.code = vec![
        BytecodeInstr::ConstI64(ten),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::BorrowLocal(LocalId(0)),
        BytecodeInstr::MakeClosureRef(target, 1),
        BytecodeInstr::StoreLocal(LocalId(1)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::ConstI64(five),
        BytecodeInstr::CallClosure(signature, 1),
        BytecodeInstr::Return,
    ];
    module.add_function(main);

    tempra_bytecode::verify::verify_module(&module).unwrap();
    assert_eq!(
        run_function(&module, "main", vec![]).unwrap(),
        VmValue::Int64(15)
    );
    // Borrowed closures now survive encode -> verified decode -> VM execution.
    let encoded = tempra_bytecode::serialize::encode_module(&module).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&encoded).unwrap();
    assert_eq!(
        run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(15)
    );
}

#[test]
fn vm_borrowed_callback_cross_frame_transitive_and_cached() {
    use tempra_bytecode::function::BytecodeSignature;
    use tempra_bytecode::serialize::{decode_and_verify_artifact, encode_module};
    let mut module = BytecodeModule::new();
    let signature = module.intern_signature(BytecodeSignature {
        params: vec![],
        ret: BytecodeType::Int64,
    });
    let base = module.add_constant(BytecodeConstant::Int64(7));
    let mut lambda = BytecodeFunction::new(
        "capture".into(),
        vec![BytecodeType::Int64],
        BytecodeType::Int64,
    );
    lambda.locals = lambda.params.clone();
    lambda.max_stack = 1;
    lambda.code = vec![BytecodeInstr::LoadLocal(LocalId(0)), BytecodeInstr::Return];
    let capture_id = module.add_function(lambda);
    let mut invoke = BytecodeFunction::new(
        "invoke".into(),
        vec![BytecodeType::Callable(signature)],
        BytecodeType::Int64,
    );
    invoke.locals = invoke.params.clone();
    invoke.max_stack = 1;
    invoke.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::CallClosure(signature, 0),
        BytecodeInstr::Return,
    ];
    let invoke_id = module.add_function(invoke);
    let mut twice = BytecodeFunction::new(
        "twice".into(),
        vec![BytecodeType::Callable(signature)],
        BytecodeType::Int64,
    );
    twice.locals = twice.params.clone();
    twice.max_stack = 2;
    twice.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::Call(invoke_id, 1),
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::Call(invoke_id, 1),
        BytecodeInstr::AddI64,
        BytecodeInstr::Return,
    ];
    let twice_id = module.add_function(twice);
    let mut main = BytecodeFunction::new("main".into(), vec![], BytecodeType::Int64);
    main.locals = vec![BytecodeType::Int64, BytecodeType::Callable(signature)];
    main.max_stack = 1;
    main.code = vec![
        BytecodeInstr::ConstI64(base),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::BorrowLocal(LocalId(0)),
        BytecodeInstr::MakeClosureRef(capture_id, 1),
        BytecodeInstr::StoreLocal(LocalId(1)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::Call(twice_id, 1),
        BytecodeInstr::Return,
    ];
    module.add_function(main);
    tempra_bytecode::verify::verify_module(&module).unwrap();
    let bytes = encode_module(&module).unwrap();
    let decoded = decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        run_function(&module, "main", vec![]).unwrap(),
        VmValue::Int64(14)
    );
    assert_eq!(
        run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(14)
    );
}

// 2B.5.A: the hidden mutable capture stores through its owner's frame slot.
#[test]
fn vm_inout_capture_updates_owner_across_calls_and_cache_roundtrip() {
    use tempra_bytecode::function::BytecodeSignature;
    use tempra_bytecode::serialize::{decode_and_verify_artifact, encode_module};
    let mut module = BytecodeModule::new();
    let signature = module.intern_signature(BytecodeSignature {
        params: vec![BytecodeType::Int64],
        ret: BytecodeType::Unit,
    });
    let ten = module.add_constant(BytecodeConstant::Int64(10));
    let five = module.add_constant(BytecodeConstant::Int64(5));
    let two = module.add_constant(BytecodeConstant::Int64(2));
    let mut child = BytecodeFunction::new(
        "mutate_capture".into(),
        vec![BytecodeType::Int64, BytecodeType::Int64],
        BytecodeType::Unit,
    );
    child.inout_params = vec![true, false];
    child.locals = child.params.clone();
    child.max_stack = 2;
    child.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::AddI64,
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::Return,
    ];
    let child_id = module.add_function(child);
    let mut main = BytecodeFunction::new("main".into(), vec![], BytecodeType::Int64);
    main.locals = vec![BytecodeType::Int64, BytecodeType::Callable(signature)];
    main.max_stack = 2;
    main.code = vec![
        BytecodeInstr::ConstI64(ten),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::BorrowLocalMut(LocalId(0)),
        BytecodeInstr::MakeClosureInout(child_id, 1),
        BytecodeInstr::StoreLocal(LocalId(1)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::ConstI64(five),
        BytecodeInstr::CallClosure(signature, 1),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::ConstI64(two),
        BytecodeInstr::CallClosure(signature, 1),
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::Return,
    ];
    module.add_function(main);
    tempra_bytecode::verify::verify_module(&module).unwrap();
    assert_eq!(
        run_function(&module, "main", vec![]).unwrap(),
        VmValue::Int64(17)
    );
    let bytes = encode_module(&module).unwrap();
    let restored = decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        run_function(&restored.module, "main", vec![]).unwrap(),
        VmValue::Int64(17)
    );
}

/// The inout signature is part of the bytecode contract and is checked again
/// after deserializing an untrusted module.
fn vm_inout_scalar_module() -> BytecodeModule {
    let mut module = BytecodeModule::new();
    let ten = module.add_constant(BytecodeConstant::Int64(10));
    let one = module.add_constant(BytecodeConstant::Int64(1));
    let mut inc = BytecodeFunction::new(
        "increment".into(),
        vec![BytecodeType::Int64],
        BytecodeType::Unit,
    );
    inc.inout_params = vec![true];
    inc.locals = inc.params.clone();
    inc.max_stack = 2;
    inc.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::AddI64,
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::Return,
    ];
    let inc_id = module.add_function(inc);
    let mut main = BytecodeFunction::new("main".into(), vec![], BytecodeType::Int64);
    main.locals = vec![BytecodeType::Int64];
    main.max_stack = 2;
    main.code = vec![
        BytecodeInstr::ConstI64(ten),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::BorrowLocalMut(LocalId(0)),
        BytecodeInstr::Call(inc_id, 1),
        BytecodeInstr::BorrowLocalMut(LocalId(0)),
        BytecodeInstr::Call(inc_id, 1),
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::Return,
    ];
    module.add_function(main);
    module
}

#[test]
fn vm_inout_scalar_parameters_preserve_owner_and_release_between_calls() {
    use tempra_bytecode::serialize::{decode_and_verify_artifact, encode_module};
    let module = vm_inout_scalar_module();
    tempra_bytecode::verify::verify_module(&module).unwrap();
    assert_eq!(
        run_function(&module, "main", vec![]).unwrap(),
        VmValue::Int64(12)
    );
    let bytes = encode_module(&module).unwrap();
    let restored = decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(restored.module.functions[0].inout_params, vec![true]);
    assert_eq!(
        run_function(&restored.module, "main", vec![]).unwrap(),
        VmValue::Int64(12)
    );
}

#[test]
fn vm_inout_verifier_rejects_by_value_for_exclusive_parameter() {
    let mut module = vm_inout_scalar_module();
    let main = module.functions.last_mut().unwrap();
    main.code[2] = BytecodeInstr::LoadLocal(LocalId(0));
    assert!(tempra_bytecode::verify::verify_module(&module).is_err());
}

#[test]
fn vm_inout_verifier_rejects_exclusive_handle_for_by_value_parameter() {
    let mut module = vm_inout_scalar_module();
    module.functions[0].inout_params = vec![false];
    assert!(tempra_bytecode::verify::verify_module(&module).is_err());
}

#[test]
fn vm_inout_verifier_rejects_invalid_signature_metadata() {
    let mut module = vm_inout_scalar_module();
    module.functions[0].inout_params.clear();
    assert!(tempra_bytecode::verify::verify_module(&module).is_err());
}

#[test]
fn vm_inout_verifier_rejects_invalid_empty_function_metadata() {
    let mut module = BytecodeModule::new();
    let mut empty = BytecodeFunction::new(
        "empty".into(),
        vec![BytecodeType::Int64],
        BytecodeType::Unit,
    );
    empty.inout_params.clear();
    module.add_function(empty);
    assert!(tempra_bytecode::verify::verify_module(&module).is_err());
}

#[test]
fn vm_inout_verifier_rejects_owner_read_while_exclusive_argument_pending() {
    let mut module = vm_inout_scalar_module();
    let main = module.functions.last_mut().unwrap();
    // Before calling increment, an ordinary read of counter would alias the
    // still-pending exclusive borrow.
    main.code.insert(3, BytecodeInstr::LoadLocal(LocalId(0)));
    main.code.insert(4, BytecodeInstr::Pop);
    assert!(tempra_bytecode::verify::verify_module(&module).is_err());
}

/// Bytecode-level fixture: exclusive subview mutations detach owning copies,
/// and sequential calls release the loan without releasing the owner.
fn vm_exclusive_slice_module() -> BytecodeModule {
    let mut module = BytecodeModule::new();
    let ten = module.add_constant(BytecodeConstant::Int64(10));
    let twenty = module.add_constant(BytecodeConstant::Int64(20));
    let thirty = module.add_constant(BytecodeConstant::Int64(30));
    let zero = module.add_constant(BytecodeConstant::Int64(0));
    let one = module.add_constant(BytecodeConstant::Int64(1));
    let three = module.add_constant(BytecodeConstant::Int64(3));
    let ninety_nine = module.add_constant(BytecodeConstant::Int64(99));
    let mut mutate = BytecodeFunction::new(
        "mutate".into(),
        vec![BytecodeType::ExclusiveSlice],
        BytecodeType::Unit,
    );
    mutate.inout_params = vec![true];
    mutate
        .exclusive_slice_elements
        .insert(0, tempra_bytecode::owned_layout::OwnedReadShape::Int64);
    mutate.locals = mutate.params.clone();
    mutate.max_stack = 2;
    mutate.code = vec![
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(ninety_nine),
        BytecodeInstr::InoutSliceSet(LocalId(0)),
        BytecodeInstr::Return,
    ];
    let target = module.add_function(mutate);
    let mut main = BytecodeFunction::new("main".into(), vec![], BytecodeType::Int64);
    main.locals = vec![BytecodeType::Any, BytecodeType::Any];
    main.max_stack = 3;
    main.code = vec![
        BytecodeInstr::ConstI64(ten),
        BytecodeInstr::ConstI64(twenty),
        BytecodeInstr::ConstI64(thirty),
        BytecodeInstr::MakeArray(3),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(1)),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::ConstI64(three),
        BytecodeInstr::BorrowSliceMut(LocalId(0)),
        BytecodeInstr::Call(target, 1),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::ConstI64(three),
        BytecodeInstr::BorrowSliceMut(LocalId(0)),
        BytecodeInstr::Call(target, 1),
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::GetIndex,
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::GetIndex,
        BytecodeInstr::AddI64,
        BytecodeInstr::Return,
    ];
    module.add_function(main);
    module
}

#[test]
fn vm_exclusive_slice_roundtrip_and_copy_isolation() {
    use tempra_bytecode::serialize::{decode_and_verify_artifact, encode_module};
    let module = vm_exclusive_slice_module();
    tempra_bytecode::verify::verify_module(&module).unwrap();
    assert_eq!(
        run_function(&module, "main", vec![]).unwrap(),
        VmValue::Int64(119)
    );
    let restored = decode_and_verify_artifact(&encode_module(&module).unwrap()).unwrap();
    assert_eq!(
        restored.module.functions[0].params,
        vec![BytecodeType::ExclusiveSlice]
    );
    assert_eq!(
        run_function(&restored.module, "main", vec![]).unwrap(),
        VmValue::Int64(119)
    );
}

#[test]
fn vm_exclusive_slice_rejects_raw_handle_duplication() {
    let mut module = vm_exclusive_slice_module();
    module.functions[1].code.insert(10, BytecodeInstr::Dup);
    module.functions[1].code.insert(11, BytecodeInstr::Pop);
    assert!(tempra_bytecode::verify::verify_module(&module).is_err());
}

#[test]
fn vm_exclusive_slice_rejects_descriptor_materialization() {
    let mut module = vm_exclusive_slice_module();
    module.functions[0]
        .code
        .insert(0, BytecodeInstr::LoadLocal(LocalId(0)));
    module.functions[0].code.insert(1, BytecodeInstr::Pop);
    assert!(tempra_bytecode::verify::verify_module(&module).is_err());
}

#[test]
fn vm_exclusive_slice_rejects_ordinary_slice_argument() {
    let mut module = vm_exclusive_slice_module();
    module.functions[1]
        .code
        .insert(7, BytecodeInstr::LoadLocal(LocalId(0)));
    module.functions[1].code[10] = BytecodeInstr::Slice;
    assert!(tempra_bytecode::verify::verify_module(&module).is_err());
}

#[test]
fn vm_exclusive_slice_rejects_missing_inout_flag() {
    let mut module = vm_exclusive_slice_module();
    module.functions[0].inout_params[0] = false;
    assert!(tempra_bytecode::verify::verify_module(&module).is_err());
}

#[test]
fn vm_exclusive_slice_rejects_simultaneous_owner_borrows() {
    let mut module = vm_exclusive_slice_module();
    let main = &mut module.functions[1];
    let second_borrow = main.code[7..10].to_vec();
    main.code.splice(10..10, second_borrow);
    main.code.insert(13, BytecodeInstr::Call(FunctionId(0), 1));
    assert!(tempra_bytecode::verify::verify_module(&module).is_err());
}

#[test]
fn a1_vm_inout_read_is_a_value_snapshot() {
    let mut module = vm_inout_scalar_module();
    let twenty = module.add_constant(BytecodeConstant::Int64(20));
    let child = &mut module.functions[0];
    child.ret = BytecodeType::Int64;
    child.locals.push(BytecodeType::Int64);
    child.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(1)),
        BytecodeInstr::ConstI64(twenty),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::Return,
    ];
    let main = &mut module.functions[1];
    main.code.drain(4..6);
    main.code.insert(5, BytecodeInstr::AddI64);
    tempra_bytecode::verify::verify_module(&module).unwrap();
    assert_eq!(
        run_function(&module, "main", vec![]).unwrap(),
        VmValue::Int64(30)
    );
}

#[test]
fn a1_verifier_rejects_plain_calls_even_without_any_borrow_opcode() {
    let mut module = vm_inout_scalar_module();
    let main = module.functions.last_mut().unwrap();
    main.code[2] = BytecodeInstr::LoadLocal(LocalId(0));
    main.code[4] = BytecodeInstr::LoadLocal(LocalId(0));
    let error = tempra_bytecode::verify::verify_module(&module).unwrap_err();
    assert!(error
        .to_string()
        .contains("violates the verified inout/non-escape contract"));
    let bytes = tempra_bytecode::serialize::encode_module(&module).unwrap();
    assert!(tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).is_err());
}

#[test]
fn a1_verifier_rejects_pending_exclusive_fused_local_reads() {
    let module = vm_inout_scalar_module();
    for read in [
        BytecodeInstr::AddI64LL(LocalId(0), LocalId(0)),
        BytecodeInstr::AddI64LC(LocalId(0), tempra_bytecode::constant::ConstId(0)),
    ] {
        let mut invalid = module.clone();
        let main = invalid.functions.last_mut().unwrap();
        main.code.insert(3, read);
        main.code.insert(4, BytecodeInstr::Pop);
        let error = tempra_bytecode::verify::verify_module(&invalid).unwrap_err();
        assert!(error.to_string().contains("exclusive argument is pending"));
    }
}

#[test]
fn a3_2a_read_slice_boundary_checks_descriptor() {
    let mut module = BytecodeModule::new();
    let mut function = BytecodeFunction::new(
        "observe".into(),
        vec![BytecodeType::ReadSlice],
        BytecodeType::Int64,
    );
    function.locals = function.params.clone();
    function.max_stack = 1;
    function.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::Len,
        BytecodeInstr::Return,
    ];
    module.add_function(function);
    // Host values cannot fabricate a loan to a VM frame. Even a plausible
    // range is insufficient without the original live owner.
    let forged = VmValue::ReadLoan(crate::value::VmBorrow {
        owner_frame: 99,
        local_id: LocalId(0),
        mutable: false,
        byte_view: false,
        range: Some((0, 1)),
        element: None,
        field: None,
        indexed: None,
    });
    assert!(matches!(run_function(&module, "observe", vec![forged]),
        Err(VmError::Message(message)) if message.contains("cannot enter the VM from the host")));
    let wrong_type = VmValue::Array(std::rc::Rc::new(vec![VmValue::Int64(7)]));
    assert!(matches!(
        run_function(&module, "observe", vec![wrong_type]),
        Err(VmError::TypeMismatch { .. })
    ));
}

fn a3_2b1_vm_downgrade_module() -> BytecodeModule {
    let mut module = BytecodeModule::new();
    let zero = module.add_constant(BytecodeConstant::Int64(0));
    let one = module.add_constant(BytecodeConstant::Int64(1));
    let two = module.add_constant(BytecodeConstant::Int64(2));
    let three = module.add_constant(BytecodeConstant::Int64(3));
    let ten = module.add_constant(BytecodeConstant::Int64(10));
    let twenty = module.add_constant(BytecodeConstant::Int64(20));
    let thirty = module.add_constant(BytecodeConstant::Int64(30));
    let ninety_nine = module.add_constant(BytecodeConstant::Int64(99));
    let forty_two = module.add_constant(BytecodeConstant::Int64(42));
    let mut normalize = BytecodeFunction::new(
        "normalize".into(),
        vec![BytecodeType::ExclusiveSlice],
        BytecodeType::ReadSlice,
    );
    normalize.inout_params[0] = true;
    normalize
        .exclusive_slice_elements
        .insert(0, tempra_bytecode::owned_layout::OwnedReadShape::Int64);
    normalize.return_provenance = tempra_bytecode::function::BytecodeReturnProvenance::Borrowed(0);
    normalize.locals = normalize.params.clone();
    normalize.max_stack = 2;
    normalize.code = vec![
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(ninety_nine),
        BytecodeInstr::InoutSliceSet(LocalId(0)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(two),
        BytecodeInstr::ReadInoutSlice(LocalId(0)),
        BytecodeInstr::Return,
    ];
    let normalize_id = module.add_function(normalize);
    let mut overwrite = BytecodeFunction::new(
        "overwrite".into(),
        vec![BytecodeType::ExclusiveSlice],
        BytecodeType::Unit,
    );
    overwrite.inout_params[0] = true;
    overwrite
        .exclusive_slice_elements
        .insert(0, tempra_bytecode::owned_layout::OwnedReadShape::Int64);
    overwrite.locals = overwrite.params.clone();
    overwrite.max_stack = 2;
    overwrite.code = vec![
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(forty_two),
        BytecodeInstr::InoutSliceSet(LocalId(0)),
        BytecodeInstr::Return,
    ];
    let overwrite_id = module.add_function(overwrite);
    let mut main = BytecodeFunction::new("main".into(), vec![], BytecodeType::Int64);
    main.locals = vec![
        BytecodeType::Any,
        BytecodeType::ReadSlice,
        BytecodeType::Int64,
    ];
    main.max_stack = 3;
    main.code = vec![
        BytecodeInstr::ConstI64(ten),
        BytecodeInstr::ConstI64(twenty),
        BytecodeInstr::ConstI64(thirty),
        BytecodeInstr::MakeArray(3),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(three),
        BytecodeInstr::BorrowSliceMut(LocalId(0)),
        BytecodeInstr::Call(normalize_id, 1),
        BytecodeInstr::StoreLocal(LocalId(1)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::GetIndex,
        BytecodeInstr::StoreLocal(LocalId(2)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::BorrowSliceMut(LocalId(0)),
        BytecodeInstr::Call(overwrite_id, 1),
        BytecodeInstr::LoadLocal(LocalId(2)),
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::GetIndex,
        BytecodeInstr::AddI64,
        BytecodeInstr::Return,
    ];
    module.add_function(main);
    module
}

#[test]
fn a3_2b1_vm_downgrade_releases_exclusive_loan_and_honors_last_use() {
    let module = a3_2b1_vm_downgrade_module();
    tempra_bytecode::verify::verify_module(&module).unwrap();
    assert_eq!(
        run_function(&module, "main", vec![]).unwrap(),
        VmValue::Int64(141)
    );
    let bytes = tempra_bytecode::serialize::encode_module(&module).unwrap();
    let decoded = tempra_bytecode::serialize::decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(
        run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::Int64(141)
    );
}

#[test]
fn a3_2b1_vm_rejects_reborrow_with_live_returned_read_loan() {
    let mut module = a3_2b1_vm_downgrade_module();
    let main = &mut module.functions[2];
    main.code.splice(
        18..18,
        [
            BytecodeInstr::LoadLocal(LocalId(1)),
            BytecodeInstr::Len,
            BytecodeInstr::Pop,
        ],
    );
    let error = tempra_bytecode::verify::verify_module(&module).unwrap_err();
    assert!(error.to_string().contains("frame read loan is live"));
}

#[test]
fn a3_2b1_vm_rejects_laundering_read_loan_into_any_slot() {
    let mut module = a3_2b1_vm_downgrade_module();
    module.functions[2].locals[1] = BytecodeType::Any;
    let error = tempra_bytecode::verify::verify_module(&module).unwrap_err();
    assert!(error.to_string().contains("unsupported operation or ABI"));
}

#[test]
fn a3_2b1_vm_checks_downgrade_bounds() {
    let mut module = a3_2b1_vm_downgrade_module();
    let four = module.add_constant(BytecodeConstant::Int64(4));
    module.functions[0].code[4] = BytecodeInstr::ConstI64(four);
    tempra_bytecode::verify::verify_module(&module).unwrap();
    assert!(matches!(
        run_function(&module, "main", vec![]),
        Err(VmError::InvalidSliceRange { .. })
    ));
}

#[test]
fn a3_2b1_vm_rejects_forged_host_read_loan() {
    use crate::value::VmBorrow;
    let mut module = BytecodeModule::new();
    let mut observe = BytecodeFunction::new(
        "observe".into(),
        vec![BytecodeType::ReadSlice],
        BytecodeType::Int64,
    );
    observe.locals = observe.params.clone();
    observe.max_stack = 1;
    observe.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::Len,
        BytecodeInstr::Return,
    ];
    module.add_function(observe);
    let forged = VmValue::ReadLoan(VmBorrow {
        owner_frame: 1,
        local_id: LocalId(0),
        mutable: false,
        byte_view: false,
        range: Some((0, 1)),
        element: None,
        field: None,
        indexed: None,
    });
    let error = run_function(&module, "observe", vec![forged]).unwrap_err();
    assert!(error
        .to_string()
        .contains("cannot enter the VM from the host"));
}

#[test]
fn a3_2b1_vm_checks_opaque_escape_in_legacy_read_parameter_callee() {
    let mut module = a3_2b1_vm_downgrade_module();
    let mut pack = BytecodeFunction::new(
        "pack".into(),
        vec![BytecodeType::ReadSlice],
        BytecodeType::Unit,
    );
    pack.locals = pack.params.clone();
    pack.max_stack = 1;
    pack.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::MakeTuple(1),
        BytecodeInstr::Pop,
        BytecodeInstr::Return,
    ];
    let pack_id = module.add_function(pack);
    module.functions[2].code.splice(
        10..10,
        [
            BytecodeInstr::LoadLocal(LocalId(1)),
            BytecodeInstr::Call(pack_id, 1),
        ],
    );
    // An ordinary read parameter can carry a frame loan from its caller.
    // This escape is now rejected before execution, independently of the caller.
    let error = tempra_bytecode::verify::verify_module(&module).unwrap_err();
    assert!(error.to_string().contains("frame read loan escapes"));
    assert!(run_function(&module, "main", vec![]).is_err());
}

fn a3_2b2_read_array_module() -> BytecodeModule {
    let mut module = BytecodeModule::new();
    let zero = module.add_constant(BytecodeConstant::Int64(0));
    let one = module.add_constant(BytecodeConstant::Int64(1));
    let mut f = BytecodeFunction::new(
        "observe".into(),
        vec![BytecodeType::Any],
        BytecodeType::Int64,
    );
    f.locals = f.params.clone();
    f.max_stack = 3;
    f.code = vec![
        BytecodeInstr::BorrowReadArray(LocalId(0)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::Slice,
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::GetIndex,
        BytecodeInstr::Return,
    ];
    module.add_function(f);
    module
}

#[test]
fn a3_2b2_vm_reads_original_array() {
    let module = a3_2b2_read_array_module();
    let data = VmValue::Array(std::rc::Rc::new(vec![VmValue::Int64(7)]));
    assert_eq!(
        run_function(&module, "observe", vec![data]).unwrap(),
        VmValue::Int64(7)
    );
}

#[test]
fn a3_2b2_vm_rejects_non_array_owner() {
    let module = a3_2b2_read_array_module();
    assert!(matches!(
        run_function(&module, "observe", vec![VmValue::Int64(7)]),
        Err(VmError::ExpectedArrayOrSlice)
    ));
}

fn a3_2b2_f01_vm_array_reborrow_fixture() -> BytecodeModule {
    let mut module = a3_2b2_read_array_module();
    module.functions[0].inout_params[0] = true;
    module.functions[0].whole_place_contracts.insert(
        0,
        tempra_bytecode::owned_layout::OwnedReadShape::Array(Box::new(
            tempra_bytecode::owned_layout::OwnedReadShape::Int64,
        )),
    );
    let mut main =
        BytecodeFunction::new("main".into(), vec![BytecodeType::Any], BytecodeType::Int64);
    // BorrowLocalMut requires an actual non-repeating owner initialization,
    // not a by-value incoming parameter. Store the host value into a new local.
    main.locals = vec![BytecodeType::Any, BytecodeType::Any];
    main.max_stack = 1;
    main.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(1)),
        BytecodeInstr::BorrowLocalMut(LocalId(1)),
        BytecodeInstr::Call(FunctionId(0), 1),
        BytecodeInstr::Return,
    ];
    module.add_function(main);
    module
}

#[test]
fn a3_2b2_f01_vm_resolves_original_owner_and_releases_frames() {
    let module = a3_2b2_f01_vm_array_reborrow_fixture();
    let buffer = std::rc::Rc::new(vec![VmValue::Int64(7)]);
    assert_eq!(
        run_function(&module, "main", vec![VmValue::Array(buffer.clone())]).unwrap(),
        VmValue::Int64(7)
    );
    assert_eq!(std::rc::Rc::strong_count(&buffer), 1);
}

#[test]
fn a3_2b2_f01_vm_rejects_non_array_exclusive_owner() {
    let module = a3_2b2_f01_vm_array_reborrow_fixture();
    assert!(matches!(
        run_function(&module, "main", vec![VmValue::Int64(7)]),
        Err(VmError::ExpectedArrayOrSlice)
    ));
}

#[test]
fn a4_1a_vm_materializes_only_explicit_owned_values() {
    let mut module = a3_2b2_read_array_module();
    module.functions[0].ret = BytecodeType::Any;
    for value in [
        VmValue::String("owned".into()),
        VmValue::Array(std::rc::Rc::new(vec![VmValue::String("nested".into())])),
        VmValue::Tuple(vec![VmValue::Int64(7), VmValue::String("tuple".into())]),
        VmValue::Enum(
            "Option".into(),
            "Some".into(),
            vec![VmValue::String("some".into())],
        ),
        VmValue::Enum("Option".into(), "None".into(), vec![]),
        VmValue::Enum("Result".into(), "Ok".into(), vec![VmValue::Int64(7)]),
        VmValue::Enum(
            "Result".into(),
            "Err".into(),
            vec![VmValue::String("error".into())],
        ),
    ] {
        let data = VmValue::Array(std::rc::Rc::new(vec![value.clone()]));
        assert_eq!(run_function(&module, "observe", vec![data]).unwrap(), value);
    }
}

#[test]
fn a4_1a_vm_rejects_nested_uncertified_values_from_any() {
    use crate::value::VmBorrow;
    let mut module = a3_2b2_read_array_module();
    module.functions[0].ret = BytecodeType::Any;
    let foreign_loan = VmValue::BorrowedLocal(crate::value::VmBorrow {
        owner_frame: 99,
        local_id: LocalId(0),
        mutable: false,
        byte_view: false,
        range: Some((0, 1)),
        element: None,
        field: None,
        indexed: None,
    });
    let handle = VmValue::BorrowedLocal(VmBorrow {
        owner_frame: 99,
        local_id: LocalId(0),
        mutable: false,
        byte_view: false,
        range: None,
        element: None,
        field: None,
        indexed: None,
    });
    for (index, value) in [
        foreign_loan.clone(),
        VmValue::Array(std::rc::Rc::new(vec![foreign_loan.clone()])),
        VmValue::Tuple(vec![VmValue::Int64(7), foreign_loan.clone()]),
        VmValue::Enum("Option".into(), "Some".into(), vec![foreign_loan]),
        VmValue::Tuple(vec![handle]),
        VmValue::Struct {
            name: "Uncertified".into(),
            fields: vec![],
        },
        VmValue::Enum("Option".into(), "Some".into(), vec![]),
    ]
    .into_iter()
    .enumerate()
    {
        let expected = if index < 5 {
            "cannot enter the VM from the host"
        } else {
            "not an explicitly owned value"
        };
        let data = VmValue::Array(std::rc::Rc::new(vec![value]));
        assert!(matches!(
            run_function(&module, "observe", vec![data]),
            Err(VmError::Message(message)) if message.contains(expected)
        ));
    }
}

#[test]
fn a4_1a2_vm_checks_concrete_struct_layout_before_copy() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = a3_2b2_read_array_module();
    module.functions[0].ret = BytecodeType::Any;
    module
        .owned_struct_layouts
        .insert("Point".into(), [("x".into(), Shape::Int64)].into());
    module.owned_struct_layouts.insert(
        "Record".into(),
        [
            ("label".into(), Shape::String),
            (
                "points".into(),
                Shape::Array(Box::new(Shape::Struct("Point".into()))),
            ),
        ]
        .into(),
    );
    let point = |name: &str, value: VmValue| VmValue::Struct {
        name: name.into(),
        fields: vec![("x".into(), value)],
    };
    let record = |points: Vec<VmValue>| VmValue::Struct {
        name: "Record".into(),
        fields: vec![
            ("points".into(), VmValue::Array(std::rc::Rc::new(points))),
            ("label".into(), VmValue::String("owned".into())),
        ],
    };
    let value = record(vec![point("Point", VmValue::Int64(42))]);
    let buffer = std::rc::Rc::new(vec![value.clone()]);
    assert_eq!(
        run_function(&module, "observe", vec![VmValue::Array(buffer.clone())]).unwrap(),
        value
    );
    assert_eq!(std::rc::Rc::strong_count(&buffer), 1);
    let foreign_loan = VmValue::BorrowedLocal(crate::value::VmBorrow {
        owner_frame: 99,
        local_id: LocalId(0),
        mutable: false,
        byte_view: false,
        range: Some((0, 1)),
        element: None,
        field: None,
        indexed: None,
    });
    for (index, value) in [
        point("Unknown", VmValue::Int64(1)),
        point("Point", VmValue::String("wrong".into())),
        record(vec![point("Point", foreign_loan)]),
        record(vec![point("Unknown", VmValue::Int64(1))]),
        VmValue::Struct {
            name: "Point".into(),
            fields: vec![],
        },
        VmValue::Struct {
            name: "Point".into(),
            fields: vec![("y".into(), VmValue::Int64(1))],
        },
    ]
    .into_iter()
    .enumerate()
    {
        let expected = if index == 2 {
            "cannot enter the VM from the host"
        } else {
            "not an explicitly owned value"
        };
        assert!(
            matches!(run_function(&module, "observe", vec![VmValue::Array(std::rc::Rc::new(vec![value]))]), Err(VmError::Message(message)) if message.contains(expected))
        );
    }
}

#[test]
fn a4_1a2c_vm_enum_read_loan_checks_all_concrete_payloads() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = a3_2b2_read_array_module();
    module.functions[0].ret = BytecodeType::Any;
    module
        .owned_struct_layouts
        .insert("Point".into(), [("x".into(), Shape::Int64)].into());
    module.owned_enum_layouts.insert(
        "Choice".into(),
        [
            ("Empty".into(), vec![]),
            (
                "Value".into(),
                vec![Shape::Struct("Point".into()), Shape::String],
            ),
        ]
        .into(),
    );
    let point = VmValue::Struct {
        name: "Point".into(),
        fields: vec![("x".into(), VmValue::Int64(42))],
    };
    let owned = VmValue::Enum(
        "Choice".into(),
        "Value".into(),
        vec![point.clone(), VmValue::String("ok".into())],
    );
    let buffer = std::rc::Rc::new(vec![owned.clone()]);
    assert_eq!(
        run_function(&module, "observe", vec![VmValue::Array(buffer.clone())]).unwrap(),
        owned
    );
    assert_eq!(std::rc::Rc::strong_count(&buffer), 1);
    let foreign_loan = VmValue::BorrowedLocal(crate::value::VmBorrow {
        owner_frame: 99,
        local_id: LocalId(0),
        mutable: false,
        byte_view: false,
        range: Some((0, 1)),
        element: None,
        field: None,
        indexed: None,
    });
    for (index, value) in [
        VmValue::Enum("Choice".into(), "Missing".into(), vec![]),
        VmValue::Enum("Choice".into(), "Value".into(), vec![point.clone()]),
        VmValue::Enum("Choice".into(), "Value".into(), vec![point, foreign_loan]),
        VmValue::Enum("Unknown".into(), "Empty".into(), vec![]),
    ]
    .into_iter()
    .enumerate()
    {
        let expected = if index == 2 {
            "cannot enter the VM from the host"
        } else {
            "not an explicitly owned value"
        };
        let data = VmValue::Array(std::rc::Rc::new(vec![value]));
        assert!(
            matches!(run_function(&module, "observe", vec![data]), Err(VmError::Message(message)) if message.contains(expected))
        );
    }
}

#[test]
fn a4_1a2c_vm_certified_constructor_checks_erased_argument() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = BytecodeModule::new();
    module.owned_enum_layouts.insert(
        "Choice".into(),
        [("Value".into(), vec![Shape::Int64])].into(),
    );
    let name = module.add_constant(BytecodeConstant::String("Choice".into()));
    let variant = module.add_constant(BytecodeConstant::String("Value".into()));
    let mut f = BytecodeFunction::new("make".into(), vec![BytecodeType::Any], BytecodeType::Any);
    f.locals = f.params.clone();
    f.max_stack = 1;
    f.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::MakeEnum(name, variant, 1),
        BytecodeInstr::Return,
    ];
    module.add_function(f);
    let good = VmValue::Int64(7);
    assert_eq!(
        run_function(&module, "make", vec![good.clone()]).unwrap(),
        VmValue::Enum("Choice".into(), "Value".into(), vec![good])
    );
    assert!(
        matches!(run_function(&module, "make", vec![VmValue::String("bad".into())]), Err(VmError::Message(message)) if message.contains("invalid certified enum payload"))
    );
}

#[test]
fn a4_1b1_erased_array_interval_must_match_element_contract() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = BytecodeModule::new();
    let zero = module.add_constant(BytecodeConstant::Int64(0));
    let two = module.add_constant(BytecodeConstant::Int64(2));
    let mut target = BytecodeFunction::new(
        "observe".into(),
        vec![BytecodeType::ExclusiveSlice],
        BytecodeType::Unit,
    );
    target.inout_params[0] = true;
    target.exclusive_slice_elements.insert(0, Shape::String);
    target.locals = target.params.clone();
    target.code = vec![BytecodeInstr::Return];
    let id = module.add_function(target);
    let mut main =
        BytecodeFunction::new("main".into(), vec![BytecodeType::Any], BytecodeType::Unit);
    // A by-value parameter cannot be a borrowed source under the
    // current frame contract. Initialize an owned local exactly once.
    main.locals = vec![BytecodeType::Any, BytecodeType::Any];
    main.max_stack = 2;
    main.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(1)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(two),
        BytecodeInstr::BorrowSliceMut(LocalId(1)),
        BytecodeInstr::Call(id, 1),
        BytecodeInstr::Return,
    ];
    module.add_function(main);
    tempra_bytecode::verify::verify_module(&module).unwrap();
    let owned = |values| VmValue::Array(std::rc::Rc::new(values));
    assert_eq!(
        run_function(
            &module,
            "main",
            vec![owned(vec![
                VmValue::String("a".into()),
                VmValue::String("b".into())
            ])]
        )
        .unwrap(),
        VmValue::Unit
    );
    // A callee which does not read or write still requires the correct shape.
    let error = run_function(
        &module,
        "main",
        vec![owned(vec![VmValue::String("a".into()), VmValue::Int64(2)])],
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("source violates element contract"),
        "{error}"
    );
}

#[test]
fn a4_1b1_erased_store_cannot_change_string_element_type() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = vm_exclusive_slice_module();
    let zero = module.add_constant(BytecodeConstant::Int64(0));
    let one = module.add_constant(BytecodeConstant::Int64(1));
    let text = module.add_constant(BytecodeConstant::String("original".into()));
    let wrong = module.add_constant(BytecodeConstant::Int64(9));
    let target = &mut module.functions[0];
    target.exclusive_slice_elements.insert(0, Shape::String);
    target.max_stack = 3;
    target.code = vec![
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(wrong),
        BytecodeInstr::MakeArray(1),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::GetIndex,
        BytecodeInstr::InoutSliceSet(LocalId(0)),
        BytecodeInstr::Return,
    ];
    let main = &mut module.functions[1];
    main.ret = BytecodeType::Unit;
    main.locals = vec![BytecodeType::Any];
    main.max_stack = 2;
    main.code = vec![
        BytecodeInstr::ConstString(text),
        BytecodeInstr::MakeArray(1),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::BorrowSliceMut(LocalId(0)),
        BytecodeInstr::Call(FunctionId(0), 1),
        BytecodeInstr::Return,
    ];
    tempra_bytecode::verify::verify_module(&module).unwrap();
    let error = run_function(&module, "main", vec![]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("write violates element contract"),
        "{error}"
    );
}

/// The host supplies erased values; only the interval and each replacement
/// are certified against the nested element shape.
fn a4_1b2_nested_exclusive_fixture() -> BytecodeModule {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = BytecodeModule::new();
    let zero = module.add_constant(BytecodeConstant::Int64(0));
    let one = module.add_constant(BytecodeConstant::Int64(1));
    let mut target = BytecodeFunction::new(
        "replace".into(),
        vec![BytecodeType::ExclusiveSlice, BytecodeType::Any],
        BytecodeType::Any,
    );
    target.inout_params[0] = true;
    target
        .exclusive_slice_elements
        .insert(0, Shape::Array(Box::new(Shape::Int64)));
    target.locals = vec![
        BytecodeType::ExclusiveSlice,
        BytecodeType::Any,
        BytecodeType::Any,
    ];
    target.max_stack = 2;
    target.code = vec![
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::InoutSliceGet(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(2)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::InoutSliceSet(LocalId(0)),
        BytecodeInstr::LoadLocal(LocalId(2)),
        BytecodeInstr::Return,
    ];
    let id = module.add_function(target);
    let mut main = BytecodeFunction::new(
        "main".into(),
        vec![BytecodeType::Any, BytecodeType::Any],
        BytecodeType::Any,
    );
    main.locals = vec![BytecodeType::Any; 3];
    main.max_stack = 2;
    main.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(2)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::BorrowSliceMut(LocalId(2)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::Call(id, 2),
        BytecodeInstr::Return,
    ];
    module.add_function(main);
    module
}

#[test]
fn a4_1b2_erased_nested_contract_checks_source_and_store() {
    let module = a4_1b2_nested_exclusive_fixture();
    tempra_bytecode::verify::verify_module(&module).unwrap();
    let array = |values| VmValue::Array(std::rc::Rc::new(values));
    let old = array(vec![VmValue::Int64(42)]);
    let replacement = array(vec![VmValue::Int64(9)]);
    let wrong = array(vec![VmValue::String("wrong".into())]);
    let original = array(vec![old.clone()]);
    assert_eq!(
        run_function(&module, "main", vec![original.clone(), replacement.clone()]).unwrap(),
        old
    );
    let error = run_function(
        &module,
        "main",
        vec![array(vec![wrong.clone()]), replacement],
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("source violates element contract"),
        "{error}"
    );
    let error = run_function(&module, "main", vec![original, wrong]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("write violates element contract"),
        "{error}"
    );
}

fn a4_1df_foreign_slice_descriptor() -> VmValue {
    VmValue::BorrowedLocal(crate::value::VmBorrow {
        owner_frame: 99,
        local_id: LocalId(0),
        mutable: false,
        byte_view: false,
        range: Some((0, 1)),
        element: None,
        field: None,
        indexed: None,
    })
}

#[test]
fn a4_1b2_erased_ordinary_parameter_cannot_carry_foreign_loan() {
    let module = a4_1b2_nested_exclusive_fixture();
    tempra_bytecode::verify::verify_module(&module).unwrap();
    let array = |values| VmValue::Array(std::rc::Rc::new(values));
    let original = array(vec![array(vec![VmValue::Int64(42)])]);
    let error = run_function(
        &module,
        "main",
        vec![original, a4_1df_foreign_slice_descriptor()],
    )
    .unwrap_err();
    // A raw descriptor is now rejected before any frame is created.
    assert!(
        matches!(
            error,
            VmError::Message(ref message)
                if message == "frame borrow descriptors cannot enter the VM from the host"
        ),
        "{error}"
    );
}

#[test]
fn a4_1df_erased_ordinary_aggregate_cannot_hide_foreign_loan() {
    let module = a4_1b2_nested_exclusive_fixture();
    tempra_bytecode::verify::verify_module(&module).unwrap();
    let array = |values| VmValue::Array(std::rc::Rc::new(values));
    let old = array(vec![VmValue::Int64(42)]);
    let original = array(vec![old.clone()]);

    // Positive control: an ordinary owned replacement remains valid.
    assert_eq!(
        run_function(
            &module,
            "main",
            vec![original.clone(), array(vec![VmValue::Int64(9)])],
        )
        .unwrap(),
        old
    );

    // A foreign descriptor must never reach LoadLocal or the exclusive call.
    // The independent ownership-predicate tests retain internal contract coverage.
    let foreign = a4_1df_foreign_slice_descriptor();
    for value in [
        array(vec![foreign.clone()]),
        VmValue::Tuple(vec![foreign.clone()]),
        VmValue::Enum("Option".into(), "Some".into(), vec![foreign]),
    ] {
        let error = run_function(&module, "main", vec![original.clone(), value]).unwrap_err();
        assert!(
            matches!(
                error,
                VmError::Message(ref message)
                    if message == "frame borrow descriptors cannot enter the VM from the host"
            ),
            "{error}"
        );
    }
}

#[test]
fn a4_1b2_nominal_replacement_checks_identity_not_only_payload() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = a4_1b2_nested_exclusive_fixture();
    for name in ["BoxA", "BoxB"] {
        module
            .owned_struct_layouts
            .insert(name.into(), [("value".into(), Shape::Int64)].into());
    }
    module.functions[0]
        .exclusive_slice_elements
        .insert(0, Shape::Struct("BoxA".into()));
    tempra_bytecode::verify::verify_module(&module).unwrap();
    let boxed = |name: &str| VmValue::Struct {
        name: name.into(),
        fields: vec![("value".into(), VmValue::Int64(42))],
    };
    let old = boxed("BoxA");
    let original = VmValue::Array(std::rc::Rc::new(vec![old.clone()]));
    assert_eq!(
        run_function(&module, "main", vec![original.clone(), boxed("BoxA")]).unwrap(),
        old
    );
    let error = run_function(&module, "main", vec![original, boxed("BoxB")]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("write violates element contract"),
        "{error}"
    );
}

fn a4_1b3_whole_place_fixture() -> BytecodeModule {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = BytecodeModule::new();
    let mut target = BytecodeFunction::new(
        "replace".into(),
        vec![BytecodeType::Any, BytecodeType::Any],
        BytecodeType::Any,
    );
    target.inout_params[0] = true;
    target
        .whole_place_contracts
        .insert(0, Shape::Array(Box::new(Shape::Int64)));
    target.locals = vec![BytecodeType::Any; 3];
    target.max_stack = 1;
    target.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(2)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::LoadLocal(LocalId(2)),
        BytecodeInstr::Return,
    ];
    let id = module.add_function(target);
    let mut main = BytecodeFunction::new(
        "main".into(),
        vec![BytecodeType::Any, BytecodeType::Any],
        BytecodeType::Any,
    );
    main.locals = vec![BytecodeType::Any; 3];
    main.max_stack = 2;
    main.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(2)),
        BytecodeInstr::BorrowLocalMut(LocalId(2)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::Call(id, 2),
        BytecodeInstr::Return,
    ];
    module.add_function(main);
    module
}

#[test]
fn a4_1b3_whole_place_erased_values_checked_on_acquisition_and_write() {
    let module = a4_1b3_whole_place_fixture();
    let good = VmValue::Array(std::rc::Rc::new(vec![VmValue::Int64(42)]));
    let replacement = VmValue::Array(std::rc::Rc::new(vec![VmValue::Int64(7)]));
    let bad = VmValue::Array(std::rc::Rc::new(vec![VmValue::Bool(true)]));
    tempra_bytecode::verify::verify_module(&module).unwrap();
    assert_eq!(
        run_function(&module, "main", vec![good.clone(), replacement.clone()]).unwrap(),
        good
    );
    let error = run_function(&module, "main", vec![bad.clone(), replacement]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("whole-place owner violates type contract"),
        "{error}"
    );
    let error = run_function(&module, "main", vec![good, bad]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("whole-place replacement violates type contract"),
        "{error}"
    );
}

#[test]
fn a4_1b3_whole_place_accepts_empty_owned_array() {
    let module = a4_1b3_whole_place_fixture();
    let empty = VmValue::Array(std::rc::Rc::new(vec![]));
    let replacement = VmValue::Array(std::rc::Rc::new(vec![VmValue::Int64(7)]));
    assert_eq!(
        run_function(&module, "main", vec![empty.clone(), replacement]).unwrap(),
        empty
    );
}

#[test]
fn a4_1b3_hidden_exclusive_capture_checks_erased_contract_at_creation_and_write() {
    use tempra_bytecode::function::BytecodeSignature;
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = BytecodeModule::new();
    let signature = module.intern_signature(BytecodeSignature {
        params: vec![BytecodeType::Any],
        ret: BytecodeType::Unit,
    });
    let mut child = BytecodeFunction::new(
        "capture".into(),
        vec![BytecodeType::Any, BytecodeType::Any],
        BytecodeType::Unit,
    );
    child.inout_params[0] = true;
    child
        .whole_place_contracts
        .insert(0, Shape::Array(Box::new(Shape::Int64)));
    child.locals = child.params.clone();
    child.max_stack = 1;
    child.code = vec![
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::Return,
    ];
    let child_id = module.add_function(child);
    let mut main = BytecodeFunction::new(
        "main".into(),
        vec![BytecodeType::Any, BytecodeType::Any],
        BytecodeType::Any,
    );
    main.locals = vec![
        BytecodeType::Any,
        BytecodeType::Any,
        BytecodeType::Any,
        BytecodeType::Callable(signature),
    ];
    main.max_stack = 2;
    main.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(2)),
        BytecodeInstr::BorrowLocalMut(LocalId(2)),
        BytecodeInstr::MakeClosureInout(child_id, 1),
        BytecodeInstr::StoreLocal(LocalId(3)),
        BytecodeInstr::LoadLocal(LocalId(3)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::CallClosure(signature, 1),
        BytecodeInstr::LoadLocal(LocalId(2)),
        BytecodeInstr::Return,
    ];
    module.add_function(main);
    tempra_bytecode::verify::verify_module(&module).unwrap();
    let good = VmValue::Array(std::rc::Rc::new(vec![VmValue::Int64(42)]));
    let replacement = VmValue::Array(std::rc::Rc::new(vec![VmValue::Int64(7)]));
    let bad = VmValue::Array(std::rc::Rc::new(vec![VmValue::Bool(true)]));
    assert_eq!(
        run_function(&module, "main", vec![good.clone(), replacement.clone()]).unwrap(),
        replacement
    );
    let error = run_function(&module, "main", vec![good.clone(), bad.clone()]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("whole-place replacement violates type contract"),
        "{error}"
    );
    // Do not invoke the closure: a bad capture must still fail at construction.
    module.functions[1].code.truncate(4);
    module.functions[1].code.extend([
        BytecodeInstr::Pop,
        BytecodeInstr::LoadLocal(LocalId(2)),
        BytecodeInstr::Return,
    ]);
    tempra_bytecode::verify::verify_module(&module).unwrap();
    let error = run_function(&module, "main", vec![bad, good]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("whole-place owner violates type contract"),
        "{error}"
    );
}

#[test]
fn a4_1b3_whole_result_contract_checks_both_payload_types() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = a4_1b3_whole_place_fixture();
    module.functions[0].whole_place_contracts.insert(
        0,
        Shape::Result(Box::new(Shape::Int64), Box::new(Shape::String)),
    );
    let ok = VmValue::Enum("Result".into(), "Ok".into(), vec![VmValue::Int64(42)]);
    let err = VmValue::Enum(
        "Result".into(),
        "Err".into(),
        vec![VmValue::String("new".into())],
    );
    let malformed = VmValue::Enum("Result".into(), "Err".into(), vec![VmValue::Int64(7)]);
    assert_eq!(
        run_function(&module, "main", vec![ok.clone(), err]).unwrap(),
        ok
    );
    let error = run_function(&module, "main", vec![ok, malformed]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("whole-place replacement violates type contract"),
        "{error}"
    );
}

#[test]
fn a4_1c1_projected_erased_root_must_match_exact_nominal_shape() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = BytecodeModule::new();
    for name in ["Record", "Other"] {
        module.owned_struct_layouts.insert(
            name.into(),
            [("items".into(), Shape::Array(Box::new(Shape::Int64)))]
                .into_iter()
                .collect(),
        );
    }
    let owner = module.add_constant(BytecodeConstant::String("Record".into()));
    let field = module.add_constant(BytecodeConstant::String("items".into()));
    let mut function =
        BytecodeFunction::new("read".into(), vec![BytecodeType::Any], BytecodeType::Int64);
    function.locals = vec![BytecodeType::Any, BytecodeType::Any];
    function.max_stack = 1;
    function.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(1)),
        BytecodeInstr::BorrowReadFieldArray(LocalId(1), owner, field),
        BytecodeInstr::Len,
        BytecodeInstr::Return,
    ];
    module.add_function(function);
    let root = |name: &str, values: Vec<VmValue>| VmValue::Struct {
        name: name.into(),
        fields: vec![("items".into(), VmValue::Array(std::rc::Rc::new(values)))],
    };
    assert_eq!(
        run_function(
            &module,
            "read",
            vec![root("Record", vec![VmValue::Int64(42)])]
        )
        .unwrap(),
        VmValue::Int64(1)
    );
    for value in [
        root("Other", vec![]),
        root("Record", vec![VmValue::Bool(true)]),
    ] {
        let error = run_function(&module, "read", vec![value]).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("projected read owner violates nominal contract"),
            "{error}"
        );
    }
}

#[test]
fn a4_1c2a_nested_erased_root_rejects_incorrect_intermediate_nominal_type() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = BytecodeModule::new();
    for name in ["Inner", "Other"] {
        module.owned_struct_layouts.insert(
            name.into(),
            [("items".into(), Shape::Array(Box::new(Shape::Int64)))].into(),
        );
    }
    module.owned_struct_layouts.insert(
        "Root".into(),
        [("inner".into(), Shape::Struct("Inner".into()))].into(),
    );
    let owner = module.add_constant(BytecodeConstant::String("Root".into()));
    let path = module.add_constant(BytecodeConstant::FieldList(vec![
        "inner".into(),
        "items".into(),
    ]));
    let mut function =
        BytecodeFunction::new("read".into(), vec![BytecodeType::Any], BytecodeType::Int64);
    function.locals = vec![BytecodeType::Any, BytecodeType::Any];
    function.max_stack = 1;
    function.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(1)),
        BytecodeInstr::BorrowReadFieldArray(LocalId(1), owner, path),
        BytecodeInstr::Len,
        BytecodeInstr::Return,
    ];
    module.add_function(function);
    let root = |name: &str, values: Vec<VmValue>| VmValue::Struct {
        name: "Root".into(),
        fields: vec![(
            "inner".into(),
            VmValue::Struct {
                name: name.into(),
                fields: vec![("items".into(), VmValue::Array(std::rc::Rc::new(values)))],
            },
        )],
    };
    assert_eq!(
        run_function(
            &module,
            "read",
            vec![root("Inner", vec![VmValue::Int64(42)])]
        )
        .unwrap(),
        VmValue::Int64(1)
    );
    for invalid in [
        root("Other", vec![]),
        root("Inner", vec![VmValue::Bool(true)]),
    ] {
        let error = run_function(&module, "read", vec![invalid]).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("projected read owner violates nominal contract"),
            "{error}"
        );
    }
}

#[test]
fn a4_1c2b1_indexed_projection_checks_bounds_and_erased_selected_value() {
    use tempra_bytecode::owned_layout::OwnedReadShape as Shape;
    let mut module = BytecodeModule::new();
    for name in ["Group", "Other"] {
        module.owned_struct_layouts.insert(
            name.into(),
            [("items".into(), Shape::Array(Box::new(Shape::Int64)))].into(),
        );
    }
    let suffix = module.add_constant(BytecodeConstant::FieldList(vec![
        "Group".into(),
        "items".into(),
    ]));
    let mut function = BytecodeFunction::new(
        "read".into(),
        vec![BytecodeType::Any, BytecodeType::Int64],
        BytecodeType::Int64,
    );
    function.locals = vec![BytecodeType::Any, BytecodeType::Int64, BytecodeType::Any];
    function.max_stack = 2;
    function.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::StoreLocal(LocalId(2)),
        BytecodeInstr::BorrowReadArray(LocalId(2)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::ProjectReadIndexArray(suffix),
        BytecodeInstr::Len,
        BytecodeInstr::Return,
    ];
    module.add_function(function);
    let root = |name: &str, values: Vec<VmValue>| {
        VmValue::Array(std::rc::Rc::new(vec![VmValue::Struct {
            name: name.into(),
            fields: vec![("items".into(), VmValue::Array(std::rc::Rc::new(values)))],
        }]))
    };
    assert_eq!(
        run_function(
            &module,
            "read",
            vec![root("Group", vec![VmValue::Int64(42)]), VmValue::Int64(0)]
        )
        .unwrap(),
        VmValue::Int64(1)
    );
    for index in [-1, 1] {
        assert!(run_function(
            &module,
            "read",
            vec![root("Group", vec![]), VmValue::Int64(index)]
        )
        .is_err());
    }
    for invalid in [
        root("Other", vec![]),
        root("Group", vec![VmValue::Bool(true)]),
    ] {
        assert!(run_function(&module, "read", vec![invalid, VmValue::Int64(0)]).is_err());
    }
}

#[test]
fn a4_1df_scalar_cursor_checks_utf8_boundary() {
    let mut module = BytecodeModule::new();
    let mut function = BytecodeFunction::new(
        "scalar".into(),
        vec![BytecodeType::String, BytecodeType::Int64],
        BytecodeType::String,
    );
    function.locals = function.params.clone();
    function.max_stack = 2;
    function.code = vec![
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::LoadLocal(LocalId(1)),
        BytecodeInstr::StringScalarAt,
        BytecodeInstr::Return,
    ];
    module.add_function(function);
    for (offset, expected) in [(0, "A"), (1, "é"), (3, "🔥")] {
        assert_eq!(
            run_function(
                &module,
                "scalar",
                vec![VmValue::String("Aé🔥".into()), VmValue::Int64(offset)]
            )
            .unwrap(),
            VmValue::String(expected.into())
        );
    }
    for offset in [-1, 2, 4, 5, 6, 7, 8] {
        assert!(run_function(
            &module,
            "scalar",
            vec![VmValue::String("Aé🔥".into()), VmValue::Int64(offset)]
        )
        .is_err());
    }
}

#[test]
fn a4_1df_host_rejects_all_nested_frame_descriptors_before_execution() {
    use crate::value::{VmBorrow, VmClosure};
    use tempra_bytecode::function::SignatureId;
    let mut module = BytecodeModule::new();
    let mut ignored =
        BytecodeFunction::new("ignore".into(), vec![BytecodeType::Any], BytecodeType::Unit);
    ignored.locals = ignored.params.clone();
    ignored.code = vec![BytecodeInstr::Return];
    module.add_function(ignored);
    let handle = VmBorrow {
        owner_frame: 1,
        local_id: LocalId(0),
        mutable: false,
        byte_view: false,
        range: None,
        element: None,
        field: None,
        indexed: None,
    };
    let mut vm = Interpreter::new(&module);
    for value in [
        VmValue::BorrowedLocal(handle),
        VmValue::BorrowedLocal(VmBorrow {
            mutable: true,
            ..handle
        }),
        VmValue::ReadLoan(VmBorrow {
            range: Some((0, 0)),
            ..handle
        }),
    ] {
        let nested = VmValue::Struct {
            name: "Hidden".into(),
            fields: vec![("v".into(), value.clone())],
        };
        let array = VmValue::Array(std::rc::Rc::new(vec![nested.clone()]));
        let closure = VmValue::Closure(VmClosure {
            function_id: FunctionId(0),
            signature_id: SignatureId(0),
            captures: vec![array.clone()],
        });
        for arg in [
            value,
            nested,
            array,
            closure,
            VmValue::Tuple(vec![VmValue::Enum(
                "Option".into(),
                "Some".into(),
                vec![VmValue::ReadLoan(handle)],
            )]),
        ] {
            assert!(
                matches!(vm.run_function_id(FunctionId(0), vec![arg]), Err(VmError::Message(message)) if message == "frame borrow descriptors cannot enter the VM from the host")
            );
            assert!(vm.call_stack.is_empty());
        }
    }
    assert_eq!(
        vm.run_function_id(FunctionId(0), vec![VmValue::Int64(17)])
            .unwrap(),
        VmValue::Unit
    );
}

#[test]
fn a4_1df_native_cannot_manufacture_hidden_descriptors_even_for_unit() {
    fn invalid(_: &[VmValue]) -> Result<VmValue, String> {
        Ok(VmValue::Tuple(vec![a4_1df_foreign_slice_descriptor()]))
    }
    fn valid(_: &[VmValue]) -> Result<VmValue, String> {
        Ok(VmValue::Int64(42))
    }
    fn valid_unit(_: &[VmValue]) -> Result<VmValue, String> {
        Ok(VmValue::Unit)
    }
    fn resolver(_: &str, name: &str) -> Option<TestHostFunction> {
        match name {
            "valid" => Some(valid),
            "valid_unit" => Some(valid_unit),
            "invalid" => Some(invalid),
            _ => None,
        }
    }
    for ret in [BytecodeType::Any, BytecodeType::Unit] {
        let mut module = BytecodeModule::new();
        let mut external = BytecodeFunction::new("host.invalid".into(), vec![], ret);
        external.is_extern = true;
        let external_id = module.add_function(external);
        let mut main = BytecodeFunction::new("main".into(), vec![], ret);
        main.max_stack = if ret == BytecodeType::Unit { 0 } else { 1 };
        main.code = vec![BytecodeInstr::Call(external_id, 0), BytecodeInstr::Return];
        module.add_function(main);
        assert!(
            matches!(run_function_with_resolver(&module, "main", vec![], VmOptions::default(), Some(resolver)), Err(VmError::Message(message)) if message == "native ABI cannot manufacture frame borrow descriptors")
        );
        module.functions[0].name = if ret == BytecodeType::Unit {
            "host.valid_unit"
        } else {
            "host.valid"
        }
        .into();
        let expected = if ret == BytecodeType::Unit {
            VmValue::Unit
        } else {
            VmValue::Int64(42)
        };
        assert_eq!(
            run_function_with_resolver(
                &module,
                "main",
                vec![],
                VmOptions::default(),
                Some(resolver)
            )
            .unwrap(),
            expected
        );
    }
}

#[test]
fn a4_1df_vm_failed_execution_releases_frames_before_reentry() {
    let module = a3_2b2_read_array_module();
    let mut vm = Interpreter::new(&module);
    assert!(vm
        .run_function_id(
            FunctionId(0),
            vec![VmValue::Array(std::rc::Rc::new(vec![]))]
        )
        .is_err());
    assert!(vm.call_stack.is_empty());
    let data = VmValue::Array(std::rc::Rc::new(vec![VmValue::Int64(42)]));
    assert_eq!(
        vm.run_function_id(FunctionId(0), vec![data]).unwrap(),
        VmValue::Int64(42)
    );
    assert!(vm.call_stack.is_empty());
}

#[test]
fn a4_1df_vm_entry_rejects_bodyless_functions_without_accessing_locals() {
    let mut module = BytecodeModule::new();
    let mut external = BytecodeFunction::new(
        "host.empty".into(),
        vec![BytecodeType::Int64],
        BytecodeType::Int64,
    );
    external.is_extern = true;
    module.add_function(external);
    let mut vm = Interpreter::new(&module);
    assert!(
        matches!(vm.run_function_id(FunctionId(0), vec![VmValue::Int64(1)]), Err(VmError::Message(message)) if message == "VM entry requires an executable function body")
    );
    assert!(vm.call_stack.is_empty());
}

type TestHostFunction = fn(&[VmValue]) -> Result<VmValue, String>;

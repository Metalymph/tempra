//! Explicit internal module storage. No source literal is promoted to Static.
use tempra_bytecode::function::BytecodeReturnProvenance;
use tempra_bytecode::serialize::{decode_and_verify_artifact, encode_module};
use tempra_bytecode::{
    BytecodeConstant, BytecodeFunction, BytecodeInstr, BytecodeModule, BytecodeType, LocalId,
};
use tempra_bytecode_lower::lower_tir_module;
use tempra_tir::builder::ModuleBuilder;
use tempra_tir::ir::*;
use tempra_tir_interp::{interp::interpret_function, value::TirRuntimeValue};
use tempra_vm::{run_function, VmValue};

fn slice() -> TirType {
    TirType::Slice(Box::new(TirType::UInt8))
}

/// The producer and forwarding frames disappear before the final observation.
fn static_fixture(start: i64, end: i64, index: i64) -> TirModule {
    let mut m = ModuleBuilder::new();
    let mut producer = m.new_function("producer", slice());
    producer.func.return_provenance = TirReturnProvenance::Static;
    let entry = producer.new_block();
    producer.set_current_block(entry);
    let bytes = producer
        .build_const(TirConst::StaticBytes("hé".into()))
        .unwrap();
    let a = producer.build_const(TirConst::Int64(start)).unwrap();
    let b = producer.build_const(TirConst::Int64(end)).unwrap();
    let view = producer.build_slice(bytes, a, b).unwrap();
    producer.build_ret(Some(view)).unwrap();
    let producer_id = producer.func.id;
    m.add_function(producer.build());

    let mut forward = m.new_function("forward", slice());
    forward.func.return_provenance = TirReturnProvenance::Borrowed(0);
    let arg = forward.add_param(slice());
    let entry = forward.new_block();
    forward.set_current_block(entry);
    let slot = forward.build_slot(slice(), None).unwrap();
    forward.build_store(slot, arg).unwrap();
    let view = forward.build_load(slot).unwrap();
    forward.build_ret(Some(view)).unwrap();
    let forward_id = forward.func.id;
    m.add_function(forward.build());

    let mut main = m.new_function("main", TirType::UInt8);
    let entry = main.new_block();
    main.set_current_block(entry);
    let bytes = main.build_call(producer_id, vec![]).unwrap();
    let view = main.build_call(forward_id, vec![bytes]).unwrap();
    let idx = main.build_const(TirConst::Int64(index)).unwrap();
    let byte = main.build_get_index(view, idx).unwrap();
    main.build_ret(Some(byte)).unwrap();
    m.add_function(main.build());
    m.module
}

#[test]
fn a4_1df_static_storage_survives_frames_and_roundtrip() {
    let module = static_fixture(1, 3, 1);
    assert_eq!(
        interpret_function(&module, "main", vec![]).unwrap(),
        TirRuntimeValue::UInt8(0xa9)
    );
    let lowered = lower_tir_module(&module).unwrap();
    let bytes = encode_module(&lowered).unwrap();
    let decoded = decode_and_verify_artifact(&bytes).unwrap();
    assert_eq!(decoded.header.format_version, 26);
    assert_eq!(
        decoded.module.functions[0].return_provenance,
        BytecodeReturnProvenance::Static
    );
    assert_eq!(
        decoded.module.functions[1].return_provenance,
        BytecodeReturnProvenance::Borrowed(0)
    );
    assert!(decoded
        .module
        .constants
        .iter()
        .any(|c| matches!(c, BytecodeConstant::StaticBytes(text) if text == "hé")));
    assert_eq!(encode_module(&decoded.module).unwrap(), bytes);
    assert_eq!(
        run_function(&decoded.module, "main", vec![]).unwrap(),
        VmValue::UInt8(0xa9)
    );
}

#[test]
fn a4_1df_static_range_failures_are_controlled() {
    for (start, end, index) in [(-1, 1, 0), (2, 1, 0), (0, 4, 0), (1, 1, 0), (1, 3, 2)] {
        let module = static_fixture(start, end, index);
        assert!(interpret_function(&module, "main", vec![]).is_err());
        let lowered = lower_tir_module(&module).unwrap();
        assert!(run_function(&lowered, "main", vec![]).is_err());
    }
}

/// A Static/Borrowed(P) join remains a Borrowed(P) contract, never Static.
fn mixed_fixture() -> TirModule {
    let mut m = ModuleBuilder::new();
    let mut select = m.new_function("select", slice());
    select.func.return_provenance = TirReturnProvenance::Borrowed(0);
    let arg = select.add_param(slice());
    let flag = select.add_param(TirType::Bool);
    let entry = select.new_block();
    let yes = select.new_block();
    let no = select.new_block();
    let join = select.new_block();
    select.set_current_block(entry);
    let slot = select.build_slot(slice(), None).unwrap();
    select.build_condbr(flag, yes, no).unwrap();
    select.set_current_block(yes);
    let bytes = select
        .build_const(TirConst::StaticBytes("S".into()))
        .unwrap();
    select.build_store(slot, bytes).unwrap();
    select.build_br(join).unwrap();
    select.set_current_block(no);
    select.build_store(slot, arg).unwrap();
    select.build_br(join).unwrap();
    select.set_current_block(join);
    let result = select.build_load(slot).unwrap();
    select.build_ret(Some(result)).unwrap();
    let id = select.func.id;
    m.add_function(select.build());
    let mut main = m.new_function("main", TirType::UInt8);
    let flag = main.add_param(TirType::Bool);
    let entry = main.new_block();
    main.set_current_block(entry);
    let owner = main.build_slot(TirType::String, None).unwrap();
    let text = main.build_const(TirConst::String("D".into())).unwrap();
    main.build_store(owner, text).unwrap();
    let arg = main.build_borrow_read_bytes(owner).unwrap();
    let view = main.build_call(id, vec![arg, flag]).unwrap();
    let idx = main.build_const(TirConst::Int64(0)).unwrap();
    let byte = main.build_get_index(view, idx).unwrap();
    main.build_ret(Some(byte)).unwrap();
    m.add_function(main.build());
    m.module
}

#[test]
fn a4_1df_static_and_borrowed_join_is_conservative() {
    let mut module = mixed_fixture();
    let mut bytecode = lower_tir_module(&module).unwrap();
    for (flag, expected) in [(true, b'S'), (false, b'D')] {
        assert_eq!(
            interpret_function(&module, "main", vec![TirRuntimeValue::Bool(flag)]).unwrap(),
            TirRuntimeValue::UInt8(expected)
        );
        assert_eq!(
            run_function(&bytecode, "main", vec![VmValue::Bool(flag)]).unwrap(),
            VmValue::UInt8(expected)
        );
    }
    module.functions[0].return_provenance = TirReturnProvenance::Static;
    assert!(tempra_tir::verifier::verify_module(&module).is_err());
    bytecode.functions[0].return_provenance = BytecodeReturnProvenance::Static;
    assert!(decode_and_verify_artifact(&encode_module(&bytecode).unwrap()).is_err());
}

#[test]
fn a4_1df_static_proof_cannot_be_forged_from_dynamic_slot() {
    let mut m = ModuleBuilder::new();
    let mut f = m.new_function("invalid", slice());
    f.func.return_provenance = TirReturnProvenance::Static;
    let entry = f.new_block();
    f.set_current_block(entry);
    let slot = f.build_slot(TirType::String, None).unwrap();
    let text = f.build_const(TirConst::String("dynamic".into())).unwrap();
    f.build_store(slot, text).unwrap();
    let view = f.build_borrow_read_bytes(slot).unwrap();
    f.build_ret(Some(view)).unwrap();
    m.add_function(f.build());
    assert!(tempra_tir::verifier::verify_module(&m.module).is_err());
    let mut b = BytecodeModule::new();
    let text = b.add_constant(BytecodeConstant::String("dynamic".into()));
    let mut f = BytecodeFunction::new("invalid".into(), vec![], BytecodeType::ReadSlice);
    f.return_provenance = BytecodeReturnProvenance::Static;
    f.locals = vec![BytecodeType::String];
    f.max_stack = 1;
    f.code = vec![
        BytecodeInstr::ConstString(text),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::BorrowReadBytes(LocalId(0)),
        BytecodeInstr::Return,
    ];
    b.add_function(f);
    assert!(decode_and_verify_artifact(&encode_module(&b).unwrap()).is_err());
}

#[test]
fn a4_1df_static_constant_kind_and_host_boundary_are_closed() {
    let module = static_fixture(0, 3, 0);
    assert!(interpret_function(&module, "producer", vec![]).is_err());
    let mut bytecode = lower_tir_module(&module).unwrap();
    assert!(run_function(&bytecode, "producer", vec![]).is_err());
    let id = bytecode
        .constants
        .iter()
        .position(|v| matches!(v, BytecodeConstant::StaticBytes(_)))
        .unwrap();
    let forged = VmValue::StaticView {
        constant: tempra_bytecode::ConstId(id as u32),
        start: 0,
        end: 1,
    };
    assert!(run_function(&bytecode, "forward", vec![forged]).is_err());
    bytecode.constants[id] = BytecodeConstant::String("hé".into());
    assert!(decode_and_verify_artifact(&encode_module(&bytecode).unwrap()).is_err());
}

#[test]
fn a4_1df_static_view_cannot_be_laundered_into_an_erased_slot() {
    let mut module = BytecodeModule::new();
    let id = module.add_constant(BytecodeConstant::StaticBytes("x".into()));
    let mut f = BytecodeFunction::new("invalid".into(), vec![], BytecodeType::Unit);
    f.locals = vec![BytecodeType::Any];
    f.max_stack = 1;
    f.code = vec![
        BytecodeInstr::ConstStaticBytes(id),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::Return,
    ];
    module.add_function(f);
    assert!(decode_and_verify_artifact(&encode_module(&module).unwrap()).is_err());
}

#[test]
fn a4_1df_static_empty_view_is_valid_and_static_forwarding_is_proved() {
    let mut m = ModuleBuilder::new();
    let mut identity = m.new_function("identity", slice());
    identity.func.return_provenance = TirReturnProvenance::Borrowed(0);
    let arg = identity.add_param(slice());
    let entry = identity.new_block();
    identity.set_current_block(entry);
    identity.build_ret(Some(arg)).unwrap();
    let identity_id = identity.func.id;
    m.add_function(identity.build());
    let mut make = m.new_function("make", slice());
    make.func.return_provenance = TirReturnProvenance::Static;
    let entry = make.new_block();
    make.set_current_block(entry);
    let empty = make
        .build_const(TirConst::StaticBytes(String::new()))
        .unwrap();
    let view = make.build_call(identity_id, vec![empty]).unwrap();
    make.build_ret(Some(view)).unwrap();
    let make_id = make.func.id;
    m.add_function(make.build());
    let mut main = m.new_function("main", TirType::Int64);
    let entry = main.new_block();
    main.set_current_block(entry);
    let view = main.build_call(make_id, vec![]).unwrap();
    let length = main.build_len(view).unwrap();
    main.build_ret(Some(length)).unwrap();
    m.add_function(main.build());
    assert_eq!(
        interpret_function(&m.module, "main", vec![]).unwrap(),
        TirRuntimeValue::Int64(0)
    );
    assert_eq!(
        run_function(&lower_tir_module(&m.module).unwrap(), "main", vec![]).unwrap(),
        VmValue::Int64(0)
    );
}

#[test]
fn a4_1df_static_producer_cannot_be_used_as_exclusive_source() {
    let mut m = ModuleBuilder::new();
    let mut f = m.new_function("invalid", TirType::Unit);
    let entry = f.new_block();
    f.set_current_block(entry);
    let a = f.build_const(TirConst::Int64(0)).unwrap();
    let b = f.build_const(TirConst::Int64(1)).unwrap();
    f.build_borrow_slice_inout(TirSliceSource::Static, a, b)
        .unwrap();
    f.build_ret(None).unwrap();
    m.add_function(f.build());
    assert!(tempra_tir::verifier::verify_module(&m.module).is_err());
    let mut b = BytecodeModule::new();
    let bytes = b.add_constant(BytecodeConstant::StaticBytes("x".into()));
    let zero = b.add_constant(BytecodeConstant::Int64(0));
    let one = b.add_constant(BytecodeConstant::Int64(1));
    let mut f = BytecodeFunction::new("invalid".into(), vec![], BytecodeType::Unit);
    f.locals = vec![BytecodeType::ReadSlice];
    f.max_stack = 3;
    f.code = vec![
        BytecodeInstr::ConstStaticBytes(bytes),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::BorrowProjectedSliceMut(LocalId(0)),
        BytecodeInstr::Pop,
        BytecodeInstr::Return,
    ];
    b.add_function(f);
    assert!(decode_and_verify_artifact(&encode_module(&b).unwrap()).is_err());
}

/// The array descriptor outlives both producer and forwarding frames without
/// retaining the producer or copying storage. Subranges are element-based.
fn static_array_fixture(
    array: TirStaticArray,
    start: i64,
    end: i64,
    index: Option<i64>,
) -> TirModule {
    let item = array.item_type();
    let view_ty = TirType::Slice(Box::new(item.clone()));
    let mut m = ModuleBuilder::new();
    let mut producer = m.new_function("array_producer", view_ty.clone());
    producer.func.return_provenance = TirReturnProvenance::Static;
    let block = producer.new_block();
    producer.set_current_block(block);
    let array = producer.build_const(TirConst::StaticArray(array)).unwrap();
    let start = producer.build_const(TirConst::Int64(start)).unwrap();
    let end = producer.build_const(TirConst::Int64(end)).unwrap();
    let view = producer.build_slice(array, start, end).unwrap();
    producer.build_ret(Some(view)).unwrap();
    let producer_id = producer.func.id;
    m.add_function(producer.build());

    let mut forward = m.new_function("array_forward", view_ty.clone());
    forward.func.return_provenance = TirReturnProvenance::Borrowed(0);
    let arg = forward.add_param(view_ty.clone());
    let block = forward.new_block();
    forward.set_current_block(block);
    let slot = forward.build_slot(view_ty, None).unwrap();
    forward.build_store(slot, arg).unwrap();
    let view = forward.build_load(slot).unwrap();
    forward.build_ret(Some(view)).unwrap();
    let forward_id = forward.func.id;
    m.add_function(forward.build());

    let mut main = m.new_function(
        "main",
        if index.is_some() {
            item
        } else {
            TirType::Int64
        },
    );
    let block = main.new_block();
    main.set_current_block(block);
    let view = main.build_call(producer_id, vec![]).unwrap();
    let view = main.build_call(forward_id, vec![view]).unwrap();
    let result = if let Some(index) = index {
        let index = main.build_const(TirConst::Int64(index)).unwrap();
        main.build_get_index(view, index).unwrap()
    } else {
        main.build_len(view).unwrap()
    };
    main.build_ret(Some(result)).unwrap();
    m.add_function(main.build());
    m.module
}

#[test]
fn a4_1df_static_scalar_arrays_survive_frames_and_wire_roundtrip() {
    let cases = [
        (
            TirStaticArray::Bool(vec![true, false, true]),
            TirRuntimeValue::Bool(false),
            VmValue::Bool(false),
        ),
        (
            TirStaticArray::Int64(vec![1, -7, 9]),
            TirRuntimeValue::Int64(-7),
            VmValue::Int64(-7),
        ),
        (
            TirStaticArray::UInt64(vec![0, u64::MAX, 1]),
            TirRuntimeValue::UInt64(u64::MAX),
            VmValue::UInt64(u64::MAX),
        ),
        (
            TirStaticArray::UInt8(vec![1, 255, 0]),
            TirRuntimeValue::UInt8(255),
            VmValue::UInt8(255),
        ),
        (
            TirStaticArray::Float64(vec![1.0, -3.25, 4.0]),
            TirRuntimeValue::Float64(-3.25),
            VmValue::Float64(-3.25),
        ),
    ];
    for (array, expected_tir, expected_vm) in cases {
        let module = static_array_fixture(array, 1, 3, Some(0));
        assert_eq!(
            interpret_function(&module, "main", vec![]).unwrap(),
            expected_tir
        );
        let lowered = lower_tir_module(&module).unwrap();
        let encoded = encode_module(&lowered).unwrap();
        let decoded = decode_and_verify_artifact(&encoded).unwrap();
        assert_eq!(decoded.header.format_version, 26);
        assert_eq!(
            decoded.module.functions[0].return_provenance,
            BytecodeReturnProvenance::Static
        );
        assert_eq!(encode_module(&decoded.module).unwrap(), encoded);
        assert_eq!(
            run_function(&decoded.module, "main", vec![]).unwrap(),
            expected_vm
        );
    }
}

#[test]
fn a4_1df_static_scalar_array_empty_and_invalid_ranges() {
    for array in [
        TirStaticArray::Bool(vec![]),
        TirStaticArray::Int64(vec![]),
        TirStaticArray::UInt64(vec![]),
        TirStaticArray::UInt8(vec![]),
        TirStaticArray::Float64(vec![]),
    ] {
        let module = static_array_fixture(array, 0, 0, None);
        assert_eq!(
            interpret_function(&module, "main", vec![]).unwrap(),
            TirRuntimeValue::Int64(0)
        );
        assert_eq!(
            run_function(&lower_tir_module(&module).unwrap(), "main", vec![]).unwrap(),
            VmValue::Int64(0)
        );
    }
    for (start, end, index) in [(-1, 1, 0), (2, 1, 0), (0, 4, 0), (1, 1, 0), (1, 3, 2)] {
        let module = static_array_fixture(
            TirStaticArray::Int64(vec![1, 2, 3]),
            start,
            end,
            Some(index),
        );
        assert!(interpret_function(&module, "main", vec![]).is_err());
        assert!(run_function(&lower_tir_module(&module).unwrap(), "main", vec![]).is_err());
    }
}

#[test]
fn a4_1df_static_array_float_payload_bits_are_preserved() {
    for expected in [(-0.0_f64).to_bits(), 0x7ff8_0000_0000_0042] {
        let module = static_array_fixture(
            TirStaticArray::Float64(vec![f64::from_bits(expected)]),
            0,
            1,
            Some(0),
        );
        let lowered = lower_tir_module(&module).unwrap();
        let encoded = encode_module(&lowered).unwrap();
        let decoded = decode_and_verify_artifact(&encoded).unwrap();
        assert_eq!(encode_module(&decoded.module).unwrap(), encoded);
        let TirRuntimeValue::Float64(a) = interpret_function(&module, "main", vec![]).unwrap()
        else {
            panic!("expected Float64")
        };
        let VmValue::Float64(b) = run_function(&decoded.module, "main", vec![]).unwrap() else {
            panic!("expected Float64")
        };
        assert_eq!(a.to_bits(), expected);
        assert_eq!(b.to_bits(), expected);
    }
}

#[test]
fn a4_1df_static_array_rejects_erased_and_foreign_descriptors() {
    let module = static_array_fixture(TirStaticArray::Int64(vec![5]), 0, 1, Some(0));
    assert!(interpret_function(&module, "array_producer", vec![]).is_err());
    let bytecode = lower_tir_module(&module).unwrap();
    assert!(run_function(&bytecode, "array_producer", vec![]).is_err());
    let id = bytecode
        .constants
        .iter()
        .position(|v| matches!(v, BytecodeConstant::StaticArray(_)))
        .unwrap();
    let forged = VmValue::StaticView {
        constant: tempra_bytecode::ConstId(id as u32),
        start: 0,
        end: 1,
    };
    assert!(run_function(&bytecode, "array_forward", vec![forged]).is_err());

    use tempra_bytecode::constant::BytecodeStaticArray;
    let mut b = BytecodeModule::new();
    let id = b.add_constant(BytecodeConstant::StaticArray(BytecodeStaticArray::Int64(
        vec![5],
    )));
    let mut f = BytecodeFunction::new("invalid".into(), vec![], BytecodeType::Unit);
    f.locals = vec![BytecodeType::Any];
    f.max_stack = 1;
    f.code = vec![
        BytecodeInstr::ConstStaticArray(id),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::Return,
    ];
    b.add_function(f);
    assert!(decode_and_verify_artifact(&encode_module(&b).unwrap()).is_err());
}

#[test]
fn a4_1df_static_array_kind_and_tir_item_type_are_verified() {
    let mut m = ModuleBuilder::new();
    let mut f = m.new_function("wrong_item", TirType::Slice(Box::new(TirType::Bool)));
    f.func.return_provenance = TirReturnProvenance::Static;
    let block = f.new_block();
    f.set_current_block(block);
    let a = f
        .build_const(TirConst::StaticArray(TirStaticArray::Int64(vec![5])))
        .unwrap();
    f.build_ret(Some(a)).unwrap();
    m.add_function(f.build());
    assert!(tempra_tir::verifier::verify_module(&m.module).is_err());
    let module = static_array_fixture(TirStaticArray::Int64(vec![5]), 0, 1, Some(0));
    let mut b = lower_tir_module(&module).unwrap();
    let id = b
        .constants
        .iter()
        .position(|v| matches!(v, BytecodeConstant::StaticArray(_)))
        .unwrap();
    b.constants[id] = BytecodeConstant::StaticBytes("x".into());
    assert!(decode_and_verify_artifact(&encode_module(&b).unwrap()).is_err());
}

#[test]
fn a4_1df_static_array_wire_rejects_noncanonical_and_truncated_payloads() {
    use tempra_bytecode::constant::BytecodeStaticArray;
    use tempra_bytecode::serialize::{decode_artifact, BytecodeSerializeError};
    let mut b = BytecodeModule::new();
    b.add_constant(BytecodeConstant::StaticArray(BytecodeStaticArray::Bool(
        vec![true, false, true, true, false],
    )));
    let encoded = encode_module(&b).unwrap();
    // Unique constant tag/kind/count/payload sequence in this small fixture.
    let pattern = [8, 0, 5, 0, 0, 0, 1, 0, 1, 1, 0];
    let offsets: Vec<_> = encoded
        .windows(pattern.len())
        .enumerate()
        .filter_map(|(i, w)| (w == pattern.as_slice()).then_some(i))
        .collect();
    assert_eq!(offsets.len(), 1);
    let pos = offsets[0];
    let mut bad = encoded.clone();
    bad[pos + 1] = 255;
    assert!(matches!(
        decode_artifact(&bad),
        Err(BytecodeSerializeError::InvalidTag)
    ));
    let mut bad = encoded.clone();
    bad[pos + 6] = 2;
    assert!(matches!(
        decode_artifact(&bad),
        Err(BytecodeSerializeError::InvalidTag)
    ));
    let mut bad = encoded.clone();
    bad[pos + 2..pos + 6].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        decode_artifact(&bad),
        Err(BytecodeSerializeError::UnexpectedEof)
    ));
    assert!(decode_artifact(&encoded[..pos + 8]).is_err());
    let mut old = encoded;
    old[4..8].copy_from_slice(&25_u32.to_le_bytes());
    assert!(matches!(
        decode_artifact(&old),
        Err(BytecodeSerializeError::UnsupportedVersion)
    ));
}

#[test]
fn a4_1df_static_array_cannot_be_promoted_or_reprojected() {
    use tempra_bytecode::constant::BytecodeStaticArray;
    let mut b = BytecodeModule::new();
    let array = b.add_constant(BytecodeConstant::StaticArray(BytecodeStaticArray::Int64(
        vec![1],
    )));
    let zero = b.add_constant(BytecodeConstant::Int64(0));
    let one = b.add_constant(BytecodeConstant::Int64(1));
    let mut f = BytecodeFunction::new("invalid".into(), vec![], BytecodeType::Unit);
    f.locals = vec![BytecodeType::ReadSlice];
    f.max_stack = 3;
    f.code = vec![
        BytecodeInstr::ConstStaticArray(array),
        BytecodeInstr::StoreLocal(LocalId(0)),
        BytecodeInstr::LoadLocal(LocalId(0)),
        BytecodeInstr::ConstI64(zero),
        BytecodeInstr::ConstI64(one),
        BytecodeInstr::BorrowProjectedSliceMut(LocalId(0)),
        BytecodeInstr::Pop,
        BytecodeInstr::Return,
    ];
    b.add_function(f);
    assert!(decode_and_verify_artifact(&encode_module(&b).unwrap()).is_err());
}

#[test]
fn a4_1df_static_array_and_borrowed_byte_join_remains_conservative() {
    let mut m = mixed_fixture();
    for instruction in m.functions[0].blocks.iter_mut().flat_map(|b| &mut b.instrs) {
        if let TirInstr::Const(_, constant) = instruction {
            if matches!(constant, TirConst::StaticBytes(_)) {
                *constant = TirConst::StaticArray(TirStaticArray::UInt8(vec![b'S']));
            }
        }
    }
    let b = lower_tir_module(&m).unwrap();
    for (flag, expected) in [(true, b'S'), (false, b'D')] {
        assert_eq!(
            interpret_function(&m, "main", vec![TirRuntimeValue::Bool(flag)]).unwrap(),
            TirRuntimeValue::UInt8(expected)
        );
        assert_eq!(
            run_function(&b, "main", vec![VmValue::Bool(flag)]).unwrap(),
            VmValue::UInt8(expected)
        );
    }
    m.functions[0].return_provenance = TirReturnProvenance::Static;
    assert!(tempra_tir::verifier::verify_module(&m).is_err());
}

use super::builder::*;
use super::ir::*;
use super::pretty::*;
use super::verifier::*;

#[test]
fn test_const_ok() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Unit);
    let b1 = func.new_block();
    func.set_current_block(b1);

    let _c = func.build_const(TirConst::Int64(42)).unwrap();
    func.build_ret(None).unwrap();

    builder.add_function(func.build());
    let module = builder.module;
    assert!(verify_module(&module).is_ok());
}

#[test]
fn test_add_i64_ok() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Int64);
    let b1 = func.new_block();
    func.set_current_block(b1);

    let a = func.build_const(TirConst::Int64(10)).unwrap();
    let b = func.build_const(TirConst::Int64(20)).unwrap();
    let res = func.build_add(a, b).unwrap();
    func.build_ret(Some(res)).unwrap();

    builder.add_function(func.build());
    let module = builder.module;
    assert!(verify_module(&module).is_ok());
}

#[test]
fn test_add_type_mismatch() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Unit);
    let b1 = func.new_block();
    func.set_current_block(b1);

    let a = func.build_const(TirConst::Int64(10)).unwrap();
    let b = func.build_const(TirConst::Bool(true)).unwrap();
    let _res = func.build_add(a, b).unwrap();
    func.build_ret(None).unwrap();

    builder.add_function(func.build());
    let module = builder.module;
    let errs = verify_module(&module).unwrap_err();
    assert!(errs.contains(&VerifierError::TypeMismatch {
        expected: TirType::Int64,
        actual: TirType::Bool,
    }));
}

#[test]
fn test_slot_load_store_ok() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Int64);
    let b1 = func.new_block();
    func.set_current_block(b1);

    let slot = func.build_slot(TirType::Int64, Some("x")).unwrap();
    let a = func.build_const(TirConst::Int64(100)).unwrap();
    func.build_store(slot, a).unwrap();
    let loaded = func.build_load(slot).unwrap();
    func.build_ret(Some(loaded)).unwrap();

    builder.add_function(func.build());
    assert!(verify_module(&builder.module).is_ok());
}

#[test]
fn test_store_mismatch() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Unit);
    let b1 = func.new_block();
    func.set_current_block(b1);

    let slot = func.build_slot(TirType::Int64, Some("x")).unwrap();
    let a = func.build_const(TirConst::Bool(true)).unwrap();
    func.build_store(slot, a).unwrap();
    func.build_ret(None).unwrap();

    builder.add_function(func.build());
    let errs = verify_module(&builder.module).unwrap_err();
    assert!(errs.contains(&VerifierError::TypeMismatch {
        expected: TirType::Int64,
        actual: TirType::Bool,
    }));
}

#[test]
fn test_return_type_ok() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Bool);
    let b1 = func.new_block();
    func.set_current_block(b1);

    let c = func.build_const(TirConst::Bool(false)).unwrap();
    func.build_ret(Some(c)).unwrap();

    builder.add_function(func.build());
    assert!(verify_module(&builder.module).is_ok());
}

#[test]
fn test_return_type_error() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Bool);
    let b1 = func.new_block();
    func.set_current_block(b1);

    let c = func.build_const(TirConst::Int64(0)).unwrap();
    func.build_ret(Some(c)).unwrap();

    builder.add_function(func.build());
    let errs = verify_module(&builder.module).unwrap_err();
    assert!(errs.contains(&VerifierError::TypeMismatch {
        expected: TirType::Bool,
        actual: TirType::Int64,
    }));
}

#[test]
fn test_condbr_bool_ok() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Unit);
    let b1 = func.new_block();
    let b2 = func.new_block();
    let b3 = func.new_block();

    func.set_current_block(b1);
    let cond = func.build_const(TirConst::Bool(true)).unwrap();
    func.build_condbr(cond, b2, b3).unwrap();

    func.set_current_block(b2);
    func.build_ret(None).unwrap();

    func.set_current_block(b3);
    func.build_ret(None).unwrap();

    builder.add_function(func.build());
    assert!(verify_module(&builder.module).is_ok());
}

#[test]
fn test_condbr_non_bool_error() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Unit);
    let b1 = func.new_block();
    let b2 = func.new_block();

    func.set_current_block(b1);
    let cond = func.build_const(TirConst::Int64(1)).unwrap();
    func.build_condbr(cond, b2, b2).unwrap();

    func.set_current_block(b2);
    func.build_ret(None).unwrap();

    builder.add_function(func.build());
    let errs = verify_module(&builder.module).unwrap_err();
    assert!(errs.contains(&VerifierError::TypeMismatch {
        expected: TirType::Bool,
        actual: TirType::Int64,
    }));
}

#[test]
fn test_branch_missing_block_error() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Unit);
    let b1 = func.new_block();
    func.set_current_block(b1);
    func.build_br(TirBlockId(999)).unwrap();

    builder.add_function(func.build());
    let errs = verify_module(&builder.module).unwrap_err();
    assert!(errs.contains(&VerifierError::InvalidBranchTarget(TirBlockId(999))));
}

#[test]
fn test_make_get_set_smoke() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Unit);
    let b1 = func.new_block();
    func.set_current_block(b1);

    let t = TirType::Struct("MyStruct".to_string());
    let val = func.build_const(TirConst::Int64(42)).unwrap();
    let obj = func.build_make(t, None, vec![val]).unwrap();
    let _extracted = func
        .build_get(obj, TirKey::Field("field".to_string()))
        .unwrap();
    func.build_set(obj, TirKey::Field("field".to_string()), val)
        .unwrap();

    func.build_ret(None).unwrap();
    builder.add_function(func.build());
    assert!(verify_module(&builder.module).is_ok());
}

#[test]
fn test_tag_unwrap_smoke() {
    let mut builder = ModuleBuilder::new();
    builder.module.owned_enum_layouts.insert(
        "MyEnum".into(),
        [("MyVariant".into(), vec![TirType::Int64])].into(),
    );
    let mut func = builder.new_function("main", TirType::Int64);
    let b1 = func.new_block();
    func.set_current_block(b1);

    let t = TirType::Enum("MyEnum".to_string());
    let value = func.build_const(TirConst::Int64(42)).unwrap();
    let obj = func
        .build_make(t, Some("MyVariant".into()), vec![value])
        .unwrap();
    let tag = func.build_tag(obj).unwrap();
    let unwrapped = func.build_unwrap(obj, "MyVariant".to_string(), 0).unwrap();

    func.build_ret(Some(unwrapped)).unwrap();
    let function = func.build();
    let id = function.id;
    builder.add_function(function);
    let verified = verify_module_with_types(&builder.module).unwrap();
    assert_eq!(verified.functions[&id][&tag], TirType::String);
    assert_eq!(verified.functions[&id][&unwrapped], TirType::Int64);
}

#[test]
fn test_tag_unwrap_rejects_missing_enum_layout() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("main", TirType::Unit);
    let b1 = func.new_block();
    func.set_current_block(b1);

    let t = TirType::Enum("MyEnum".to_string());
    let obj = func.build_make(t, None, vec![]).unwrap();
    let _tag = func.build_tag(obj).unwrap();
    let _unwrapped = func.build_unwrap(obj, "MyVariant".to_string(), 0).unwrap();

    func.build_ret(None).unwrap();
    builder.add_function(func.build());
    let errors = verify_module(&builder.module).unwrap_err();
    assert!(errors.contains(&VerifierError::GenericError(
        "certified enum construction must match its variant payload layout".into(),
    )));
    assert!(errors.contains(&VerifierError::GenericError(
        "invalid certified enum payload projection".into(),
    )));
}

#[test]
fn test_pretty_printer() {
    let mut builder = ModuleBuilder::new();
    let mut func = builder.new_function("example", TirType::Int64);
    func.add_param(TirType::Int64);

    let b1 = func.new_block();
    func.set_current_block(b1);
    let s = func.build_slot(TirType::Int64, Some("acc")).unwrap();
    let a = func.build_const(TirConst::Int64(10)).unwrap();
    func.build_store(s, a).unwrap();
    let l = func.build_load(s).unwrap();
    func.build_ret(Some(l)).unwrap();

    builder.add_function(func.build());

    let out = format_tir_module(&builder.module);
    assert!(out.contains("fn example (%0: i64) -> i64 {"));
    assert!(out.contains("// slot $0 = acc"));
    assert!(out.contains("%1 = const 10i64"));
    assert!(out.contains("store $0, %1"));
}

#[test]
fn tag_is_a_string_but_comparisons_remain_same_type() {
    for compare_to_string in [true, false] {
        let mut module = ModuleBuilder::new();
        let mut function = module.new_function("tag_compare", TirType::Bool);
        let entry = function.new_block();
        function.set_current_block(entry);
        let value = function
            .build_make(
                TirType::Option(Box::new(TirType::Int64)),
                Some("None".into()),
                vec![],
            )
            .unwrap();
        let tag = function.build_tag(value).unwrap();
        let literal = if compare_to_string {
            TirConst::String("None".into())
        } else {
            TirConst::Int64(0)
        };
        let wanted = function.build_const(literal).unwrap();
        let condition = function.build_eq(tag, wanted).unwrap();
        function.build_ret(Some(condition)).unwrap();
        module.add_function(function.build());
        if compare_to_string {
            assert!(verify_module(&module.module).is_ok());
        } else {
            assert!(verify_module(&module.module).unwrap_err().contains(
                &VerifierError::TypeMismatch {
                    expected: TirType::String,
                    actual: TirType::Int64,
                },
            ));
        }
    }
}

#[test]
fn mismatched_result_store_and_return_are_still_rejected() {
    let expected = TirType::Result(Box::new(TirType::Int64), Box::new(TirType::String));
    let wrong = TirType::Result(Box::new(TirType::Int64), Box::new(TirType::Unit));
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("wrong_result", expected.clone());
    let entry = function.new_block();
    function.set_current_block(entry);
    let payload = function.build_const(TirConst::Int64(1)).unwrap();
    let value = function
        .build_make(wrong.clone(), Some("Ok".into()), vec![payload])
        .unwrap();
    let slot = function.build_slot(expected.clone(), None).unwrap();
    function.build_store(slot, value).unwrap();
    function.build_ret(Some(value)).unwrap();
    module.add_function(function.build());
    let mismatch = VerifierError::TypeMismatch {
        expected,
        actual: wrong,
    };
    let errors = verify_module(&module.module).unwrap_err();
    assert_eq!(errors.iter().filter(|error| **error == mismatch).count(), 2);
}

#[test]
fn typed_verification_resolves_uint64_and_float64_arithmetic() {
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("typed_arithmetic", TirType::Unit);
    let entry = function.new_block();
    function.set_current_block(entry);

    let u64_left = function.build_const(TirConst::UInt64(1)).unwrap();
    let u64_right = function.build_const(TirConst::UInt64(2)).unwrap();
    let u64_sum = function.build_add(u64_left, u64_right).unwrap();

    let f64_left = function.build_const(TirConst::Float64(1.5)).unwrap();
    let f64_right = function.build_const(TirConst::Float64(2.5)).unwrap();
    let f64_sum = function.build_add(f64_left, f64_right).unwrap();
    let ordered = function.build_lt(f64_left, f64_right).unwrap();
    let equal = function.build_eq(f64_left, f64_right).unwrap();

    function.build_ret(None).unwrap();
    let built = function.build();
    let function_id = built.id;
    module.add_function(built);

    let verified = match verify_module_with_types(&module.module) {
        Ok(verified) => verified,
        Err(errors) => panic!("typed verification failed: {errors:?}"),
    };
    let types = verified.functions.get(&function_id).unwrap();
    assert_eq!(types.get(&u64_sum), Some(&TirType::UInt64));
    assert_eq!(types.get(&f64_sum), Some(&TirType::Float64));
    assert_eq!(types.get(&ordered), Some(&TirType::Bool));
    assert_eq!(types.get(&equal), Some(&TirType::Bool));
}

#[test]
fn non_numeric_and_unresolved_arithmetic_types_are_rejected() {
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("bad_arithmetic", TirType::Unit);
    let entry = function.new_block();
    function.set_current_block(entry);

    let text = function.build_const(TirConst::String("x".into())).unwrap();
    let number = function.build_const(TirConst::Int64(1)).unwrap();
    let _invalid = function.build_add(text, text).unwrap();
    let _mismatch = function.build_sub(number, text).unwrap();

    let unknown_member = function.build_make_struct("Empty".into(), vec![]).unwrap();
    let unresolved = function
        .build_get(unknown_member, TirKey::Field("missing".into()))
        .unwrap();
    let _unresolved_add = function.build_add(unresolved, number).unwrap();

    function.build_ret(None).unwrap();
    module.add_function(function.build());

    let errors = verify_module(&module.module).unwrap_err();
    assert!(errors.contains(&VerifierError::InvalidArithmeticType(TirType::String)));
    assert!(errors.contains(&VerifierError::TypeMismatch {
        expected: TirType::Int64,
        actual: TirType::String,
    }));
    assert!(errors.contains(&VerifierError::UnresolvedValueType(unresolved)));
}

#[test]
fn ordering_comparisons_require_numeric_types_but_equality_does_not() {
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("bad_comparison", TirType::Unit);
    let entry = function.new_block();
    function.set_current_block(entry);

    let left = function.build_const(TirConst::Bool(true)).unwrap();
    let right = function.build_const(TirConst::Bool(false)).unwrap();
    let _ordered = function.build_lt(left, right).unwrap();
    let _equal = function.build_eq(left, right).unwrap();

    function.build_ret(None).unwrap();
    module.add_function(function.build());

    let errors = verify_module(&module.module).unwrap_err();
    assert!(errors.contains(&VerifierError::InvalidComparisonType(TirType::Bool)));
    assert!(!errors.contains(&VerifierError::InvalidArithmeticType(TirType::Bool)));
}

// K3-H1: struct field inference must reject conflicting nominal layouts and
// must retain field discoveries made earlier in the same inference pass.

fn conflict_pairs(errors: &[VerifierError]) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = errors
        .iter()
        .filter_map(|error| match error {
            VerifierError::StructFieldTypeConflict { struct_name, field } => {
                Some((struct_name.clone(), field.clone()))
            }
            _ => None,
        })
        .collect();
    pairs.sort();
    pairs
}

fn expected_conflict(struct_name: &str, field: &str) -> (String, String) {
    (struct_name.to_string(), field.to_string())
}

fn conflicting_counter_in_one_function(float_first: bool) -> TirModule {
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("main", TirType::Unit);
    let entry = function.new_block();
    function.set_current_block(entry);

    let values = if float_first {
        [TirConst::Float64(1.5), TirConst::Int64(1)]
    } else {
        [TirConst::Int64(1), TirConst::Float64(1.5)]
    };
    for value in values {
        let value = function.build_const(value).unwrap();
        function
            .build_make_struct("Counter".into(), vec![("value".into(), value)])
            .unwrap();
    }

    function.build_ret(None).unwrap();
    module.add_function(function.build());
    module.module
}

fn conflicting_counter_across_functions(float_first: bool) -> TirModule {
    let mut module = ModuleBuilder::new();

    let mut make_int = module.new_function("make_int", TirType::Struct("Counter".into()));
    let entry = make_int.new_block();
    make_int.set_current_block(entry);
    let int_value = make_int.build_const(TirConst::Int64(1)).unwrap();
    let int_struct = make_int
        .build_make_struct("Counter".into(), vec![("value".into(), int_value)])
        .unwrap();
    make_int.build_ret(Some(int_struct)).unwrap();
    let int_function = make_int.build();

    let mut make_float = module.new_function("make_float", TirType::Struct("Counter".into()));
    let entry = make_float.new_block();
    make_float.set_current_block(entry);
    let float_value = make_float.build_const(TirConst::Float64(1.5)).unwrap();
    let float_struct = make_float
        .build_make_struct("Counter".into(), vec![("value".into(), float_value)])
        .unwrap();
    make_float.build_ret(Some(float_struct)).unwrap();
    let float_function = make_float.build();

    if float_first {
        module.add_function(float_function);
        module.add_function(int_function);
    } else {
        module.add_function(int_function);
        module.add_function(float_function);
    }
    module.module
}

#[test]
fn struct_field_conflict_in_one_function_is_rejected() {
    let module = conflicting_counter_in_one_function(false);
    let errors = verify_module(&module).unwrap_err();
    assert_eq!(
        conflict_pairs(&errors),
        vec![expected_conflict("Counter", "value")]
    );
}

#[test]
fn struct_field_conflict_detection_is_order_independent() {
    for float_first in [false, true] {
        let module = conflicting_counter_in_one_function(float_first);
        let errors = verify_module(&module).unwrap_err();
        assert_eq!(
            conflict_pairs(&errors),
            vec![expected_conflict("Counter", "value")],
            "float_first={float_first}"
        );
    }
}

#[test]
fn struct_field_conflict_across_functions_is_rejected() {
    for float_first in [false, true] {
        let module = conflicting_counter_across_functions(float_first);
        let errors = verify_module(&module).unwrap_err();
        assert_eq!(
            conflict_pairs(&errors),
            vec![expected_conflict("Counter", "value")],
            "float_first={float_first}"
        );
    }
}

#[test]
fn valid_repeated_struct_constructions_are_accepted() {
    for reverse in [false, true] {
        let mut module = ModuleBuilder::new();

        let mut make_one = module.new_function("make_one", TirType::Struct("Counter".into()));
        let entry = make_one.new_block();
        make_one.set_current_block(entry);
        let one = make_one.build_const(TirConst::Int64(1)).unwrap();
        let first = make_one
            .build_make_struct("Counter".into(), vec![("value".into(), one)])
            .unwrap();
        make_one.build_ret(Some(first)).unwrap();
        let make_one = make_one.build();

        let mut make_two = module.new_function("make_two", TirType::Struct("Counter".into()));
        let entry = make_two.new_block();
        make_two.set_current_block(entry);
        let two = make_two.build_const(TirConst::Int64(2)).unwrap();
        let second = make_two
            .build_make_struct("Counter".into(), vec![("value".into(), two)])
            .unwrap();
        make_two.build_ret(Some(second)).unwrap();
        let make_two = make_two.build();

        let mut read = module.new_function("read", TirType::Int64);
        let counter = read.add_param(TirType::Struct("Counter".into()));
        let entry = read.new_block();
        read.set_current_block(entry);
        let field = read
            .build_get(counter, TirKey::Field("value".into()))
            .unwrap();
        let one = read.build_const(TirConst::Int64(1)).unwrap();
        let sum = read.build_add(field, one).unwrap();
        read.build_ret(Some(sum)).unwrap();
        let read_id = read.func.id;
        let read = read.build();

        if reverse {
            module.add_function(read);
            module.add_function(make_two);
            module.add_function(make_one);
        } else {
            module.add_function(make_one);
            module.add_function(make_two);
            module.add_function(read);
        }

        let verified = verify_module_with_types(&module.module).unwrap();
        let types = verified.functions.get(&read_id).unwrap();
        assert_eq!(types.get(&field), Some(&TirType::Int64));
        assert_eq!(types.get(&sum), Some(&TirType::Int64));
    }
}

#[test]
fn disjoint_struct_field_sets_are_merged_across_constructions() {
    let mut module = ModuleBuilder::new();

    let mut make_a = module.new_function("make_a", TirType::Struct("S".into()));
    let entry = make_a.new_block();
    make_a.set_current_block(entry);
    let a_value = make_a.build_const(TirConst::Int64(1)).unwrap();
    let with_a = make_a
        .build_make_struct("S".into(), vec![("a".into(), a_value)])
        .unwrap();
    make_a.build_ret(Some(with_a)).unwrap();

    let mut make_b = module.new_function("make_b", TirType::Struct("S".into()));
    let entry = make_b.new_block();
    make_b.set_current_block(entry);
    let b_value = make_b.build_const(TirConst::Int64(2)).unwrap();
    let with_b = make_b
        .build_make_struct("S".into(), vec![("b".into(), b_value)])
        .unwrap();
    make_b.build_ret(Some(with_b)).unwrap();

    let mut read = module.new_function("read", TirType::Int64);
    let value = read.add_param(TirType::Struct("S".into()));
    let entry = read.new_block();
    read.set_current_block(entry);
    let a = read.build_get(value, TirKey::Field("a".into())).unwrap();
    let b = read.build_get(value, TirKey::Field("b".into())).unwrap();
    let sum = read.build_add(a, b).unwrap();
    read.build_ret(Some(sum)).unwrap();
    let read_id = read.func.id;

    module.add_function(make_a.build());
    module.add_function(make_b.build());
    module.add_function(read.build());

    let verified = verify_module_with_types(&module.module).unwrap();
    let types = verified.functions.get(&read_id).unwrap();
    assert_eq!(types.get(&a), Some(&TirType::Int64));
    assert_eq!(types.get(&b), Some(&TirType::Int64));
}

#[test]
fn cross_function_struct_field_access_is_typed() {
    for accessor_first in [false, true] {
        let mut module = ModuleBuilder::new();

        let mut make = module.new_function("make", TirType::Struct("Counter".into()));
        let entry = make.new_block();
        make.set_current_block(entry);
        let value = make.build_const(TirConst::Int64(7)).unwrap();
        let counter = make
            .build_make_struct("Counter".into(), vec![("value".into(), value)])
            .unwrap();
        make.build_ret(Some(counter)).unwrap();
        let make = make.build();

        let mut read = module.new_function("read", TirType::Int64);
        let counter = read.add_param(TirType::Struct("Counter".into()));
        let entry = read.new_block();
        read.set_current_block(entry);
        let field = read
            .build_get(counter, TirKey::Field("value".into()))
            .unwrap();
        let one = read.build_const(TirConst::Int64(1)).unwrap();
        let sum = read.build_add(field, one).unwrap();
        read.build_ret(Some(sum)).unwrap();
        let read_id = read.func.id;
        let read = read.build();

        if accessor_first {
            module.add_function(read);
            module.add_function(make);
        } else {
            module.add_function(make);
            module.add_function(read);
        }

        let verified = verify_module_with_types(&module.module).unwrap();
        assert_eq!(
            verified.functions.get(&read_id).unwrap().get(&field),
            Some(&TirType::Int64),
            "accessor_first={accessor_first}"
        );
    }
}

#[test]
fn internal_iterator_structs_remain_polymorphic() {
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("main", TirType::Unit);
    let entry = function.new_block();
    function.set_current_block(entry);

    let int_array = function
        .build_make(TirType::Array(Box::new(TirType::Int64)), None, vec![])
        .unwrap();
    let string_array = function
        .build_make(TirType::Array(Box::new(TirType::String)), None, vec![])
        .unwrap();
    let first_index = function.build_const(TirConst::Int64(0)).unwrap();
    let second_index = function.build_const(TirConst::Int64(0)).unwrap();

    let first_iter = function
        .build_make_struct(
            "$ArrayIter".into(),
            vec![("data".into(), int_array), ("idx".into(), first_index)],
        )
        .unwrap();
    function
        .build_make_struct(
            "$ArrayIter".into(),
            vec![("data".into(), string_array), ("idx".into(), second_index)],
        )
        .unwrap();

    let int_slice = function
        .build_make(TirType::Slice(Box::new(TirType::Int64)), None, vec![])
        .unwrap();
    let string_slice = function
        .build_make(TirType::Slice(Box::new(TirType::String)), None, vec![])
        .unwrap();
    let third_index = function.build_const(TirConst::Int64(0)).unwrap();
    let fourth_index = function.build_const(TirConst::Int64(0)).unwrap();

    function
        .build_make_struct(
            "$SliceIter".into(),
            vec![("data".into(), int_slice), ("idx".into(), third_index)],
        )
        .unwrap();
    function
        .build_make_struct(
            "$SliceIter".into(),
            vec![("data".into(), string_slice), ("idx".into(), fourth_index)],
        )
        .unwrap();

    let index = function
        .build_get(first_iter, TirKey::Field("idx".into()))
        .unwrap();
    let sum = function.build_add(index, second_index).unwrap();
    let _ = sum;

    function.build_ret(None).unwrap();
    module.add_function(function.build());

    let errors = match verify_module(&module.module) {
        Ok(()) => Vec::new(),
        Err(errors) => errors,
    };
    assert!(
        conflict_pairs(&errors).is_empty(),
        "internal iterator structs must not produce nominal field conflicts: {errors:?}"
    );
    assert!(errors.is_empty(), "iterator module must verify: {errors:?}");
}

fn two_conflict_module(reverse: bool) -> TirModule {
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("main", TirType::Unit);
    let entry = function.new_block();
    function.set_current_block(entry);

    let mut values = vec![
        ("Counter", "value", TirConst::Int64(1)),
        ("Counter", "value", TirConst::Float64(1.5)),
        ("Other", "count", TirConst::Bool(true)),
        ("Other", "count", TirConst::Int64(2)),
    ];
    if reverse {
        values.reverse();
    }
    for (struct_name, field, value) in values {
        let value = function.build_const(value).unwrap();
        function
            .build_make_struct(struct_name.into(), vec![(field.into(), value)])
            .unwrap();
    }

    function.build_ret(None).unwrap();
    module.add_function(function.build());
    module.module
}

#[test]
fn struct_field_conflicts_are_deterministic() {
    let expected = vec![
        expected_conflict("Counter", "value"),
        expected_conflict("Other", "count"),
    ];
    for reverse in [false, true] {
        let module = two_conflict_module(reverse);
        let first = verify_module(&module).unwrap_err();
        let second = verify_module(&module).unwrap_err();
        assert_eq!(conflict_pairs(&first), expected, "reverse={reverse}");
        assert_eq!(
            conflict_pairs(&first),
            conflict_pairs(&second),
            "reverse={reverse}"
        );
    }
}

#[test]
fn cross_struct_field_dependency_converges() {
    let mut module = ModuleBuilder::new();

    // Deliberately place the dependent construction first so the fixed point
    // must propagate B.y into A.x over multiple passes.
    let mut make_a = module.new_function("make_a", TirType::Struct("A".into()));
    let b = make_a.add_param(TirType::Struct("B".into()));
    let entry = make_a.new_block();
    make_a.set_current_block(entry);
    let y = make_a.build_get(b, TirKey::Field("y".into())).unwrap();
    let a = make_a
        .build_make_struct("A".into(), vec![("x".into(), y)])
        .unwrap();
    make_a.build_ret(Some(a)).unwrap();

    let mut make_b = module.new_function("make_b", TirType::Struct("B".into()));
    let entry = make_b.new_block();
    make_b.set_current_block(entry);
    let one = make_b.build_const(TirConst::Int64(1)).unwrap();
    let b = make_b
        .build_make_struct("B".into(), vec![("y".into(), one)])
        .unwrap();
    make_b.build_ret(Some(b)).unwrap();

    let mut read = module.new_function("read", TirType::Int64);
    let a = read.add_param(TirType::Struct("A".into()));
    let entry = read.new_block();
    read.set_current_block(entry);
    let x = read.build_get(a, TirKey::Field("x".into())).unwrap();
    let one = read.build_const(TirConst::Int64(1)).unwrap();
    let sum = read.build_add(x, one).unwrap();
    read.build_ret(Some(sum)).unwrap();
    let read_id = read.func.id;

    module.add_function(make_a.build());
    module.add_function(make_b.build());
    module.add_function(read.build());

    let verified = verify_module_with_types(&module.module).unwrap();
    assert_eq!(
        verified.functions.get(&read_id).unwrap().get(&x),
        Some(&TirType::Int64)
    );
}

fn chained_struct_module(depth: usize) -> TirModule {
    let mut module = ModuleBuilder::new();

    for index in 0..depth {
        let struct_name = format!("S{index}");
        let mut function = module.new_function(
            &format!("make_{index}"),
            TirType::Struct(struct_name.clone()),
        );
        let entry = function.new_block();
        function.set_current_block(entry);

        let value = if index + 1 < depth {
            let next = function.add_param(TirType::Struct(format!("S{}", index + 1)));
            let field = function.build_get(next, TirKey::Field("x".into())).unwrap();
            function
                .build_make_struct(struct_name, vec![("x".into(), field)])
                .unwrap()
        } else {
            let one = function.build_const(TirConst::Int64(1)).unwrap();
            function
                .build_make_struct(struct_name, vec![("x".into(), one)])
                .unwrap()
        };
        function.build_ret(Some(value)).unwrap();
        module.add_function(function.build());
    }

    let mut read = module.new_function("read", TirType::Int64);
    let root = read.add_param(TirType::Struct("S0".into()));
    let entry = read.new_block();
    read.set_current_block(entry);
    let x = read.build_get(root, TirKey::Field("x".into())).unwrap();
    let one = read.build_const(TirConst::Int64(1)).unwrap();
    let sum = read.build_add(x, one).unwrap();
    read.build_ret(Some(sum)).unwrap();
    module.add_function(read.build());

    module.module
}

#[test]
fn deep_struct_dependency_chain_converges_within_bound() {
    // One struct dependency level is propagated per pass, so a short chain
    // proves the fixed point still converges after the merge change.
    let module = chained_struct_module(8);
    verify_module_with_types(&module).unwrap();
}

#[test]
fn struct_field_inference_guard_bounds_deep_dependency_chains() {
    // The 128-pass bound is a deliberate defensive limit. A chain longer than
    // the bound must still fail with the existing non-convergence error rather
    // than looping or accepting a partially inferred layout.
    let module = chained_struct_module(130);
    let errors = verify_module(&module).unwrap_err();
    assert!(
        matches!(
            errors.as_slice(),
            [VerifierError::GenericError(message)] if message.contains("did not converge")
        ),
        "expected bounded-inference error, got {errors:?}"
    );
}

// VM Parity 2A.2: typed callable IR gate, independent of bytecode emission.
#[test]
fn closure_tir_valid_call_and_capture_signature() {
    let mut module = ModuleBuilder::new();
    let mut lambda = module.new_function("$closure$0", TirType::Int64);
    let block = lambda.new_block();
    lambda.set_current_block(block);
    let captured = lambda.add_param(TirType::Int64);
    let argument = lambda.add_param(TirType::Int64);
    let sum = lambda.build_add(captured, argument).unwrap();
    lambda.build_ret(Some(sum)).unwrap();
    let lambda_id = lambda.func.id;
    module.add_function(lambda.build());

    let mut main = module.new_function("main", TirType::Int64);
    let block = main.new_block();
    main.set_current_block(block);
    let captured = main.build_const(TirConst::Int64(2)).unwrap();
    let callable = main.build_make_closure(lambda_id, vec![captured]).unwrap();
    let input = main.build_const(TirConst::Int64(10)).unwrap();
    let result = main.build_call_closure(callable, vec![input]).unwrap();
    main.build_ret(Some(result)).unwrap();
    module.add_function(main.build());

    let verified = verify_module_with_types(&module.module).unwrap();
    let main_id = module.function_table["main"];
    assert_eq!(
        verified.functions[&main_id][&callable],
        TirType::Function(vec![TirType::Int64], Box::new(TirType::Int64))
    );
    assert_eq!(verified.functions[&main_id][&result], TirType::Int64);
    let ir = format_tir_module(&module.module);
    assert!(ir.contains("make_closure"));
    assert!(ir.contains("call_closure"));
}

#[test]
fn closure_tir_rejects_missing_target() {
    let mut module = ModuleBuilder::new();
    let mut main = module.new_function("main", TirType::Unit);
    let block = main.new_block();
    main.set_current_block(block);
    main.build_make_closure(TirFunctionId(999), vec![]).unwrap();
    main.build_ret(None).unwrap();
    module.add_function(main.build());
    let errors = verify_module(&module.module).unwrap_err();
    assert!(errors.contains(&VerifierError::FunctionNotFound(TirFunctionId(999))));
}

#[test]
fn closure_tir_rejects_wrong_call_arity_and_argument_type() {
    let mut module = ModuleBuilder::new();
    let mut lambda = module.new_function("$closure$1", TirType::Int64);
    let block = lambda.new_block();
    lambda.set_current_block(block);
    let p = lambda.add_param(TirType::Int64);
    lambda.build_ret(Some(p)).unwrap();
    let lambda_id = lambda.func.id;
    module.add_function(lambda.build());

    let mut main = module.new_function("main", TirType::Unit);
    let block = main.new_block();
    main.set_current_block(block);
    let callable = main.build_make_closure(lambda_id, vec![]).unwrap();
    main.build_call_closure(callable, vec![]).unwrap();
    let wrong = main.build_const(TirConst::Bool(true)).unwrap();
    main.build_call_closure(callable, vec![wrong]).unwrap();
    main.build_ret(None).unwrap();
    module.add_function(main.build());

    let errors = verify_module(&module.module).unwrap_err();
    assert!(errors.iter().any(|err| matches!(err,
        VerifierError::GenericError(message) if message.contains("closure call arity mismatch")
    )));
    assert!(errors.contains(&VerifierError::TypeMismatch {
        expected: TirType::Int64,
        actual: TirType::Bool,
    }));
}

#[test]
fn closure_tir_rejects_invalid_capture_and_noncallable() {
    let mut module = ModuleBuilder::new();
    let mut lambda = module.new_function("$closure$2", TirType::Unit);
    let block = lambda.new_block();
    lambda.set_current_block(block);
    lambda.add_param(TirType::Int64);
    lambda.build_ret(None).unwrap();
    let lambda_id = lambda.func.id;
    module.add_function(lambda.build());

    let mut main = module.new_function("main", TirType::Unit);
    let block = main.new_block();
    main.set_current_block(block);
    let wrong = main.build_const(TirConst::Bool(true)).unwrap();
    main.build_make_closure(lambda_id, vec![wrong]).unwrap();
    main.build_call_closure(wrong, vec![]).unwrap();
    main.build_ret(None).unwrap();
    module.add_function(main.build());

    let errors = verify_module(&module.module).unwrap_err();
    assert!(errors.contains(&VerifierError::TypeMismatch {
        expected: TirType::Int64,
        actual: TirType::Bool,
    }));
    assert!(errors.iter().any(|err| matches!(err,
        VerifierError::GenericError(message) if message.contains("non-function")
    )));
}

// VM Parity 2B.1b: borrowed slots are distinct from captured SSA values.
#[test]
fn borrowed_closure_tir_tracks_original_slot_and_types() {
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

    let mut main = module.new_function("main", TirType::Int64);
    let entry = main.new_block();
    main.set_current_block(entry);
    let slot = main.build_slot(TirType::Int64, Some("base")).unwrap();
    let value = main.build_const(TirConst::Int64(10)).unwrap();
    main.build_store(slot, value).unwrap();
    let closure = main.build_make_closure_ref(lambda_id, vec![slot]).unwrap();
    let argument = main.build_const(TirConst::Int64(5)).unwrap();
    let result = main.build_call_closure(closure, vec![argument]).unwrap();
    main.build_ret(Some(result)).unwrap();
    module.add_function(main.build());

    assert!(verify_module(&module.module).is_ok());
    let tir = format_tir_module(&module.module);
    assert!(tir.contains("make_closure_ref @"));
    assert!(tir.contains("captures ($0)"));
    assert!(!tir.contains("make_closure @"));
}

#[test]
fn borrowed_closure_tir_rejects_missing_and_wrong_typed_slots() {
    let mut module = ModuleBuilder::new();
    let mut lambda = module.new_function("lambda", TirType::Unit);
    let entry = lambda.new_block();
    lambda.set_current_block(entry);
    lambda.add_param(TirType::Int64);
    lambda.build_ret(None).unwrap();
    let lambda_id = lambda.func.id;
    module.add_function(lambda.build());

    let mut main = module.new_function("main", TirType::Unit);
    let entry = main.new_block();
    main.set_current_block(entry);
    main.build_make_closure_ref(lambda_id, vec![TirSlotId(999)])
        .unwrap();
    let wrong_slot = main.build_slot(TirType::Bool, Some("wrong")).unwrap();
    main.build_make_closure_ref(lambda_id, vec![wrong_slot])
        .unwrap();
    main.build_make_closure_ref(lambda_id, vec![]).unwrap();
    main.build_ret(None).unwrap();
    module.add_function(main.build());

    let errors = verify_module(&module.module).unwrap_err();
    assert!(errors.contains(&VerifierError::UndeclaredSlot(TirSlotId(999))));
    assert!(errors.contains(&VerifierError::TypeMismatch {
        expected: TirType::Int64,
        actual: TirType::Bool,
    }));
    assert!(errors.iter().any(|error| matches!(error,
        VerifierError::GenericError(message) if message.contains("requires at least one borrowed slot")
    )));
}

// VM Parity 2B.1d: borrowed closure storage never outlives the frame.
#[test]
fn borrowed_closure_lifetime_rejects_return_through_local_slot() {
    let mut module = ModuleBuilder::new();
    let call_ty = TirType::Function(vec![], Box::new(TirType::Unit));
    let mut lambda = module.new_function("borrowed_body", TirType::Unit);
    let entry = lambda.new_block();
    lambda.set_current_block(entry);
    lambda.add_param(TirType::Int64);
    lambda.build_ret(None).unwrap();
    let target = lambda.func.id;
    module.add_function(lambda.build());

    let mut main = module.new_function("main", call_ty.clone());
    let entry = main.new_block();
    main.set_current_block(entry);
    let source = main.build_slot(TirType::Int64, Some("source")).unwrap();
    let ten = main.build_const(TirConst::Int64(10)).unwrap();
    main.build_store(source, ten).unwrap();
    let borrowed = main.build_make_closure_ref(target, vec![source]).unwrap();
    let holder = main.build_slot(call_ty, Some("holder")).unwrap();
    main.build_store(holder, borrowed).unwrap();
    let returned = main.build_load(holder).unwrap();
    main.build_ret(Some(returned)).unwrap();
    module.add_function(main.build());

    let errors = verify_module(&module.module).unwrap_err();
    assert!(
        errors.iter().any(|e| matches!(e,
            VerifierError::GenericError(msg) if msg.contains("through return")
        )),
        "{errors:?}"
    );
}

#[test]
fn borrowed_closure_lifetime_accepts_verified_nonescaping_call_argument() {
    let mut module = ModuleBuilder::new();
    let call_ty = TirType::Function(vec![], Box::new(TirType::Unit));
    let mut lambda = module.new_function("borrowed_body", TirType::Unit);
    let entry = lambda.new_block();
    lambda.set_current_block(entry);
    lambda.add_param(TirType::Int64);
    lambda.build_ret(None).unwrap();
    let target = lambda.func.id;
    module.add_function(lambda.build());

    let mut sink = module.new_function("sink", TirType::Unit);
    let entry = sink.new_block();
    sink.set_current_block(entry);
    sink.add_param(call_ty);
    sink.build_ret(None).unwrap();
    let sink_id = sink.func.id;
    module.add_function(sink.build());

    let mut main = module.new_function("main", TirType::Unit);
    let entry = main.new_block();
    main.set_current_block(entry);
    let source = main.build_slot(TirType::Int64, Some("source")).unwrap();
    let ten = main.build_const(TirConst::Int64(10)).unwrap();
    main.build_store(source, ten).unwrap();
    let borrowed = main.build_make_closure_ref(target, vec![source]).unwrap();
    main.build_call(sink_id, vec![borrowed]).unwrap();
    main.build_ret(None).unwrap();
    module.add_function(main.build());

    assert!(verify_module(&module.module).is_ok());
}

// Add a frame-owning caller with one immutable borrowed callback passed to
// `target`. The target must prove the callback cannot escape its call frame.
fn add_borrowed_callback_owner(module: &mut ModuleBuilder, target: TirFunctionId) {
    let mut body = module.new_function("callback_target_body", TirType::Unit);
    let entry = body.new_block();
    body.set_current_block(entry);
    body.add_param(TirType::Int64);
    body.build_ret(None).unwrap();
    let body_id = body.func.id;
    module.add_function(body.build());

    let mut owner = module.new_function("callback_owner", TirType::Unit);
    let entry = owner.new_block();
    owner.set_current_block(entry);
    let slot = owner.build_slot(TirType::Int64, Some("captured")).unwrap();
    let value = owner.build_const(TirConst::Int64(42)).unwrap();
    owner.build_store(slot, value).unwrap();
    let borrowed = owner.build_make_closure_ref(body_id, vec![slot]).unwrap();
    owner.build_call(target, vec![borrowed]).unwrap();
    owner.build_ret(None).unwrap();
    module.add_function(owner.build());
}

#[test]
fn borrowed_closure_lifetime_accepts_direct_and_transitive_verified_callbacks() {
    let mut module = ModuleBuilder::new();
    let callback_ty = TirType::Function(vec![], Box::new(TirType::Unit));
    let mut invoke = module.new_function("invoke_callback", TirType::Unit);
    let entry = invoke.new_block();
    invoke.set_current_block(entry);
    let callback = invoke.add_param(callback_ty.clone());
    let alias = invoke
        .build_slot(callback_ty.clone(), Some("callback_alias"))
        .unwrap();
    invoke.build_store(alias, callback).unwrap();
    let loaded = invoke.build_load(alias).unwrap();
    invoke.build_call_closure(loaded, vec![]).unwrap();
    invoke.build_ret(None).unwrap();
    let invoke_id = invoke.func.id;
    module.add_function(invoke.build());

    let mut forward = module.new_function("forward_callback", TirType::Unit);
    let entry = forward.new_block();
    forward.set_current_block(entry);
    let callback = forward.add_param(callback_ty);
    forward.build_call(invoke_id, vec![callback]).unwrap();
    forward.build_call(invoke_id, vec![callback]).unwrap();
    forward.build_ret(None).unwrap();
    let forward_id = forward.func.id;
    module.add_function(forward.build());

    add_borrowed_callback_owner(&mut module, forward_id);
    assert!(verify_module(&module.module).is_ok());
}

#[test]
fn borrowed_closure_lifetime_rejects_escaping_callback_return() {
    let mut module = ModuleBuilder::new();
    let callback_ty = TirType::Function(vec![], Box::new(TirType::Unit));
    let mut escape = module.new_function("return_callback", callback_ty.clone());
    let entry = escape.new_block();
    escape.set_current_block(entry);
    let callback = escape.add_param(callback_ty.clone());
    let alias = escape
        .build_slot(callback_ty, Some("escaping_alias"))
        .unwrap();
    escape.build_store(alias, callback).unwrap();
    let loaded = escape.build_load(alias).unwrap();
    escape.build_ret(Some(loaded)).unwrap();
    let escape_id = escape.func.id;
    module.add_function(escape.build());

    add_borrowed_callback_owner(&mut module, escape_id);
    let errors = verify_module(&module.module).unwrap_err();
    assert!(
        errors.iter().any(|error| matches!(error,
            VerifierError::GenericError(message) if message.contains("escapes its owner frame")
        )),
        "{errors:?}"
    );
}

#[test]
fn borrowed_closure_lifetime_rejects_callback_embedded_in_aggregate() {
    let mut module = ModuleBuilder::new();
    let callback_ty = TirType::Function(vec![], Box::new(TirType::Unit));
    let mut embed = module.new_function("embed_callback", TirType::Unit);
    let entry = embed.new_block();
    embed.set_current_block(entry);
    let callback = embed.add_param(callback_ty.clone());
    embed
        .build_make(TirType::Tuple(vec![callback_ty]), None, vec![callback])
        .unwrap();
    embed.build_ret(None).unwrap();
    let embed_id = embed.func.id;
    module.add_function(embed.build());

    add_borrowed_callback_owner(&mut module, embed_id);
    let errors = verify_module(&module.module).unwrap_err();
    assert!(
        errors.iter().any(|error| matches!(error,
            VerifierError::GenericError(message) if message.contains("escapes its owner frame")
        )),
        "{errors:?}"
    );
}

#[test]
fn borrowed_closure_lifetime_rejects_unproved_recursive_forwarding() {
    let mut module = ModuleBuilder::new();
    let callback_ty = TirType::Function(vec![], Box::new(TirType::Unit));
    let mut recursive = module.new_function("recursive_callback", TirType::Unit);
    let entry = recursive.new_block();
    recursive.set_current_block(entry);
    let callback = recursive.add_param(callback_ty);
    let recursive_id = recursive.func.id;
    recursive.build_call(recursive_id, vec![callback]).unwrap();
    recursive.build_ret(None).unwrap();
    module.add_function(recursive.build());

    add_borrowed_callback_owner(&mut module, recursive_id);
    let errors = verify_module(&module.module).unwrap_err();
    assert!(
        errors.iter().any(|error| matches!(error,
            VerifierError::GenericError(message) if message.contains("escapes its owner frame")
        )),
        "{errors:?}"
    );
}

#[test]
fn borrowed_closure_lifetime_rejects_callback_forwarded_to_indirect_target() {
    let mut module = ModuleBuilder::new();
    let callback_ty = TirType::Function(vec![], Box::new(TirType::Unit));
    let mut invoke = module.new_function("indirect_invoke", TirType::Unit);
    let entry = invoke.new_block();
    invoke.set_current_block(entry);
    invoke.add_param(callback_ty.clone());
    invoke.build_ret(None).unwrap();
    let invoke_id = invoke.func.id;
    module.add_function(invoke.build());

    let mut forward = module.new_function("indirect_forward", TirType::Unit);
    let entry = forward.new_block();
    forward.set_current_block(entry);
    let callback = forward.add_param(callback_ty.clone());
    let dynamic_target = forward.add_param(TirType::Function(
        vec![callback_ty.clone()],
        Box::new(TirType::Unit),
    ));
    forward
        .build_call_closure(dynamic_target, vec![callback])
        .unwrap();
    forward.build_ret(None).unwrap();
    let forward_id = forward.func.id;
    module.add_function(forward.build());

    // Provide a valid dynamic target; the verifier must still refuse because
    // the forwarding contract is not statically established.
    let mut owner = module.new_function("callback_owner", TirType::Unit);
    let entry = owner.new_block();
    owner.set_current_block(entry);
    let slot = owner.build_slot(TirType::Int64, Some("captured")).unwrap();
    let value = owner.build_const(TirConst::Int64(42)).unwrap();
    owner.build_store(slot, value).unwrap();
    let mut body = module.new_function("callback_target_body", TirType::Unit);
    let body_entry = body.new_block();
    body.set_current_block(body_entry);
    body.add_param(TirType::Int64);
    body.build_ret(None).unwrap();
    let body_id = body.func.id;
    module.add_function(body.build());
    let borrowed = owner.build_make_closure_ref(body_id, vec![slot]).unwrap();
    let callable = owner.build_make_closure(invoke_id, vec![]).unwrap();
    owner
        .build_call(forward_id, vec![borrowed, callable])
        .unwrap();
    owner.build_ret(None).unwrap();
    module.add_function(owner.build());

    let errors = verify_module(&module.module).unwrap_err();
    assert!(
        errors.iter().any(|error| matches!(error,
            VerifierError::GenericError(message) if message.contains("escapes its owner frame")
        )),
        "{errors:?}"
    );
}

#[test]
fn borrowed_closure_lifetime_rejects_source_reassignment() {
    let mut module = ModuleBuilder::new();
    let mut lambda = module.new_function("borrowed_body", TirType::Unit);
    let entry = lambda.new_block();
    lambda.set_current_block(entry);
    lambda.add_param(TirType::Int64);
    lambda.build_ret(None).unwrap();
    let target = lambda.func.id;
    module.add_function(lambda.build());

    let mut main = module.new_function("main", TirType::Unit);
    let entry = main.new_block();
    main.set_current_block(entry);
    let source = main.build_slot(TirType::Int64, Some("source")).unwrap();
    let ten = main.build_const(TirConst::Int64(10)).unwrap();
    main.build_store(source, ten).unwrap();
    let borrowed = main.build_make_closure_ref(target, vec![source]).unwrap();
    let eleven = main.build_const(TirConst::Int64(11)).unwrap();
    main.build_store(source, eleven).unwrap();
    main.build_call_closure(borrowed, vec![]).unwrap();
    main.build_ret(None).unwrap();
    module.add_function(main.build());

    let errors = verify_module(&module.module).unwrap_err();
    assert!(errors.iter().any(|e| matches!(e,
        VerifierError::GenericError(msg) if msg.contains("exactly one entry-block initialization")
    )), "{errors:?}");
}

#[test]
fn borrowed_closure_lifetime_rejects_aggregate_escape() {
    let mut module = ModuleBuilder::new();
    let mut lambda = module.new_function("borrowed_body", TirType::Unit);
    let entry = lambda.new_block();
    lambda.set_current_block(entry);
    lambda.add_param(TirType::Int64);
    lambda.build_ret(None).unwrap();
    let target = lambda.func.id;
    module.add_function(lambda.build());

    let mut main = module.new_function("main", TirType::Unit);
    let entry = main.new_block();
    main.set_current_block(entry);
    let source = main.build_slot(TirType::Int64, Some("source")).unwrap();
    let ten = main.build_const(TirConst::Int64(10)).unwrap();
    main.build_store(source, ten).unwrap();
    let borrowed = main.build_make_closure_ref(target, vec![source]).unwrap();
    main.build_make_struct("Envelope".into(), vec![("callback".into(), borrowed)])
        .unwrap();
    main.build_ret(None).unwrap();
    module.add_function(main.build());

    let errors = verify_module(&module.module).unwrap_err();
    assert!(
        errors.iter().any(|e| matches!(e,
            VerifierError::GenericError(msg) if msg.contains("escapes its owner frame")
        )),
        "{errors:?}"
    );
}

#[test]
fn borrowed_closure_lifetime_rejects_uninitialized_source() {
    let mut module = ModuleBuilder::new();
    let mut lambda = module.new_function("borrowed_body", TirType::Unit);
    let entry = lambda.new_block();
    lambda.set_current_block(entry);
    lambda.add_param(TirType::Int64);
    lambda.build_ret(None).unwrap();
    let target = lambda.func.id;
    module.add_function(lambda.build());

    let mut main = module.new_function("main", TirType::Unit);
    let entry = main.new_block();
    main.set_current_block(entry);
    let source = main.build_slot(TirType::Int64, Some("source")).unwrap();
    main.build_make_closure_ref(target, vec![source]).unwrap();
    let ten = main.build_const(TirConst::Int64(10)).unwrap();
    main.build_store(source, ten).unwrap();
    main.build_ret(None).unwrap();
    module.add_function(main.build());

    let errors = verify_module(&module.module).unwrap_err();
    assert!(
        errors.iter().any(|e| matches!(e,
            VerifierError::GenericError(msg) if msg.contains("initialization before the borrow")
        )),
        "{errors:?}"
    );
}

// CFG Borrow Safety: one syntactic Store in a cyclic entry block can execute
// again after a borrow was created; the structural 2B.1 proof must reject it.
#[test]
fn borrowed_closure_lifetime_rejects_reentering_owner_initializer() {
    let mut module = ModuleBuilder::new();
    let mut lambda = module.new_function("borrowed_body", TirType::Unit);
    let lambda_entry = lambda.new_block();
    lambda.set_current_block(lambda_entry);
    lambda.add_param(TirType::Int64);
    lambda.build_ret(None).unwrap();
    let target = lambda.func.id;
    module.add_function(lambda.build());

    let mut main = module.new_function("main", TirType::Unit);
    let entry = main.new_block();
    let body = main.new_block();
    let exit = main.new_block();
    main.set_current_block(entry);
    let owner = main.build_slot(TirType::Int64, Some("owner")).unwrap();
    let ten = main.build_const(TirConst::Int64(10)).unwrap();
    main.build_store(owner, ten).unwrap();
    let cond = main.build_const(TirConst::Bool(true)).unwrap();
    main.build_condbr(cond, body, exit).unwrap();

    main.set_current_block(body);
    let callback = main.build_make_closure_ref(target, vec![owner]).unwrap();
    main.build_call_closure(callback, vec![]).unwrap();
    main.build_br(entry).unwrap();

    main.set_current_block(exit);
    main.build_ret(None).unwrap();
    module.add_function(main.build());

    let errors = verify_module(&module.module).unwrap_err();
    assert!(
        errors.iter().any(|error| matches!(error,
            VerifierError::GenericError(msg) if msg.contains("entry-block initialization")
        )),
        "{errors:?}"
    );
}

#[test]
fn borrowed_closure_lifetime_accepts_separate_branch_calls() {
    let mut module = ModuleBuilder::new();
    let mut lambda = module.new_function("borrowed_body", TirType::Unit);
    let lambda_entry = lambda.new_block();
    lambda.set_current_block(lambda_entry);
    lambda.add_param(TirType::Int64);
    lambda.build_ret(None).unwrap();
    let target = lambda.func.id;
    module.add_function(lambda.build());

    let mut main = module.new_function("main", TirType::Unit);
    let entry = main.new_block();
    let yes = main.new_block();
    let no = main.new_block();
    let exit = main.new_block();
    main.set_current_block(entry);
    let owner = main.build_slot(TirType::Int64, Some("owner")).unwrap();
    let ten = main.build_const(TirConst::Int64(10)).unwrap();
    main.build_store(owner, ten).unwrap();
    let borrowed = main.build_make_closure_ref(target, vec![owner]).unwrap();
    let cond = main.build_const(TirConst::Bool(true)).unwrap();
    main.build_condbr(cond, yes, no).unwrap();

    main.set_current_block(yes);
    main.build_call_closure(borrowed, vec![]).unwrap();
    main.build_br(exit).unwrap();

    main.set_current_block(no);
    main.build_call_closure(borrowed, vec![]).unwrap();
    main.build_br(exit).unwrap();

    main.set_current_block(exit);
    main.build_ret(None).unwrap();
    module.add_function(main.build());
    assert!(verify_module(&module.module).is_ok());
}

#[test]
fn exclusive_inout_tir_verifier_accepts_only_matching_direct_call() {
    let mut module = ModuleBuilder::new();
    let mut inc = module.new_function("increment", TirType::Unit);
    let b = inc.new_block();
    inc.set_current_block(b);
    inc.add_inout_param(TirType::Int64);
    inc.build_ret(None).unwrap();
    let inc_id = inc.func.id;
    module.add_function(inc.build());

    let mut main = module.new_function("main", TirType::Unit);
    let b = main.new_block();
    main.set_current_block(b);
    let slot = main.build_slot(TirType::Int64, Some("x")).unwrap();
    let x = main.build_const(TirConst::Int64(1)).unwrap();
    main.build_store(slot, x).unwrap();
    let handle = main.build_borrow_inout(slot).unwrap();
    main.build_call(inc_id, vec![handle]).unwrap();
    main.build_ret(None).unwrap();
    module.add_function(main.build());
    assert!(verify_module(&module.module).is_ok());

    module.module.functions[0].inout_params = vec![false];
    assert!(verify_module(&module.module).is_err());
}

#[test]
fn a1_inout_binding_is_explicit_and_unique() {
    let mut module = ModuleBuilder::new();
    let mut func = module.new_function("update", TirType::Unit);
    let block = func.new_block();
    func.set_current_block(block);
    let incoming = func.add_inout_param(TirType::Int64);
    let slot = func.build_slot(TirType::Int64, Some("owner")).unwrap();
    func.build_bind_inout(slot, 0).unwrap();
    let value = func.build_const(TirConst::Int64(42)).unwrap();
    func.build_store(slot, value).unwrap();
    func.build_ret(None).unwrap();
    module.add_function(func.build());
    assert!(verify_module(&module.module).is_ok());

    let mut invalid = module.module.clone();
    invalid.functions[0].inout_params[0] = false;
    assert!(verify_module(&invalid).is_err());

    let mut invalid = module.module.clone();
    invalid.functions[0].blocks[0].instrs[1] = TirInstr::Store(slot, incoming);
    assert!(verify_module(&invalid).is_err());

    let mut invalid = module.module.clone();
    let other = TirSlotId(slot.0 + 1);
    invalid.functions[0].blocks[0].instrs.extend([
        TirInstr::Slot(other, TirType::Int64),
        TirInstr::BindInout(other, 0),
    ]);
    assert!(verify_module(&invalid).is_err());

    let mut invalid = module.module.clone();
    invalid.functions[0].blocks[0].instrs[1] = TirInstr::BindInout(slot, 99);
    assert!(verify_module(&invalid).is_err());

    let mut invalid = module.module.clone();
    invalid.functions[0].blocks[0].terminator = Some(TirTerminator::Br(block));
    assert!(verify_module(&invalid).is_err());
}

#[test]
fn a1_tir_rejects_inout_public_callable_parameter() {
    let mut module = ModuleBuilder::new();
    let mut target = module.new_function("target", TirType::Unit);
    let block = target.new_block();
    target.set_current_block(block);
    target.add_inout_param(TirType::Int64);
    target.build_ret(None).unwrap();
    let target_id = target.func.id;
    module.add_function(target.build());
    let mut main = module.new_function("main", TirType::Unit);
    let block = main.new_block();
    main.set_current_block(block);
    main.build_make_closure(target_id, vec![]).unwrap();
    main.build_ret(None).unwrap();
    module.add_function(main.build());
    assert!(verify_module(&module.module).is_err());
}

fn a3_2a_tir_join_fixture(other_owner: bool) -> TirModule {
    let slice = TirType::Slice(Box::new(TirType::Int64));
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("select", slice.clone());
    let first = function.add_param(slice.clone());
    let second = function.add_param(slice.clone());
    let flag = function.add_param(TirType::Bool);
    function.func.return_provenance = crate::ir::TirReturnProvenance::Borrowed(0);
    let entry = function.new_block();
    let yes = function.new_block();
    let no = function.new_block();
    let join = function.new_block();
    function.set_current_block(entry);
    let slot = function.build_slot(slice, Some("selected")).unwrap();
    function.build_condbr(flag, yes, no).unwrap();
    function.set_current_block(yes);
    function.build_store(slot, first).unwrap();
    function.build_br(join).unwrap();
    function.set_current_block(no);
    function
        .build_store(slot, if other_owner { second } else { first })
        .unwrap();
    function.build_br(join).unwrap();
    function.set_current_block(join);
    let value = function.build_load(slot).unwrap();
    function.build_ret(Some(value)).unwrap();
    module.add_function(function.build());
    module.module
}

#[test]
fn a3_2a_tir_same_origin_at_join_is_valid() {
    verify_module(&a3_2a_tir_join_fixture(false)).unwrap();
}

#[test]
fn a3_2a_tir_different_origin_at_join_is_rejected() {
    let errors = verify_module(&a3_2a_tir_join_fixture(true)).unwrap_err();
    assert!(format!("{errors:?}").contains("read slice return must derive"));
}

#[test]
fn a3_2a_tir_missing_or_forged_origin_is_rejected() {
    let mut module = a3_2a_tir_join_fixture(false);
    for contract in [None, Some(1), Some(2), Some(usize::MAX)] {
        module.functions[0].return_provenance = contract.map_or(
            crate::ir::TirReturnProvenance::Owned,
            crate::ir::TirReturnProvenance::Borrowed,
        );
        let errors = verify_module(&module).unwrap_err();
        assert!(format!("{errors:?}").contains("read slice return must derive"));
    }
}

#[test]
fn a3_2a_tir_local_array_cannot_satisfy_return_contract() {
    let mut module = ModuleBuilder::new();
    let slice = TirType::Slice(Box::new(TirType::Int64));
    let mut function = module.new_function("escape", slice.clone());
    function.add_param(slice);
    function.func.return_provenance = crate::ir::TirReturnProvenance::Borrowed(0);
    let entry = function.new_block();
    function.set_current_block(entry);
    let item = function.build_const(TirConst::Int64(7)).unwrap();
    let array = function
        .build_make(TirType::Array(Box::new(TirType::Int64)), None, vec![item])
        .unwrap();
    let start = function.build_const(TirConst::Int64(0)).unwrap();
    let end = function.build_const(TirConst::Int64(1)).unwrap();
    let view = function.build_slice(array, start, end).unwrap();
    function.build_ret(Some(view)).unwrap();
    module.add_function(function.build());
    let errors = verify_module(&module.module).unwrap_err();
    assert!(format!("{errors:?}").contains("read slice return must derive"));
}

fn a3_2b1_tir_downgrade_fixture(conflict: bool) -> TirModule {
    let slice = TirType::Slice(Box::new(TirType::Int64));
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("normalize", slice.clone());
    function.add_inout_param(slice);
    function.func.return_provenance = crate::ir::TirReturnProvenance::Borrowed(0);
    let block = function.new_block();
    function.set_current_block(block);
    let zero = function.build_const(TirConst::Int64(0)).unwrap();
    let one = function.build_const(TirConst::Int64(1)).unwrap();
    let value = function.build_const(TirConst::Int64(99)).unwrap();
    if !conflict {
        function.build_inout_slice_set(0, zero, value).unwrap();
    }
    let view = function.build_read_inout_slice(0, zero, one).unwrap();
    if conflict {
        function.build_inout_slice_set(0, zero, value).unwrap();
    }
    function.build_ret(Some(view)).unwrap();
    module.add_function(function.build());
    module.module
}

#[test]
fn a3_2b1_tir_accepts_downgrade_after_mutation() {
    verify_module(&a3_2b1_tir_downgrade_fixture(false)).unwrap();
}

#[test]
fn a3_2b1_tir_rejects_mutation_before_returned_view_last_use() {
    let errors = verify_module(&a3_2b1_tir_downgrade_fixture(true)).unwrap_err();
    assert!(format!("{errors:?}").contains("frame read loan is live"));
}

#[test]
fn a3_2b1_tir_rejects_nonexclusive_read_inout_source() {
    let mut module = a3_2b1_tir_downgrade_fixture(false);
    module.functions[0].inout_params[0] = false;
    assert!(verify_module(&module).is_err());
}

fn a3_2b2_read_array_fixture(conflict: bool) -> TirModule {
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("main", TirType::Int64);
    let block = function.new_block();
    function.set_current_block(block);
    let ty = TirType::Array(Box::new(TirType::Int64));
    let slot = function.build_slot(ty.clone(), Some("data")).unwrap();
    let item = function.build_const(TirConst::Int64(7)).unwrap();
    let array = function.build_make(ty, None, vec![item]).unwrap();
    function.build_store(slot, array).unwrap();
    let view = function.build_borrow_read_array(slot).unwrap();
    if conflict {
        function.build_store(slot, array).unwrap();
    }
    let len = function.build_len(view).unwrap();
    if !conflict {
        function.build_store(slot, array).unwrap();
    }
    function.build_ret(Some(len)).unwrap();
    module.add_function(function.build());
    module.module
}

#[test]
fn a3_2b2_tir_accepts_owner_store_after_last_use() {
    verify_module(&a3_2b2_read_array_fixture(false)).unwrap();
}

#[test]
fn a3_2b2_tir_rejects_owner_store_before_last_use() {
    let errors = verify_module(&a3_2b2_read_array_fixture(true)).unwrap_err();
    assert!(format!("{errors:?}").contains("frame read loan is live"));
}

#[test]
fn a3_2b2_cursor_tir_still_rejects_opaque_iterator_loan() {
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("main", TirType::Int64);
    let block = function.new_block();
    function.set_current_block(block);
    let ty = TirType::Array(Box::new(TirType::Int64));
    let slot = function.build_slot(ty.clone(), Some("data")).unwrap();
    let item = function.build_const(TirConst::Int64(7)).unwrap();
    let array = function.build_make(ty, None, vec![item]).unwrap();
    function.build_store(slot, array).unwrap();
    let view = function.build_borrow_read_array(slot).unwrap();
    let zero = function.build_const(TirConst::Int64(0)).unwrap();
    function
        .build_make_struct(
            "$SliceIter".into(),
            vec![("data".into(), view), ("idx".into(), zero)],
        )
        .unwrap();
    let len = function.build_len(view).unwrap();
    function.build_ret(Some(len)).unwrap();
    module.add_function(function.build());
    let errors = verify_module(&module.module).unwrap_err();
    assert!(format!("{errors:?}").contains("frame read loan escapes"));
}

fn a3_2b2_f01_tir_bound_array(conflict: bool, forward: bool) -> TirModule {
    let mut module = ModuleBuilder::new();
    let ty = TirType::Array(Box::new(TirType::Int64));
    let mut sink = module.new_function("sink", TirType::Unit);
    let block = sink.new_block();
    sink.set_current_block(block);
    sink.add_inout_param(ty.clone());
    sink.build_ret(None).unwrap();
    let sink_id = sink.func.id;
    module.add_function(sink.build());

    let mut f = module.new_function("observe", TirType::Int64);
    let block = f.new_block();
    f.set_current_block(block);
    f.add_inout_param(ty.clone());
    let slot = f.build_slot(ty.clone(), Some("data")).unwrap();
    f.build_bind_inout(slot, 0).unwrap();
    let view = f.build_borrow_read_array(slot).unwrap();
    let len = if conflict {
        None
    } else {
        Some(f.build_len(view).unwrap())
    };
    if forward {
        let handle = f.build_borrow_inout(slot).unwrap();
        f.build_call(sink_id, vec![handle]).unwrap();
    } else {
        let replacement = f.build_make(ty, None, vec![]).unwrap();
        f.build_store(slot, replacement).unwrap();
    }
    let len = len.unwrap_or_else(|| f.build_len(view).unwrap());
    f.build_ret(Some(len)).unwrap();
    module.add_function(f.build());
    module.module
}

#[test]
fn a3_2b2_f01_tir_accepts_bound_array_after_last_use() {
    for forward in [false, true] {
        verify_module(&a3_2b2_f01_tir_bound_array(false, forward)).unwrap();
    }
}

#[test]
fn a3_2b2_f01_tir_rejects_bound_array_conflicts() {
    for forward in [false, true] {
        let errors = verify_module(&a3_2b2_f01_tir_bound_array(true, forward)).unwrap_err();
        assert!(format!("{errors:?}").contains("frame read loan is live"));
    }
}

#[test]
fn a3_2b2_f01_tir_rejects_whole_array_read_return_contract() {
    let mut module = ModuleBuilder::new();
    let ty = TirType::Array(Box::new(TirType::Int64));
    let mut f = module.new_function("escape", TirType::Slice(Box::new(TirType::Int64)));
    let block = f.new_block();
    f.set_current_block(block);
    f.add_inout_param(ty.clone());
    let slot = f.build_slot(ty, Some("data")).unwrap();
    f.build_bind_inout(slot, 0).unwrap();
    let view = f.build_borrow_read_array(slot).unwrap();
    f.build_ret(Some(view)).unwrap();
    f.func.return_provenance = crate::ir::TirReturnProvenance::Borrowed(0);
    module.add_function(f.build());
    let errors = verify_module(&module.module).unwrap_err();
    assert!(format!("{errors:?}").contains("read slice return must derive"));
}

#[test]
fn a3_2b2_f01_tir_rejects_exclusive_subview_before_last_use() {
    let mut module = ModuleBuilder::new();
    let slice = TirType::Slice(Box::new(TirType::Int64));
    let mut sink = module.new_function("sink", TirType::Unit);
    let block = sink.new_block();
    sink.set_current_block(block);
    sink.add_inout_param(slice);
    sink.build_ret(None).unwrap();
    let sink_id = sink.func.id;
    module.add_function(sink.build());
    let mut f = module.new_function("observe", TirType::Int64);
    let block = f.new_block();
    f.set_current_block(block);
    let ty = TirType::Array(Box::new(TirType::Int64));
    f.add_inout_param(ty.clone());
    let slot = f.build_slot(ty, Some("data")).unwrap();
    f.build_bind_inout(slot, 0).unwrap();
    let view = f.build_borrow_read_array(slot).unwrap();
    let zero = f.build_const(TirConst::Int64(0)).unwrap();
    let one = f.build_const(TirConst::Int64(1)).unwrap();
    let handle = f
        .build_borrow_slice_inout(TirSliceSource::Owner(slot), zero, one)
        .unwrap();
    f.build_call(sink_id, vec![handle]).unwrap();
    let len = f.build_len(view).unwrap();
    f.build_ret(Some(len)).unwrap();
    module.add_function(f.build());
    let errors = verify_module(&module.module).unwrap_err();
    assert!(format!("{errors:?}").contains("frame read loan is live"));
}

fn a4_1a_owned_read_fixture(element: TirType, extract: bool, conflict: bool) -> TirModule {
    let mut module = ModuleBuilder::new();
    let ret = if extract {
        element.clone()
    } else {
        TirType::Int64
    };
    let mut function = module.new_function("observe", ret);
    let ty = TirType::Array(Box::new(element));
    let arg = function.add_param(ty.clone());
    let block = function.new_block();
    function.set_current_block(block);
    let slot = function.build_slot(ty, Some("data")).unwrap();
    function.build_store(slot, arg).unwrap();
    let view = function.build_borrow_read_array(slot).unwrap();
    if conflict {
        function.build_store(slot, arg).unwrap();
    }
    let result = if extract {
        let zero = function.build_const(TirConst::Int64(0)).unwrap();
        function.build_get_index(view, zero).unwrap()
    } else {
        function.build_len(view).unwrap()
    };
    if !conflict {
        function.build_store(slot, arg).unwrap();
    }
    function.build_ret(Some(result)).unwrap();
    module.add_function(function.build());
    module.module
}

#[test]
fn a4_1a_tir_accepts_explicit_owned_shapes() {
    for ty in [
        TirType::String,
        TirType::Array(Box::new(TirType::String)),
        TirType::Tuple(vec![TirType::Int64, TirType::String]),
        TirType::Option(Box::new(TirType::String)),
        TirType::Result(Box::new(TirType::Int64), Box::new(TirType::String)),
    ] {
        verify_module(&a4_1a_owned_read_fixture(ty, true, false)).unwrap();
    }
}

#[test]
fn a4_1a_tir_rejects_uncertified_element_shapes() {
    let slice = TirType::Slice(Box::new(TirType::Int64));
    for ty in [
        slice.clone(),
        TirType::Array(Box::new(slice.clone())),
        TirType::Tuple(vec![TirType::Int64, slice.clone()]),
        TirType::Option(Box::new(slice.clone())),
        TirType::Result(Box::new(TirType::Int64), Box::new(slice)),
        TirType::Struct("Point".into()),
        TirType::Enum("Choice".into()),
        TirType::Function(vec![], Box::new(TirType::Int64)),
    ] {
        let errors = verify_module(&a4_1a_owned_read_fixture(ty, false, false)).unwrap_err();
        assert!(format!("{errors:?}").contains("explicitly owned elements"));
    }
}

#[test]
fn a4_1a_tir_owned_element_does_not_weaken_owner_liveness() {
    let errors = verify_module(&a4_1a_owned_read_fixture(TirType::String, true, true)).unwrap_err();
    assert!(format!("{errors:?}").contains("frame read loan is live"));
}

#[test]
fn a4_1a_tir_keeps_exclusive_non_scalar_reborrow_unsupported() {
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("observe", TirType::Int64);
    let ty = TirType::Array(Box::new(TirType::String));
    function.add_inout_param(ty.clone());
    let block = function.new_block();
    function.set_current_block(block);
    let slot = function.build_slot(ty, Some("data")).unwrap();
    function.build_bind_inout(slot, 0).unwrap();
    let view = function.build_borrow_read_array(slot).unwrap();
    let len = function.build_len(view).unwrap();
    function.build_ret(Some(len)).unwrap();
    module.add_function(function.build());
    let errors = verify_module(&module.module).unwrap_err();
    assert!(format!("{errors:?}").contains("frame read loan escapes"));
}

#[test]
fn a4_1a2_tir_certifies_concrete_owned_structs() {
    let mut module = a4_1a_owned_read_fixture(TirType::Struct("Record".into()), true, false);
    module
        .owned_struct_layouts
        .insert("Point".into(), [("x".into(), TirType::Int64)].into());
    module.owned_struct_layouts.insert(
        "Record".into(),
        [
            ("label".into(), TirType::String),
            (
                "points".into(),
                TirType::Array(Box::new(TirType::Struct("Point".into()))),
            ),
        ]
        .into(),
    );
    verify_module(&module).unwrap();
    module.owned_struct_layouts.remove("Point");
    assert!(format!("{:?}", verify_module(&module).unwrap_err())
        .contains("invalid certified owned struct layout"));
}

#[test]
fn a4_1a2_tir_rejects_borrowed_and_recursive_layouts() {
    for field in [
        TirType::Option(Box::new(TirType::Slice(Box::new(TirType::Int64)))),
        TirType::Array(Box::new(TirType::Struct("Record".into()))),
        TirType::Function(vec![], Box::new(TirType::Unit)),
    ] {
        let mut module = a4_1a_owned_read_fixture(TirType::Struct("Record".into()), false, false);
        module
            .owned_struct_layouts
            .insert("Record".into(), [("field".into(), field)].into());
        assert!(format!("{:?}", verify_module(&module).unwrap_err())
            .contains("invalid certified owned struct layout"));
    }
}

#[test]
fn a4_1a2_tir_rejects_forged_certified_constructors() {
    for fields in [
        vec![],
        vec![
            ("x".to_string(), TirValueId(0)),
            ("x".to_string(), TirValueId(0)),
        ],
        vec![("y".to_string(), TirValueId(0))],
        vec![("x".to_string(), TirValueId(0))],
    ] {
        let mut module = ModuleBuilder::new();
        module
            .module
            .owned_struct_layouts
            .insert("Point".into(), [("x".into(), TirType::Int64)].into());
        let mut f = module.new_function("forge", TirType::Struct("Point".into()));
        let block = f.new_block();
        f.set_current_block(block);
        let value = f.build_const(TirConst::String("wrong".into())).unwrap();
        assert_eq!(value, TirValueId(0));
        let result = f.build_make_struct("Point".into(), fields).unwrap();
        f.build_ret(Some(result)).unwrap();
        module.add_function(f.build());
        assert!(format!("{:?}", verify_module(&module.module).unwrap_err())
            .contains("certified struct"));
    }
}

#[test]
fn a4_1a2_tir_rejects_wrong_certified_field_update() {
    let mut module = ModuleBuilder::new();
    module
        .module
        .owned_struct_layouts
        .insert("Point".into(), [("x".into(), TirType::Int64)].into());
    let mut f = module.new_function("forge", TirType::Struct("Point".into()));
    let point = f.add_param(TirType::Struct("Point".into()));
    let block = f.new_block();
    f.set_current_block(block);
    let value = f.build_const(TirConst::String("wrong".into())).unwrap();
    let result = f
        .build_set(point, TirKey::Field("x".into()), value)
        .unwrap();
    f.build_ret(Some(result)).unwrap();
    module.add_function(f.build());
    assert!(format!("{:?}", verify_module(&module.module).unwrap_err())
        .contains("certified struct update"));
}

#[test]
fn a4_1a2c_certified_enum_read_elements_and_mixed_layouts() {
    let choice = TirType::Enum("Choice".into());
    let mut module = a4_1a_owned_read_fixture(choice.clone(), true, false);
    module.owned_enum_layouts.insert(
        "Choice".into(),
        [
            ("Empty".into(), vec![]),
            ("Point".into(), vec![TirType::Struct("Point".into())]),
        ]
        .into(),
    );
    module
        .owned_struct_layouts
        .insert("Point".into(), [("x".into(), TirType::Int64)].into());
    verify_module(&module).unwrap();
    // Even an unselected variant must not contain a borrowed payload.
    module.owned_enum_layouts.get_mut("Choice").unwrap().insert(
        "Borrowed".into(),
        vec![TirType::Slice(Box::new(TirType::Int64))],
    );
    assert!(verify_module(&module).is_err());
    module
        .owned_enum_layouts
        .get_mut("Choice")
        .unwrap()
        .remove("Borrowed");
    module
        .owned_struct_layouts
        .get_mut("Point")
        .unwrap()
        .insert("cycle".into(), choice);
    assert!(verify_module(&module).is_err());
}

#[test]
fn a4_1a2c_enum_constructor_and_projection_are_typed() {
    for (variant, wrong_type, index, valid) in [
        ("Value", false, 0, true),
        ("Missing", false, 0, false),
        ("Value", true, 0, false),
        ("Value", false, 1, false),
        ("Empty", false, 0, false),
    ] {
        let mut module = ModuleBuilder::new();
        module.module.owned_enum_layouts.insert(
            "Choice".into(),
            [
                ("Empty".into(), vec![]),
                ("Value".into(), vec![TirType::Int64]),
            ]
            .into(),
        );
        let mut f = module.new_function("main", TirType::Int64);
        let block = f.new_block();
        f.set_current_block(block);
        let value = f
            .build_const(if wrong_type {
                TirConst::String("bad".into())
            } else {
                TirConst::Int64(42)
            })
            .unwrap();
        let tagged = f
            .build_make(
                TirType::Enum("Choice".into()),
                Some(variant.into()),
                vec![value],
            )
            .unwrap();
        let payload = f.build_unwrap(tagged, "Value".into(), index).unwrap();
        f.build_ret(Some(payload)).unwrap();
        module.add_function(f.build());
        assert_eq!(
            verify_module(&module.module).is_ok(),
            valid,
            "{variant} {wrong_type} {index}"
        );
    }
}

#[test]
fn a4_1a2c_enum_layout_rejects_wrong_kind_and_reserved_names() {
    for (name, payload) in [
        ("Choice", TirType::Struct("Choice".into())),
        ("Choice", TirType::Enum("Missing".into())),
        ("Option", TirType::Int64),
        ("Result", TirType::Int64),
    ] {
        let mut module = TirModule::default();
        module
            .owned_enum_layouts
            .insert(name.into(), [("Value".into(), vec![payload])].into());
        assert!(verify_module(&module).is_err());
    }
}

#[test]
fn a4_1b2_tir_checks_even_unused_exclusive_aggregate_parameters() {
    for (element, expected) in [
        (TirType::Array(Box::new(TirType::Int64)), true),
        (
            TirType::Array(Box::new(TirType::Slice(Box::new(TirType::Int64)))),
            false,
        ),
        (TirType::Struct("Missing".into()), false),
        (TirType::Unit, false),
    ] {
        assert_eq!(element.is_exclusive_slice_element(), expected);
        let mut module = ModuleBuilder::new();
        let mut function = module.new_function("observe", TirType::Unit);
        function.add_inout_param(TirType::Slice(Box::new(element)));
        let block = function.new_block();
        function.set_current_block(block);
        function.build_ret(None).unwrap();
        module.add_function(function.build());
        assert_eq!(verify_module(&module.module).is_ok(), expected);
    }
}

#[test]
fn a4_1b3_whole_place_parameter_requires_closed_nominal_layout() {
    let mut module = ModuleBuilder::new();
    let mut function = module.new_function("replace", TirType::Unit);
    let block = function.new_block();
    function.set_current_block(block);
    function.add_inout_param(TirType::Struct("Point".into()));
    function.build_ret(None).unwrap();
    module.add_function(function.build());
    assert!(verify_module(&module.module).is_err());
    module
        .module
        .owned_struct_layouts
        .insert("Point".into(), [("x".into(), TirType::Int64)].into());
    assert!(verify_module(&module.module).is_ok());
}

#[test]
fn a4_1c1_tir_projected_element_claim_must_match_layout() {
    for element in [TirType::Int64, TirType::Bool] {
        let mut builder = ModuleBuilder::new();
        builder.module.owned_struct_layouts.insert(
            "Record".into(),
            [("items".into(), TirType::Array(Box::new(TirType::Int64)))]
                .into_iter()
                .collect(),
        );
        let mut func = builder.new_function("read", TirType::Int64);
        let param = func.add_param(TirType::Struct("Record".into()));
        let block = func.new_block();
        func.set_current_block(block);
        let slot = func
            .build_slot(TirType::Struct("Record".into()), Some("root"))
            .unwrap();
        func.build_store(slot, param).unwrap();
        let view = func
            .build_borrow_read_field_array(slot, "Record".into(), "items".into(), element.clone())
            .unwrap();
        let len = func.build_len(view).unwrap();
        func.build_ret(Some(len)).unwrap();
        builder.add_function(func.build());
        assert_eq!(
            verify_module(&builder.module).is_ok(),
            element == TirType::Int64
        );
    }
}

#[test]
fn a4_1c2a_tir_nested_path_requires_exact_terminal_shape() {
    for (path, element, valid) in [
        (vec!["inner", "items"], TirType::Int64, true),
        (vec!["inner", "items"], TirType::Bool, false),
        (vec!["items", "inner"], TirType::Int64, false),
        (vec!["inner"], TirType::Int64, false),
        (vec![], TirType::Int64, false),
    ] {
        let mut builder = ModuleBuilder::new();
        builder.module.owned_struct_layouts.insert(
            "Root".into(),
            [("inner".into(), TirType::Struct("Inner".into()))].into(),
        );
        builder.module.owned_struct_layouts.insert(
            "Inner".into(),
            [("items".into(), TirType::Array(Box::new(TirType::Int64)))].into(),
        );
        let mut func = builder.new_function("read", TirType::Int64);
        let param = func.add_param(TirType::Struct("Root".into()));
        let block = func.new_block();
        func.set_current_block(block);
        let slot = func
            .build_slot(TirType::Struct("Root".into()), Some("root"))
            .unwrap();
        func.build_store(slot, param).unwrap();
        let view = func
            .build_borrow_read_field_path(
                slot,
                "Root".into(),
                path.into_iter().map(str::to_owned).collect(),
                element,
            )
            .unwrap();
        let len = func.build_len(view).unwrap();
        func.build_ret(Some(len)).unwrap();
        builder.add_function(func.build());
        assert_eq!(verify_module(&builder.module).is_ok(), valid);
    }
}

#[test]
fn a4_1c2b1_tir_indexed_projection_requires_exact_element_type() {
    for (element, valid) in [(TirType::Int64, true), (TirType::Bool, false)] {
        let mut builder = ModuleBuilder::new();
        let root_ty = TirType::Array(Box::new(TirType::Array(Box::new(TirType::Int64))));
        let mut func = builder.new_function("read", TirType::Int64);
        let param = func.add_param(root_ty.clone());
        let block = func.new_block();
        func.set_current_block(block);
        let slot = func.build_slot(root_ty, Some("root")).unwrap();
        func.build_store(slot, param).unwrap();
        let parent = func.build_borrow_read_array(slot).unwrap();
        let index = func.build_const(TirConst::Int64(0)).unwrap();
        let view = func
            .build_project_read_index_array(parent, index, vec![], element)
            .unwrap();
        let len = func.build_len(view).unwrap();
        func.build_ret(Some(len)).unwrap();
        builder.add_function(func.build());
        assert_eq!(verify_module(&builder.module).is_ok(), valid);
    }
}

#[test]
fn a4_1c_tir_multi_projection_and_exclusive_promotion_require_exact_root() {
    for (wrong_root, alias) in [(false, false), (true, false), (false, true)] {
        let mut builder = ModuleBuilder::new();
        let mut callee = builder.new_function("write", TirType::Unit);
        callee.add_inout_param(TirType::Slice(Box::new(TirType::Int64)));
        let block = callee.new_block();
        callee.set_current_block(block);
        callee.build_ret(None).unwrap();
        let target = callee.func.id;
        builder.add_function(callee.build());
        let inner = TirType::Array(Box::new(TirType::Int64));
        let root_ty = TirType::Array(Box::new(TirType::Array(Box::new(inner.clone()))));
        let mut func = builder.new_function("main", TirType::Unit);
        let param = func.add_param(root_ty.clone());
        let block = func.new_block();
        func.set_current_block(block);
        let root = func.build_slot(root_ty.clone(), Some("root")).unwrap();
        let other = func.build_slot(root_ty, Some("other")).unwrap();
        func.build_store(root, param).unwrap();
        func.build_store(other, param).unwrap();
        let parent = func.build_borrow_read_array(root).unwrap();
        let zero = func.build_const(TirConst::Int64(0)).unwrap();
        let one = func.build_const(TirConst::Int64(1)).unwrap();
        let first = func
            .build_project_read_index_array(parent, zero, vec![], inner)
            .unwrap();
        let view = func
            .build_project_read_index_array(first, zero, vec![], TirType::Int64)
            .unwrap();
        let loan = func
            .build_borrow_projected_slice_inout(
                if wrong_root { other } else { root },
                view,
                zero,
                one,
            )
            .unwrap();
        func.build_call(target, vec![loan]).unwrap();
        if alias {
            func.build_len(view).unwrap();
        }
        func.build_ret(None).unwrap();
        builder.add_function(func.build());
        assert_eq!(
            verify_module(&builder.module).is_ok(),
            !wrong_root && !alias
        );
    }
}

#[derive(Clone, Copy, Debug)]
enum ReviewReadOrigin {
    Fresh,
    Downgraded,
    Forwarded,
    Joined,
    FreshForwarded,
}

#[derive(Clone, Copy, Debug)]
enum ReviewProjection {
    Read,
    Exclusive,
    Observe,
}

fn a4_1c_review_fixture(origin: ReviewReadOrigin, action: ReviewProjection) -> TirModule {
    let mut module = ModuleBuilder::new();
    let array = TirType::Array(Box::new(TirType::Int64));
    let slice = TirType::Slice(Box::new(array.clone()));
    let mut observe = module.new_function("observe", slice.clone());
    observe.add_inout_param(slice.clone());
    observe.func.return_provenance = crate::ir::TirReturnProvenance::Borrowed(0);
    let entry = observe.new_block();
    observe.set_current_block(entry);
    let zero = observe.build_const(TirConst::Int64(0)).unwrap();
    let one = observe.build_const(TirConst::Int64(1)).unwrap();
    let view = observe.build_read_inout_slice(0, zero, one).unwrap();
    observe.build_ret(Some(view)).unwrap();
    let observe_id = observe.func.id;
    module.add_function(observe.build());

    let mut forward = module.new_function("forward", slice.clone());
    let input = forward.add_param(slice.clone());
    forward.func.return_provenance = crate::ir::TirReturnProvenance::Borrowed(0);
    let entry = forward.new_block();
    forward.set_current_block(entry);
    forward.build_ret(Some(input)).unwrap();
    let forward_id = forward.func.id;
    module.add_function(forward.build());

    let mut write = module.new_function("write", TirType::Unit);
    write.add_inout_param(slice.clone());
    let entry = write.new_block();
    write.set_current_block(entry);
    write.build_ret(None).unwrap();
    let write_id = write.func.id;
    module.add_function(write.build());

    let root_ty = TirType::Array(Box::new(TirType::Array(Box::new(array.clone()))));
    let mut main = module.new_function("main", TirType::Unit);
    let input = main.add_param(root_ty.clone());
    let flag = main.add_param(TirType::Bool);
    let entry = main.new_block();
    main.set_current_block(entry);
    let root = main.build_slot(root_ty, Some("root")).unwrap();
    let slot = main.build_slot(slice, Some("view")).unwrap();
    main.build_store(root, input).unwrap();
    let zero = main.build_const(TirConst::Int64(0)).unwrap();
    let one = main.build_const(TirConst::Int64(1)).unwrap();
    let view = if matches!(origin, ReviewReadOrigin::Joined) {
        let yes = main.new_block();
        let no = main.new_block();
        let join = main.new_block();
        main.build_condbr(flag, yes, no).unwrap();
        // Visit the fresh predecessor first. Adding only the certificate
        // fact at the join must trigger another worklist iteration.
        main.set_current_block(yes);
        let root_read = main.build_borrow_read_array(root).unwrap();
        let fresh = main
            .build_project_read_index_array(root_read, zero, vec![], array.clone())
            .unwrap();
        main.build_store(slot, fresh).unwrap();
        main.build_br(join).unwrap();
        main.set_current_block(no);
        let root_read = main.build_borrow_read_array(root).unwrap();
        let fresh = main
            .build_project_read_index_array(root_read, zero, vec![], array.clone())
            .unwrap();
        let loan = main
            .build_borrow_projected_slice_inout(root, fresh, zero, one)
            .unwrap();
        let read = main.build_call(observe_id, vec![loan]).unwrap();
        main.build_store(slot, read).unwrap();
        main.build_br(join).unwrap();
        main.set_current_block(join);
        main.build_load(slot).unwrap()
    } else {
        let root_read = main.build_borrow_read_array(root).unwrap();
        let mut read = main
            .build_project_read_index_array(root_read, zero, vec![], array)
            .unwrap();
        if matches!(
            origin,
            ReviewReadOrigin::Downgraded | ReviewReadOrigin::Forwarded
        ) {
            let loan = main
                .build_borrow_projected_slice_inout(root, read, zero, one)
                .unwrap();
            read = main.build_call(observe_id, vec![loan]).unwrap();
        }
        if matches!(
            origin,
            ReviewReadOrigin::Forwarded | ReviewReadOrigin::FreshForwarded
        ) {
            read = main.build_call(forward_id, vec![read]).unwrap();
            read = main.build_slice(read, zero, one).unwrap();
            main.build_store(slot, read).unwrap();
            read = main.build_load(slot).unwrap();
        }
        read
    };
    match action {
        ReviewProjection::Read => {
            let projected = main
                .build_project_read_index_array(view, zero, vec![], TirType::Int64)
                .unwrap();
            main.build_len(projected).unwrap();
        }
        ReviewProjection::Exclusive => {
            let loan = main
                .build_borrow_projected_slice_inout(root, view, zero, one)
                .unwrap();
            main.build_call(write_id, vec![loan]).unwrap();
        }
        ReviewProjection::Observe => {
            main.build_len(view).unwrap();
        }
    }
    main.build_ret(None).unwrap();
    module.add_function(main.build());
    module.module
}

#[test]
fn a4_1c_review_rejects_reprojection() {
    for origin in [
        ReviewReadOrigin::Downgraded,
        ReviewReadOrigin::Forwarded,
        ReviewReadOrigin::Joined,
    ] {
        let errors = verify_module(&a4_1c_review_fixture(origin, ReviewProjection::Read))
            .expect_err("review regression: accepted downgraded reprojection");
        assert!(
            format!("{errors:?}").contains("downgraded exclusive slice"),
            "{origin:?}: {errors:?}"
        );
    }
}

#[test]
fn a4_1c_review_rejects_repromotion() {
    for origin in [
        ReviewReadOrigin::Downgraded,
        ReviewReadOrigin::Forwarded,
        ReviewReadOrigin::Joined,
    ] {
        let errors = verify_module(&a4_1c_review_fixture(origin, ReviewProjection::Exclusive))
            .expect_err("review regression: accepted downgraded repromotion");
        assert!(
            format!("{errors:?}").contains("downgraded exclusive slice"),
            "{origin:?}: {errors:?}"
        );
    }
}

#[test]
fn a4_1c_review_preserves_supported_reads_and_fresh_promotion() {
    for origin in [ReviewReadOrigin::Fresh, ReviewReadOrigin::FreshForwarded] {
        for action in [ReviewProjection::Read, ReviewProjection::Exclusive] {
            verify_module(&a4_1c_review_fixture(origin, action)).unwrap();
        }
    }
    for origin in [
        ReviewReadOrigin::Downgraded,
        ReviewReadOrigin::Forwarded,
        ReviewReadOrigin::Joined,
    ] {
        verify_module(&a4_1c_review_fixture(origin, ReviewProjection::Observe)).unwrap();
    }
}

fn a4_1df_tir_byte_view_fixture(overwrite: bool, slot_type: TirType) -> TirModule {
    let mut builder = ModuleBuilder::new();
    let mut function = builder.new_function("main", TirType::Int64);
    let entry = function.new_block();
    function.set_current_block(entry);
    let slot = function
        .build_slot(slot_type.clone(), Some("text"))
        .unwrap();
    let initial = match slot_type {
        TirType::String => TirConst::String("hé".into()),
        _ => TirConst::Int64(1),
    };
    let initial = function.build_const(initial).unwrap();
    function.build_store(slot, initial).unwrap();
    let view = function.build_borrow_read_bytes(slot).unwrap();
    if overwrite {
        function.build_store(slot, initial).unwrap();
    }
    let len = function.build_len(view).unwrap();
    function.build_ret(Some(len)).unwrap();
    builder.add_function(function.build());
    builder.module
}

#[test]
fn a4_1df_tir_byte_view_requires_a_live_string_slot() {
    assert!(verify_module(&a4_1df_tir_byte_view_fixture(false, TirType::String)).is_ok());
    let wrong = verify_module(&a4_1df_tir_byte_view_fixture(false, TirType::Int64)).unwrap_err();
    assert!(wrong
        .iter()
        .any(|e| format!("{e:?}").contains("frame-owned String")));
    let conflict = verify_module(&a4_1df_tir_byte_view_fixture(true, TirType::String)).unwrap_err();
    assert!(conflict
        .iter()
        .any(|e| format!("{e:?}").contains("conflicting write")));
}

#[test]
fn a4_1df_tir_rejects_legacy_owning_bytes_and_raw_array_slice() {
    for bytes in [false, true] {
        let mut module = ModuleBuilder::new();
        let mut f = module.new_function("probe", TirType::Unit);
        let block = f.new_block();
        f.set_current_block(block);
        if bytes {
            let text = f.build_const(TirConst::String("é".into())).unwrap();
            f.build_bytes(text).unwrap();
        } else {
            let array = f
                .build_make(TirType::Array(Box::new(TirType::Int64)), None, vec![])
                .unwrap();
            let zero = f.build_const(TirConst::Int64(0)).unwrap();
            f.build_slice(array, zero, zero).unwrap();
        }
        f.build_ret(None).unwrap();
        module.add_function(f.build());
        let errors = verify_module(&module.module).unwrap_err();
        assert!(format!("{errors:?}").contains(if bytes {
            "legacy owning Bytes"
        } else {
            "existing certified read view"
        }));
    }
}

#[test]
fn a4_1df_tir_projected_byte_view_cannot_be_promoted_after_join_and_forward() {
    for promote in [false, true] {
        let mut module = ModuleBuilder::new();
        module.module.owned_struct_layouts.insert(
            "Record".into(),
            [
                ("raw".into(), TirType::Array(Box::new(TirType::UInt8))),
                ("text".into(), TirType::String),
            ]
            .into(),
        );
        let slice = TirType::Slice(Box::new(TirType::UInt8));
        let mut forward = module.new_function("forward", slice.clone());
        let input = forward.add_param(slice.clone());
        forward.func.return_provenance = crate::ir::TirReturnProvenance::Borrowed(0);
        let entry = forward.new_block();
        forward.set_current_block(entry);
        forward.build_ret(Some(input)).unwrap();
        let forward_id = forward.func.id;
        module.add_function(forward.build());
        let mut write = module.new_function("write", TirType::Unit);
        write.add_inout_param(slice.clone());
        let entry = write.new_block();
        write.set_current_block(entry);
        write.build_ret(None).unwrap();
        let write_id = write.func.id;
        module.add_function(write.build());
        let root_ty = TirType::Struct("Record".into());
        let mut main = module.new_function("main", TirType::Unit);
        let input = main.add_param(root_ty.clone());
        let flag = main.add_param(TirType::Bool);
        let entry = main.new_block();
        main.set_current_block(entry);
        let root = main.build_slot(root_ty, Some("root")).unwrap();
        let slot = main.build_slot(slice, Some("view")).unwrap();
        main.build_store(root, input).unwrap();
        let zero = main.build_const(TirConst::Int64(0)).unwrap();
        let one = main.build_const(TirConst::Int64(1)).unwrap();
        let yes = main.new_block();
        let no = main.new_block();
        let join = main.new_block();
        main.build_condbr(flag, yes, no).unwrap();
        main.set_current_block(yes);
        let raw = main
            .build_borrow_read_field_array(root, "Record".into(), "raw".into(), TirType::UInt8)
            .unwrap();
        main.build_store(slot, raw).unwrap();
        main.build_br(join).unwrap();
        main.set_current_block(no);
        let bytes = main
            .build_borrow_read_field_bytes(root, "Record".into(), vec!["text".into()])
            .unwrap();
        main.build_store(slot, bytes).unwrap();
        main.build_br(join).unwrap();
        main.set_current_block(join);
        let view = main.build_load(slot).unwrap();
        let view = main.build_call(forward_id, vec![view]).unwrap();
        let view = main.build_slice(view, zero, one).unwrap();
        if promote {
            let loan = main
                .build_borrow_projected_slice_inout(root, view, zero, one)
                .unwrap();
            main.build_call(write_id, vec![loan]).unwrap();
        } else {
            main.build_len(view).unwrap();
        }
        main.build_ret(None).unwrap();
        module.add_function(main.build());
        if promote {
            let error = verify_module(&module.module).unwrap_err();
            assert!(
                format!("{error:?}").contains("immutable byte view"),
                "{error:?}"
            );
        } else {
            verify_module(&module.module).unwrap();
        }
    }
}

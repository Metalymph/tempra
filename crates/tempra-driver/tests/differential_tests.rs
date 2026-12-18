use tempra_driver::{check_source, run_source_hir, run_source_vm};
use tempra_interpreter::value::{OptionValue, Value, ValueResult};
use tempra_vm::value::VmValue;

#[derive(Debug, PartialEq, Clone)]
enum NormalizedValue {
    Unit,
    Bool(bool),
    Int(i64),
    UInt64(u64),
    UInt8(u8),
    Float(f64),
    String(String),
    Array(Vec<NormalizedValue>),
    Tuple(Vec<NormalizedValue>),
    Struct(String, Vec<(String, NormalizedValue)>),
    Enum(String, String, Vec<NormalizedValue>),
    Unsupported(String),
}

fn normalize_hir(val: Value) -> NormalizedValue {
    match val {
        Value::Unit => NormalizedValue::Unit,
        Value::Bool(b) => NormalizedValue::Bool(b),
        Value::Int64(i) => NormalizedValue::Int(i),
        Value::UInt8(u) => NormalizedValue::UInt8(u),
        Value::Float64(f) => NormalizedValue::Float(f),
        Value::String(s) => NormalizedValue::String(s),
        Value::Array(arr) => {
            let inner = arr
                .borrow()
                .iter()
                .map(|v| normalize_hir(v.clone()))
                .collect();
            NormalizedValue::Array(inner)
        }
        Value::Slice(s) => match s.to_vec() {
            Some(values) => NormalizedValue::Array(values.into_iter().map(normalize_hir).collect()),
            None => NormalizedValue::Unsupported("expired_hir_slice".into()),
        },
        Value::Tuple(elements) => {
            let inner = elements.into_iter().map(normalize_hir).collect();
            NormalizedValue::Tuple(inner)
        }
        Value::Struct(s) => {
            let mut fields: Vec<_> = s
                .fields
                .into_iter()
                .map(|(k, v)| (k, normalize_hir(v)))
                .collect();
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            NormalizedValue::Struct(s.name, fields)
        }
        Value::Enum(e) => {
            let payloads = e.payloads.into_iter().map(normalize_hir).collect();
            NormalizedValue::Enum(e.enum_name, e.variant_name, payloads)
        }
        Value::Result(res) => match *res {
            ValueResult::Ok(v) => {
                NormalizedValue::Enum("Result".into(), "Ok".into(), vec![normalize_hir(v)])
            }
            ValueResult::Err(v) => {
                NormalizedValue::Enum("Result".into(), "Err".into(), vec![normalize_hir(v)])
            }
        },
        Value::Option(opt) => match opt {
            OptionValue::Some(v) => {
                NormalizedValue::Enum("Option".into(), "Some".into(), vec![normalize_hir(*v)])
            }
            OptionValue::None => NormalizedValue::Enum("Option".into(), "None".into(), vec![]),
        },
        _ => NormalizedValue::Unsupported(format!("{:?}", val)),
    }
}

fn normalize_vm(val: VmValue) -> NormalizedValue {
    match val {
        VmValue::Unit => NormalizedValue::Unit,
        VmValue::Bool(b) => NormalizedValue::Bool(b),
        VmValue::Int64(i) => NormalizedValue::Int(i),
        VmValue::UInt64(u) => NormalizedValue::UInt64(u),
        VmValue::UInt8(u) => NormalizedValue::UInt8(u),
        VmValue::Float64(f) => NormalizedValue::Float(f),
        VmValue::String(s) => NormalizedValue::String(s),
        VmValue::Closure(_) => NormalizedValue::Unsupported("vm_closure".into()),
        VmValue::BorrowedLocal(_) | VmValue::ReadLoan(_) | VmValue::StaticView { .. } => {
            NormalizedValue::Unsupported("vm_borrow".into())
        }
        VmValue::Array(arr) => {
            let inner = arr.iter().map(|v| normalize_vm(v.clone())).collect();
            NormalizedValue::Array(inner)
        }
        VmValue::Tuple(elements) => {
            let inner = elements.into_iter().map(normalize_vm).collect();
            NormalizedValue::Tuple(inner)
        }
        VmValue::Struct { name, fields } => {
            let mut normalized_fields: Vec<_> = fields
                .into_iter()
                .map(|(k, v)| (k, normalize_vm(v)))
                .collect();
            normalized_fields.sort_by(|a, b| a.0.cmp(&b.0));
            NormalizedValue::Struct(name, normalized_fields)
        }
        VmValue::Enum(enum_name, variant_name, payloads) => {
            let normalized_payloads = payloads.into_iter().map(normalize_vm).collect();
            NormalizedValue::Enum(enum_name, variant_name, normalized_payloads)
        }
    }
}

fn assert_differential(source: &str) {
    let hir_res = match run_source_hir(source, &[]) {
        Ok(v) => v,
        Err(e) => panic!(
            "HIR execution failed for source:\n{}\nError: {:?}",
            source, e
        ),
    };
    let vm_res = match run_source_vm(source, &[]) {
        Ok(v) => v,
        Err(e) => panic!(
            "VM execution failed for source:\n{}\nError: {:?}",
            source, e
        ),
    };

    let normalized_hir = normalize_hir(hir_res);
    let normalized_vm = normalize_vm(vm_res);

    assert_eq!(
        normalized_hir, normalized_vm,
        "Result mismatch for source:\n{}",
        source
    );
}

/// Checked Int64 failures surface through different error types in the HIR and
/// VM pipelines (`DriverError::RuntimeError` versus
/// `DriverError::VmError("Int64Arithmetic(...)")`). The differential gate
/// therefore asserts that both pipelines fail in the same semantic category
/// rather than demanding byte-identical diagnostics.
fn assert_differential_int64_error(source: &str, hir_message: &str, vm_variant: &str) {
    let hir_error = match run_source_hir(source, &[]) {
        Ok(value) => panic!(
            "HIR unexpectedly succeeded with {:?} for source:\n{}",
            value, source
        ),
        Err(error) => format!("{:?}", error),
    };
    let vm_error = match run_source_vm(source, &[]) {
        Ok(value) => panic!(
            "VM unexpectedly succeeded with {:?} for source:\n{}",
            value, source
        ),
        Err(error) => format!("{:?}", error),
    };

    assert!(
        hir_error.contains(hir_message),
        "HIR error {:?} did not contain {:?} for source:\n{}",
        hir_error,
        hir_message,
        source
    );
    assert!(
        vm_error.contains(vm_variant),
        "VM error {:?} did not contain {:?} for source:\n{}",
        vm_error,
        vm_variant,
        source
    );
}

#[test]
fn test_diff_arithmetic() {
    assert_differential("fn main() -> Int64 { return 1 + 2 * 3 }");
    assert_differential("fn main() -> Int64 { return (10 - 2) / 2 }");
}

#[test]
fn test_diff_int64_arithmetic_errors() {
    // Addition overflow.
    assert_differential_int64_error(
        "fn main() -> Int64 { return 9223372036854775807 + 1 }",
        "integer overflow",
        "Int64Arithmetic(Overflow)",
    );
    // Subtraction overflow.
    assert_differential_int64_error(
        "fn main() -> Int64 { return (0 - 9223372036854775807) - 2 }",
        "integer overflow",
        "Int64Arithmetic(Overflow)",
    );
    // Multiplication overflow.
    assert_differential_int64_error(
        "fn main() -> Int64 { return 9223372036854775807 * 2 }",
        "integer overflow",
        "Int64Arithmetic(Overflow)",
    );
    // Integer division by zero.
    assert_differential_int64_error(
        "fn main() -> Int64 { return 1 / 0 }",
        "integer division by zero",
        "Int64Arithmetic(DivisionByZero)",
    );
    // i64::MIN / -1 overflow.
    assert_differential_int64_error(
        "fn main() -> Int64 { return (0 - 9223372036854775807 - 1) / (0 - 1) }",
        "integer overflow",
        "Int64Arithmetic(Overflow)",
    );
}

#[test]
fn test_diff_bool() {
    assert_differential("fn main() -> Bool { return true && false || !false }");
    assert_differential("fn main() -> Bool { return 10 > 5 && 2 <= 2 }");
}

#[test]
fn test_diff_logical_short_circuit_skips_rhs() {
    assert_differential("fn main() -> Bool { return false && (1 / 0 == 0) }");
    assert_differential("fn main() -> Bool { return true || (1 / 0 == 0) }");
}

#[test]
fn test_diff_logical_short_circuit_requires_rhs() {
    assert_differential_int64_error(
        "fn main() -> Bool { return true && (1 / 0 == 0) }",
        "integer division by zero",
        "Int64Arithmetic(DivisionByZero)",
    );
    assert_differential_int64_error(
        "fn main() -> Bool { return false || (1 / 0 == 0) }",
        "integer division by zero",
        "Int64Arithmetic(DivisionByZero)",
    );
}

#[test]
fn test_diff_nested_logical_short_circuit() {
    assert_differential(
        "fn main() -> Bool { return (false && (1 / 0 == 0)) || (true && (2 > 1)) }",
    );
    assert_differential("fn main() -> Bool { return false && (true || (1 / 0 == 0)) }");
}

#[test]
fn test_diff_logical_left_operand_is_evaluated_first() {
    assert_differential_int64_error(
        "fn main() -> Bool { return (1 / 0 == 0) && false }",
        "integer division by zero",
        "Int64Arithmetic(DivisionByZero)",
    );
}

#[test]
fn test_diff_if_else() {
    let source = r#"
        fn main() -> Int64 {
            let x = 10
            if x > 5 {
                return 1
            } else {
                return 0
            }
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_function_call() {
    let source = r#"
        fn add(a: Int64, b: Int64) -> Int64 { return a + b }
        fn main() -> Int64 { return add(10, 20) }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_call_arguments_are_evaluated_in_source_order() {
    let first_fails = r#"
        fn combine(a: Int64, b: Int64) -> Int64 { return a + b }
        fn main() -> Int64 {
            return combine(9223372036854775807 + 1, 1 / 0)
        }
    "#;
    assert_differential_int64_error(first_fails, "integer overflow", "Int64Arithmetic(Overflow)");

    let second_fails = r#"
        fn combine(a: Int64, b: Int64) -> Int64 { return a + b }
        fn main() -> Int64 {
            return combine(1 + 1, 1 / 0)
        }
    "#;
    assert_differential_int64_error(
        second_fails,
        "integer division by zero",
        "Int64Arithmetic(DivisionByZero)",
    );
}

#[test]
fn test_diff_binary_lhs_is_evaluated_before_rhs() {
    assert_differential_int64_error(
        "fn main() -> Int64 { return (9223372036854775807 + 1) + (1 / 0) }",
        "integer overflow",
        "Int64Arithmetic(Overflow)",
    );
}

#[test]
fn test_diff_unselected_if_branch_is_not_executed() {
    let source = r#"
        fn selected_true(flag: Bool) -> Int64 {
            if flag {
                return 7
            } else {
                return 1 / 0
            }
        }

        fn selected_false(flag: Bool) -> Int64 {
            if flag {
                return 1 / 0
            } else {
                return 9
            }
        }

        fn main() -> Int64 {
            return selected_true(true) + selected_false(false)
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_nested_calls_preserve_first_failure_order() {
    let inner_first = r#"
        fn nested_add(a: Int64, b: Int64) -> Int64 { return a + b }
        fn main() -> Int64 {
            return nested_add(nested_add(9223372036854775807, 1), 1 / 0)
        }
    "#;
    assert_differential_int64_error(inner_first, "integer overflow", "Int64Arithmetic(Overflow)");

    let outer_first = r#"
        fn nested_add(a: Int64, b: Int64) -> Int64 { return a + b }
        fn main() -> Int64 {
            return nested_add(1 / 0, nested_add(9223372036854775807, 1))
        }
    "#;
    assert_differential_int64_error(
        outer_first,
        "integer division by zero",
        "Int64Arithmetic(DivisionByZero)",
    );
}

#[test]
fn test_diff_unreachable_continuation_after_terminating_if() {
    let source = r#"
        fn choose(flag: Bool) -> Int64 {
            if flag {
                return 11
            } else {
                return 22
            }
            return 1 / 0
        }

        fn main() -> Int64 {
            return choose(true) + choose(false)
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_nested_terminating_branch_values() {
    let source = r#"
        fn bucket(n: Int64) -> Int64 {
            if n < 10 {
                if n < 0 { return 0 } else { return 1 }
            } else {
                if n < 100 { return 2 } else { return 3 }
            }
        }

        fn main() -> Int64 {
            return bucket(-1) + bucket(5) + bucket(50) + bucket(500)
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_function_call_chain() {
    let source = r#"
        fn level3(a: Int64) -> Int64 { return a + 3 }
        fn level2(a: Int64) -> Int64 { return level3(a) + 2 }
        fn level1(a: Int64) -> Int64 { return level2(a) + 1 }
        fn main() -> Int64 { return level1(1) + level1(2) }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_nested_terminating_branches() {
    let source = r#"
        fn classify(n: Int64) -> Int64 {
            if n < 0 {
                return -1
            } else {
                if n == 0 {
                    return 0
                } else {
                    if n > 100 {
                        return 2
                    } else {
                        return 1
                    }
                }
            }
        }
        fn main() -> Int64 {
            return classify(-10) + classify(0) + classify(5) + classify(50) + classify(150)
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_array_ops() {
    assert_differential("fn main() -> Int64 { let xs = [1, 2, 3]; return xs[1] }");
    assert_differential("fn main() -> Int64 { let xs = [1, 2, 3]; return xs.len() }");
}

#[test]
fn test_diff_reject_escaping_slice_from_local_owner() {
    let source = "fn main() -> Slice(Int64) { let xs: [Int64] = [1, 2, 3, 4]; return xs[1..3] }";
    let err = format!(
        "{:?}",
        check_source(source).expect_err("borrowed local slice must not escape")
    );
    assert!(
        err.contains("borrow escape"),
        "unexpected diagnostic: {err}"
    );
}

#[test]
fn test_diff_struct_ops() {
    let source = r#"
        struct Point { var x: Int64, var y: Int64 }
        fn main() -> Int64 {
            var p = Point { x: 10, y: 20 }
            p.x = 30
            return p.x + p.y
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_methods() {
    let source = r#"
        struct User { age: Int64 }
        extend User {
            fn get_age(self) -> Int64 { return self.age }
        }
        fn main() -> Int64 {
            let u = User { age: 42 }
            return u.get_age()
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_for_expr() {
    let source = r#"
        fn main() -> [Int64] {
            let xs: [Int64] = [1, 2, 3]
            return for x in xs { x * 2 }
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_string_basics() {
    assert_differential("fn main() -> Int64 { return \"hello\".len() }");
    assert_differential("fn main() -> Int64 { return \"hello\".size() }");
}

#[test]
fn test_diff_result_question() {
    let source = r#"
        fn fail() -> Result(Int64, String) { return Err("boom") }
        fn ok() -> Result(Int64, String) { return Ok(42) }
        
        fn test_ok() -> Result(Int64, String) {
            let x = ok()?
            return Ok(x + 1)
        }
        
        fn main() -> Result(Int64, String) {
            return test_ok()
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_is_narrowing() {
    let source = r#"
        fn main() -> Int64 {
            let x: Option(Int64) = Some(42)
            if x is Some(val) {
                return val
            } else {
                return 0
            }
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_match_bool() {
    let source = r#"
        fn main() -> Int64 {
            let x = true
            return match x {
                true => 1
                false => 0
            }
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_match_int() {
    let source = r#"
        fn main() -> Int64 {
            let x = 2
            return match x {
                1 => 10
                2 => 20
                _ => 0
            }
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_match_option() {
    let source = r#"
        fn main() -> Int64 {
            let x: Option(Int64) = Some(41)
            let zero: Int64 = 0
            return match x {
                Some(v) => v + 1
                None => zero
            }
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_match_result() {
    let source = r#"
        fn main() -> Int64 {
            let r: Result(Int64, String) = Err("bad")
            let zero: Int64 = 0
            return match r {
                Ok(v) => v
                Err(e) => zero
            }
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_diff_match_wildcard_binding() {
    let source = r#"
        fn main() -> Int64 {
            let x = 100
            return match x {
                1 => 1
                other => other
            }
        }
    "#;
    assert_differential(source);
}

#[test]
fn test_match_non_exhaustive_error() {
    let source = r#"
        fn main() -> Int64 {
            let x = 1
            return match x {
                1 => 10
            }
        }
    "#;
    let vm_res = run_source_vm(source, &[]);
    assert!(vm_res.is_err());
    let err = format!("{:?}", vm_res.err().unwrap());
    assert!(
        err.contains("non-exhaustive match"),
        "Unexpected error: {}",
        err
    );
}

#[test]
fn test_closure_no_capture_is_first_class() {
    let source = r#"
        fn main() -> Int64 {
            let f = fn(x: Int64) -> Int64 { x + 1 }
            return f(10)
        }
    "#;

    assert_differential(source);

    let result = run_source_vm(source, &[]).expect("capture-free closure must execute on the VM");
    assert_eq!(result, VmValue::Int64(11));
}

#[test]
fn test_diff_string_for_in() {
    let source = r#"
        fn main() -> Int64 {
            let s = "abc"
            var count = 0
            for ch in s {
                count = count + 1
            }
            return count
        }
    "#;
    let vm_res = run_source_vm(source, &[]);
    assert_eq!(vm_res.unwrap(), VmValue::Int64(3));
}

#[test]
fn test_unsupported_match_guard() {
    let source = r#"
        fn main() -> Int64 {
            let x = 1
            return match x {
                1 if true => 10,
                _ => 0
            }
        }
    "#;
    let vm_res = run_source_vm(source, &[]);
    assert!(vm_res.is_err(), "VM should have failed for match guards");
    let err = format!("{:?}", vm_res.err().unwrap());
    assert!(
        err.contains("match guards are not yet supported"),
        "Unexpected error: {}",
        err
    );
}

#[test]
fn test_unsupported_nested_pattern() {
    let source = r#"
        fn main() -> Int64 {
            let x: Option(Option(Int64)) = Some(Some(1))
            let fallback: Int64 = 0
            return match x {
                Some(Some(v)) => v,
                _ => fallback
            }
        }
    "#;
    let vm_res = run_source_vm(source, &[]);
    assert!(vm_res.is_err(), "VM should have failed for nested patterns");
    let err = format!("{:?}", vm_res.err().unwrap());
    assert!(
        err.contains("not yet supported in experimental VM"),
        "Unexpected error: {}",
        err
    );
}

fn canonical_float_bits(value: f64) -> u64 {
    if value.is_nan() {
        f64::NAN.to_bits()
    } else {
        value.to_bits()
    }
}

/// Float64 parity is asserted on canonicalized IEEE 754 bits so `NaN` is a
/// stable value and signed zero is observable (unlike `f64 ==`).
fn assert_differential_float(source: &str, expected: f64) {
    let hir_result = run_source_hir(source, &[])
        .unwrap_or_else(|error| panic!("HIR execution failed for source:\n{source}\n{error:?}"));
    let vm_result = run_source_vm(source, &[])
        .unwrap_or_else(|error| panic!("VM execution failed for source:\n{source}\n{error:?}"));

    let expected = canonical_float_bits(expected);
    match (normalize_hir(hir_result), normalize_vm(vm_result)) {
        (NormalizedValue::Float(hir), NormalizedValue::Float(vm)) => {
            assert_eq!(
                canonical_float_bits(hir),
                expected,
                "HIR Float64 result mismatch for source:\n{source}"
            );
            assert_eq!(
                canonical_float_bits(vm),
                expected,
                "VM Float64 result mismatch for source:\n{source}"
            );
        }
        (hir, vm) => {
            panic!("expected Float64 results for source:\n{source}\nHIR: {hir:?}\nVM: {vm:?}")
        }
    }
}

fn assert_differential_bool(source: &str, expected: bool) {
    let hir_result = run_source_hir(source, &[])
        .unwrap_or_else(|error| panic!("HIR execution failed for source:\n{source}\n{error:?}"));
    let vm_result = run_source_vm(source, &[])
        .unwrap_or_else(|error| panic!("VM execution failed for source:\n{source}\n{error:?}"));

    assert_eq!(
        normalize_hir(hir_result),
        NormalizedValue::Bool(expected),
        "HIR Bool result mismatch for source:\n{source}"
    );
    assert_eq!(
        normalize_vm(vm_result),
        NormalizedValue::Bool(expected),
        "VM Bool result mismatch for source:\n{source}"
    );
}

#[test]
fn test_diff_float64_ieee_arithmetic() {
    let cases = [
        ("fn main() -> Float64 { return 1.5 + 2.5 }", 4.0_f64),
        ("fn main() -> Float64 { return 5.0 - 8.0 }", -3.0_f64),
        ("fn main() -> Float64 { return 1.5 * 2.0 }", 3.0_f64),
        ("fn main() -> Float64 { return 7.0 / 2.0 }", 3.5_f64),
        ("fn main() -> Float64 { return 1.0 / 0.0 }", f64::INFINITY),
        (
            "fn main() -> Float64 { return (0.0 - 1.0) / 0.0 }",
            f64::NEG_INFINITY,
        ),
        ("fn main() -> Float64 { return 0.0 / 0.0 }", f64::NAN),
        (
            "fn main() -> Float64 { return (0.0 - 1.0) * 0.0 }",
            -0.0_f64,
        ),
        ("fn main() -> Float64 { return -1.5 }", -1.5_f64),
        ("fn main() -> Float64 { return -0.0 }", -0.0_f64),
        (
            "fn main() -> Float64 { return -(1.0 / 0.0) }",
            f64::NEG_INFINITY,
        ),
    ];

    for (source, expected) in cases {
        assert_differential_float(source, expected);
    }
}

#[test]
fn test_diff_float64_nan_ordering_and_signed_zero() {
    let cases = [
        ("fn main() -> Bool { return 0.0 / 0.0 < 1.0 }", false),
        ("fn main() -> Bool { return 0.0 / 0.0 > 1.0 }", false),
        ("fn main() -> Bool { return 0.0 / 0.0 <= 1.0 }", false),
        ("fn main() -> Bool { return 0.0 / 0.0 >= 1.0 }", false),
        ("fn main() -> Bool { return 0.0 / 0.0 == 0.0 / 0.0 }", false),
        ("fn main() -> Bool { return 0.0 / 0.0 != 0.0 / 0.0 }", true),
        ("fn main() -> Bool { return 1.0 / 0.0 > 1.0 }", true),
        ("fn main() -> Bool { return (0.0 - 1.0) / 0.0 < 0.0 }", true),
        ("fn main() -> Bool { return 0.0 == (0.0 - 0.0) }", true),
    ];

    for (source, expected) in cases {
        assert_differential_bool(source, expected);
    }
}

#[test]
fn vm_parity_ref_capture_immutable_single() {
    let source = r#"
        fn main() -> Int64 {
            let base = 10
            let add = fn[ref base](x: Int64) -> Int64 {
                base + x
            }
            return add(5)
        }
    "#;

    assert_differential(source);
}

#[test]
fn vm_parity_ref_capture_immutable_ordered() {
    let source = r#"
        fn main() -> Int64 {
            let a = 7
            let b = 4
            let compute = fn[ref a, ref b](x: Int64) -> Int64 {
                a * x + b
            }
            return compute(3)
        }
    "#;

    assert_differential(source);
}

// VM Parity 2B.2: source-to-bytecode CFG coverage for nonescaping ref captures.
#[test]
fn vm_parity_ref_capture_called_across_if_branches() {
    let source = r#"
        fn main() -> Int64 {
            let base = 10
            let add = fn[ref base](x: Int64) -> Int64 {
                base + x
            }
            if 2 > 1 {
                return add(5)
            } else {
                return add(7)
            }
        }
    "#;
    assert_differential(source);
}

#[test]
fn vm_parity_ref_capture_created_in_conditional_branch() {
    let source = r#"
        fn main() -> Int64 {
            let base = 10
            if 1 < 2 {
                let add = fn[ref base](x: Int64) -> Int64 {
                    base + x
                }
                return add(5)
            } else {
                return 17
            }
        }
    "#;
    assert_differential(source);
}

#[test]
fn vm_parity_ref_capture_non_escaping_direct_callback() {
    let source = r#"
        fn invoke(callback: fn() -> Int) -> Int { return callback() }
        fn main() -> Int {
            let base = 10
            let get = fn[ref base]() -> Int { base }
            return invoke(get)
        }
    "#;
    assert_differential(source);
}

#[test]
fn vm_parity_ref_capture_non_escaping_transitive_callback() {
    let source = r#"
        fn invoke(callback: fn() -> Int) -> Int { return callback() }
        fn twice(callback: fn() -> Int) -> Int {
            return invoke(callback) + invoke(callback)
        }
        fn main() -> Int {
            let base = 10
            let get = fn[ref base]() -> Int { base }
            return twice(get)
        }
    "#;
    assert_differential(source);
}

// VM Parity 2B.4 — implicit returns must agree with the HIR interpreter.
#[test]
fn vm_parity_implicit_return_scalar() {
    assert_differential("fn double(x: Int) -> Int { x * 2 } fn main() -> Int { double(17) }");
}

#[test]
fn vm_parity_implicit_return_if_value() {
    assert_differential(
        r#"
        fn compute(x: Int) -> Int {
            if x > 0 { x * 2 } else { 5 }
        }
        fn main() -> Int { compute(2) + compute(0) }
    "#,
    );
}

#[test]
fn vm_parity_implicit_return_nested_if() {
    assert_differential(
        r#"
        fn classify(x: Int) -> Int {
            if x > 5 {
                if x > 10 { 100 } else { 50 }
            } else if x > 0 { 10 } else { 0 }
        }
        fn main() -> Int { classify(1) + classify(8) + classify(11) }
    "#,
    );
}

#[test]
fn vm_parity_implicit_return_mixed_explicit_early_return() {
    assert_differential(
        r#"
        fn check(x: Int) -> Int {
            if x < 0 { return 7 }
            x + 1
        }
        fn main() -> Int { check(-1) + check(9) }
    "#,
    );
}

#[test]
fn vm_parity_implicit_return_match() {
    assert_differential(
        r#"
        fn classify(x: Int) -> Int {
            match x {
                0 => 10
                1 => 20
                _ => 30
            }
        }
        fn main() -> Int { classify(0) + classify(1) + classify(3) }
    "#,
    );
}

#[test]
fn vm_parity_implicit_return_closure_if() {
    assert_differential(
        r#"
        fn main() -> Int {
            let convert = fn(x: Int) -> Int {
                if x > 0 { x + 2 } else { 10 }
            }
            convert(3) + convert(0)
        }
    "#,
    );
}

#[test]
fn vm_parity_implicit_return_borrowed_callback() {
    assert_differential(
        r#"
        fn invoke(callback: fn() -> Int) -> Int { callback() }
        fn main() -> Int {
            let base = 10
            let get = fn[ref base]() -> Int { base }
            invoke(get)
        }
    "#,
    );
}

#[test]
fn vm_parity_implicit_return_contextual_option() {
    assert_differential(
        r#"
        fn choose(flag: Bool) -> Option(Int) {
            if flag { Some(7) } else { None }
        }
        fn main() -> Int {
            let result = choose(true)
            match result {
                Some(v) => v
                None => 0
            }
        }
    "#,
    );
}

// VM Parity 2B.5.A: exclusive capture mutates original owner, not a copy.
#[test]
fn vm_parity_inout_capture_persistent_mutation() {
    assert_differential(
        r#"
        fn main() -> Int {
            var total = 10
            let accumulate = fn[inout total](x: Int) {
                total = total + x
            }
            accumulate(5)
            accumulate(2)
            return total
        }
    "#,
    );
}

#[test]
fn vm_parity_inout_capture_nested_nonescaping_call() {
    assert_differential(
        r#"
        fn invoke(callback: fn(Int) -> Unit) {
            callback(3)
        }
        fn main() -> Int {
            var total = 4
            let inc = fn[inout total](x: Int) { total = total + x }
            invoke(inc)
            return total
        }
    "#,
    );
}

#[test]
fn vm_parity_inout_parameter_repeated_mutation() {
    let source = r#"
        fn increment(inout value: Int) {
            value = value + 1
        }
        fn main() -> Int {
            var counter = 10
            increment(inout counter)
            increment(inout counter)
            counter
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(12));
}

#[test]
fn vm_parity_inout_parameter_nested_reborrow() {
    let source = r#"
        fn increment(inout value: Int) {
            value = value + 1
        }
        fn twice(inout value: Int) {
            increment(inout value)
            increment(inout value)
        }
        fn main() -> Int {
            var counter = 10
            twice(inout counter)
            counter
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(12));
}

#[test]
fn vm_parity_inout_parameter_named_call() {
    let source = r#"
        fn increment(inout value: Int) {
            value = value + 1
        }
        fn main() -> Int {
            var counter = 10
            increment(value=inout counter)
            counter
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(11));
}

#[test]
fn vm_parity_inout_slice_preserves_owner_and_independent_copy() {
    let source = r#"
        fn mutate(inout data: Slice(Int)) { data[0] = 99 }
        fn main() -> Int {
            var data = [10, 20, 30]
            let before = data
            mutate(inout data[1..3])
            data[1] + before[1]
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(119));
}

#[test]
fn vm_parity_inout_slice_nested_subview_and_sequential_calls() {
    let source = r#"
        fn increment(inout view: Slice(Int)) { view[0] = view[0] + 1 }
        fn update(inout view: Slice(Int)) {
            increment(inout view[1..2])
            increment(inout view[1..2])
        }
        fn main() -> Int {
            var data = [10, 20, 30, 40]
            update(inout data[1..4])
            data[2]
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(32));
}

#[test]
fn vm_parity_inout_slice_length_and_read_after_write() {
    let source = r#"
        fn update(inout view: Slice(Int)) -> Int {
            view[0] = view[0] + 5
            view[0] + view.len()
        }
        fn main() -> Int {
            var data = [10, 20, 30]
            update(inout data[1..3])
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(27));
}

#[test]
fn vm_parity_inout_slice_out_of_range_write() {
    let source = r#"
        fn mutate(inout data: Slice(Int)) { data[1] = 99 }
        fn main() {
            var data = [10, 20, 30]
            mutate(inout data[1..2])
        }
    "#;
    let hir = format!("{:?}", run_source_hir(source, &[]).unwrap_err());
    let vm = format!("{:?}", run_source_vm(source, &[]).unwrap_err());
    assert!(hir.to_lowercase().contains("out of bounds"), "{hir}");
    assert!(
        vm.contains("IndexOutOfBounds") || vm.to_lowercase().contains("out of bounds"),
        "{vm}"
    );
}

#[test]
fn vm_parity_a1_inout_parameter_snapshot() {
    let source = r#"
        fn update(inout value: Int) -> Int {
            let before = value
            value = 20
            before
        }
        fn main() -> Int {
            var number = 10
            let before = update(inout number)
            number + before
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(30));
}

#[test]
fn vm_parity_a1_inout_parameter_copy_mutation() {
    let source = r#"
        fn update(inout value: Int) -> Int {
            var independent = value
            independent = independent + 7
            value = value + 1
            independent
        }
        fn main() -> Int {
            var number = 10
            let independent = update(inout number)
            number + independent
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(28));
}

#[test]
fn vm_parity_a1_inout_capture_snapshot() {
    let source = r#"
        fn main() -> Int {
            var total = 10
            let update = fn[inout total]() -> Int {
                let before = total
                total = 20
                before
            }
            let before = update()
            before + total
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(30));
}

#[test]
fn vm_parity_a1_ref_capture_copy_mutation() {
    let source = r#"
        fn main() -> Int {
            let base = 10
            let compute = fn[ref base]() -> Int {
                var independent = base
                independent = independent + 3
                independent + base
            }
            compute()
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(23));
}

#[test]
fn vm_parity_a3_1_readonly_return_after_scalar_observation() {
    let source = r#"
        fn prefix(data: Slice(Int)) -> Slice(Int) {
            let count = data.len()
            data[0..count]
        }
        fn overwrite(inout view: Slice(Int)) {
            view[0] = 42
        }
        fn main() -> Int {
            var data = [10, 20, 30]
            let view = prefix(data[1..3])
            let first = view[0]
            overwrite(inout data[1..2])
            first + data[1]
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(62));
}

// Direct array-index assignment remains a VM parity gap.
#[test]
fn hir_a3_1_readonly_return_before_direct_index_assignment() {
    let source = r#"
        fn prefix(data: Slice(Int)) -> Slice(Int) {
            let count = data.len()
            data[0..count]
        }
        fn main() -> Int {
            var data = [10, 20, 30]
            let view = prefix(data[1..3])
            let first = view[0]
            data[1] = 42
            first + data[1]
        }
    "#;
    assert_eq!(
        normalize_hir(run_source_hir(source, &[]).unwrap()),
        NormalizedValue::Int(62)
    );
}

#[test]
fn vm_parity_a3_2a_transitive_read_return_with_same_owner_branches() {
    let source = r#"
        fn choose(data: Slice(Int), flag: Bool) -> Slice(Int) {
            if flag { return data[0..1] }
            data[1..2]
        }
        fn forward(data: Slice(Int), flag: Bool) -> Slice(Int) {
            choose(data, flag)
        }
        fn main() -> Int {
            let data = [10, 20, 30]
            let first = forward(data[0..2], true)
            let second = forward(data[0..2], false)
            first[0] + second[0]
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(30));
}

#[test]
fn vm_parity_a3_2b1_exclusive_to_read_then_reborrow() {
    let source = r#"
        fn normalize(inout data: Slice(Int)) -> Slice(Int) {
            data[0] = 99
            data[0..2]
        }
        fn overwrite(inout data: Slice(Int)) {
            data[0] = 42
        }
        fn main() -> Int {
            var data = [10, 20, 30, 40]
            let view = normalize(inout data[0..3])
            let first = view[0]
            overwrite(inout data[0..1])
            first + data[0]
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(141));
}

#[test]
fn vm_parity_a3_2b1_nested_downgrade_preserves_absolute_range() {
    let source = r#"
        fn normalize(inout data: Slice(Int)) -> Slice(Int) {
            data[0] = 99
            data[0..2]
        }
        fn forward(inout data: Slice(Int)) -> Slice(Int) {
            normalize(inout data[1..3])
        }
        fn narrow(data: Slice(Int)) -> Slice(Int) {
            data[0..1]
        }
        fn main() -> Int {
            var data = [10, 20, 30, 40]
            let view = forward(inout data[0..4])
            let first = narrow(view)
            first[0] + data[0] + data[2]
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(139));
}

#[test]
fn vm_parity_a3_2b1_downgrade_preserves_independent_owner_copies() {
    let source = r#"
        fn normalize(inout data: Slice(Int)) -> Slice(Int) {
            data[0] = 99
            data[0..1]
        }
        fn main() -> Int {
            var data = [10, 20, 30]
            let before = data
            let view = normalize(inout data[1..3])
            view[0] + before[1] + data[0]
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(129));
}

#[test]
fn vm_parity_a3_2b2_direct_read_loan_then_reborrow() {
    let source = r#"
        fn narrow(data: Slice(Int)) -> Slice(Int) { data[1..2] }
        fn overwrite(inout data: Slice(Int)) { data[0] = 42 }
        fn main() -> Int {
            var data = [10, 20, 30]
            let before = data
            let view = narrow(data[1..3])
            let first = view[0]
            overwrite(inout data[2..3])
            first + data[2] + before[2]
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(102));
}

#[test]
fn vm_parity_a3_2b2_slice_for_statement() {
    let source = r#"
        fn main() -> Int {
            let data = [10, 20, 30]
            let view = data[1..3]
            var sum = 0
            for x in view { sum = sum + x }
            sum
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(50));
}

#[test]
fn vm_parity_a3_2b2_slice_for_expression() {
    let source = r#"
        fn main() -> [Int] {
            let data = [10, 20, 30]
            let view = data[1..3]
            return for x in view { x * 2 }
        }
    "#;
    assert_differential(source);
}

#[test]
fn a3_2b2_cursor_fold_matches_hir_explicit_loop() {
    // The legacy HIR interpreter does not implement eager collection helpers.
    // Compare equivalent programs, not the same source on both backends.
    let vm_source = r#"
        fn digits(a: Int, b: Int) -> Int { a * 10 + b }
        fn main() -> Int {
            let xs = [1, 2, 3, 4]
            let view = xs[1..4]
            view.fold(0, digits)
        }
    "#;
    let hir_source = r#"
        fn main() -> Int {
            let xs = [1, 2, 3, 4]
            let view = xs[1..4]
            var acc = 0
            for x in view { acc = acc * 10 + x }
            acc
        }
    "#;
    let hir = normalize_hir(run_source_hir(hir_source, &[]).unwrap());
    let vm = normalize_vm(run_source_vm(vm_source, &[]).unwrap());
    assert_eq!(hir, NormalizedValue::Int(234));
    assert_eq!(vm, hir);
}

#[test]
fn vm_parity_a4_1a_owned_string_subview() {
    let source = r#"
        fn main() -> String {
            let data = ["first", "second", "third"]
            let view = data[0..3]
            let sub = view[1..2]
            sub[0]
        }
    "#;
    assert_differential(source);
    assert_eq!(
        run_source_vm(source, &[]).unwrap(),
        VmValue::String("second".into())
    );
}

#[test]
fn vm_parity_a4_1a2_owned_struct_view() {
    let source = r#"
        struct Point { x: Int }
        fn main() -> Int {
            let data = [Point { x: 42 }]
            let view = data[0..1]
            view[0].x
        }
    "#;
    assert_differential(source);
    assert_eq!(run_source_vm(source, &[]).unwrap(), VmValue::Int64(42));
}

#[test]
fn a4_1df_scalar_iterator_value_copies_and_exhaustion() {
    assert_differential(
        r#"
        fn main() -> (String?, String?, String?, String?, String?) {
            var it = "Aé🔥".iter()
            var copy = it
            let a = it.next()
            let b = it.next()
            let c = it.next()
            let done = it.next()
            return (a, b, c, done, copy.next())
        }
    "#,
    );
}

#[test]
fn a4_1df_scalar_iteration_empty_and_combining() {
    assert_differential(
        r#"
        fn main() -> (Array(String), Array(String)) {
            let xs = for ch in "é🔥" { ch }
            let empty = for ch in "" { ch }
            return (xs, empty)
        }
    "#,
    );
}

#[test]
fn a4_1df_local_borrowed_slice_iterator_copies_and_exhaustion() {
    assert_differential(
        r#"
        fn main() -> (Int?, Int?, Int?, Int?, Int?) {
            let data = [1, 2, 3]
            let view = data[0..3]
            var it = view.iter()
            var copy = it
            let a = it.next()
            let b = it.next()
            let c = it.next()
            let done = it.next()
            return (a, b, c, done, copy.next())
        }
    "#,
    );
}

#[test]
fn a4_1df_local_byte_iterator_copies_and_exhaustion() {
    assert_differential(
        r#"
        fn main() -> (UInt8?, UInt8?, UInt8?, UInt8?) {
            let text = "é"
            let bytes = text.bytes()
            var it = bytes.iter()
            var copy = it
            let a = it.next()
            let b = it.next()
            let done = it.next()
            return (a, b, done, copy.next())
        }
    "#,
    );
}

#[test]
fn a4_1df_iterator_rebinding_preserves_cursor_and_provenance() {
    let source = r#"
        fn main() -> (Int?, Int?, Int?, Int?) {
            let data = [1, 2, 3]
            let view = data[0..3]
            var it = view.iter()
            var copy = it
            let a = it.next()
            copy = it
            let b = copy.next()
            let c = it.next()
            it = view.iter()
            it = it
            return (a, b, c, it.next())
        }
    "#;
    assert_differential(source);
}

#[test]
fn a4_1df_owned_array_iterators_preserve_cursor_and_snapshot() {
    let source = r#"
        fn change(inout view: Slice(Int)) { view[0] = 9 }
        fn main() -> (Int?, Int?, Int?) {
            var data = [1, 2, 3]
            var it = data.iter()
            var copy = it
            let a = it.next()
            change(inout data[0..1])
            let b = it.next()
            return (a, b, copy.next())
        }
    "#;
    assert_differential(source);
}

#[test]
fn a4_1df_abi_by_value_cursor_is_independent() {
    let source = r#"
        fn observe(type T: Iterator, it: T) -> T.Item? {
            var copy = it
            copy.next()
        }
        fn main() -> (Int?, Int?, Int?, Int?) {
            let data = [10, 20, 30]
            let view = data[0..3]
            var it = view.iter()
            let a = observe(it)
            let b = it.next()
            let c = observe(it)
            return (a, b, c, it.next())
        }
    "#;
    assert_differential(source);
    let some = |n| VmValue::Enum("Option".into(), "Some".into(), vec![VmValue::Int64(n)]);
    assert_eq!(
        run_source_vm(source, &[]).unwrap(),
        VmValue::Tuple(vec![some(10), some(10), some(20), some(20)])
    );
}

#[test]
fn a4_1df_abi_inout_cursor_preserves_independent_copy() {
    let source = r#"
        fn advance(type T: Iterator, inout it: T) -> T.Item? {
            it.next()
        }
        fn main() -> (Int?, Int?, Int?, Int?) {
            let data = [10, 20]
            var it = data[0..2].iter()
            var copy = it
            let a = advance(inout it)
            let b = advance(inout it)
            let done = advance(inout it)
            return (a, b, done, copy.next())
        }
    "#;
    assert_differential(source);
    let some = |n| VmValue::Enum("Option".into(), "Some".into(), vec![VmValue::Int64(n)]);
    let none = VmValue::Enum("Option".into(), "None".into(), vec![]);
    assert_eq!(
        run_source_vm(source, &[]).unwrap(),
        VmValue::Tuple(vec![some(10), some(20), none, some(10)])
    );
}

#[test]
fn a4_1df_abi_utf8_and_string_items_specialize_independently() {
    let source = r#"
        fn advance(type T: Iterator, inout it: T) -> T.Item? {
            it.next()
        }
        fn main() -> (UInt8?, UInt8?, UInt8?, String?, String?) {
            let text = "é"
            var bytes = text.bytes().iter()
            let strings = ["first", "second"]
            var words = strings[0..2].iter()
            let a = advance(inout bytes)
            let b = advance(inout bytes)
            let done = advance(inout bytes)
            let first = advance(inout words)
            return (a, b, done, first, advance(inout words))
        }
    "#;
    assert_differential(source);
}

#[test]
fn a4_1df_abi_owner_replacement_after_last_call() {
    let source = r#"
        fn advance(type T: Iterator, inout it: T) -> T.Item? {
            it.next()
        }
        fn main() -> Int? {
            var data = [7, 8]
            var it = data[0..2].iter()
            let first = advance(inout it)
            data = [9, 10]
            return first
        }
    "#;
    assert_differential(source);
    assert_eq!(
        run_source_vm(source, &[]).unwrap(),
        VmValue::Enum("Option".into(), "Some".into(), vec![VmValue::Int64(7)])
    );
}

#[test]
fn a4_1df_abi_transitive_value_forwarding() {
    let source = r#"
        fn outer(type T: Iterator, it: T) -> T.Item? { middle(it) }
        fn middle(type U: Iterator, item: U) -> U.Item? { return observe(item) }
        fn observe(type V: Iterator, value: V) -> V.Item? {
            var copy = value
            copy.next()
        }
        fn main() -> (Int?, Int?, Int?) {
            let data = [10, 20]
            var it = data[0..2].iter()
            let a = outer(it)
            let b = it.next()
            return (a, b, outer(it))
        }
    "#;
    assert_differential(source);
    let some = |n| VmValue::Enum("Option".into(), "Some".into(), vec![VmValue::Int64(n)]);
    assert_eq!(
        run_source_vm(source, &[]).unwrap(),
        VmValue::Tuple(vec![some(10), some(10), some(20)])
    );
}

#[test]
fn a4_1df_abi_transitive_exclusive_cursor_forwarding() {
    let source = r#"
        fn outer(type T: Iterator, inout it: T) -> T.Item? { middle(inout it) }
        fn middle(type U: Iterator, inout item: U) -> U.Item? { return advance(inout item) }
        fn advance(type V: Iterator, inout value: V) -> V.Item? { value.next() }
        fn main() -> (Int?, Int?, Int?, Int?) {
            let data = [10, 20]
            var it = data[0..2].iter()
            var copy = it
            let a = outer(inout it)
            let b = outer(inout it)
            let done = outer(inout it)
            return (a, b, done, copy.next())
        }
    "#;
    assert_differential(source);
    let some = |n| VmValue::Enum("Option".into(), "Some".into(), vec![VmValue::Int64(n)]);
    let none = VmValue::Enum("Option".into(), "None".into(), vec![]);
    assert_eq!(
        run_source_vm(source, &[]).unwrap(),
        VmValue::Tuple(vec![some(10), some(20), none, some(10)])
    );
}

#[test]
fn a4_1df_abi_transitive_forwarding_keeps_concrete_specializations() {
    let source = r#"
        fn outer(type T: Iterator, inout it: T) -> T.Item? { middle(inout it) }
        fn middle(type U: Iterator, inout it: U) -> U.Item? { advance(inout it) }
        fn advance(type V: Iterator, inout it: V) -> V.Item? { it.next() }
        fn main() -> (UInt8?, String?, UInt8?, String?) {
            let text = "é"
            let words = ["alpha", "beta"]
            var bytes = text.bytes().iter()
            var items = words[0..2].iter()
            let a = outer(inout bytes)
            let b = outer(inout items)
            return (a, b, outer(inout bytes), outer(inout items))
        }
    "#;
    assert_differential(source);
    let some = |value| VmValue::Enum("Option".into(), "Some".into(), vec![value]);
    assert_eq!(
        run_source_vm(source, &[]).unwrap(),
        VmValue::Tuple(vec![
            some(VmValue::UInt8(0xc3)),
            some(VmValue::String("alpha".into())),
            some(VmValue::UInt8(0xa9)),
            some(VmValue::String("beta".into())),
        ])
    );
}

fn borrowed_forward_edge_mut<'a>(
    hir: &'a mut tempra_hir::HirFile,
    name: &str,
) -> &'a mut tempra_hir::HirCall {
    use tempra_hir::{HirExpression, HirItem, HirStatement};
    let function = hir
        .items
        .iter_mut()
        .find_map(|item| match item {
            HirItem::Function(function) if function.name == name => Some(function),
            _ => None,
        })
        .expect("wrapper exists");
    let [statement] = function.body.as_mut().unwrap().statements.as_mut_slice() else {
        panic!("expected a single forwarding statement");
    };
    match statement {
        HirStatement::Expr(HirExpression::Call(call))
        | HirStatement::Return(Some(HirExpression::Call(call))) => call,
        _ => panic!("expected a forwarding call"),
    }
}

const BORROWED_FORWARD_FIXTURE: &str = r#"
    fn outer(type T: Iterator, it: T) -> T.Item? { middle(it) }
    fn middle(type U: Iterator, item: U) -> U.Item? { return observe(item) }
    fn observe(type V: Iterator, value: V) -> V.Item? {
        var copy = value
        copy.next()
    }
    fn main() -> Int? {
        let data = [17, 18]
        var it = data[0..2].iter()
        return outer(it)
    }
"#;

#[test]
fn a4_1df_abi_hir_requires_complete_checked_forwarding_chain() {
    use tempra_hir::{HirExpression, HirItem};
    use tempra_interpreter::RuntimeError;
    let ast = tempra_parser::parse_source(BORROWED_FORWARD_FIXTURE).unwrap();
    let mut hir = tempra_hir::lower_file(BORROWED_FORWARD_FIXTURE, &ast);
    tempra_typeck::check_file(&mut hir).unwrap();
    let expected = Value::Option(OptionValue::Some(Box::new(Value::Int64(17))));
    assert_eq!(tempra_interpreter::run(&hir).unwrap(), expected);
    assert_eq!(
        borrowed_forward_edge_mut(&mut hir, "outer")
            .borrowed_iterator_forward_target
            .as_deref(),
        Some("middle")
    );
    assert_eq!(
        borrowed_forward_edge_mut(&mut hir, "middle")
            .borrowed_iterator_forward_target
            .as_deref(),
        Some("observe")
    );
    for corruption in 0..5 {
        let mut malformed = tempra_hir::HirFile {
            items: hir.items.clone(),
            top_level_statements: hir.top_level_statements.clone(),
        };
        if corruption == 4 {
            let middle = malformed
                .items
                .iter_mut()
                .find_map(|item| match item {
                    HirItem::Function(function) if function.name == "middle" => Some(function),
                    _ => None,
                })
                .unwrap();
            middle.parameters[1].is_inout = true;
        } else {
            let edge = borrowed_forward_edge_mut(&mut malformed, "middle");
            match corruption {
                0 => edge.borrowed_iterator_forward_target = None,
                1 => edge.borrowed_iterator_forward_target = Some("outer".into()),
                2 | 3 => {
                    // A matching textual name and forged target still cannot
                    // authorize a missing declaration or a cycle.
                    let target = if corruption == 2 { "missing" } else { "outer" };
                    *edge.callee = HirExpression::Name(edge.span, target.into());
                    edge.borrowed_iterator_forward_target = Some(target.into());
                }
                _ => unreachable!(),
            }
        }
        assert!(
            matches!(tempra_interpreter::run(&malformed),
            Err(RuntimeError::Message(message)) if message == "invalid borrowed iterator call contract"),
            "corruption {corruption} must fail closed"
        );
    }
    // Running corrupted clones cannot affect the original checked declaration.
    assert_eq!(tempra_interpreter::run(&hir).unwrap(), expected);
}

#[test]
fn a4_1df_abi_hir_forwarding_is_module_qualified() {
    use std::collections::HashMap;
    use tempra_interpreter::{
        interpreter::{Interpreter, InterpreterModule},
        RuntimeError,
    };
    use tempra_typeck::{check_modules, ModuleToCheck};
    let mut entry = tempra_hir::lower_file(
        BORROWED_FORWARD_FIXTURE,
        &tempra_parser::parse_source(BORROWED_FORWARD_FIXTURE).unwrap(),
    );
    let other_source = r#"
        fn observe(type T: Iterator, item: T) -> T.Item? {
            var copy = item
            copy.next()
        }
    "#;
    let mut other = tempra_hir::lower_file(
        other_source,
        &tempra_parser::parse_source(other_source).unwrap(),
    );
    let imports = HashMap::new();
    check_modules(
        &mut [
            ModuleToCheck {
                name: "entry".into(),
                imports: imports.clone(),
                file: &mut entry,
            },
            ModuleToCheck {
                name: "other".into(),
                imports: imports.clone(),
                file: &mut other,
            },
        ],
        false,
    )
    .unwrap();
    let run = |entry: &tempra_hir::HirFile| {
        let mut interpreter = Interpreter::new_for_modules([
            InterpreterModule {
                name: "entry",
                imports: &imports,
                file: entry,
            },
            InterpreterModule {
                name: "other",
                imports: &imports,
                file: &other,
            },
        ]);
        assert!(interpreter.select_module("entry"));
        interpreter.run_main()
    };
    assert_eq!(
        run(&entry).unwrap(),
        Value::Option(OptionValue::Some(Box::new(Value::Int64(17))))
    );
    let edge = borrowed_forward_edge_mut(&mut entry, "middle");
    assert_eq!(
        edge.borrowed_iterator_forward_target.as_deref(),
        Some("entry.observe")
    );
    edge.borrowed_iterator_forward_target = Some("other.observe".into());
    assert!(
        matches!(run(&entry), Err(RuntimeError::Message(message)) if message == "invalid borrowed iterator call contract")
    );
}

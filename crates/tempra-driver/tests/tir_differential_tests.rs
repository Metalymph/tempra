//! K3.3A/K3.3B source-level HIR <-> TIR interpreter differential tests.
//!
//! TIR execution goes through `interpret_tir_source`, which lowers, verifies
//! and interprets TIR directly. These tests intentionally do not use
//! `emit_tir_source` plus the bytecode VM.

use tempra_driver::{run_source_hir, DriverError};
use tempra_interpreter::value::Value;
use tempra_tir_interp::{TirInterpError, TirRuntimeValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SupportedValue {
    Unit,
    Bool(bool),
    Int64(i64),
    /// Canonicalized IEEE 754 bit pattern so `NaN` compares as one value and
    /// signed zero (`+0.0` vs `-0.0`) is observable across backends.
    FloatBits(u64),
}

fn canonical_float_bits(value: f64) -> u64 {
    if value.is_nan() {
        f64::NAN.to_bits()
    } else {
        value.to_bits()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Int64Failure {
    Overflow,
    DivisionByZero,
}

fn normalize_hir(value: Value) -> Result<SupportedValue, String> {
    match value {
        Value::Unit => Ok(SupportedValue::Unit),
        Value::Bool(value) => Ok(SupportedValue::Bool(value)),
        Value::Int64(value) => Ok(SupportedValue::Int64(value)),
        Value::Float64(value) => Ok(SupportedValue::FloatBits(canonical_float_bits(value))),
        other => Err(format!(
            "HIR result is outside the K3.3A supported subset: {other:?}"
        )),
    }
}

fn normalize_tir(value: TirRuntimeValue) -> Result<SupportedValue, String> {
    match value {
        TirRuntimeValue::Unit => Ok(SupportedValue::Unit),
        TirRuntimeValue::Bool(value) => Ok(SupportedValue::Bool(value)),
        TirRuntimeValue::Int64(value) => Ok(SupportedValue::Int64(value)),
        TirRuntimeValue::Float64(value) => {
            Ok(SupportedValue::FloatBits(canonical_float_bits(value)))
        }
        other => Err(format!(
            "TIR result is outside the K3.3A supported subset: {other:?}"
        )),
    }
}

fn assert_supported_parity(source: &str) -> SupportedValue {
    let hir_value = run_source_hir(source, &[]).unwrap_or_else(|error| {
        panic!("HIR execution failed for source:\n{source}\nError: {error:?}")
    });
    let tir_value = tempra_driver::pipeline::interpret_tir_source(source, "main", vec![])
        .unwrap_or_else(|error| {
            panic!("TIR interpretation failed for source:\n{source}\nError: {error:?}")
        });

    let hir_value = normalize_hir(hir_value).unwrap_or_else(|message| {
        panic!("K3.3A coverage limitation for source:\n{source}\n{message}")
    });
    let tir_value = normalize_tir(tir_value).unwrap_or_else(|message| {
        panic!("K3.3A coverage limitation for source:\n{source}\n{message}")
    });

    assert_eq!(
        hir_value, tir_value,
        "HIR/TIR result mismatch for source:\n{source}"
    );
    hir_value
}

/// HIR exposes arithmetic failures only as runtime text, so message
/// classification is confined to `DriverError::RuntimeError`. TIR failures are
/// gated on their typed `TirInterpError` variants below.
fn classify_int64_message(message: &str) -> Option<Int64Failure> {
    if message.contains("overflow") {
        Some(Int64Failure::Overflow)
    } else if message.contains("division by zero") {
        Some(Int64Failure::DivisionByZero)
    } else {
        None
    }
}

fn classify_tir_int64_failure(error: &TirInterpError) -> Option<Int64Failure> {
    match error {
        TirInterpError::Int64Arithmetic(error) => {
            // `tempra-driver` does not depend directly on `tempra-runtime`, so
            // the inner enum is not nameable here. The typed TIR variant is the
            // gate; exact inner variants are asserted by tempra-tir-interp unit
            // tests. The message only distinguishes the arithmetic
            // subcategory, it is never compared as a diagnostic string.
            classify_int64_message(&error.to_string())
        }
        TirInterpError::DivisionByZero => Some(Int64Failure::DivisionByZero),
        _ => None,
    }
}

fn classify_int64_failure(error: &DriverError) -> Option<Int64Failure> {
    match error {
        DriverError::RuntimeError(message) => classify_int64_message(message),
        DriverError::TirInterpError(error) => classify_tir_int64_failure(error),
        _ => None,
    }
}

fn is_typed_tir_arithmetic_error(error: &DriverError) -> bool {
    matches!(
        error,
        DriverError::TirInterpError(
            TirInterpError::Int64Arithmetic(_) | TirInterpError::DivisionByZero
        )
    )
}

fn expect_non_semantic_tir_error(
    result: Result<TirRuntimeValue, DriverError>,
    context: &str,
) -> DriverError {
    match result {
        Ok(value) => panic!(
            "{context} unexpectedly produced a value that could be normalized as parity: {value:?}"
        ),
        Err(error) => {
            assert_eq!(
                classify_int64_failure(&error),
                None,
                "{context} was incorrectly classified as a semantic Int64 failure: {error:?}"
            );
            error
        }
    }
}

fn assert_int64_failure_parity(source: &str, expected: Int64Failure) {
    let hir_error = run_source_hir(source, &[]).expect_err(&format!(
        "HIR unexpectedly succeeded for source:\n{source}\nExpected: {expected:?}"
    ));
    let tir_error = tempra_driver::pipeline::interpret_tir_source(source, "main", vec![])
        .expect_err(&format!(
            "TIR unexpectedly succeeded for source:\n{source}\nExpected: {expected:?}"
        ));

    assert!(
        is_typed_tir_arithmetic_error(&tir_error),
        "TIR must report arithmetic failure through a typed TirInterpError variant, got {tir_error:?}"
    );

    let hir_failure = classify_int64_failure(&hir_error).unwrap_or_else(|| {
        panic!(
            "HIR failure was not a recognized Int64 category for source:\n{source}\nError: {hir_error:?}"
        )
    });
    let tir_failure = classify_int64_failure(&tir_error).unwrap_or_else(|| {
        panic!(
            "TIR failure was not a recognized Int64 category for source:\n{source}\nError: {tir_error:?}"
        )
    });

    assert_eq!(
        hir_failure, expected,
        "HIR failure category mismatch for source:\n{source}"
    );
    assert_eq!(
        tir_failure, expected,
        "TIR failure category mismatch for source:\n{source}"
    );
}

#[test]
fn int64_arithmetic_matches() {
    assert_eq!(
        assert_supported_parity("fn main() -> Int64 { return 1 + 2 * 3 }"),
        SupportedValue::Int64(7)
    );
    assert_eq!(
        assert_supported_parity("fn main() -> Int64 { return (10 - 2) / 2 }"),
        SupportedValue::Int64(4)
    );
}

#[test]
fn bool_expressions_match() {
    assert_eq!(
        assert_supported_parity(
            "fn main() -> Bool { let a = true; let b = false; return a || !b }"
        ),
        SupportedValue::Bool(true)
    );
    assert_eq!(
        assert_supported_parity("fn main() -> Bool { return 10 > 5 && 2 <= 2 }"),
        SupportedValue::Bool(true)
    );
}

#[test]
fn logical_short_circuit_skips_rhs_in_tir() {
    assert_eq!(
        assert_supported_parity("fn main() -> Bool { return false && (1 / 0 == 0) }"),
        SupportedValue::Bool(false)
    );
    assert_eq!(
        assert_supported_parity("fn main() -> Bool { return true || (1 / 0 == 0) }"),
        SupportedValue::Bool(true)
    );
}

#[test]
fn logical_short_circuit_requires_rhs_in_tir() {
    assert_int64_failure_parity(
        "fn main() -> Bool { return true && (1 / 0 == 0) }",
        Int64Failure::DivisionByZero,
    );
    assert_int64_failure_parity(
        "fn main() -> Bool { return false || (1 / 0 == 0) }",
        Int64Failure::DivisionByZero,
    );
}

#[test]
fn nested_logical_short_circuit_matches_in_tir() {
    assert_eq!(
        assert_supported_parity(
            "fn main() -> Bool { return (false && (1 / 0 == 0)) || (true && (2 > 1)) }"
        ),
        SupportedValue::Bool(true)
    );
    assert_eq!(
        assert_supported_parity("fn main() -> Bool { return false && (true || (1 / 0 == 0)) }"),
        SupportedValue::Bool(false)
    );
}

#[test]
fn left_operand_is_evaluated_before_rhs_in_tir() {
    assert_int64_failure_parity(
        "fn main() -> Bool { return (1 / 0 == 0) && false }",
        Int64Failure::DivisionByZero,
    );
}

#[test]
fn unit_results_match() {
    assert_eq!(
        assert_supported_parity("fn main() {}"),
        SupportedValue::Unit
    );
}

#[test]
fn let_var_and_assignment_match() {
    let source = r#"
fn main() -> Int64 {
    let base = 10
    var total = base
    total = total + 5
    total = total * 2
    return total
}
"#;
    assert_eq!(assert_supported_parity(source), SupportedValue::Int64(30));
}

#[test]
fn parameters_and_calls_match() {
    let source = r#"
fn add(a: Int64, b: Int64) -> Int64 {
    return a + b
}

fn twice(value: Int64) -> Int64 {
    return add(value, value)
}

fn main() -> Int64 {
    return twice(21)
}
"#;
    assert_eq!(assert_supported_parity(source), SupportedValue::Int64(42));
}

#[test]
fn call_arguments_are_evaluated_in_source_order_in_tir() {
    let first_fails = r#"
fn combine(a: Int64, b: Int64) -> Int64 {
    return a + b
}

fn main() -> Int64 {
    return combine(9223372036854775807 + 1, 1 / 0)
}
"#;
    assert_int64_failure_parity(first_fails, Int64Failure::Overflow);

    let second_fails = r#"
fn combine(a: Int64, b: Int64) -> Int64 {
    return a + b
}

fn main() -> Int64 {
    return combine(1 + 1, 1 / 0)
}
"#;
    assert_int64_failure_parity(second_fails, Int64Failure::DivisionByZero);
}

#[test]
fn binary_lhs_is_evaluated_before_rhs_in_tir() {
    assert_int64_failure_parity(
        "fn main() -> Int64 { return (9223372036854775807 + 1) + (1 / 0) }",
        Int64Failure::Overflow,
    );
}

#[test]
fn unselected_if_branch_is_not_executed_in_tir() {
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
    assert_eq!(assert_supported_parity(source), SupportedValue::Int64(16));
}

#[test]
fn nested_calls_preserve_first_failure_order_in_tir() {
    let inner_first = r#"
fn nested_add(a: Int64, b: Int64) -> Int64 {
    return a + b
}

fn main() -> Int64 {
    return nested_add(nested_add(9223372036854775807, 1), 1 / 0)
}
"#;
    assert_int64_failure_parity(inner_first, Int64Failure::Overflow);

    let outer_first = r#"
fn nested_add(a: Int64, b: Int64) -> Int64 {
    return a + b
}

fn main() -> Int64 {
    return nested_add(1 / 0, nested_add(9223372036854775807, 1))
}
"#;
    assert_int64_failure_parity(outer_first, Int64Failure::DivisionByZero);
}

#[test]
fn unreachable_continuation_after_terminating_if_is_not_executed_in_tir() {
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
    assert_eq!(assert_supported_parity(source), SupportedValue::Int64(33));
}

#[test]
fn nested_terminating_branches_preserve_expected_values_in_tir() {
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
    return classify(-10) + classify(0) + classify(5) + classify(150)
}
"#;
    assert_eq!(assert_supported_parity(source), SupportedValue::Int64(2));
}

#[test]
fn if_else_match() {
    let source = r#"
fn choose(flag: Bool) -> Int64 {
    if flag {
        return 11
    } else {
        return 22
    }
}

fn main() -> Int64 {
    return choose(true) + choose(false)
}
"#;
    assert_eq!(assert_supported_parity(source), SupportedValue::Int64(33));
}

#[test]
fn nested_terminating_branches_match() {
    let source = r#"
fn classify(n: Int64) -> Int64 {
    if n < 0 {
        return -1
    } else {
        if n == 0 {
            return 0
        } else {
            if n > 100 { return 2 } else { return 1 }
        }
    }
}

fn main() -> Int64 {
    return classify(150)
}
"#;
    assert_eq!(assert_supported_parity(source), SupportedValue::Int64(2));
}

#[test]
fn checked_int64_overflow_matches_by_category() {
    for source in [
        "fn main() -> Int64 { return 9223372036854775807 + 1 }",
        "fn main() -> Int64 { return (0 - 9223372036854775807) - 2 }",
        "fn main() -> Int64 { return 9223372036854775807 * 2 }",
        "fn main() -> Int64 { return (0 - 9223372036854775807 - 1) / (0 - 1) }",
    ] {
        assert_int64_failure_parity(source, Int64Failure::Overflow);
    }
}

#[test]
fn checked_int64_division_by_zero_matches_by_category() {
    assert_int64_failure_parity(
        "fn main() -> Int64 { return 1 / 0 }",
        Int64Failure::DivisionByZero,
    );
}

#[test]
fn unsupported_aggregate_results_are_reported_as_coverage_limitations() {
    // The normalizers reject anything outside Unit/Bool/Int64. This explicit
    // probe records an unsupported boundary instead of treating a TIR error as
    // successful parity.
    const SOURCE: &str = r#"
fn main() -> Array(Int) {
    let values: Array(Int) = [1, 2, 3]
    return values
}
"#;

    let hir_value = run_source_hir(SOURCE, &[]).expect("HIR supports array results");
    assert!(
        matches!(hir_value, Value::Array(_)),
        "unexpected HIR value for coverage probe: {hir_value:?}"
    );

    let error = expect_non_semantic_tir_error(
        tempra_driver::pipeline::interpret_tir_source(SOURCE, "main", vec![]),
        "unsupported aggregate result",
    );
    match error {
        DriverError::TirInterpError(TirInterpError::UnsupportedInstr(message)) => {
            assert!(
                !message.is_empty(),
                "unsupported instruction error must identify the boundary"
            );
        }
        other => panic!("expected UnsupportedInstr, got {other:?}"),
    }
}

#[test]
fn unknown_function_is_distinct_from_unsupported_instruction() {
    let error = expect_non_semantic_tir_error(
        tempra_driver::pipeline::interpret_tir_source(
            "fn main() -> Int64 { return 1 }",
            "missing",
            vec![],
        ),
        "unknown function",
    );

    match error {
        DriverError::TirInterpError(TirInterpError::UnknownFunction(name)) => {
            assert_eq!(name, "missing");
        }
        other => panic!("expected UnknownFunction, got {other:?}"),
    }
}

#[test]
fn wrong_arity_is_distinct_from_unsupported_instruction() {
    let source = "fn main(value: Int64) -> Int64 { return value }";
    let error = expect_non_semantic_tir_error(
        tempra_driver::pipeline::interpret_tir_source(source, "main", vec![]),
        "wrong function arity",
    );

    match error {
        DriverError::TirInterpError(TirInterpError::WrongArity {
            name,
            expected,
            found,
        }) => {
            assert_eq!(name, "main");
            assert_eq!(expected, 1);
            assert_eq!(found, 0);
        }
        other => panic!("expected WrongArity, got {other:?}"),
    }
}

#[test]
fn invalid_and_internal_errors_are_not_semantic_failures() {
    // Source-level interpretation cannot inject an invalid TIR module; the
    // verifier-before-execution assertion lives in tempra-tir-interp unit
    // tests. These cases gate the driver-side classifier so structural and
    // internal errors can never be treated as Int64 semantic parity.
    for (context, error) in [
        (
            "invalid TIR",
            DriverError::TirInterpError(TirInterpError::VerifierFailed(
                "MissingReturn(^block0)".to_string(),
            )),
        ),
        (
            "internal TIR",
            DriverError::TirInterpError(TirInterpError::UnreachableExecuted),
        ),
    ] {
        assert_eq!(
            classify_int64_failure(&error),
            None,
            "{context} must not be normalized as semantic Int64 parity: {error:?}"
        );
    }
}

#[test]
fn float64_ieee_arithmetic_matches_hir_and_tir() {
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
        assert_eq!(
            assert_supported_parity(source),
            SupportedValue::FloatBits(canonical_float_bits(expected)),
            "unexpected Float64 parity result for source:\n{source}"
        );
    }
}

#[test]
fn float64_nan_ordering_and_signed_zero_match_hir_and_tir() {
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
        assert_eq!(
            assert_supported_parity(source),
            SupportedValue::Bool(expected),
            "unexpected Float64 parity result for source:\n{source}"
        );
    }
}

#[test]
fn a4_1df_tir_byte_view_forwarding_and_last_use() {
    let source = r#"
        fn narrow(data: Slice(UInt8)) -> Slice(UInt8) { data[1..3] }
        fn forward(data: Slice(UInt8)) -> Slice(UInt8) { narrow(data) }
        fn main() -> UInt8 {
            var text = "hé"
            let view = forward(text.bytes())
            let byte = view[1]
            text = "X"
            return byte
        }
    "#;
    assert_eq!(run_source_hir(source, &[]).unwrap(), Value::UInt8(0xa9));
    assert_eq!(
        tempra_driver::pipeline::interpret_tir_source(source, "main", vec![]).unwrap(),
        TirRuntimeValue::UInt8(0xa9)
    );
    assert_eq!(
        tempra_driver::run_source_vm(source, &[]).unwrap(),
        tempra_vm::value::VmValue::UInt8(0xa9)
    );
}

#[test]
fn a4_1df_tir_byte_view_cursor_and_empty_range() {
    let source = r#"
        fn main() -> Int64 {
            let view = "hé".bytes()
            var count = view[1..1].len()
            for byte in view { count = count + 1 }
            return count
        }
    "#;
    assert_eq!(assert_supported_parity(source), SupportedValue::Int64(3));
}

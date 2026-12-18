use tempra_bytecode_lower::lower_tir_module;
use tempra_hir::{lower_file, HirItem};
use tempra_parser::parse_source;
use tempra_tir::builder::ModuleBuilder;
use tempra_tir_lower::lower::lower_function as lower_tir_function;
use tempra_typeck::check_file_with_context;
use tempra_vm::*;

fn run_source(source: &str, entry: &str, args: Vec<VmValue>) -> VmValue {
    let ast = parse_source(source).expect("Parse error");
    let mut hir = lower_file(source, &ast);
    let type_ctx = check_file_with_context(&mut hir).expect("Typecheck error");

    let mut tir_builder = ModuleBuilder::new();
    for item in &hir.items {
        match item {
            HirItem::Function(func) => {
                let tir_func = lower_tir_function(func, &type_ctx, &mut tir_builder, None, None)
                    .expect("TIR lower error");
                tir_builder.add_function(tir_func);
            }
            HirItem::Extend(extend) => {
                let (target_name, target_ty) = match &extend.target {
                    tempra_hir::HirType::Named(_, name) => {
                        let ty = if type_ctx.structs.contains_key(name) {
                            tempra_hir::Type::Struct(name.clone(), vec![])
                        } else {
                            tempra_typeck::types::resolve_named_type(name)
                        };
                        (name.clone(), ty)
                    }
                    _ => continue,
                };
                for method in &extend.methods {
                    let mut method_clone = method.clone();
                    method_clone.name = format!("{}.{}", target_name, method.name);
                    let tir_func = lower_tir_function(
                        &method_clone,
                        &type_ctx,
                        &mut tir_builder,
                        Some(target_ty.clone()),
                        None,
                    )
                    .expect("TIR lower error");
                    tir_builder.add_function(tir_func);
                }
            }
            _ => {}
        }
    }

    let bc_module = lower_tir_module(&tir_builder.module).expect("Bytecode lower error");

    run_function(&bc_module, entry, args).expect("VM execution error")
}

#[test]
fn test_pipeline_add() {
    let source = "fn add(a: Int64, b: Int64) -> Int64 { return a + b; }";
    let res = run_source(source, "add", vec![VmValue::Int64(10), VmValue::Int64(20)]);
    assert_eq!(res, VmValue::Int64(30));
}

#[test]
fn test_pipeline_if() {
    let source = "fn abs(x: Int64) -> Int64 { if x < 0 { return -x; } else { return x; } }";
    assert_eq!(
        run_source(source, "abs", vec![VmValue::Int64(10)]),
        VmValue::Int64(10)
    );
    assert_eq!(
        run_source(source, "abs", vec![VmValue::Int64(-5)]),
        VmValue::Int64(5)
    );
}

#[test]
fn test_pipeline_vars() {
    let source = "fn test(x: Int64) -> Int64 { var y = x + 1; return y * 2; }";
    assert_eq!(
        run_source(source, "test", vec![VmValue::Int64(10)]),
        VmValue::Int64(22)
    );
}
#[test]
fn test_pipeline_is_some_narrowing() {
    let source = r#"
        fn main() -> Int64 {
            let x: Int64? = Some(41)
            if x is Some(v) {
                return v + 1
            } else {
                return 0
            }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn test_pipeline_is_none() {
    let source = r#"
        fn main() -> Int64 {
            let x: Int64? = None
            if x is None {
                return 1
            } else {
                return 0
            }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(1));
}

#[test]
fn test_pipeline_is_ok_narrowing() {
    let source = r#"
        fn main() -> Int64 {
            let r: Int64!String = Ok(10)
            let handled = match r {
                Ok(_) => 0
                Err(_) => 0
            }
            if r is Ok(v) {
                return v
            } else {
                return 0
            }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(10));
}

#[test]
fn test_pipeline_is_err_narrowing() {
    let source = r#"
        fn main() -> Int64 {
            let r: Int64!String = Err("bad")
            let handled = match r {
                Ok(_) => 0
                Err(_) => 0
            }
            if r is Err(e) {
                return 1
            } else {
                return 0
            }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(1));
}

#[test]
fn test_pipeline_is_outside_if_no_binding() {
    let source = r#"
        fn main() -> Bool {
            let x: Int64? = Some(42)
            return x is Some
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Bool(true));
}

#[test]
fn test_pipeline_array_literal() {
    let source = "fn main() -> Int64 { let xs = [1, 2, 3]; return xs[1]; }";
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(2));
}

#[test]
fn test_pipeline_array_len_call() {
    let source = "fn main() -> Int64 { let xs = [1, 2]; return xs.len(); }";
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(2));
}

#[test]
fn test_pipeline_array_len_member() {
    let source = "fn main() -> Int64 { let xs = [1, 2, 3]; return xs.len; }";
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(3));
}

#[test]
fn test_pipeline_slice_basics() {
    let source = r#"
        fn main() -> Int64 {
            let xs = [0, 1, 2, 3, 4, 5]
            let s = xs[1..4] // [1, 2, 3]
            return s[1]      // 2
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(2));
}

#[test]
fn test_pipeline_slice_len() {
    let source = "fn main() -> Int64 { let xs = [0, 1, 2, 3, 4]; return xs[1..4].len(); }";
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(3));
}

#[test]
fn test_pipeline_nested_slice() {
    let source = r#"
        fn main() -> Int64 {
            let xs = [0, 1, 2, 3, 4, 5, 6]
            let s1 = xs[1..6] // [1, 2, 3, 4, 5]
            let s2 = s1[1..4] // [2, 3, 4]
            return s2[0]      // 2
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(2));
}

#[test]
fn test_pipeline_for_array_sum() {
    let source = r#"
        fn main() -> Int64 {
            let xs = [1, 2, 3, 4]
            var sum = 0
            for x in xs {
                sum = sum + x
            }
            return sum
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(10));
}

#[test]
fn test_pipeline_for_slice_sum() {
    let source = r#"
        fn main() -> Int64 {
            let xs = [1, 2, 3, 4, 5]
            let s = xs[1..4] // [2, 3, 4]
            var sum = 0
            for x in s {
                sum = sum + x
            }
            return sum
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(9));
}

#[test]
fn test_pipeline_for_empty() {
    let source = r#"
        fn main() -> Int64 {
            let xs: [Int64] = []
            var count = 0
            for x in xs {
                count = count + 1
            }
            return count
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(0));
}

#[test]
fn test_pipeline_nested_for() {
    let source = r#"
        fn main() -> Int64 {
            let xss = [[1, 2], [3, 4]]
            var sum = 0
            for xs in xss {
                for x in xs {
                    sum = sum + x
                }
            }
            return sum
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(10));
}
#[test]
fn test_pipeline_for_unsupported_error() {
    let source = r#"
        fn main() -> Int64 {
            let x = 123
            var sum = 0
            for i in x {
                sum = sum + i
            }
            return sum
        }
    "#;
    let res = std::panic::catch_unwind(|| run_source(source, "main", vec![]));
    assert!(res.is_err());
}

#[test]
fn test_pipeline_string_basics() {
    let source = r#"
        fn main() -> String {
            return "hello tempra"
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::String("hello tempra".into())
    );
}

#[test]
fn test_pipeline_string_eq() {
    let source = r#"
        fn main() -> Bool {
            let s1 = "abc"
            let s2 = "abc"
            let s3 = "def"
            return s1 == s2 && s1 != s3
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Bool(true));
}

#[test]
fn test_pipeline_string_len() {
    let source = r#"
        fn main() -> Int64 {
            let s = "👋 tempra" // 👋 is 1 char, space 1, tempra 6 -> total 8
            return s.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(8));
}

#[test]
fn test_pipeline_string_size() {
    let source = r#"
        fn main() -> Int64 {
            let s = "👋 tempra" // 👋 is 4 bytes, space 1, tempra 6 -> total 11
            return s.size()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(11));
}

#[test]
fn test_pipeline_string_bytes() {
    let source = r#"
        fn main() -> UInt8 {
            let s = "ABC"
            let bs = s.bytes()
            return bs[0] // 'A' is 65
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::UInt8(65));
}

#[test]
fn test_pipeline_string_unsupported() {
    let source = r#"
        fn main() -> UInt8 {
            let s = "ABC"
            return s[0]
        }
    "#;
    let res = std::panic::catch_unwind(|| run_source(source, "main", vec![]));
    assert!(res.is_err());
}

#[test]
fn test_experimental_vm_struct_literal_field_get() {
    let source = r#"
        struct User {
            name: String
            age: Int64
        }
        fn main() -> Int64 {
            let u = User { name: "Ada", age: 42 }
            return u.age
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn test_experimental_vm_struct_multiple_fields() {
    let source = r#"
        struct Point {
            x: Int64
            y: Int64
        }
        fn main() -> Int64 {
            let p = Point { x: 10, y: 20 }
            return p.x + p.y
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(30));
}

#[test]
fn test_experimental_vm_struct_field_set_value_semantics() {
    let source = r#"
        struct Point {
            var x: Int64
            var y: Int64
        }
        fn main() -> Int64 {
            var p = Point { x: 10, y: 20 }
            p.x = 100
            return p.x + p.y
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(120));
}

#[test]
fn test_experimental_vm_method_basic() {
    let source = r#"
        struct User {
            age: Int64
        }
        extend User {
            fn get_age(self) -> Int64 {
                return self.age
            }
        }
        fn main() -> Int64 {
            let u = User { age: 42 }
            return u.get_age()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn test_experimental_vm_method_with_args() {
    let source = r#"
        struct User {
            age: Int64
        }
        extend User {
            fn plus(self, n: Int64) -> Int64 {
                return self.age + n
            }
        }
        fn main() -> Int64 {
            let u = User { age: 42 }
            return u.plus(1)
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(43));
}

#[test]
fn test_experimental_vm_extend_method() {
    let source = r#"
        struct Point {
            x: Int64
            y: Int64
        }
        extend Point {
            fn sum(self) -> Int64 {
                return self.x + self.y
            }
        }
        fn main() -> Int64 {
            let p = Point { x: 2, y: 3 }
            return p.sum()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(5));
}

#[test]
fn test_experimental_vm_for_expr_map() {
    let source = r#"
        fn main() -> Int64 {
            let xs = [1, 2, 3]
            let ys = for x in xs {
                x + 10
            }
            return ys[1]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(12));
}

#[test]
fn test_experimental_vm_reduce_integer_sum() {
    let source = r#"
        fn add(a: Int, b: Int) -> Int { return a + b }
        fn main() -> Int64 {
            let xs: Array(Int) = [1, 2, 3]
            let reduced = xs.reduce(add)
            if reduced is Some(v) {
                return v
            }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(6));
}

#[test]
fn test_experimental_vm_reduce_single_element_skips_callback() {
    let source = r#"
        fn wrong(a: Int, b: Int) -> Int { return 999 }
        fn main() -> Int64 {
            let xs: Array(Int) = [42]
            let reduced = xs.reduce(wrong)
            if reduced is Some(v) {
                return v
            }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn test_experimental_vm_fold_integer_sum() {
    let source = r#"
        fn add(a: Int, b: Int) -> Int { return a + b }
        fn main() -> Int64 {
            let xs: Array(Int) = [1, 2, 3]
            return xs.fold(10, add)
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(16));
}

#[test]
fn test_experimental_vm_reductions_on_slices_and_empty() {
    let source = r#"
        fn add(a: Int, b: Int) -> Int { return a + b }
        fn main() -> Int64 {
            let xs: Array(Int) = [1, 2, 3, 4]
            let sl: Slice(Int) = xs[1..4]
            let reduced = sl.reduce(add)
            let empty: Array(Int) = []
            let empty_reduced = empty.reduce(add)
            let empty_folded = empty.fold(100, add)

            var total = empty_folded
            if reduced is Some(v) {
                total = total + v
            } else {
                total = 0
            }
            if empty_reduced is Some(v) {
                return 0
            }
            return total
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(109));
}

#[test]
fn test_experimental_vm_fold_boolean_reduction() {
    let source = r#"
        fn and_bool(a: Bool, b: Bool) -> Bool { return a && b }
        fn main() -> Bool {
            let xs: Array(Bool) = [true, true, false]
            return xs.fold(true, and_bool)
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Bool(false));
}

#[test]
fn test_experimental_vm_tuple_construction() {
    let source = r#"
        fn main() -> (Int, String) {
            let pair: (Int, String) = (1, "a")
            return pair
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::Tuple(vec![VmValue::Int64(1), VmValue::String("a".to_string())])
    );
}

#[test]
fn test_experimental_vm_tuple_equality() {
    let source = r#"
        fn main() -> Int64 {
            if (1, 2) != (1, 2) {
                return 1
            }
            if (1, 2) == (1, 3) {
                return 2
            }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(0));
}

#[test]
fn test_experimental_vm_tuple_destructuring_match() {
    let source = r#"
        fn main() -> Int64 {
            let pair = (10, 20)
            let res = match pair {
                (a, b) => a + b,
                _ => 0,
            }
            return res
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(30));
}

#[test]
fn test_experimental_vm_nested_tuple_destructuring_match() {
    let source = r#"
        fn main() -> Int64 {
            let nested = ((1, 2), 3)
            let res = match nested {
                ((a, _), b) => a + b,
                _ => 0,
            }
            return res
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(4));
}

#[test]
fn test_experimental_vm_enumerate_array() {
    let source = r#"
        fn main() -> Int64 {
            let xs: Array(Int64) = [10, 20, 30]
            let pairs = xs.enumerate()
            let zero: Int64 = 0
            let first = match pairs[0] {
                (i, v) => i + v,
                _ => zero,
            }
            let third = match pairs[2] {
                (i, v) => i + v,
                _ => zero,
            }
            return first + third + pairs.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(45));
}

#[test]
fn test_experimental_vm_enumerate_slice() {
    let source = r#"
        fn main() -> Int64 {
            let xs: Array(Int64) = [5, 6, 7, 8]
            let sl: Slice(Int64) = xs[1..3]
            let pairs = sl.enumerate()
            let zero: Int64 = 0
            let first = match pairs[0] {
                (i, v) => i + v,
                _ => zero,
            }
            let second = match pairs[1] {
                (i, v) => i + v,
                _ => zero,
            }
            return first + second + pairs.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(16));
}

#[test]
fn test_experimental_vm_zip_array_array() {
    let source = r#"
        fn main() -> Int64 {
            let xs: Array(Int64) = [1, 2]
            let ys: Array(Int64) = [10, 20]
            let pairs = xs.zip(ys)
            let zero: Int64 = 0
            let second = match pairs[1] {
                (a, b) => a + b,
                _ => zero,
            }
            return second + pairs.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(24));
}

#[test]
fn test_experimental_vm_zip_array_slice_and_slice_array() {
    let source = r#"
        fn main() -> Int64 {
            let xs: Array(Int64) = [1, 2, 3]
            let ys: Array(Int64) = [10, 20, 30]
            let xsl: Slice(Int64) = xs[0..2]
            let ysl: Slice(Int64) = ys[1..3]

            let array_slice = xs.zip(ysl)
            let slice_array = xsl.zip(ys)
            let zero: Int64 = 0
            let a = match array_slice[1] {
                (left, right) => left + right,
                _ => zero,
            }
            let b = match slice_array[1] {
                (left, right) => left + right,
                _ => zero,
            }
            return a + b + array_slice.len() + slice_array.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(58));
}

#[test]
fn test_experimental_vm_zip_slice_slice() {
    let source = r#"
        fn main() -> Int64 {
            let xs: Array(Int64) = [1, 2, 3]
            let ys: Array(Int64) = [10, 20, 30]
            let xsl: Slice(Int64) = xs[1..3]
            let ysl: Slice(Int64) = ys[0..2]
            let pairs = xsl.zip(ysl)
            let zero: Int64 = 0
            let first = match pairs[0] {
                (left, right) => left + right,
                _ => zero,
            }
            return first + pairs.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(14));
}

#[test]
fn test_experimental_vm_zip_stops_at_shortest_and_empty() {
    let source = r#"
        fn main() -> Int64 {
            let left_short: Array(Int) = [1]
            let right_long: Array(Int) = [10, 20, 30]
            let a = left_short.zip(right_long)

            let left_long: Array(Int) = [1, 2, 3]
            let right_short: Array(Int) = [10]
            let b = left_long.zip(right_short)

            let empty: Array(Int) = []
            let c = empty.zip(left_long)

            return a.len() + b.len() + c.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(2));
}

#[test]
fn test_experimental_vm_take_boundaries() {
    let source = r#"
        fn main() -> Int64 {
            let xs: Array(Int64) = [1, 2, 3]
            let take_zero = xs.take(0)
            let take_partial = xs.take(2)
            let take_exact = xs.take(3)
            let take_greater = xs.take(10)
            let take_negative = xs.take(-1)
            let empty: Array(Int64) = []
            let take_empty = empty.take(3)

            return take_zero.len()
                + take_partial.len()
                + take_partial[0]
                + take_partial[1]
                + take_exact.len()
                + take_greater.len()
                + take_greater[2]
                + take_negative.len()
                + take_empty.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(14));
}

#[test]
fn test_experimental_vm_skip_boundaries() {
    let source = r#"
        fn main() -> Int64 {
            let xs: Array(Int64) = [1, 2, 3]
            let skip_zero = xs.skip(0)
            let skip_partial = xs.skip(2)
            let skip_exact = xs.skip(3)
            let skip_greater = xs.skip(10)
            let skip_negative = xs.skip(-1)
            let empty: Array(Int64) = []
            let skip_empty = empty.skip(3)

            return skip_zero.len()
                + skip_zero[0]
                + skip_partial.len()
                + skip_partial[0]
                + skip_exact.len()
                + skip_greater.len()
                + skip_negative.len()
                + skip_negative[2]
                + skip_empty.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(14));
}

#[test]
fn test_experimental_vm_chain_combinations_and_order() {
    let source = r#"
        fn main() -> Int64 {
            let xs: Array(Int64) = [1, 2]
            let ys: Array(Int64) = [3, 4]
            let xsl: Slice(Int64) = xs[0..2]
            let ysl: Slice(Int64) = ys[0..2]

            let array_array = xs.chain(ys)
            let array_slice = xs.chain(ysl)
            let slice_array = xsl.chain(ys)
            let slice_slice = xsl.chain(ysl)

            return array_array.len()
                + array_array[0]
                + array_array[3]
                + array_slice[2]
                + slice_array[3]
                + slice_slice[1]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(18));
}

#[test]
fn test_experimental_vm_chain_empty_combinations() {
    let source = r#"
        fn main() -> Int64 {
            let empty: Array(Int64) = []
            let xs: Array(Int64) = [7, 8]

            let empty_non_empty = empty.chain(xs)
            let non_empty_empty = xs.chain(empty)
            let empty_empty = empty.chain(empty)

            return empty_non_empty.len()
                + empty_non_empty[0]
                + empty_non_empty[1]
                + non_empty_empty.len()
                + non_empty_empty[0]
                + non_empty_empty[1]
                + empty_empty.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(34));
}

#[test]
fn test_experimental_vm_chained_linear_helpers() {
    let source = r#"
        fn main() -> Int64 {
            let xs: Array(Int64) = [1, 2, 3, 4, 5, 6, 7, 8]
            let other: Array(Int64) = [100, 200]
            let result = xs.skip(2).take(5).chain(other)

            return result.len()
                + result[0]
                + result[4]
                + result[5]
                + result[6]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(317));
}

#[test]
fn test_experimental_vm_for_expr_slice() {
    let source = r#"
        fn main() -> Int64 {
            let xs = [1, 2, 3, 4]
            let s = xs[1..3]
            let ys = for x in s {
                x * 2
            }
            return ys[1]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(6));
}

#[test]
fn test_experimental_vm_for_expr_empty() {
    let source = r#"
        fn main() -> Int64 {
            let xs: [Int64] = []
            let ys = for x in xs {
                x + 1
            }
            return ys.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(0));
}

#[test]
fn test_experimental_vm_for_expr_complex_body() {
    let source = r#"
        fn main() -> Int64 {
            let xs = [1, 2, 3]
            let ys = for x in xs {
                let y = x * 2
                y + 5
            }
            return ys[2]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(11));
}

#[test]
fn a3_2b2_cursor_zip_same_owner_and_empty_slice() {
    let source = r#"
        fn main() -> Int64 {
            let xs = [10, 20, 30]
            let left = xs[0..2]
            let right = xs[1..3]
            let empty = xs[1..1]
            let pairs = left.zip(right)
            let total = match pairs[1] {
                (a, b) => a + b,
                _ => 0,
            }
            total + pairs.len() + empty.zip(right).len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(52));
}

#[test]
fn a3_2b2_cursor_slice_take_skip_boundaries() {
    let source = r#"
        fn main() -> Int64 {
            let xs = [10, 20, 30, 40]
            let view = xs[1..3]
            let empty = xs[2..2]
            let taken = view.take(1)
            let skipped = view.skip(1)
            taken[0] + skipped[0]
                + view.take(0).len() + view.take(-1).len()
                + view.take(10).len() + view.skip(-1).len()
                + view.skip(10).len() + empty.take(1).len()
                + empty.skip(1).len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(54));
}

#[test]
fn a3_2b2_cursor_materialization_releases_source_loan() {
    let source = r#"
        fn overwrite(inout data: Slice(Int)) { data[0] = 42 }
        fn main() -> Int64 {
            var data = [10, 20, 30]
            let before = data
            let view = data[1..3]
            let values = view.take(2)
            overwrite(inout data[1..2])
            values[0] + values[1] + data[1] + before[1]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(112));
}

#[test]
fn a3_2b2_cursor_receiver_evaluated_once_and_fold_order() {
    let source = r#"
        fn digits(a: Int, b: Int) -> Int { a * 10 + b }
        fn make(inout calls: Int) -> [Int] {
            calls = calls + 1
            return [2, 3, 4]
        }
        fn main() -> Int64 {
            var calls = 0
            let folded = make(inout calls).fold(0, digits)
            folded + calls * 1000
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(1234));
}

#[test]
fn a3_2b2_cursor_scalar_slice_functional_helpers() {
    let source = r#"
        fn twice(x: Int) -> Int { x * 2 }
        fn large(x: Int) -> Bool { x > 2 }
        fn visit(x: Int) {}
        fn digits(a: Int, b: Int) -> Int { a * 10 + b }
        fn main() -> Int64 {
            let xs = [1, 2, 3, 4]
            let view = xs[1..4]
            let empty = xs[0..0]
            let mapped = view.map(twice)
            let filtered = view.filter(large)
            view.for_each(visit)
            if !view.any(large) || view.all(large) || !empty.all(large) || empty.any(large) {
                return 0
            }
            let empty_reduced = empty.reduce(digits)
            if empty_reduced is Some(v) { return v }
            let found = view.find(large)
            let first = match found {
                Some(v) => v,
                None => 0,
            }
            let reduction = view.reduce(digits)
            let reduced = match reduction {
                Some(v) => v,
                None => 0,
            }
            mapped[0] + mapped[2] + filtered[0] + filtered.len() + first
                + view.count() + reduced + empty.fold(7, digits)
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(264));
}

#[test]
fn a3_2b2_f01_array_reborrow_then_replace() {
    let source = r#"
        fn inspect(inout data: Array(Int)) -> Int {
            let view = data[0..2]
            let old = view[0] + view[1]
            data = [7, 8]
            let current = data[0..1]
            old + current[0]
        }
        fn main() -> Int {
            var data = [10, 20, 30]
            let before = data
            let result = inspect(inout data)
            result + data[0] + before[0]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(54));
}

#[test]
fn a3_2b2_f01_nested_array_forwarding_and_slice_mutation() {
    let source = r#"
        fn read(data: Slice(Int)) -> Int { data[0] }
        fn overwrite(inout data: Slice(Int)) { data[0] = 42 }
        fn step(inout data: Array(Int)) -> Int {
            let view = data[0..3]
            let sub = view[1..2]
            let first = read(sub)
            overwrite(inout data[1..2])
            let second = data[1..2]
            first + read(second)
        }
        fn forward(inout data: Array(Int)) -> Int { step(inout data) }
        fn main() -> Int {
            var data = [10, 20, 30]
            let before = data
            let result = forward(inout data)
            result + data[1] + before[1]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(124));
}

#[test]
fn a4_1a_string_subview_materializes_before_owner_replacement() {
    let source = r#"
        fn main() -> String {
            var data = ["first", "second", "third"]
            let view = data[0..3]
            let sub = view[1..2]
            let copied = sub[0]
            data = ["replacement"]
            copied
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::String("second".into())
    );
}

#[test]
fn a4_1a_nested_array_extraction_is_an_owned_value() {
    let source = r#"
        fn main() -> Int {
            var data = [[10, 20], [30, 40]]
            let view = data[0..2]
            let copied = view[1]
            data = [[7, 8]]
            copied[0] + data[0][0]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(37));
}

#[test]
fn a4_1a_tuple_element_materializes_without_loan() {
    let source = r#"
        fn main() -> (Int, String) {
            let data = [(1, "first"), (2, "second")]
            let view = data[1..2]
            view[0]
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::Tuple(vec![VmValue::Int64(2), VmValue::String("second".into()),])
    );
}

#[test]
fn a4_1a_option_element_materializes_without_loan() {
    let source = r#"
        fn main() -> Int {
            let one: Int? = Some(7)
            let two: Int? = Some(9)
            let data = [one, two]
            let view = data[1..2]
            let result = view[0]
            match result {
                Some(v) => v,
                None => 0,
            }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(9));
}

#[test]
fn a4_1a2_struct_view_copy_survives_owner_replacement() {
    let source = r#"
        struct Point { x: Int, y: Int }
        fn main() -> Int {
            var data = [Point { x: 10, y: 20 }, Point { x: 30, y: 40 }]
            let view = data[0..2]
            let sub = view[1..2]
            let copied = sub[0]
            data = [Point { x: 1, y: 2 }]
            copied.x + copied.y + data[0].x
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(71));
}

#[test]
fn a4_1a2_nested_owned_struct_read_element() {
    let source = r#"
        struct Point { x: Int }
        struct Record { label: String, points: Array(Point) }
        fn main() -> Int {
            let data = [Record { label: "owned", points: [Point { x: 42 }] }]
            let view = data[0..1]
            let record = view[0]
            record.points[0].x
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1a2b_distinct_generic_instances_and_owned_copy() {
    let source = r#"
        struct Box(type T) { value: T }
        fn number(b: Box(Int)) -> Int { b.value }
        fn main() -> String {
            var numbers = [Box(Int) { value: 42 }]
            let labels = [Box(String) { value: "ok" }]
            let view = numbers[0..1]
            let label_view = labels[0..1]
            let copied = view[0]
            numbers = [Box(Int) { value: 0 }]
            if number(copied) == 42 { return label_view[0].value }
            return "bad"
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::String("ok".into())
    );
}

#[test]
fn a4_1a2b_nested_same_base_generic_layouts() {
    let source = r#"
        struct Box(type T) { value: T }
        fn main() -> Int {
            var data = [Box(Box(Int)) { value: Box(Int) { value: 42 } }]
            let view = data[0..1]
            let copied = view[0]
            data = [Box(Box(Int)) { value: Box(Int) { value: 0 } }]
            copied.value.value
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1a2c2_owned_enum_copy_survives_owner_replacement() {
    let source = r#"
        enum Choice { Vacant, Stored(Int) }
        fn main() -> Int {
            var data = [Stored(42)]
            let view = data[0..1]
            let copied = view[0]
            data = [Vacant]
            match copied { Stored(value) => value, Vacant => 0 }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1a2c2_multi_payload_and_nominal_function_boundary() {
    let source = r#"
        enum Message { Empty, Pair(Int, Int) }
        fn make() -> Message { Pair(20, 22) }
        fn total(message: Message) -> Int {
            match message { Pair(left, right) => left + right, Empty => 0 }
        }
        fn main() -> Int { total(make()) }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1a2c2_is_narrowing_binds_nominal_payload() {
    let source = r#"
        enum Choice { Vacant, Stored(Int) }
        fn main() -> Int {
            let choice = Stored(42)
            if choice is Stored(value) {
                return value
            } else {
                return 0
            }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1a2c2_mixed_struct_enum_layout_and_payload_projection() {
    let source = r#"
        struct Point { x: Int }
        enum Choice { Vacant, Stored(Point) }
        struct Record { choice: Choice }
        fn main() -> Int {
            var data = [Record { choice: Stored(Point { x: 42 }) }]
            let view = data[0..1]
            let copied = view[0]
            data = [Record { choice: Vacant }]
            match copied.choice { Stored(point) => point.x, Vacant => 0 }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1a2c2_f01_pattern_bindings_preserve_source_array_type() {
    let source = r#"
        enum Choice { Vacant, Stored(Array(Int)) }
        fn main() -> Int {
            let fallback: Array(Int) = [0]
            let data: Array(Int) = [42]
            let choice = Stored(data)
            let selected = match choice {
                Stored(values) => values,
                Vacant => fallback
            }
            selected[0]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1a2c2_f01_pattern_bindings_preserve_source_integer_width() {
    let source = r#"
        enum Choice { Vacant, Stored(Int32) }
        fn main(input: Int32) -> Int32 {
            let fallback: Int32 = input
            let choice = Stored(input)
            match choice { Stored(value) => value, Vacant => fallback }
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![VmValue::Int64(42)]),
        VmValue::Int64(42)
    );
}

#[test]
fn a4_1a2c3_generic_enum_copy_survives_owner_replacement() {
    let source = r#"
        enum Choice(type T) { Vacant, Stored(T) }
        fn main() -> Int {
            var data: Array(Choice(Int)) = [Stored(42)]
            let empty: Choice(Int) = Vacant
            let view = data[0..1]
            let copied = view[0]
            data = [empty]
            match copied { Stored(value) => value, Vacant => 0 }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1a2c3_generic_enum_direct_call_and_narrowing() {
    let source = r#"
        enum Choice(type T) { Vacant, Stored(T) }
        fn make() -> Choice(Int) { Stored(42) }
        fn read(value: Choice(Int)) -> Int {
            if value is Stored(item) { return item } else { return 0 }
        }
        fn main() -> Int { read(make()) }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1a2c3_nested_finite_generic_enum() {
    let source = r#"
        enum Choice(type T) { Vacant, Stored(T) }
        fn main() -> Int {
            let inner: Choice(Int) = Stored(42)
            let outer: Choice(Choice(Int)) = Stored(inner)
            let selected = match outer { Stored(value) => value, Vacant => inner }
            match selected { Stored(value) => value, Vacant => 0 }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1a2c3_generic_enum_pattern_preserves_array_source_type() {
    let source = r#"
        enum Choice(type T) { Vacant, Stored(T) }
        fn main() -> Int {
            let data: Array(Int) = [42]
            let choice: Choice(Array(Int)) = Stored(data)
            let selected = match choice { Stored(values) => values, Vacant => data }
            selected[0]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1a2c3_mixed_generic_enum_struct_layouts() {
    let source = r#"
        struct Box(type T) { value: T }
        enum Choice(type T) { Vacant, Stored(T) }
        fn main() -> Int {
            let choice: Choice(Box(Int)) = Stored(Box(Int) { value: 42 })
            var data = [Box(Choice(Box(Int))) { value: choice }]
            let view = data[0..1]
            let copied = view[0]
            let empty: Choice(Box(Int)) = Vacant
            data = [Box(Choice(Box(Int))) { value: empty }]
            match copied.value { Stored(boxed) => boxed.value, Vacant => 0 }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1b1_string_exclusive_reborrow_preserves_value_semantics() {
    let source = r#"
        fn replace(inout data: Slice(String), replacement: String) -> String {
            let old = data[0]
            data[0] = replacement
            return old
        }
        fn forward(inout data: Slice(String)) -> String {
            return replace(inout data[1..2], "new")
        }
        fn main() -> String {
            var data = ["first", "old", "last"]
            let before = data
            let old = forward(inout data[0..3])
            if data[1] == "new" && before[1] == "old" {
                return old
            }
            return "unexpected"
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::String("old".into())
    );
}

#[test]
fn a4_1b1_string_exclusive_read_downgrade_ends_at_last_use() {
    let source = r#"
        fn view(inout data: Slice(String)) -> Slice(String) {
            data[0] = "changed"
            return data[0..1]
        }
        fn replace(inout data: Slice(String)) {
            data[0] = "replacement"
        }
        fn main() -> String {
            var data = ["old", "other"]
            let read = view(inout data[0..2])
            let copied = read[0]
            replace(inout data[0..1])
            if data[0] == "replacement" {
                return copied
            }
            return "unexpected"
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::String("changed".into())
    );
}

#[test]
fn a4_1b1_string_read_subview_during_active_exclusive_loan() {
    let source = r#"
        fn observe(inout data: Slice(String)) -> String {
            let read = data[0..1]
            let old = read[0]
            data[0] = "changed"
            return old
        }
        fn main() -> String {
            var data = ["old"]
            let old = observe(inout data[0..1])
            if data[0] == "changed" { return old }
            return "unexpected"
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::String("old".into())
    );
}

#[test]
fn a4_1b2_nested_array_exchange_and_reborrow_preserve_cow() {
    let source = r#"
        fn exchange(inout data: Slice(Array(Int)), replacement: Array(Int)) -> Array(Int) {
            let old = data[0]
            data[0] = replacement
            return old
        }
        fn forward(inout data: Slice(Array(Int)), replacement: Array(Int)) -> Array(Int) {
            return exchange(inout data[0..1], replacement)
        }
        fn main() -> Int {
            var data: Array(Array(Int)) = [[20, 22]]
            let before = data
            let replacement: Array(Int) = [7, 8]
            let old = forward(inout data[0..1], replacement)
            if data[0][0] == 7 && before[0][0] == 20 {
                return old[0] + old[1]
            }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1b2_tuple_exchange_returns_owned_value() {
    let source = r#"
        fn exchange(inout data: Slice((Int, String)), replacement: (Int, String)) -> (Int, String) {
            let old = data[0]
            data[0] = replacement
            return old
        }
        fn main() -> (Int, String) {
            var data: Array((Int, String)) = [(42, "old")]
            let replacement: (Int, String) = (0, "new")
            return exchange(inout data[0..1], replacement)
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::Tuple(vec![VmValue::Int64(42), VmValue::String("old".into())])
    );
}

#[test]
fn a4_1b2_option_and_result_exchanges() {
    let source = r#"
        fn exchange_option(inout data: Slice(Int?), replacement: Int?) -> Int? {
            let old = data[0]
            data[0] = replacement
            return old
        }
        fn exchange_result(inout data: Slice(Result(Int, String)), replacement: Result(Int, String)) -> Result(Int, String) {
            let old = data[0]
            data[0] = replacement
            return old
        }
        fn main() -> Int {
            let first: Int? = Some(20)
            let second: Int? = Some(0)
            let success: Result(Int, String) = Ok(22)
            let failure: Result(Int, String) = Err("new")
            let success_value = match success { Ok(value) => value, Err(_) => 0 }
            let failure_ok = match failure { Ok(_) => false, Err(message) => message == "new" }
            if success_value != 22 || !failure_ok {
                return 0
            }
            var options = [first]
            var results = [success]
            let old_option = exchange_option(inout options[0..1], second)
            let old_result = exchange_result(inout results[0..1], failure)
            let left = match old_option { Some(value) => value, None => 0 }
            let right = match old_result { Ok(value) => value, Err(_) => 0 }
            let replaced_option = match options[0] { Some(value) => value == 0, None => false }
            let replaced_result = match results[0] { Ok(_) => false, Err(message) => message == "new" }
            if !replaced_option || !replaced_result {
                return 0
            }
            return left + right
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1b2_mixed_generic_nominal_exchange() {
    let source = r#"
        struct Box(type T) { value: T }
        enum Choice(type T) { Vacant, Stored(T) }
        fn exchange(inout data: Slice(Box(Choice(Box(Int)))), replacement: Box(Choice(Box(Int)))) -> Box(Choice(Box(Int))) {
            let old = data[0]
            data[0] = replacement
            return old
        }
        fn main() -> Int {
            let choice: Choice(Box(Int)) = Stored(Box(Int) { value: 42 })
            let empty: Choice(Box(Int)) = Vacant
            var data = [Box(Choice(Box(Int))) { value: choice }]
            let replacement = Box(Choice(Box(Int))) { value: empty }
            let old = exchange(inout data[0..1], replacement)
            match old.value { Stored(boxed) => boxed.value, Vacant => 0 }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1b2_nominal_read_downgrade_and_sequential_exclusive_calls() {
    let source = r#"
        struct Point { x: Int }
        fn view(inout data: Slice(Point)) -> Slice(Point) { return data[0..1] }
        fn replace(inout data: Slice(Point)) { data[0] = Point { x: 7 } }
        fn main() -> Int {
            var data = [Point { x: 42 }]
            let read = view(inout data[0..1])
            let copied = read[0]
            replace(inout data[0..1])
            if data[0].x == 7 { return copied.x }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1b2_concrete_enum_exchange() {
    let source = r#"
        enum Choice { Vacant, Stored(Int) }
        fn exchange(inout data: Slice(Choice), replacement: Choice) -> Choice {
            let old = data[0]
            data[0] = replacement
            return old
        }
        fn main() -> Int {
            var data = [Stored(42)]
            let old = exchange(inout data[0..1], Vacant)
            match old { Stored(value) => value, Vacant => 0 }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1b3_whole_string_exchange_and_forward() {
    let source = r#"
        fn exchange(inout data: String, replacement: String) -> String {
            let old = data
            data = replacement
            return old
        }
        fn forward(inout data: String, replacement: String) -> String {
            return exchange(inout data, replacement)
        }
        fn main() -> String {
            var data = "old"
            let before = data
            let old = forward(inout data, "new")
            if data == "new" && before == "old" { return old }
            return "unexpected"
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::String("old".into())
    );
}

#[test]
fn a4_1b3_whole_nested_array_exchange_preserves_snapshots() {
    let source = r#"
        fn exchange(inout data: Array(Array(Int)), replacement: Array(Array(Int))) -> Array(Array(Int)) {
            let old = data
            data = replacement
            return old
        }
        fn forward(inout data: Array(Array(Int)), replacement: Array(Array(Int))) -> Array(Array(Int)) {
            return exchange(inout data, replacement)
        }
        fn main() -> Int {
            var data: Array(Array(Int)) = [[20, 22]]
            let before = data
            let replacement: Array(Array(Int)) = [[7, 8]]
            let old = forward(inout data, replacement)
            if data[0][0] == 7 && before[0][0] == 20 { return old[0][0] + old[0][1] }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1b3_whole_tuple_exchange() {
    let source = r#"
        fn exchange(inout data: (Int, String), replacement: (Int, String)) -> (Int, String) {
            let old = data
            data = replacement
            return old
        }
        fn main() -> (Int, String) {
            var data: (Int, String) = (42, "old")
            let replacement: (Int, String) = (0, "new")
            return exchange(inout data, replacement)
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::Tuple(vec![VmValue::Int64(42), VmValue::String("old".into())])
    );
}

#[test]
fn a4_1b3_whole_generic_nominal_exchange() {
    let source = r#"
        struct Box(type T) { value: T }
        enum Choice(type T) { Vacant, Stored(T) }
        fn exchange(inout data: Box(Choice(Int)), replacement: Box(Choice(Int))) -> Box(Choice(Int)) {
            let old = data
            data = replacement
            return old
        }
        fn main() -> Int {
            let choice: Choice(Int) = Stored(42)
            let empty: Choice(Int) = Vacant
            var data = Box(Choice(Int)) { value: choice }
            let replacement = Box(Choice(Int)) { value: empty }
            let old = exchange(inout data, replacement)
            match old.value { Stored(value) => value, Vacant => 0 }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1b3_whole_option_exchange() {
    let source = r#"
        fn exchange(inout data: Int?, replacement: Int?) -> Int? {
            let old = data
            data = replacement
            return old
        }
        fn main() -> Int {
            var data: Int? = Some(42)
            let replacement: Int? = Some(7)
            let old = exchange(inout data, replacement)
            let current = match data { Some(value) => value, None => 0 }
            if current != 7 { return 0 }
            match old { Some(value) => value, None => 0 }
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c1_projected_array_reads_and_forwards_without_copying_owner() {
    let source = r#"
        struct Record { items: Array(Int), label: String }
        fn tail(view: Slice(Int)) -> Slice(Int) {
            return view[1..2]
        }
        fn main() -> Int {
            var data = Record { items: [20, 42], label: "before" }
            let view = data.items[0..2]
            let sub = tail(view)
            let value = sub[0]
            data = Record { items: [7], label: "after" }
            if data.items[0] == 7 { return value }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c1_projected_generic_field_owned_extraction() {
    let source = r#"
        struct Box(type T) { items: Array(T) }
        struct Point { x: Int }
        fn main() -> Int {
            let data = Box(Point) { items: [Point { x: 42 }] }
            let view = data.items[0..1]
            let point = view[0]
            return point.x
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c2a_nested_field_read_forwarding_and_root_replacement() {
    let source = r#"
        struct Inner { items: Array(Int) }
        struct Root { inner: Inner, label: String }
        fn tail(view: Slice(Int)) -> Slice(Int) { return view[1..2] }
        fn main() -> Int {
            var data = Root { inner: Inner { items: [20, 42] }, label: "before" }
            let view = data.inner.items[0..2]
            let sub = tail(view)
            let value = sub[0]
            data = Root { inner: Inner { items: [7] }, label: "after" }
            if data.inner.items[0] == 7 { return value }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c2a_nested_generic_field_owned_extraction() {
    let source = r#"
        struct Point { x: Int }
        struct Box(type T) { items: Array(T) }
        struct Root { inner: Box(Point) }
        fn main() -> Int {
            let data = Root { inner: Box(Point) { items: [Point { x: 42 }] } }
            let view = data.inner.items[0..1]
            let point = view[0]
            return point.x
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c2b1_index_is_captured_and_forwarded() {
    let source = r#"
        fn tail(view: Slice(Int)) -> Slice(Int) { return view[1..2] }
        fn main() -> Int {
            var data: Array(Array(Int)) = [[20, 42], [7, 8]]
            var index = 0
            let view = data[index][0..2]
            index = 1
            let sub = tail(view)
            let value = sub[0]
            data = [[9]]
            if index == 1 { return value }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c2b1_mixed_static_dynamic_projection() {
    let source = r#"
        struct Group { items: Array(Int) }
        struct Root { groups: Array(Group) }
        fn main() -> Int {
            let data = Root { groups: [Group { items: [7] }, Group { items: [42] }] }
            let index = 1
            let view = data.groups[index].items[0..1]
            return view[0]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c2b1_index_expression_runs_once() {
    let source = r#"
        fn next(inout index: Int) -> Int {
            let previous = index
            index = index + 1
            return previous
        }
        fn main() -> Int {
            let data: Array(Array(Int)) = [[20, 22], [7, 8]]
            var index = 0
            let view = data[next(inout index)][0..2]
            let sum = view[0] + view[1]
            if index == 1 { return sum }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c_multiple_indices_are_frozen_and_forwarded() {
    let source = r#"
        fn tail(view: Slice(Int)) -> Slice(Int) { return view[1..2] }
        fn main() -> Int {
            var data: Array(Array(Array(Int))) = [[[20, 42], [5, 6]], [[7, 8]]]
            var i = 0
            var j = 0
            let view = data[i][j][0..2]
            i = 1
            j = 1
            let sub = tail(view)
            let value = sub[0]
            data = [[[9]]]
            if i == 1 && j == 1 { return value }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c_mixed_indices_execute_once_in_order() {
    let source = r#"
        struct Group { items: Array(Array(Int)) }
        struct Root { groups: Array(Group) }
        fn next(inout index: Int) -> Int {
            let previous = index
            index = index + 1
            return previous
        }
        fn main() -> Int {
            let data = Root { groups: [Group { items: [[7], [42]] }, Group { items: [[8], [9]] }] }
            var index = 0
            let view = data.groups[next(inout index)].items[next(inout index)][0..1]
            let value = view[0]
            if index == 2 { return value }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c_exclusive_mixed_projection_reborrow_preserves_cow() {
    let source = r#"
        struct Group { items: Array(Array(Int)) }
        struct Root { groups: Array(Group) }
        fn exchange(inout view: Slice(Int), value: Int) -> Int {
            let old = view[0]
            view[0] = value
            return old
        }
        fn forward(inout view: Slice(Int)) -> Int {
            return exchange(inout view[1..2], 7)
        }
        fn main() -> Int {
            var data = Root { groups: [Group { items: [[20, 42]] }] }
            let before = data
            let old = forward(inout data.groups[0].items[0][0..2])
            if data.groups[0].items[0][1] == 7 && before.groups[0].items[0][1] == 42 {
                return old
            }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c_projected_exclusive_downgrade_and_sequential_promotion() {
    let source = r#"
        struct Record { items: Array(Int) }
        struct Root { records: Array(Record) }
        fn observe(inout view: Slice(Int)) -> Slice(Int) {
            view[0] = 42
            return view[0..1]
        }
        fn update(inout view: Slice(Int)) { view[0] = 7 }
        fn main() -> Int {
            var data = Root { records: [Record { items: [1] }] }
            let read = observe(inout data.records[0].items[0..1])
            let value = read[0]
            update(inout data.records[0].items[0..1])
            if data.records[0].items[0] == 7 { return value }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c_exclusive_static_field_and_owned_element() {
    let source = r#"
        struct Point { x: Int }
        struct Inner { items: Array(Point) }
        struct Root { inner: Inner }
        fn update(inout view: Slice(Point)) -> Point {
            let old = view[0]
            view[0] = Point { x: 7 }
            return old
        }
        fn main() -> Int {
            var data = Root { inner: Inner { items: [Point { x: 42 }] } }
            let before = data
            let old = update(inout data.inner.items[0..1])
            if data.inner.items[0].x == 7 && before.inner.items[0].x == 42 { return old.x }
            return 0
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1c_temporary_projected_root_is_owned_once_and_can_forward() {
    let source = r#"
        struct Group { items: Array(Array(Int)) }
        struct Root { groups: Array(Group) }
        fn make() -> Root { return Root { groups: [Group { items: [[7], [20, 42]] }] } }
        fn tail(view: Slice(Int)) -> Slice(Int) { return view[1..2] }
        fn main() -> Int {
            let view = make().groups[0].items[1][0..2]
            let sub = tail(view)
            return sub[0]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(42));
}

#[test]
fn a4_1df_utf8_byte_view_subrange_and_forwarding() {
    let source = r#"
        fn prefix(data: Slice(UInt8)) -> Slice(UInt8) {
            return data[1..3]
        }
        fn main() -> UInt8 {
            let text = "hé"
            let bytes = text.bytes()
            let view = prefix(bytes)
            return view[0]
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::UInt8(0xc3));
}

#[test]
fn a4_1df_utf8_byte_view_temporary_and_last_use() {
    let temporary = r#"
        fn main() -> UInt8 {
            let bytes = "hé".bytes()
            return bytes[2]
        }
    "#;
    assert_eq!(run_source(temporary, "main", vec![]), VmValue::UInt8(0xa9));
    let last_use = r#"
        fn main() -> UInt8 {
            var text = "A"
            let bytes = text.bytes()
            let first = bytes[0]
            text = "B"
            return first
        }
    "#;
    assert_eq!(run_source(last_use, "main", vec![]), VmValue::UInt8(65));
}

#[test]
fn a4_1df_utf8_byte_view_loop_and_empty_bounds() {
    let source = r#"
        fn main() -> Int64 {
            let text = "hé"
            var count = 0
            for byte in text.bytes() {
                count = count + 1
            }
            let empty = text.bytes()[3..3]
            return count + empty.len()
        }
    "#;
    assert_eq!(run_source(source, "main", vec![]), VmValue::Int64(3));
}

#[test]
fn a4_1df_unicode_scalar_for_and_for_expression() {
    let source = r#"
        fn main() -> (String, Int, Int) {
            var last = ""
            var count = 0
            for ch in "Aé🔥" {
                last = ch
                count = count + 1
            }
            let scalars = for ch in "Aé🔥" { ch }
            return (last, count, scalars[1].size())
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::Tuple(vec![
            VmValue::String("🔥".into()),
            VmValue::Int64(3),
            VmValue::Int64(2),
        ])
    );
}

#[test]
fn a4_1df_projected_utf8_terminal_paths() {
    let source = r#"
        struct Record { text: String }
        struct Group { records: Array(Record) }
        struct Root { groups: Array(Group) }
        fn make() -> Root {
            return Root { groups: [Group { records: [Record { text: "Aé" }] }] }
        }
        fn tail(view: Slice(UInt8)) -> Slice(UInt8) { return view[1..3] }
        fn main() -> (UInt8, UInt8, UInt8, UInt8) {
            let record = Record { text: "Aé" }
            let field = record.text.bytes()
            let root = make()
            let nested = tail(root.groups[0].records[0].text.bytes())
            let temporary = make().groups[0].records[0].text.bytes()
            let texts = ["A", "é"]
            let indexed = texts[1].bytes()
            return (field[0], nested[0], temporary[2], indexed[1])
        }
    "#;
    assert_eq!(
        run_source(source, "main", vec![]),
        VmValue::Tuple(vec![
            VmValue::UInt8(65),
            VmValue::UInt8(0xc3),
            VmValue::UInt8(0xa9),
            VmValue::UInt8(0xa9),
        ])
    );
}

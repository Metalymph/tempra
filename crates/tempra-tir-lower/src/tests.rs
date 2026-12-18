use crate::lower::{lower_function, map_type, unmap_type};
use tempra_hir::*;
use tempra_span::Span;
use tempra_tir::builder::ModuleBuilder;
use tempra_tir::ir::*;
use tempra_tir::pretty::format_tir_module;
use tempra_tir::verifier::verify_module;
use tempra_typeck::context::{FunctionParam, FunctionSignature, TypeContext};
use tempra_typeck::Type;

fn empty_span() -> Span {
    Span::new(0, 0)
}

fn create_test_ctx() -> TypeContext {
    TypeContext::new()
}

fn create_function(name: &str, ret_ty: HirType, stmts: Vec<HirStatement>) -> HirFunction {
    HirFunction {
        deny_contract: None,
        pure_span: None,
        name: name.to_string(),
        span: empty_span(),
        visibility: tempra_ast::Visibility::Private,
        generic_parameters: vec![],
        parameters: vec![],
        return_type: Some(ret_ty),
        body: Some(HirBlock {
            span: empty_span(),
            statements: stmts,
        }),
        is_extern: false,
        is_fallible: false,
    }
}

#[test]
fn lower_const_return_i64() {
    let func = create_function(
        "test",
        HirType::Named(empty_span(), "Int64".to_string()),
        vec![HirStatement::Return(Some(HirExpression::Integer(
            empty_span(),
            "42".to_string(),
        )))],
    );

    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let tir_func = lower_function(&func, &ctx, &mut builder, None, None).unwrap();
    builder.add_function(tir_func);
    let module = builder.module;

    assert!(verify_module(&module).is_ok());
    assert_eq!(module.functions.len(), 1);
    let f = &module.functions[0];
    assert!(matches!(
        f.blocks[0].terminator,
        Some(tempra_tir::ir::TirTerminator::Ret(Some(_)))
    ));
}

#[test]
fn lower_add_return_i64() {
    let expr = HirExpression::Binary(HirBinary {
        span: empty_span(),
        left: Box::new(HirExpression::Integer(empty_span(), "10".to_string())),
        op: HirBinaryOp::Add,
        right: Box::new(HirExpression::Integer(empty_span(), "20".to_string())),
    });

    let func = create_function(
        "test_add",
        HirType::Named(empty_span(), "Int64".to_string()),
        vec![HirStatement::Return(Some(expr))],
    );

    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let tir_func = lower_function(&func, &ctx, &mut builder, None, None).unwrap();
    builder.add_function(tir_func);

    assert!(verify_module(&builder.module).is_ok());

    // Golden test
    let out = format_tir_module(&builder.module);
    assert!(out.contains("%0 = const 10i64"));
    assert!(out.contains("%1 = const 20i64"));
    assert!(out.contains("%2 = add %0, %1"));
    assert!(out.contains("ret %2"));
}

#[test]
fn lower_param_return() {
    let mut func = create_function(
        "id",
        HirType::Named(empty_span(), "Int64".to_string()),
        vec![HirStatement::Return(Some(HirExpression::Name(
            empty_span(),
            "x".to_string(),
        )))],
    );
    func.parameters.push(HirParameter {
        name: "x".to_string(),
        ty: HirType::Named(empty_span(), "Int64".to_string()),
        span: empty_span(),
        is_inout: false,
        kind: tempra_ast::ParameterKind::Runtime,
    });

    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let tir_func = lower_function(&func, &ctx, &mut builder, None, None).unwrap();
    builder.add_function(tir_func);

    assert!(verify_module(&builder.module).is_ok());
    let out = format_tir_module(&builder.module);
    assert!(out.contains("fn id (%0: i64) -> i64"));
}

#[test]
fn var_assign_return_ok() {
    let stmt1 = HirStatement::Var(HirVar {
        span: empty_span(),
        name: "mut_x".to_string(),
        ty: None,
        value: HirExpression::Integer(empty_span(), "100".to_string()),
    });

    let assign = HirExpression::Binary(HirBinary {
        span: empty_span(),
        left: Box::new(HirExpression::Name(empty_span(), "mut_x".to_string())),
        op: HirBinaryOp::Assign,
        right: Box::new(HirExpression::Integer(empty_span(), "200".to_string())),
    });

    let stmt2 = HirStatement::Expr(assign);
    let stmt3 = HirStatement::Return(Some(HirExpression::Name(empty_span(), "mut_x".to_string())));

    let func = create_function(
        "test_var",
        HirType::Named(empty_span(), "Int64".to_string()),
        vec![stmt1, stmt2, stmt3],
    );

    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let tir_func = lower_function(&func, &ctx, &mut builder, None, None).unwrap();
    builder.add_function(tir_func);

    assert!(verify_module(&builder.module).is_ok());
}

#[test]
fn let_assign_error() {
    let stmt1 = HirStatement::Let(HirLet {
        span: empty_span(),
        name: "x".to_string(),
        ty: None,
        value: HirExpression::Integer(empty_span(), "100".to_string()),
    });

    let assign = HirExpression::Binary(HirBinary {
        span: empty_span(),
        left: Box::new(HirExpression::Name(empty_span(), "x".to_string())),
        op: HirBinaryOp::Assign,
        right: Box::new(HirExpression::Integer(empty_span(), "200".to_string())),
    });

    let func = create_function(
        "test_let_err",
        HirType::Named(empty_span(), "Int64".to_string()),
        vec![stmt1, HirStatement::Expr(assign)],
    );

    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let res = lower_function(&func, &ctx, &mut builder, None, None);
    assert!(res.is_err());
    assert!(res
        .unwrap_err()
        .to_string()
        .contains("cannot assign to let binding"));
}

#[test]
fn call_known_function_ok() {
    let mut ctx = create_test_ctx();
    ctx.functions.insert(
        "other".to_string(),
        FunctionSignature {
            visibility: tempra_ast::Visibility::Public,
            generic_params: vec![],
            params: vec![FunctionParam {
                name: "a".to_string(),
                ty: Type::Int64,
                is_inout: false,
                kind: tempra_ast::ParameterKind::Runtime,
            }],
            return_type: Type::Int64,
            is_fallible: false,
        },
    );

    let call = HirExpression::Call(HirCall {
        borrowed_iterator: None,
        borrowed_iterator_forward_target: None,
        span: empty_span(),
        callee: Box::new(HirExpression::Name(empty_span(), "other".to_string())),
        type_args: None,
        inout_arguments: vec![],
        args: vec![HirCallArgument::Positional(HirExpression::Integer(
            empty_span(),
            "5".to_string(),
        ))],
    });

    let func = create_function(
        "main",
        HirType::Named(empty_span(), "Int64".to_string()),
        vec![HirStatement::Return(Some(call))],
    );

    let mut builder = ModuleBuilder::new();
    builder.add_declaration("other", vec![TirType::Int64], TirType::Int64);
    let tir_func = lower_function(&func, &ctx, &mut builder, None, None).unwrap();
    builder.add_function(tir_func);

    if let Err(e) = verify_module(&builder.module) {
        panic!("Verification failed: {:?}", e);
    }
    let out = format_tir_module(&builder.module);
    assert!(out.contains("call @0 (%0)"));
}

#[test]
fn if_both_branches_return_ok() {
    let cond = HirExpression::Bool(empty_span(), true);
    let if_expr = HirExpression::If(HirIf {
        span: empty_span(),
        condition: Box::new(cond),
        then_block: HirBlock {
            span: empty_span(),
            statements: vec![HirStatement::Return(Some(HirExpression::Integer(
                empty_span(),
                "1".to_string(),
            )))],
        },
        else_branch: Some(Box::new(HirExpression::Block(HirBlock {
            span: empty_span(),
            statements: vec![HirStatement::Return(Some(HirExpression::Integer(
                empty_span(),
                "2".to_string(),
            )))],
        }))),
        is_comptime: false,
    });

    let func = create_function(
        "test_if",
        HirType::Named(empty_span(), "Int64".to_string()),
        vec![HirStatement::Expr(if_expr)],
    );

    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let tir_func = lower_function(&func, &ctx, &mut builder, None, None).unwrap();
    builder.add_function(tir_func);

    assert!(verify_module(&builder.module).is_ok());
}

fn int_return(value: &str) -> HirStatement {
    HirStatement::Return(Some(HirExpression::Integer(
        empty_span(),
        value.to_string(),
    )))
}

fn block(statements: Vec<HirStatement>) -> HirBlock {
    HirBlock {
        span: empty_span(),
        statements,
    }
}

fn if_expr(
    condition: bool,
    then_statements: Vec<HirStatement>,
    else_statements: Option<Vec<HirStatement>>,
) -> HirExpression {
    HirExpression::If(HirIf {
        span: empty_span(),
        condition: Box::new(HirExpression::Bool(empty_span(), condition)),
        then_block: block(then_statements),
        else_branch: else_statements
            .map(|statements| Box::new(HirExpression::Block(block(statements)))),
        is_comptime: false,
    })
}

fn lower_and_verify(func: &HirFunction) -> TirModule {
    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let tir_func = lower_function(func, &ctx, &mut builder, None, None).unwrap();
    builder.add_function(tir_func);

    assert!(verify_module(&builder.module).is_ok());
    builder.module
}

#[test]
fn nested_if_all_branches_return_ok() {
    let nested_then = if_expr(false, vec![int_return("1")], Some(vec![int_return("2")]));
    let nested_else = if_expr(true, vec![int_return("3")], Some(vec![int_return("4")]));
    let outer = if_expr(
        true,
        vec![HirStatement::Expr(nested_then)],
        Some(vec![HirStatement::Expr(nested_else)]),
    );

    let func = create_function(
        "nested_if",
        HirType::Named(empty_span(), "Int64".to_string()),
        vec![HirStatement::Expr(outer)],
    );

    let module = lower_and_verify(&func);
    let f = &module.functions[0];
    assert!(
        f.blocks
            .iter()
            .all(|block| !matches!(&block.terminator, Some(TirTerminator::Unreachable))),
        "terminating branches must not leave reachable unreachable terminators: {}",
        format_tir_module(&module)
    );
    assert_eq!(f.blocks.len(), 7, "dead join blocks should be pruned");
}

#[test]
fn nested_if_partial_return_error() {
    let nested_then = if_expr(false, vec![int_return("1")], Some(vec![int_return("2")]));
    let outer = if_expr(
        true,
        vec![HirStatement::Expr(nested_then)],
        Some(Vec::new()),
    );

    let func = create_function(
        "nested_if_partial",
        HirType::Named(empty_span(), "Int64".to_string()),
        vec![HirStatement::Expr(outer)],
    );

    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let err = lower_function(&func, &ctx, &mut builder, None, None).unwrap_err();
    assert!(err.to_string().contains("missing return"));
}

#[test]
fn unreachable_join_after_terminating_if_ok() {
    let outer = if_expr(true, vec![int_return("1")], Some(vec![int_return("2")]));
    let dead_let = HirStatement::Let(HirLet {
        span: empty_span(),
        name: "dead".to_string(),
        ty: None,
        value: HirExpression::Integer(empty_span(), "3".to_string()),
    });

    let func = create_function(
        "dead_join",
        HirType::Named(empty_span(), "Int64".to_string()),
        vec![HirStatement::Expr(outer), dead_let],
    );

    let module = lower_and_verify(&func);
    let f = &module.functions[0];
    assert_eq!(f.blocks.len(), 3, "unreachable join must be pruned");
    assert!(
        f.blocks
            .iter()
            .all(|block| !matches!(&block.terminator, Some(TirTerminator::Unreachable))),
        "pruned CFG should not need unreachable terminators: {}",
        format_tir_module(&module)
    );
}

#[test]
fn if_mixed_implicit_and_explicit_returns_ok() {
    let cond = HirExpression::Bool(empty_span(), true);
    let if_expr = HirExpression::If(HirIf {
        span: empty_span(),
        condition: Box::new(cond),
        then_block: HirBlock {
            span: empty_span(),
            statements: vec![HirStatement::Expr(HirExpression::Integer(
                empty_span(),
                "1".to_string(),
            ))],
        },
        else_branch: Some(Box::new(HirExpression::Block(HirBlock {
            span: empty_span(),
            statements: vec![HirStatement::Return(Some(HirExpression::Integer(
                empty_span(),
                "2".to_string(),
            )))],
        }))),
        is_comptime: false,
    });

    let func = create_function(
        "test_if_err",
        HirType::Named(empty_span(), "Int64".to_string()),
        vec![HirStatement::Expr(if_expr)],
    );

    let module = lower_and_verify(&func);
    assert!(module.functions[0]
        .blocks
        .iter()
        .all(|block| { !matches!(&block.terminator, Some(TirTerminator::Unreachable)) }));
}

// VM Parity 2A.1: callable signatures must survive HIR <-> TIR conversion.
#[test]
fn closure_function_type_roundtrip_including_nested_callable() {
    let signature = Type::Function(
        vec![
            Type::Int64,
            Type::Function(vec![Type::Bool], Box::new(Type::String)),
        ],
        Box::new(Type::Option(Box::new(Type::UInt8))),
    );

    let mapped = map_type(&signature).expect("function signature must lower to TIR");
    assert_eq!(
        mapped,
        TirType::Function(
            vec![
                TirType::Int64,
                TirType::Function(vec![TirType::Bool], Box::new(TirType::String)),
            ],
            Box::new(TirType::Option(Box::new(TirType::UInt8))),
        )
    );
    assert_eq!(
        unmap_type(&mapped).expect("TIR function signature must map to HIR"),
        signature
    );
}

#[test]
fn closure_function_type_rejects_unresolved_nested_types() {
    let bad_parameter = Type::Function(vec![Type::Unknown], Box::new(Type::Unit));
    assert!(map_type(&bad_parameter).is_err());

    let bad_return = Type::Function(vec![Type::Int64], Box::new(Type::Error));
    assert!(map_type(&bad_return).is_err());
}

// VM Parity 2A.5a — HIR closure lowering into verified, deterministic TIR.
#[test]
fn lower_capture_free_closure_as_first_class_value() {
    let span = Span::new(100, 135);
    let int = || HirType::Named(span, "Int64".to_string());
    let closure = HirExpression::Closure(HirClosure {
        span,
        captures: vec![],
        parameters: vec![HirParameter {
            span,
            name: "x".into(),
            ty: int(),
            is_inout: false,
            kind: tempra_ast::ParameterKind::Runtime,
        }],
        return_type: Some(int()),
        body: HirBlock {
            span,
            statements: vec![HirStatement::Expr(HirExpression::Binary(HirBinary {
                span,
                left: Box::new(HirExpression::Name(span, "x".into())),
                op: HirBinaryOp::Add,
                right: Box::new(HirExpression::Integer(span, "1".into())),
            }))],
        },
    });

    let call = HirExpression::Call(HirCall {
        borrowed_iterator: None,
        borrowed_iterator_forward_target: None,
        span,
        callee: Box::new(HirExpression::Name(span, "f".into())),
        type_args: None,
        inout_arguments: vec![],
        args: vec![HirCallArgument::Positional(HirExpression::Integer(
            span,
            "10".into(),
        ))],
    });
    let func = create_function(
        "main",
        int(),
        vec![
            HirStatement::Let(HirLet {
                span,
                name: "f".into(),
                ty: None,
                value: closure,
            }),
            HirStatement::Return(Some(call)),
        ],
    );
    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let main = lower_function(&func, &ctx, &mut builder, None, None).unwrap();
    builder.add_function(main);

    assert!(verify_module(&builder.module).is_ok());
    assert_eq!(builder.module.functions.len(), 2);
    let formatted = format_tir_module(&builder.module);
    assert!(formatted.contains("make_closure @"));
    assert!(formatted.contains("call_closure %"));
    assert!(formatted.contains("add %"));
    assert!(formatted.contains("ret %"));
    assert!(builder
        .module
        .functions
        .iter()
        .any(|f| f.name == "main$closure$100$135"));
}

#[test]
fn closure_lifting_rejects_unknown_ref_capture_local() {
    let span = Span::new(3, 45);
    let closure = HirExpression::Closure(HirClosure {
        span,
        captures: vec![HirCapture::Named(HirCaptureNamed {
            span,
            mode: HirCaptureMode::Ref,
            name: "base".into(),
        })],
        parameters: vec![],
        return_type: Some(HirType::Named(span, "Int64".into())),
        body: HirBlock {
            span,
            statements: vec![HirStatement::Expr(HirExpression::Integer(span, "1".into()))],
        },
    });
    let func = create_function(
        "main",
        HirType::Named(span, "Unit".into()),
        vec![HirStatement::Let(HirLet {
            span,
            name: "f".into(),
            ty: None,
            value: closure,
        })],
    );
    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let err = lower_function(&func, &ctx, &mut builder, None, None).unwrap_err();
    assert!(err.to_string().contains("unknown local variable"));
}

#[test]
fn closure_lifting_is_reproducible() {
    let span = Span::new(10, 20);
    let func = create_function(
        "main",
        HirType::Named(span, "Unit".into()),
        vec![HirStatement::Let(HirLet {
            span,
            name: "f".into(),
            ty: None,
            value: HirExpression::Closure(HirClosure {
                span,
                captures: vec![],
                parameters: vec![],
                return_type: Some(HirType::Named(span, "Int64".into())),
                body: HirBlock {
                    span,
                    statements: vec![HirStatement::Expr(HirExpression::Integer(
                        span,
                        "11".into(),
                    ))],
                },
            }),
        })],
    );

    let generate = || {
        let ctx = create_test_ctx();
        let mut builder = ModuleBuilder::new();
        let main = lower_function(&func, &ctx, &mut builder, None, None).unwrap();
        builder.add_function(main);
        assert!(verify_module(&builder.module).is_ok());
        format_tir_module(&builder.module)
    };
    assert_eq!(generate(), generate());
}

// VM Parity 2B.1c: source-level immutable borrow becomes slot-based TIR.
#[test]
fn lower_immutable_ref_capture_preserves_hidden_parameter_order() {
    let span = Span::new(200, 260);
    let int = || HirType::Named(span, "Int64".into());
    let ref_capture = |name: &str| {
        HirCapture::Named(HirCaptureNamed {
            span,
            mode: HirCaptureMode::Ref,
            name: name.to_string(),
        })
    };
    let addition = HirExpression::Binary(HirBinary {
        span,
        op: HirBinaryOp::Add,
        left: Box::new(HirExpression::Name(span, "a".into())),
        right: Box::new(HirExpression::Name(span, "b".into())),
    });
    let closure = HirExpression::Closure(HirClosure {
        span,
        captures: vec![ref_capture("a"), ref_capture("b")],
        parameters: vec![],
        return_type: Some(int()),
        body: HirBlock {
            span,
            statements: vec![HirStatement::Expr(addition)],
        },
    });
    let func = create_function(
        "main",
        int(),
        vec![
            HirStatement::Let(HirLet {
                span,
                name: "a".into(),
                ty: None,
                value: HirExpression::Integer(span, "7".into()),
            }),
            HirStatement::Let(HirLet {
                span,
                name: "b".into(),
                ty: None,
                value: HirExpression::Integer(span, "4".into()),
            }),
            HirStatement::Let(HirLet {
                span,
                name: "f".into(),
                ty: None,
                value: closure,
            }),
            HirStatement::Return(Some(HirExpression::Call(HirCall {
                borrowed_iterator: None,
                borrowed_iterator_forward_target: None,
                span,
                callee: Box::new(HirExpression::Name(span, "f".into())),
                type_args: None,
                inout_arguments: vec![],
                args: vec![],
            }))),
        ],
    );
    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let main = lower_function(&func, &ctx, &mut builder, None, None).unwrap();
    builder.add_function(main);
    assert!(verify_module(&builder.module).is_ok());
    let formatted = format_tir_module(&builder.module);
    assert!(formatted.contains("make_closure_ref @"));
    assert!(formatted.contains("captures ($0, $1)"));
    assert!(formatted.contains("call_closure %"));
}

#[test]
fn lower_ref_capture_rejects_mutable_var() {
    let span = Span::new(10, 50);
    let int = || HirType::Named(span, "Int64".into());
    let closure = HirExpression::Closure(HirClosure {
        span,
        captures: vec![HirCapture::Named(HirCaptureNamed {
            span,
            mode: HirCaptureMode::Ref,
            name: "x".into(),
        })],
        parameters: vec![],
        return_type: Some(int()),
        body: HirBlock {
            span,
            statements: vec![HirStatement::Expr(HirExpression::Name(span, "x".into()))],
        },
    });
    let func = create_function(
        "main",
        int(),
        vec![
            HirStatement::Var(HirVar {
                span,
                name: "x".into(),
                ty: None,
                value: HirExpression::Integer(span, "7".into()),
            }),
            HirStatement::Let(HirLet {
                span,
                name: "f".into(),
                ty: None,
                value: closure,
            }),
        ],
    );
    let ctx = create_test_ctx();
    let mut builder = ModuleBuilder::new();
    let err = lower_function(&func, &ctx, &mut builder, None, None).unwrap_err();
    assert!(err.to_string().contains("immutable let"));
}

// VM Parity 2B.4: the final expression must produce the function value.
#[test]
fn implicit_return_integer_tail_ok() {
    let func = create_function(
        "implicit_tail",
        HirType::Named(empty_span(), "Int64".into()),
        vec![HirStatement::Expr(HirExpression::Integer(
            empty_span(),
            "42".into(),
        ))],
    );
    let module = lower_and_verify(&func);
    assert!(matches!(
        &module.functions[0].blocks[0].terminator,
        Some(TirTerminator::Ret(Some(_)))
    ));
    assert!(format_tir_module(&module).contains("ret %"));
}

#[test]
fn implicit_return_if_with_two_value_branches_ok() {
    let func = create_function(
        "implicit_if",
        HirType::Named(empty_span(), "Int64".into()),
        vec![HirStatement::Expr(if_expr(
            true,
            vec![HirStatement::Expr(HirExpression::Integer(
                empty_span(),
                "10".into(),
            ))],
            Some(vec![HirStatement::Expr(HirExpression::Integer(
                empty_span(),
                "20".into(),
            ))]),
        ))],
    );
    let module = lower_and_verify(&func);
    assert_eq!(module.functions[0].blocks.len(), 3);
    assert!(module.functions[0].blocks.iter().all(|block| {
        matches!(
            &block.terminator,
            Some(TirTerminator::CondBr(..)) | Some(TirTerminator::Ret(Some(_)))
        )
    }));
}

#[test]
fn implicit_return_if_missing_else_is_rejected() {
    let func = create_function(
        "implicit_missing_else",
        HirType::Named(empty_span(), "Int64".into()),
        vec![HirStatement::Expr(if_expr(
            true,
            vec![HirStatement::Expr(HirExpression::Integer(
                empty_span(),
                "1".into(),
            ))],
            None,
        ))],
    );
    let mut builder = ModuleBuilder::new();
    let err = lower_function(&func, &create_test_ctx(), &mut builder, None, None).unwrap_err();
    assert!(err.to_string().contains("missing return"));
}

#[test]
fn implicit_return_final_let_is_rejected() {
    let func = create_function(
        "implicit_final_let",
        HirType::Named(empty_span(), "Int64".into()),
        vec![HirStatement::Let(HirLet {
            span: empty_span(),
            name: "x".into(),
            ty: None,
            value: HirExpression::Integer(empty_span(), "1".into()),
        })],
    );
    let mut builder = ModuleBuilder::new();
    let err = lower_function(&func, &create_test_ctx(), &mut builder, None, None).unwrap_err();
    assert!(err.to_string().contains("missing return"));
}

#[test]
fn implicit_return_in_nested_block_ok() {
    let func = create_function(
        "implicit_block",
        HirType::Named(empty_span(), "Int64".into()),
        vec![HirStatement::Expr(HirExpression::Block(block(vec![
            HirStatement::Expr(HirExpression::Integer(empty_span(), "9".into())),
        ])))],
    );
    lower_and_verify(&func);
}

#[test]
fn a4_1a2b_concrete_nominal_keys_are_injective_and_reversible() {
    let instance = |name: &str, args: Vec<Type>| Type::Struct(name.into(), args);
    let types = vec![
        instance("Box", vec![Type::Int]),
        instance("Box", vec![Type::Int64]),
        instance("Box", vec![Type::String]),
        instance("Box", vec![Type::Slice(Box::new(Type::Int))]),
        instance("Box", vec![instance("Box", vec![Type::String])]),
        instance("Box", vec![Type::Tuple(vec![Type::Int, Type::String])]),
        instance("Box", vec![Type::Int, Type::String]),
        instance("module.Box", vec![Type::Int]),
        instance("Box_Int", vec![]),
    ];
    let mut seen = std::collections::HashSet::new();
    for ty in types {
        let mapped = map_type(&ty).unwrap();
        assert!(seen.insert(mapped.clone()));
        assert_eq!(map_type(&ty).unwrap(), mapped);
        assert_eq!(unmap_type(&mapped).unwrap(), ty);
    }
}

#[test]
fn a4_1a2b_unresolved_or_malformed_nominal_identity_is_rejected() {
    let ty = Type::Struct("Box".into(), vec![Type::Unknown]);
    assert!(map_type(&ty).is_err());
    let ty = Type::Struct(
        "Box".into(),
        vec![Type::GenericParam {
            id: GenericParamId(0),
            name: "T".into(),
            constraint: None,
        }],
    );
    assert!(map_type(&ty).is_err());
    for key in [
        "@nominal:",
        "@nominal:N3:Box1:",
        "@nominal:N3:Box0:",
        "@nominal:N03:Box1:i",
        "@nominal:N3:Box1:ix",
    ] {
        assert!(unmap_type(&TirType::Struct(key.into())).is_err());
    }
}

#[test]
fn a4_1a2b_tir_rejects_cross_instance_store_even_with_equal_field_shape() {
    let first = map_type(&Type::Struct("Box".into(), vec![Type::Int])).unwrap();
    let second = map_type(&Type::Struct("Box".into(), vec![Type::Int64])).unwrap();
    let TirType::Struct(first_name) = &first else {
        unreachable!()
    };
    let mut module = ModuleBuilder::new();
    let mut builder = module.new_function("main", TirType::Unit);
    let entry = builder.new_block();
    builder.set_current_block(entry);
    let value = builder.build_const(TirConst::Int64(1)).unwrap();
    let instance = builder
        .build_make_struct(first_name.clone(), vec![("value".into(), value)])
        .unwrap();
    let slot = builder.build_slot(second, None).unwrap();
    builder.build_store(slot, instance).unwrap();
    builder.build_ret(None).unwrap();
    module.add_function(builder.build());
    let errors = verify_module(&module.module).unwrap_err();
    assert!(errors
        .iter()
        .any(|e| matches!(e, tempra_tir::verifier::VerifierError::TypeMismatch { .. })));
}

#[test]
fn a4_1a2c3_tir_rejects_cross_enum_instance_store_with_equal_payload_shape() {
    let first = map_type(&Type::Enum("Choice".into(), vec![Type::Int])).unwrap();
    let second = map_type(&Type::Enum("Choice".into(), vec![Type::Int64])).unwrap();
    let mut module = ModuleBuilder::new();
    for ty in [&first, &second] {
        let TirType::Enum(name) = ty else {
            unreachable!()
        };
        module.module.owned_enum_layouts.insert(
            name.clone(),
            [("Stored".into(), vec![TirType::Int64])].into(),
        );
    }
    let mut builder = module.new_function("main", TirType::Unit);
    let entry = builder.new_block();
    builder.set_current_block(entry);
    let value = builder.build_const(TirConst::Int64(1)).unwrap();
    let instance = builder
        .build_make(first, Some("Stored".into()), vec![value])
        .unwrap();
    let slot = builder.build_slot(second, None).unwrap();
    builder.build_store(slot, instance).unwrap();
    builder.build_ret(None).unwrap();
    module.add_function(builder.build());
    let errors = verify_module(&module.module).unwrap_err();
    assert!(errors
        .iter()
        .any(|e| matches!(e, tempra_tir::verifier::VerifierError::TypeMismatch { .. })));
}

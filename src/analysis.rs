use crate::diagnostic::{Diagnostic, Error};
use crate::parser::{DeclKind, Expr, ExprKind, Name, Statement};
use crate::source::Span;
use crate::types::{Literal, Operator, Type};
use std::collections::HashMap;

/// Checked stack operations. Binary carries the operand type, If the result type.
#[derive(Debug, PartialEq, Eq)]
pub enum Op {
    Literal(Literal),
    Read(u32),
    Call(u32),
    Binary(Operator, Type),
    If(Type),
    Else,
    End,
    Bind(u32),
    Whisper(Type),
}

#[derive(Debug)]
pub struct Function {
    pub result: Type,
    pub ops: Vec<Op>,
}

#[derive(Debug, Default)]
pub struct Program {
    pub locals: Vec<Type>,
    pub ops: Vec<Op>,
    pub functions: Vec<Function>,
}

// Locals and functions have independent, source-ordered indices.
#[derive(Clone, Copy)]
enum Binding {
    Constant(u32),
    Function(u32),
}

struct Scope<'a> {
    names: &'a HashMap<&'a str, (Binding, Type)>,
    in_function: bool,
}

pub fn analyze(statements: &[Statement]) -> Result<Program, Vec<Diagnostic>> {
    let mut names = HashMap::new();
    let mut declarations = Vec::new();
    let mut program = Program::default();
    for statement in statements {
        match statement {
            Statement::Declaration {
                kind,
                name,
                ty,
                value,
                span,
            } => {
                if names.contains_key(name.text) {
                    return Err(vec![Diagnostic {
                        span: name.span,
                        error: Error::Duplicate(name.text.into()),
                    }]);
                }
                // Resolve before insertion, including bodies that may be unused.
                let scope = Scope {
                    names: &names,
                    in_function: *kind == DeclKind::Function,
                };
                let mut body = Vec::new();
                let ops = if scope.in_function {
                    &mut body
                } else {
                    &mut program.ops
                };
                let found = resolve(value, &scope, ops).map_err(|e| vec![e])?;
                let expected = *ty;
                if found != expected {
                    return Err(vec![Diagnostic {
                        span: value.span,
                        error: match kind {
                            DeclKind::Const => Error::DeclarationMismatch { expected, found },
                            DeclKind::Function => Error::ReturnMismatch { expected, found },
                        },
                    }]);
                }
                let binding = match kind {
                    DeclKind::Const => {
                        let local = program.locals.len() as u32;
                        program.locals.push(*ty);
                        program.ops.push(Op::Bind(local));
                        Binding::Constant(local)
                    }
                    DeclKind::Function => {
                        let index = program.functions.len() as u32;
                        program.functions.push(Function {
                            result: *ty,
                            ops: body,
                        });
                        Binding::Function(index)
                    }
                };
                declarations.push((*name, *span, binding));
                names.insert(name.text, (binding, *ty));
            }
            Statement::Whisper(value) => {
                let scope = Scope {
                    names: &names,
                    in_function: false,
                };
                let ty = resolve(value, &scope, &mut program.ops).map_err(|e| vec![e])?;
                program.ops.push(Op::Whisper(ty));
            }
        }
    }

    let errors = unused(&program, declarations);
    if errors.is_empty() {
        Ok(program)
    } else {
        Err(errors)
    }
}

fn unused(program: &Program, declarations: Vec<(Name, Span, Binding)>) -> Vec<Diagnostic> {
    // Each statement in main ends in Bind or Whisper. Propagate dependencies
    // through live expressions only, including conditions and both arms.
    let mut used = vec![false; program.locals.len()];
    let mut called = vec![false; program.functions.len()];
    let mut needed = false;
    for op in program.ops.iter().rev() {
        match *op {
            Op::Whisper(_) => needed = true,
            Op::Bind(i) => needed = used[i as usize],
            Op::Read(i) if needed => used[i as usize] = true,
            Op::Call(i) if needed => called[i as usize] = true,
            _ => {}
        }
    }
    // Bodies can only depend on earlier functions, so one reverse pass suffices.
    for (i, function) in program.functions.iter().enumerate().rev() {
        if !called[i] {
            continue;
        }
        for op in &function.ops {
            if let Op::Call(callee) = *op {
                called[callee as usize] = true;
            }
        }
    }
    let mut errors = Vec::new();
    for (name, declaration, binding) in declarations {
        let error = match binding {
            Binding::Constant(i) if !used[i as usize] => Error::Unused {
                name: name.text.into(),
                declaration,
            },
            Binding::Function(i) if !called[i as usize] => Error::UnusedFunction {
                name: name.text.into(),
                declaration,
            },
            _ => continue,
        };
        errors.push(Diagnostic {
            span: name.span,
            error,
        });
    }
    errors
}

fn resolve(expr: &Expr, scope: &Scope, ops: &mut Vec<Op>) -> Result<Type, Diagnostic> {
    match &expr.kind {
        ExprKind::Literal(value) => {
            ops.push(Op::Literal(*value));
            Ok(value.ty())
        }
        ExprKind::Name(name) | ExprKind::Call(name) => {
            let error = |kind: fn(String) -> Error| Diagnostic {
                span: name.span,
                error: kind(name.text.into()),
            };
            let call = matches!(expr.kind, ExprKind::Call(_));
            let Some(&(binding, ty)) = scope.names.get(name.text) else {
                return Err(error(if call {
                    Error::UndefinedFunction
                } else {
                    Error::Undefined
                }));
            };
            ops.push(match (binding, call) {
                (Binding::Constant(_), true) => return Err(error(Error::NotCallable)),
                (Binding::Constant(_), false) if scope.in_function => {
                    return Err(error(Error::Capture));
                }
                (Binding::Constant(i), false) => Op::Read(i),
                (Binding::Function(_), false) => return Err(error(Error::FunctionValue)),
                (Binding::Function(i), true) => Op::Call(i),
            });
            Ok(ty)
        }
        ExprKind::Neg(value) => {
            // Reserve the left operand for 0 - value until we know its width.
            let zero = ops.len();
            ops.push(Op::Literal(Literal::Int32(0)));
            let ty = resolve(value, scope, ops)?;
            match ty {
                Type::Bool => {
                    return Err(Diagnostic {
                        span: value.span,
                        error: Error::ExpectedInteger,
                    });
                }
                Type::Int64 => ops[zero] = Op::Literal(Literal::Int64(0)),
                Type::Int32 => {}
            }
            ops.push(Op::Binary(Operator::Sub, ty));
            Ok(ty)
        }
        ExprKind::Chain(first, rest) => {
            let ty = resolve(first, scope, ops)?;
            for (op, rhs) in rest {
                binary(first, ty, *op, rhs, scope, ops)?;
            }
            Ok(ty)
        }
        ExprKind::Compare(left, op, right) => {
            let ty = resolve(left, scope, ops)?;
            binary(left, ty, *op, right, scope, ops)
        }
        ExprKind::If(condition, yes, no) => {
            let condition_ty = resolve(condition, scope, ops)?;
            if condition_ty != Type::Bool {
                return Err(Diagnostic {
                    span: condition.span,
                    error: Error::IfCondition(condition_ty),
                });
            }
            // Wasm needs the result type before the first arm.
            let header = ops.len();
            ops.push(Op::If(Type::Bool));
            let expected = resolve(yes, scope, ops)?;
            ops[header] = Op::If(expected);
            ops.push(Op::Else);
            let found = resolve(no, scope, ops)?;
            if expected != found {
                return Err(Diagnostic {
                    span: no.span,
                    error: Error::BranchMismatch { expected, found },
                });
            }
            ops.push(Op::End);
            Ok(expected)
        }
    }
}

fn binary(
    left: &Expr,
    expected: Type,
    op: Operator,
    right: &Expr,
    scope: &Scope,
    ops: &mut Vec<Op>,
) -> Result<Type, Diagnostic> {
    let result = op.result(expected).ok_or(Diagnostic {
        span: left.span,
        error: Error::ExpectedInteger,
    })?;
    let found = resolve(right, scope, ops)?;
    if found != expected {
        return Err(Diagnostic {
            span: right.span,
            error: Error::OperandMismatch { expected, found },
        });
    }
    ops.push(Op::Binary(op, expected));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser};

    fn check(source: &str) -> Result<Program, Vec<Diagnostic>> {
        analyze(&parser::parse(&lexer::lex(source).unwrap()).unwrap())
    }

    #[test]
    fn calls_and_local_reads_use_independent_indices() {
        use Op::*;
        let p = check(
            "func first() -> int64 { int64(1) }
             const a: int64 = first();
             func next() -> int64 { first() + first() }
             const b: int64 = next() - a;
             whisper(b);",
        )
        .unwrap();
        assert_eq!(p.locals, [Type::Int64; 2]);
        assert_eq!(p.functions.len(), 2);
        assert_eq!(p.functions[1].result, Type::Int64);
        assert_eq!(
            p.functions[1].ops,
            [Call(0), Call(0), Binary(Operator::Add, Type::Int64)]
        );
        assert_eq!(
            p.ops,
            [
                Call(0),
                Bind(0),
                Call(1),
                Read(0),
                Binary(Operator::Sub, Type::Int64),
                Bind(1),
                Read(1),
                Whisper(Type::Int64)
            ]
        );
    }

    #[test]
    fn only_previous_functions_are_callable_and_constants_cannot_be_captured() {
        for (source, error) in [
            ("func f()->bool{f()}", Error::UndefinedFunction("f".into())),
            (
                "func g()->bool{f()} func f()->bool{true}",
                Error::UndefinedFunction("f".into()),
            ),
            (
                "const x:bool=f(); func f()->bool{true}",
                Error::UndefinedFunction("f".into()),
            ),
            (
                "func f()->bool{true} func f()->bool{false}",
                Error::Duplicate("f".into()),
            ),
            (
                "func f()->bool{true} const f:bool=false;",
                Error::Duplicate("f".into()),
            ),
            (
                "const f:bool=true; func f()->bool{false}",
                Error::Duplicate("f".into()),
            ),
            (
                "const f:bool=true; whisper(f());",
                Error::NotCallable("f".into()),
            ),
            (
                "func f()->bool{true} whisper(f);",
                Error::FunctionValue("f".into()),
            ),
            (
                "const f:bool=true; func g()->bool{if true {false} else {f}}",
                Error::Capture("f".into()),
            ),
        ] {
            let errors = check(source).unwrap_err();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].error, error, "{source}");
            let span = errors[0].span;
            assert_eq!(&source[span.start..span.end], "f");
        }
    }

    #[test]
    fn every_body_and_call_requires_an_exact_result_type_even_when_unused() {
        for (found, value) in [
            (Type::Int32, "int32(0)"),
            (Type::Int64, "int64(0)"),
            (Type::Bool, "false"),
        ] {
            for expected in [Type::Bool, Type::Int32, Type::Int64] {
                let source = format!("func f()->{found}{{{value}}} func g()->{expected}{{f()}}");
                if found == expected {
                    check(&format!("{source} whisper(g());")).unwrap();
                } else {
                    let errors = check(&source).unwrap_err();
                    assert_eq!(errors.len(), 1);
                    assert_eq!(errors[0].error, Error::ReturnMismatch { expected, found });
                    let span = errors[0].span;
                    assert_eq!(&source[span.start..span.end], "f()");
                }
            }
        }
    }

    #[test]
    fn usage_reaches_both_arms_but_skips_dead_functions_and_initializers() {
        let source = "func yes()->bool{true} func no()->bool{false}
                      func dead()->bool{no()} const a:bool=dead();
                      func both()->bool{if true {yes()} else {no()}}
                      func _other()->bool{yes()} const b:bool=both(); whisper(b);";
        let errors = check(source).unwrap_err();
        let names = errors
            .iter()
            .map(|d| &source[d.span.start..d.span.end])
            .collect::<Vec<_>>();
        assert_eq!(names, ["dead", "a", "_other"]);
        assert!(matches!(errors[0].error, Error::UnusedFunction { .. }));
        assert!(matches!(errors[1].error, Error::Unused { .. }));
    }

    #[test]
    fn resolves_names_to_locals_in_declaration_order() {
        use crate::types::Literal::Int32;
        use Op::*;
        let p = check("const x:int32=int32(1); const y:int32=x+int32(1); whisper(y-x);").unwrap();
        assert_eq!(p.locals, [Type::Int32, Type::Int32]);
        assert_eq!(
            p.ops,
            [
                Literal(Int32(1)),
                Bind(0),
                Read(0),
                Literal(Int32(1)),
                Binary(Operator::Add, Type::Int32),
                Bind(1),
                Read(1),
                Read(0),
                Binary(Operator::Sub, Type::Int32),
                Whisper(Type::Int32)
            ]
        );
    }

    #[test]
    fn negation_subtracts_the_whole_group_from_zero() {
        use crate::types::Literal::Int64;
        use Op::*;
        let p = check("const n:int64=int64(7); whisper(-(n-int64(2)));").unwrap();
        assert_eq!(
            p.ops,
            [
                Literal(Int64(7)),
                Bind(0),
                Literal(Int64(0)),
                Read(0),
                Literal(Int64(2)),
                Binary(Operator::Sub, Type::Int64),
                Binary(Operator::Sub, Type::Int64),
                Whisper(Type::Int64)
            ]
        );
    }

    #[test]
    fn scope_starts_after_declaration_and_forbids_redefinition() {
        for (source, start) in [
            ("whisper(x);", 8),
            ("whisper(x); const x:bool=true;", 8),
            ("const x:bool=x;", 13),
        ] {
            assert_eq!(
                check(source).unwrap_err(),
                [Diagnostic {
                    span: Span {
                        start,
                        end: start + 1
                    },
                    error: Error::Undefined("x".into()),
                }]
            );
        }
        assert_eq!(
            check("const x:bool=true; const x:int64=int64(2);").unwrap_err(),
            [Diagnostic {
                span: Span { start: 25, end: 26 },
                error: Error::Duplicate("x".into()),
            }]
        );
    }

    #[test]
    fn reports_a_whole_unused_chain_but_keeps_shared_dependencies() {
        let source = "const a:bool=false; const b:bool=a; const c:bool=b; whisper(a);";
        let errors = check(source).unwrap_err();
        assert_eq!(errors.len(), 2);
        for (diagnostic, (expected, statement)) in errors
            .iter()
            .zip([("b", "const b:bool=a;"), ("c", "const c:bool=b;")])
        {
            let Error::Unused { name, declaration } = &diagnostic.error else {
                panic!("unexpected diagnostic: {diagnostic:?}");
            };
            assert_eq!(name, expected);
            assert_eq!(
                &source[diagnostic.span.start..diagnostic.span.end],
                expected
            );
            assert_eq!(&source[declaration.start..declaration.end], statement);
        }
    }

    #[test]
    fn comparisons_and_if_carry_distinct_operand_and_result_types() {
        use crate::types::Literal::{Bool, Int64};
        use Op::*;
        let p = check("whisper(if int64(1) < int64(2) { true } else { false });").unwrap();
        assert_eq!(
            p.ops,
            [
                Literal(Int64(1)),
                Literal(Int64(2)),
                Binary(Operator::Lt, Type::Int64),
                If(Type::Bool),
                Literal(Bool(true)),
                Else,
                Literal(Bool(false)),
                End,
                Whisper(Type::Bool)
            ]
        );
    }

    #[test]
    fn every_binary_operator_rejects_mixed_types_and_widths() {
        let values = [
            ("int32(1)", Type::Int32),
            ("int64(1)", Type::Int64),
            ("true", Type::Bool),
        ];
        for op in ["+", "-", "==", "!=", "<", "<=", ">", ">="] {
            for (left, expected) in values {
                for (right, found) in values {
                    let source = format!("whisper({left} {op} {right});");
                    let result = check(&source);
                    if expected == Type::Bool && !matches!(op, "==" | "!=") {
                        assert_eq!(
                            result.unwrap_err()[0].error,
                            Error::ExpectedInteger,
                            "{source}"
                        );
                    } else if expected != found {
                        assert_eq!(
                            result.unwrap_err()[0].error,
                            Error::OperandMismatch { expected, found },
                            "{source}"
                        );
                    } else {
                        result.unwrap();
                    }
                }
            }
        }
    }

    #[test]
    fn type_diagnostics_highlight_the_offending_expression() {
        use Type::*;
        for (source, part, error) in [
            (
                "const n:int32 = int64(-5);",
                "int64(-5)",
                Error::DeclarationMismatch {
                    expected: Int32,
                    found: Int64,
                },
            ),
            (
                "const n:int64 = (int32(3)+int32(4));",
                "(int32(3)+int32(4))",
                Error::DeclarationMismatch {
                    expected: Int64,
                    found: Int32,
                },
            ),
            (
                "const n:bool = int32(1);",
                "int32(1)",
                Error::DeclarationMismatch {
                    expected: Bool,
                    found: Int32,
                },
            ),
            (
                "const n:int32 = true;",
                "true",
                Error::DeclarationMismatch {
                    expected: Int32,
                    found: Bool,
                },
            ),
            ("whisper(-false);", "false", Error::ExpectedInteger),
            (
                "whisper((true == false) + true);",
                "(true == false)",
                Error::ExpectedInteger,
            ),
            (
                "whisper(int32(0) + -int64(1));",
                "-int64(1)",
                Error::OperandMismatch {
                    expected: Int32,
                    found: Int64,
                },
            ),
            (
                "whisper(if int64(2) { true } else { false });",
                "int64(2)",
                Error::IfCondition(Int64),
            ),
            (
                "whisper(if int32(1)+int32(1) { true } else { false });",
                "int32(1)+int32(1)",
                Error::IfCondition(Int32),
            ),
            (
                "whisper(if true { int64(1) } else { int32(0) });",
                "int32(0)",
                Error::BranchMismatch {
                    expected: Int64,
                    found: Int32,
                },
            ),
            (
                "whisper(if false { true } else { int32(0) });",
                "int32(0)",
                Error::BranchMismatch {
                    expected: Bool,
                    found: Int32,
                },
            ),
            (
                "whisper(if true { int32(1) } else { false });",
                "false",
                Error::BranchMismatch {
                    expected: Int32,
                    found: Bool,
                },
            ),
            (
                "whisper(if true { false } else { missing });",
                "missing",
                Error::Undefined("missing".into()),
            ),
        ] {
            let start = source.find(part).unwrap();
            assert_eq!(
                check(source).unwrap_err(),
                [Diagnostic {
                    span: Span {
                        start,
                        end: start + part.len()
                    },
                    error
                }],
                "{source}"
            );
        }
    }
}

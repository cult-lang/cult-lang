use crate::diagnostic::{Diagnostic, Error};
use crate::parser::{Expr, ExprKind, Statement};
use crate::types::{Literal, Operator, Type};
use std::collections::HashMap;

/// Checked stack operations. Binary carries the operand type, If the result type.
#[derive(Debug, PartialEq, Eq)]
pub enum Op {
    Literal(Literal),
    Read(u32),
    Binary(Operator, Type),
    If(Type),
    Else,
    End,
    Bind(u32),
    Whisper(Type),
}

#[derive(Debug)]
pub struct Program {
    pub locals: Vec<Type>,
    pub ops: Vec<Op>,
}

pub fn analyze(statements: &[Statement]) -> Result<Program, Vec<Diagnostic>> {
    let mut names = HashMap::new();
    let mut declarations = Vec::new();
    let mut locals = Vec::new();
    let mut ops = Vec::new();
    for statement in statements {
        match statement {
            Statement::Const {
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
                // Resolve first: the new name isn't visible in its own initializer.
                let found = resolve(value, &names, &mut ops).map_err(|e| vec![e])?;
                if found != *ty {
                    return Err(vec![Diagnostic {
                        span: value.span,
                        error: Error::DeclarationMismatch {
                            expected: *ty,
                            found,
                        },
                    }]);
                }
                let local = declarations.len() as u32;
                declarations.push((*name, *span));
                locals.push(*ty);
                names.insert(name.text, (local, *ty));
                ops.push(Op::Bind(local));
            }
            Statement::Whisper(value) => {
                let ty = resolve(value, &names, &mut ops).map_err(|e| vec![e])?;
                ops.push(Op::Whisper(ty));
            }
        }
    }

    // Each statement ends in Bind or Whisper. Walking backwards, only propagate
    // reads from values that reach an output, including conditions and both arms.
    let mut used = vec![false; declarations.len()];
    let mut needed = false;
    for op in ops.iter().rev() {
        match *op {
            Op::Whisper(_) => needed = true,
            Op::Bind(i) => needed = used[i as usize],
            Op::Read(i) if needed => used[i as usize] = true,
            _ => {}
        }
    }
    let mut errors = Vec::new();
    for ((name, span), used) in declarations.iter().zip(used) {
        if !used {
            errors.push(Diagnostic {
                span: name.span,
                error: Error::Unused {
                    name: name.text.into(),
                    declaration: *span,
                },
            });
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Program { locals, ops })
}

type Names<'a> = HashMap<&'a str, (u32, Type)>;

fn resolve(expr: &Expr, names: &Names, ops: &mut Vec<Op>) -> Result<Type, Diagnostic> {
    match &expr.kind {
        ExprKind::Literal(value) => {
            ops.push(Op::Literal(*value));
            Ok(value.ty())
        }
        ExprKind::Name(name) => {
            let Some(&(local, ty)) = names.get(name.text) else {
                return Err(Diagnostic {
                    span: name.span,
                    error: Error::Undefined(name.text.into()),
                });
            };
            ops.push(Op::Read(local));
            Ok(ty)
        }
        ExprKind::Neg(value) => {
            // Reserve the left operand for 0 - value until we know its width.
            let zero = ops.len();
            ops.push(Op::Literal(Literal::Int32(0)));
            let ty = resolve(value, names, ops)?;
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
            let ty = resolve(first, names, ops)?;
            for (op, rhs) in rest {
                binary(first, ty, *op, rhs, names, ops)?;
            }
            Ok(ty)
        }
        ExprKind::Compare(left, op, right) => {
            let ty = resolve(left, names, ops)?;
            binary(left, ty, *op, right, names, ops)
        }
        ExprKind::If(condition, yes, no) => {
            let condition_ty = resolve(condition, names, ops)?;
            if condition_ty != Type::Bool {
                return Err(Diagnostic {
                    span: condition.span,
                    error: Error::IfCondition(condition_ty),
                });
            }
            // Wasm needs the result type before the first arm.
            let header = ops.len();
            ops.push(Op::If(Type::Bool));
            let expected = resolve(yes, names, ops)?;
            ops[header] = Op::If(expected);
            ops.push(Op::Else);
            let found = resolve(no, names, ops)?;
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
    names: &Names,
    ops: &mut Vec<Op>,
) -> Result<Type, Diagnostic> {
    let result = op.result(expected).ok_or(Diagnostic {
        span: left.span,
        error: Error::ExpectedInteger,
    })?;
    let found = resolve(right, names, ops)?;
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
    use crate::{lexer, parser, source::Span};

    fn check(source: &str) -> Result<Program, Vec<Diagnostic>> {
        analyze(&parser::parse(&lexer::lex(source).unwrap()).unwrap())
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

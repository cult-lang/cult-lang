use crate::diagnostic::{Diagnostic, Error};
use crate::parser::{Expr, Operator, Statement};
use std::collections::HashMap;

/// Checked stack operations. Every value and every local has type i32.
#[derive(Debug, PartialEq, Eq)]
pub enum Op {
    Integer(i32),
    Read(u32),
    Add,
    Sub,
    Bind(u32),
    Whisper,
}

#[derive(Debug)]
pub struct Program {
    pub locals: u32,
    pub ops: Vec<Op>,
}

pub fn analyze(statements: &[Statement]) -> Result<Program, Vec<Diagnostic>> {
    let mut names = HashMap::new();
    let mut declarations = Vec::new();
    let mut ops = Vec::new();
    for statement in statements {
        match statement {
            Statement::Const { name, value, span } => {
                if names.contains_key(name.text) {
                    return Err(vec![Diagnostic {
                        span: name.span,
                        error: Error::Duplicate(name.text.into()),
                    }]);
                }
                // Resolve first: the new name isn't visible in its own initializer.
                resolve(value, &names, &mut ops).map_err(|e| vec![e])?;
                let local = declarations.len() as u32;
                declarations.push((*name, *span));
                names.insert(name.text, local);
                ops.push(Op::Bind(local));
            }
            Statement::Whisper(value) => {
                resolve(value, &names, &mut ops).map_err(|e| vec![e])?;
                ops.push(Op::Whisper);
            }
        }
    }

    // Each statement ends in Bind or Whisper. Walking backwards, only propagate
    // reads from values that reach an output. This catches whole unused chains.
    let mut used = vec![false; declarations.len()];
    let mut needed = false;
    for op in ops.iter().rev() {
        match *op {
            Op::Whisper => needed = true,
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
    Ok(Program {
        locals: declarations.len() as u32,
        ops,
    })
}

fn resolve(expr: &Expr, names: &HashMap<&str, u32>, ops: &mut Vec<Op>) -> Result<(), Diagnostic> {
    match expr {
        Expr::Integer(n) => ops.push(Op::Integer(*n)),
        Expr::Name(name) => {
            let Some(&local) = names.get(name.text) else {
                return Err(Diagnostic {
                    span: name.span,
                    error: Error::Undefined(name.text.into()),
                });
            };
            ops.push(Op::Read(local));
        }
        Expr::Neg(value) => {
            ops.push(Op::Integer(0));
            resolve(value, names, ops)?;
            ops.push(Op::Sub);
        }
        Expr::Chain(first, rest) => {
            resolve(first, names, ops)?;
            for (operator, rhs) in rest {
                resolve(rhs, names, ops)?;
                ops.push(match operator {
                    Operator::Add => Op::Add,
                    Operator::Sub => Op::Sub,
                });
            }
        }
    }
    Ok(())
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
        use Op::*;
        let p = check("const x=1; const y=x+1; whisper(y-x);").unwrap();
        assert_eq!(p.locals, 2);
        assert_eq!(
            p.ops,
            [
                Integer(1),
                Bind(0),
                Read(0),
                Integer(1),
                Add,
                Bind(1),
                Read(1),
                Read(0),
                Sub,
                Whisper
            ]
        );
    }

    #[test]
    fn negation_subtracts_the_whole_group_from_zero() {
        use Op::*;
        let p = check("const n=7; whisper(-(n-2));").unwrap();
        assert_eq!(
            p.ops,
            [
                Integer(7),
                Bind(0),
                Integer(0),
                Read(0),
                Integer(2),
                Sub,
                Sub,
                Whisper
            ]
        );
    }

    #[test]
    fn scope_starts_after_declaration_and_forbids_redefinition() {
        for source in ["whisper(x);", "whisper(x); const x=1;", "const x=x;"] {
            assert_eq!(
                check(source).unwrap_err(),
                [Diagnostic {
                    span: Span { start: 8, end: 9 },
                    error: Error::Undefined("x".into()),
                }]
            );
        }
        assert_eq!(
            check("const x=1; const x=2;").unwrap_err(),
            [Diagnostic {
                span: Span { start: 17, end: 18 },
                error: Error::Duplicate("x".into()),
            }]
        );
    }

    #[test]
    fn reports_a_whole_unused_chain_but_keeps_shared_dependencies() {
        let source = "const a=0; const b=a; const c=b; whisper(a);";
        let errors = check(source).unwrap_err();
        assert_eq!(errors.len(), 2);
        for (diagnostic, (expected, statement)) in errors
            .iter()
            .zip([("b", "const b=a;"), ("c", "const c=b;")])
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
}

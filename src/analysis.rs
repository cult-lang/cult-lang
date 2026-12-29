use crate::diagnostic::{Diagnostic, Error};
use crate::parser::{Block, Constant, Expr, ExprKind, Name, Statement};
use crate::source::Span;
use crate::types::{Literal, Operator, Signature, Type};
use std::collections::HashMap;

/// Checked stack operations. Binary carries the operand type, If the result type.
#[derive(Debug, PartialEq, Eq)]
pub enum Op {
    Literal(Literal),
    Read(u32),
    Parameter(u32),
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
    pub signature: Signature,
    pub locals: Vec<Type>,
    pub ops: Vec<Op>,
}

#[derive(Debug, Default)]
pub struct Program {
    pub locals: Vec<Type>,
    pub ops: Vec<Op>,
    pub functions: Vec<Function>,
}

// Declaration IDs are independent of the per-body Wasm slots.
#[derive(Clone, Copy)]
enum Binding {
    Global(u32, Type, Span),
    Local(u32, Type, Span),
    Parameter(u32, Type),
    Function(u32, Span),
}

struct Declaration<'a> {
    name: Name<'a>,
    binding: Binding,
    dependencies: Vec<usize>,
}

#[derive(Default)]
struct Body {
    in_function: bool,
    locals: Vec<Type>,
    ops: Vec<Op>,
}

struct Analyzer<'a> {
    scopes: Vec<HashMap<&'a str, usize>>,
    declarations: Vec<Declaration<'a>>,
    functions: Vec<Function>,
}

pub fn analyze(statements: &[Statement]) -> Result<Program, Vec<Diagnostic>> {
    let mut analyzer = Analyzer {
        scopes: vec![HashMap::new()],
        declarations: Vec::new(),
        functions: Vec::new(),
    };
    let mut main = Body::default();
    let mut outputs = Vec::new();
    for statement in statements {
        analyzer
            .statement(statement, &mut main, &mut outputs)
            .map_err(|e| vec![e])?;
    }
    let errors = unused(&analyzer.declarations, outputs);
    if errors.is_empty() {
        Ok(Program {
            locals: main.locals,
            ops: main.ops,
            functions: analyzer.functions,
        })
    } else {
        Err(errors)
    }
}

fn mark_used(
    declarations: &[Declaration],
    used: &mut [bool],
    mut pending: Vec<usize>,
    follow: impl Fn(Binding) -> bool,
) {
    while let Some(id) = pending.pop() {
        let decl = &declarations[id];
        if !used[id] && follow(decl.binding) {
            used[id] = true;
            pending.extend(&decl.dependencies);
        }
    }
}

fn unused(declarations: &[Declaration], outputs: Vec<usize>) -> Vec<Diagnostic> {
    let mut used = vec![false; declarations.len()];
    mark_used(declarations, &mut used, outputs, |_| true);

    // Also check each unused function relative to its own result. Follow its
    // argument reads and local chains without making its callees live.
    let mut results = Vec::new();
    for (decl, &live) in declarations.iter().zip(&used) {
        if !live && matches!(decl.binding, Binding::Function(..)) {
            results.extend(&decl.dependencies);
        }
    }
    mark_used(declarations, &mut used, results, |binding| {
        matches!(binding, Binding::Local(..) | Binding::Parameter(..))
    });

    let mut errors = Vec::new();
    for (decl, live) in declarations.iter().zip(used) {
        if live {
            continue;
        }
        let name = decl.name.text.into();
        let error = match decl.binding {
            Binding::Global(_, _, declaration) => Error::Unused { name, declaration },
            Binding::Local(_, _, declaration) => Error::UnusedLocal { name, declaration },
            Binding::Function(_, declaration) => Error::UnusedFunction { name, declaration },
            Binding::Parameter(..) => Error::UnusedParameter(name),
        };
        errors.push(Diagnostic {
            span: decl.name.span,
            error,
        });
    }
    errors
}

impl<'a> Analyzer<'a> {
    // Reserve the ID in source order, but publish the name only after checking
    // its initializer/body. A shadowing initializer still sees the outer name.
    fn declare(&mut self, name: Name<'a>, binding: Binding) -> Result<usize, Diagnostic> {
        if self.scopes.last().unwrap().contains_key(name.text) {
            return Err(Diagnostic {
                span: name.span,
                error: match binding {
                    Binding::Parameter(..) => Error::DuplicateParameter(name.text.into()),
                    _ => Error::Duplicate(name.text.into()),
                },
            });
        }
        let id = self.declarations.len();
        self.declarations.push(Declaration {
            name,
            binding,
            dependencies: Vec::new(),
        });
        Ok(id)
    }

    fn bind(&mut self, id: usize, dependencies: Vec<usize>) {
        let decl = &mut self.declarations[id];
        decl.dependencies = dependencies;
        self.scopes.last_mut().unwrap().insert(decl.name.text, id);
    }

    fn statement(
        &mut self,
        statement: &Statement<'a>,
        main: &mut Body,
        outputs: &mut Vec<usize>,
    ) -> Result<(), Diagnostic> {
        match statement {
            Statement::Const(c) => self.constant(c, main)?,
            Statement::Whisper(value) => {
                let ty = self.resolve(value, main, outputs)?;
                main.ops.push(Op::Whisper(ty));
            }
            Statement::Function {
                name,
                params,
                ty,
                body,
                span,
            } => {
                let id =
                    self.declare(*name, Binding::Function(self.functions.len() as u32, *span))?;
                self.scopes.push(HashMap::with_capacity(params.len()));
                for (index, param) in params.iter().enumerate() {
                    let param_id =
                        self.declare(param.name, Binding::Parameter(index as u32, param.ty))?;
                    self.bind(param_id, Vec::new());
                }
                let mut code = Body {
                    in_function: true,
                    ..Body::default()
                };
                let mut deps = Vec::new();
                let found = self.block_contents(body, &mut code, &mut deps)?;
                if found != *ty {
                    return Err(Diagnostic {
                        span: body.result.span,
                        error: Error::ReturnMismatch {
                            expected: *ty,
                            found,
                        },
                    });
                }
                self.scopes.pop();
                self.functions.push(Function {
                    signature: Signature {
                        params: params.iter().map(|p| p.ty).collect(),
                        result: *ty,
                    },
                    locals: code.locals,
                    ops: code.ops,
                });
                self.bind(id, deps);
            }
        }
        Ok(())
    }

    fn constant(&mut self, c: &Constant<'a>, body: &mut Body) -> Result<(), Diagnostic> {
        let slot = body.locals.len() as u32;
        let binding = if self.scopes.len() == 1 {
            Binding::Global(slot, c.ty, c.span)
        } else {
            Binding::Local(slot, c.ty, c.span)
        };
        let id = self.declare(c.name, binding)?;
        body.locals.push(c.ty);
        // Only a read of this constant connects its initializer to a consumer.
        let mut deps = Vec::new();
        let found = self.resolve(&c.value, body, &mut deps)?;
        if found != c.ty {
            return Err(Diagnostic {
                span: c.value.span,
                error: Error::DeclarationMismatch {
                    expected: c.ty,
                    found,
                },
            });
        }
        body.ops.push(Op::Bind(slot));
        self.bind(id, deps);
        Ok(())
    }

    fn block_contents(
        &mut self,
        block: &Block<'a>,
        body: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<Type, Diagnostic> {
        for local in &block.locals {
            self.constant(local, body)?;
        }
        self.resolve(&block.result, body, deps)
    }

    fn child_block(
        &mut self,
        block: &Block<'a>,
        body: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<Type, Diagnostic> {
        self.scopes.push(HashMap::new());
        let result = self.block_contents(block, body, deps);
        self.scopes.pop();
        result
    }

    fn resolve_name(
        &mut self,
        name: Name<'a>,
        args: Option<&[Expr<'a>]>,
        body: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<Type, Diagnostic> {
        let error = |kind: fn(String) -> Error| Diagnostic {
            span: name.span,
            error: kind(name.text.into()),
        };
        let Some(&id) = self
            .scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name.text))
        else {
            return Err(error(match args {
                Some(_) => Error::UndefinedFunction,
                None if body.in_function => Error::UndefinedParameter,
                None => Error::Undefined,
            }));
        };
        deps.push(id);
        match (self.declarations[id].binding, args) {
            (Binding::Parameter(..), Some(_)) => Err(error(Error::ParameterNotCallable)),
            (Binding::Parameter(i, ty), None) => {
                body.ops.push(Op::Parameter(i));
                Ok(ty)
            }
            (Binding::Local(..) | Binding::Global(..), Some(_)) => Err(error(Error::NotCallable)),
            (Binding::Global(..), None) if body.in_function => Err(error(Error::Capture)),
            (Binding::Local(i, ty, _) | Binding::Global(i, ty, _), None) => {
                body.ops.push(Op::Read(i));
                Ok(ty)
            }
            (Binding::Function(..), None) => Err(error(Error::FunctionValue)),
            (Binding::Function(i, _), Some(args)) => {
                self.resolve_arguments(name, i as usize, args, body, deps)?;
                body.ops.push(Op::Call(i));
                Ok(self.functions[i as usize].signature.result)
            }
        }
    }

    fn resolve_arguments(
        &mut self,
        name: Name,
        callee: usize,
        args: &[Expr<'a>],
        body: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<(), Diagnostic> {
        let count = self.functions[callee].signature.params.len();
        if args.len() != count {
            return Err(Diagnostic {
                span: name.span,
                error: Error::ArgumentCount {
                    name: name.text.into(),
                    expected: count,
                    found: args.len(),
                },
            });
        }
        for (i, arg) in args.iter().enumerate() {
            let expected = self.functions[callee].signature.params[i];
            let found = self.resolve(arg, body, deps)?;
            if found != expected {
                return Err(Diagnostic {
                    span: arg.span,
                    error: Error::ArgumentMismatch {
                        name: name.text.into(),
                        position: i + 1,
                        expected,
                        found,
                    },
                });
            }
        }
        Ok(())
    }

    fn resolve(
        &mut self,
        expr: &Expr<'a>,
        body: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<Type, Diagnostic> {
        match &expr.kind {
            ExprKind::Literal(value) => {
                body.ops.push(Op::Literal(*value));
                Ok(value.ty())
            }
            ExprKind::Name(name) => self.resolve_name(*name, None, body, deps),
            ExprKind::Call(name, args) => self.resolve_name(*name, Some(args), body, deps),
            ExprKind::Block(block) => self.child_block(block, body, deps),
            ExprKind::Neg(value) => {
                // Reserve the left operand for 0 - value until we know its width.
                let zero = body.ops.len();
                body.ops.push(Op::Literal(Literal::Int32(0)));
                let ty = self.resolve(value, body, deps)?;
                match ty {
                    Type::Bool => {
                        return Err(Diagnostic {
                            span: value.span,
                            error: Error::ExpectedInteger,
                        });
                    }
                    Type::Int64 => body.ops[zero] = Op::Literal(Literal::Int64(0)),
                    Type::Int32 => {}
                }
                body.ops.push(Op::Binary(Operator::Sub, ty));
                Ok(ty)
            }
            ExprKind::Chain(first, rest) => {
                let ty = self.resolve(first, body, deps)?;
                for (op, rhs) in rest {
                    self.binary(first, ty, *op, rhs, body, deps)?;
                }
                Ok(ty)
            }
            ExprKind::Compare(left, op, right) => {
                let ty = self.resolve(left, body, deps)?;
                self.binary(left, ty, *op, right, body, deps)
            }
            ExprKind::If(condition, yes, no) => {
                let condition_ty = self.resolve(condition, body, deps)?;
                if condition_ty != Type::Bool {
                    return Err(Diagnostic {
                        span: condition.span,
                        error: Error::IfCondition(condition_ty),
                    });
                }
                // Wasm needs the result type before the first arm.
                let header = body.ops.len();
                body.ops.push(Op::If(Type::Bool));
                let expected = self.child_block(yes, body, deps)?;
                body.ops[header] = Op::If(expected);
                body.ops.push(Op::Else);
                let found = self.child_block(no, body, deps)?;
                if expected != found {
                    return Err(Diagnostic {
                        span: no.result.span,
                        error: Error::BranchMismatch { expected, found },
                    });
                }
                body.ops.push(Op::End);
                Ok(expected)
            }
        }
    }

    fn binary(
        &mut self,
        left: &Expr,
        expected: Type,
        op: Operator,
        right: &Expr<'a>,
        body: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<Type, Diagnostic> {
        let result = op.result(expected).ok_or(Diagnostic {
            span: left.span,
            error: Error::ExpectedInteger,
        })?;
        let found = self.resolve(right, body, deps)?;
        if found != expected {
            return Err(Diagnostic {
                span: right.span,
                error: Error::OperandMismatch { expected, found },
            });
        }
        body.ops.push(Op::Binary(op, expected));
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::Span;
    use crate::{lexer, parser};

    fn check(source: &str) -> Result<Program, Vec<Diagnostic>> {
        analyze(&parser::parse(&lexer::lex(source).unwrap()).unwrap())
    }

    #[test]
    fn shadowing_initializers_read_outer_bindings_and_restore_them_on_exit() {
        use Op::*;
        let p = check(
            "const value:bool=true;
             func pick()->bool{true}
             func f(x:int32)->int32{
                 const value:int32=x;
                 {const x:int32=x-value; {const x:int32=x+value; x}} + x
             }
             whisper(f(int32(4)));
             whisper({const value:bool=value; const pick:bool=pick(); value==pick});",
        )
        .unwrap();
        assert_eq!(p.functions[1].locals, [Type::Int32; 3]);
        assert_eq!(
            p.functions[1].ops,
            [
                Parameter(0),
                Bind(0),
                Parameter(0),
                Read(0),
                Binary(Operator::Sub, Type::Int32),
                Bind(1),
                Read(1),
                Read(0),
                Binary(Operator::Add, Type::Int32),
                Bind(2),
                Read(2),
                Parameter(0),
                Binary(Operator::Add, Type::Int32),
            ]
        );
    }

    #[test]
    fn block_visibility_and_duplicate_checks_apply_to_the_nearest_scope() {
        for (source, error) in [
            (
                "func f(x:bool)->bool{const x:bool=true; x}",
                Error::Duplicate("x".into()),
            ),
            (
                "whisper({const x:bool=true; const x:bool=x; x});",
                Error::Duplicate("x".into()),
            ),
            (
                "whisper({const x:bool=x; x});",
                Error::Undefined("x".into()),
            ),
            (
                "whisper({const a:bool=x; const x:bool=true; a});",
                Error::Undefined("x".into()),
            ),
            (
                "whisper({const x:bool=true; x} == x);",
                Error::Undefined("x".into()),
            ),
            (
                "whisper(if true {const x:bool=true; x} else {x});",
                Error::Undefined("x".into()),
            ),
            (
                "func f()->bool{if {const x:bool=true; x} {x} else {true}}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func f()->bool{const x:bool=true; x} whisper(x);",
                Error::Undefined("x".into()),
            ),
            (
                "func x()->bool{true} func f()->bool{const x:bool=true; x()}",
                Error::NotCallable("x".into()),
            ),
            (
                "const x:bool=true; func f()->bool{{const x:bool=x; x}}",
                Error::Capture("x".into()),
            ),
            (
                "const x:bool=true; func f()->bool{if true {false} else {const dead:bool=x; true}}",
                Error::Capture("x".into()),
            ),
        ] {
            let errors = check(source).unwrap_err();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].error, error, "{source}");
            let span = errors[0].span;
            assert_eq!(&source[span.start..span.end], "x");
        }
    }

    #[test]
    fn every_local_and_block_result_requires_an_exact_type() {
        use Type::*;
        for (source, part, error) in [
            (
                "func f()->bool{if true{true}else{const dead:int32=int64(1); true}}",
                "int64(1)",
                Error::DeclarationMismatch {
                    expected: Int32,
                    found: Int64,
                },
            ),
            (
                "whisper({const x:bool={const y:int32=int32(1); y}; x});",
                "{const y:int32=int32(1); y}",
                Error::DeclarationMismatch {
                    expected: Bool,
                    found: Int32,
                },
            ),
            (
                "func f()->int32{const x:bool=false; x}",
                "x",
                Error::ReturnMismatch {
                    expected: Int32,
                    found: Bool,
                },
            ),
            (
                "whisper(if true{const a:bool=true; a}else{const b:int32=int32(1); b});",
                "b",
                Error::BranchMismatch {
                    expected: Bool,
                    found: Int32,
                },
            ),
            (
                "func f(x:int64)->int64{x} whisper(f({const y:int32=int32(1); y}));",
                "{const y:int32=int32(1); y}",
                Error::ArgumentMismatch {
                    name: "f".into(),
                    position: 1,
                    expected: Int64,
                    found: Int32,
                },
            ),
        ] {
            let start = source.rfind(part).unwrap();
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

    #[test]
    fn unused_bodies_check_result_dependencies_without_reaching_global_callees() {
        let source = "func id(n:bool)->bool{n}
                      func old(x:bool,y:bool)->bool{
                          const keep:bool=id(x);
                          const first:bool=y;
                          const second:bool={const nested:bool=first; id(nested)};
                          if true {const _unused:bool=false; true} else {keep}
                      }";
        let errors = check(source).unwrap_err();
        let names: Vec<_> = errors
            .iter()
            .map(|d| &source[d.span.start..d.span.end])
            .collect();
        assert_eq!(
            names,
            ["id", "old", "y", "first", "second", "nested", "_unused"]
        );
        assert_eq!(errors[2].error, Error::UnusedParameter("y".into()));
        for d in &errors[3..] {
            let Error::UnusedLocal { name, declaration } = &d.error else {
                panic!("{d:?}")
            };
            let text = &source[declaration.start..declaration.end];
            assert!(text.starts_with(&format!("const {name}:")));
            assert!(text.ends_with(';'));
        }
    }

    #[test]
    fn nested_dead_calls_do_not_hide_live_operands_conditions_or_sibling_arguments() {
        let source = "func dead(v:int32)->int32{v}
                      func add(a:int32,b:int32)->int32{a+b}
                      func left()->int32{int32(1)}
                      func right()->int32{int32(2)}
                      const n:int32=int32(3);
                      const extra:int32=int32(4);
                      const flag:bool=true;
                      whisper(add(left()+n, if flag {
                          const old:int32=dead({const temp:int32=extra; temp});
                          int32(0)
                      } else {const live:int32=right(); live}));";
        let errors = check(source).unwrap_err();
        let names: Vec<_> = errors
            .iter()
            .map(|d| &source[d.span.start..d.span.end])
            .collect();
        assert_eq!(names, ["dead", "extra", "old", "temp"]);
    }

    #[test]
    fn long_local_chains_are_checked_iteratively() {
        let mut source = String::from("whisper({ const x0:bool=true;");
        for n in 1..=10_000 {
            source.push_str(&format!("const x{n}:bool=x{};", n - 1));
        }
        source.push_str("x10000});");
        check(&source).unwrap();
    }

    #[test]
    fn calls_evaluate_arguments_in_caller_scope_left_to_right() {
        use crate::types::Literal::Int32;
        use Op::*;
        let program = check(
            "func sub(a:int32,b:int32)->int32{a-b}
             func flip(a:int32,b:int32)->int32{sub(b,a)}
             whisper(flip(sub(int32(7),int32(2)),int32(9)));",
        )
        .unwrap();
        assert_eq!(program.functions[0].signature.params, [Type::Int32; 2]);
        assert_eq!(
            program.functions[1].ops,
            [Parameter(1), Parameter(0), Call(0)]
        );
        assert_eq!(
            program.ops,
            [
                Literal(Int32(7)),
                Literal(Int32(2)),
                Call(0),
                Literal(Int32(9)),
                Call(1),
                Whisper(Type::Int32)
            ]
        );
    }

    #[test]
    fn parameters_shadow_constants_and_functions_only_inside_their_body() {
        check(
            "const x:bool=true; func f()->bool{true}
               func g(x:int64,f:int64)->int64{x-f}
               whisper(g(int64(1),int64(2))); whisper(f()==x);",
        )
        .unwrap();
        let source = "const x:bool=true; func f()->bool{false}
                      func g(x:bool,f:bool)->bool{x==f} whisper(g(true,false));";
        let errors = check(source).unwrap_err();
        assert_eq!(errors.len(), 2);
        assert!(matches!(errors[0].error, Error::Unused { .. }));
        assert!(matches!(errors[1].error, Error::UnusedFunction { .. }));

        for (source, error) in [
            (
                "func f(x:bool,x:int64)->bool{x}",
                Error::DuplicateParameter("x".into()),
            ),
            (
                "func x()->bool{true} func f(x:bool)->bool{x()}",
                Error::ParameterNotCallable("x".into()),
            ),
            (
                "func f(x:bool)->bool{x} whisper(x);",
                Error::Undefined("x".into()),
            ),
            (
                "func f(x:bool)->bool{x} func g()->bool{f(x)}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "const x:bool=true; func f(a:bool)->bool{a} func g()->bool{f(x)}",
                Error::Capture("x".into()),
            ),
            (
                "func x(a:bool)->bool{x(a)}",
                Error::UndefinedFunction("x".into()),
            ),
            (
                "func f(a:bool)->bool{x(a)} func x(a:bool)->bool{a}",
                Error::UndefinedFunction("x".into()),
            ),
        ] {
            let errors = check(source).unwrap_err();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].error, error, "{source}");
            let span = errors[0].span;
            assert_eq!(&source[span.start..span.end], "x");
        }
    }

    #[test]
    fn unused_bodies_and_unselected_branches_require_exact_arguments() {
        for expected in [Type::Bool, Type::Int32, Type::Int64] {
            for (found, arg) in [
                (Type::Bool, "true"),
                (Type::Int32, "int32(1)"),
                (Type::Int64, "int64(1)"),
            ] {
                let source = format!(
                    "func f(a:bool,b:{expected})->bool{{if a{{true}}else{{b==b}}}}
                     func g()->bool{{if true{{true}}else{{f(false,{arg})}}}}"
                );
                if found == expected {
                    check(&format!("{source} whisper(g());")).unwrap();
                } else {
                    let errors = check(&source).unwrap_err();
                    assert_eq!(errors.len(), 1);
                    assert_eq!(
                        errors[0].error,
                        Error::ArgumentMismatch {
                            name: "f".into(),
                            position: 2,
                            expected,
                            found
                        }
                    );
                    let span = errors[0].span;
                    assert_eq!(&source[span.start..span.end], arg);
                }
            }
        }
        for (args, found) in [("", 0), ("true,false", 2)] {
            let source = format!(
                "func f(x:bool)->bool{{x}} func g()->bool{{if false{{f({args})}}else{{true}}}}"
            );
            let errors = check(&source).unwrap_err();
            assert_eq!(
                errors[0].error,
                Error::ArgumentCount {
                    name: "f".into(),
                    expected: 1,
                    found
                }
            );
            assert_eq!(errors[0].span.start, source.rfind("f(").unwrap());
        }
    }

    #[test]
    fn parameter_usage_counts_reads_in_both_arms_and_in_dead_bodies() {
        let source = "func id(x:bool)->bool{x}
                      func dead(_:bool,a:bool,b:bool,_c:int32)->bool{if false{id(a)}else{b}}
                      func live(x:bool,y:bool)->bool{x} whisper(live(true,false));";
        let errors = check(source).unwrap_err();
        assert_eq!(errors.len(), 5);
        assert!(matches!(errors[0].error, Error::UnusedFunction { .. }));
        assert!(matches!(errors[1].error, Error::UnusedFunction { .. }));
        for (diagnostic, name) in errors[2..].iter().zip(["_", "_c", "y"]) {
            assert_eq!(diagnostic.error, Error::UnusedParameter(name.into()));
            assert_eq!(&source[diagnostic.span.start..diagnostic.span.end], name);
        }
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
        assert_eq!(p.functions[1].signature.result, Type::Int64);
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

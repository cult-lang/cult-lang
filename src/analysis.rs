use crate::diagnostic::{Diagnostic, Error};
use crate::eval::Value;
use crate::parser::{
    Block, Closure, Constant, Expr, ExprKind, FunctionBody, Item, Name, Parameter, Statement,
};
use crate::source::Span;
use crate::types::{Literal, Operator, Signature, Type};
use std::collections::HashMap;
use std::rc::Rc;

/// Checked stack operations. Binary carries the operand type, If the result type.
#[derive(Debug, PartialEq, Eq)]
pub enum Op {
    Literal(Literal),
    Read(u32),
    Parameter(u32),
    Call(u32),
    FunctionRef(u32),
    /// Consumes the arguments followed by the saved target.
    Invoke(Rc<Signature>),
    Binary(Operator, Type),
    If(Type),
    Else,
    End,
    Bind(u32),
    Whisper(Type),
}

#[derive(Debug)]
pub struct Function {
    pub signature: Rc<Signature>,
    pub locals: Vec<Type>,
    pub ops: Vec<Op>,
}

#[derive(Debug)]
pub struct Program {
    pub main: Function,
    pub functions: Vec<Function>,
}

// Declaration IDs are independent of the per-body Wasm slots.
#[derive(Clone)]
enum Binding {
    Global(usize, Span),
    Local(u32, Type, Span),
    Parameter(u32, Type),
    Capture(u32, Type),
    Closure,
    Function(u32, Span),
    Main,
}

struct Declaration<'a> {
    name: Name<'a>,
    binding: Binding,
    dependencies: Vec<usize>,
}

#[derive(Default)]
struct Body {
    global_initializer: bool,
    parameter_count: u32,
    locals: Vec<Type>,
    ops: Vec<Op>,
}

impl Body {
    fn function(signature: &Signature) -> Self {
        Self {
            parameter_count: signature.inputs().count() as u32,
            ..Self::default()
        }
    }

    fn slot(&mut self, ty: &Type, span: Span) -> Result<u32, Diagnostic> {
        let slot = self.locals.len() as u32;
        // Wasm engines count parameters towards the local limit. Folded
        // initializers have no Wasm frame and use the evaluator's budget.
        if !self.global_initializer && self.parameter_count + slot + ty.width() > 50_000 {
            return Err(Diagnostic {
                span,
                error: Error::LayoutLimit,
            });
        }
        self.locals.extend(ty.components().cloned());
        Ok(slot)
    }

    fn store(&mut self, slot: u32, ty: &Type) {
        // Pop the last component first. Reads always use source order.
        self.ops
            .extend((slot..slot + ty.width()).rev().map(Op::Bind));
    }
}

struct Analyzer<'a> {
    scopes: Vec<HashMap<&'a str, usize>>,
    // Scopes strictly between file scope and this index need explicit captures.
    closure_scope: usize,
    declarations: Vec<Declaration<'a>>,
    functions: Vec<Function>,
    main: Option<(usize, Function)>,
    globals: Vec<(Type, Vec<Value>)>,
    fuel: usize,
}

pub fn analyze(items: &[Item]) -> Result<Program, Vec<Diagnostic>> {
    let mut analyzer = Analyzer {
        scopes: vec![HashMap::new()],
        closure_scope: 0,
        declarations: Vec::new(),
        functions: Vec::new(),
        main: None,
        globals: Vec::new(),
        fuel: crate::eval::BUDGET,
    };
    for item in items {
        analyzer.item(item).map_err(|e| vec![e])?;
    }
    let Some((root, main)) = analyzer.main else {
        return Err(vec![Diagnostic {
            span: Span { start: 0, end: 0 },
            error: Error::MissingMain,
        }]);
    };
    let errors = unused(&analyzer.declarations, &analyzer.functions, root);
    if errors.is_empty() {
        Ok(Program {
            main,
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
    follow: impl Fn(&Binding) -> bool,
) {
    while let Some(id) = pending.pop() {
        let decl = &declarations[id];
        if !used[id] && follow(&decl.binding) {
            used[id] = true;
            pending.extend(&decl.dependencies);
        }
    }
}

fn unused(declarations: &[Declaration], functions: &[Function], root: usize) -> Vec<Diagnostic> {
    let mut used = vec![false; declarations.len()];
    mark_used(declarations, &mut used, vec![root], |_| true);

    // Check dead bodies relative to their own result or statements. Follow
    // local chains without making their globals or callees live.
    let mut results = Vec::new();
    for (decl, &live) in declarations.iter().zip(&used) {
        if !live && matches!(decl.binding, Binding::Function(..) | Binding::Closure) {
            results.extend(&decl.dependencies);
        }
    }
    mark_used(declarations, &mut used, results, |binding| {
        matches!(
            binding,
            Binding::Local(..) | Binding::Parameter(..) | Binding::Capture(..)
        )
    });

    let mut errors = Vec::new();
    for (decl, live) in declarations.iter().zip(used) {
        if live {
            continue;
        }
        let name = decl.name.text.into();
        let error = match decl.binding {
            Binding::Global(_, declaration) => Error::Unused { name, declaration },
            Binding::Local(_, _, declaration) => Error::UnusedLocal { name, declaration },
            Binding::Function(i, _) if functions[i as usize].signature.result.is_none() => {
                Error::UnusedUnitFunction(name)
            }
            Binding::Function(_, declaration) => Error::UnusedFunction { name, declaration },
            Binding::Parameter(..) => Error::UnusedParameter(name),
            Binding::Capture(..) => Error::UnusedCapture(name),
            Binding::Closure => continue,
            Binding::Main => unreachable!("main is the usage root"),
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
                    Binding::Capture(..) => Error::DuplicateCapture(name.text.into()),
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

    fn item(&mut self, item: &Item<'a>) -> Result<(), Diagnostic> {
        match item {
            Item::Const(c) => {
                let id = self.declare(c.name, Binding::Global(self.globals.len(), c.span))?;
                let mut body = Body {
                    global_initializer: true,
                    ..Body::default()
                };
                let deps = self.initializer(c, &mut body)?;
                let value = crate::eval::evaluate(
                    &body.ops,
                    body.locals.len(),
                    &self.functions,
                    &mut self.fuel,
                )
                .ok_or(Diagnostic {
                    span: c.value.span,
                    error: Error::GlobalLimit,
                })?;
                self.globals.push((c.ty.clone(), value));
                self.bind(id, deps);
            }
            Item::Function {
                name,
                params,
                body,
                span,
            } => {
                let binding = if name.text == "main" {
                    if self.main.is_some() {
                        return Err(Diagnostic {
                            span: name.span,
                            error: Error::DuplicateMain,
                        });
                    }
                    Binding::Main
                } else {
                    Binding::Function(self.functions.len() as u32, *span)
                };
                let is_main = matches!(binding, Binding::Main);
                let id = self.declare(*name, binding)?;
                let result = match body {
                    FunctionBody::Pure(ty, _) => Some(ty.clone()),
                    FunctionBody::Unit(_) => None,
                };
                let signature = self.parameters(&[], params, result)?;
                let index = (!is_main).then(|| self.reserve(signature.clone()));
                let mut code = Body::function(&signature);
                let mut deps = Vec::new();
                self.function_body(body, &mut code, &mut deps)?;
                self.scopes.pop();
                if let Some(i) = index {
                    self.finish(i, code);
                } else {
                    self.main = Some((
                        id,
                        Function {
                            signature,
                            locals: code.locals,
                            ops: code.ops,
                        },
                    ));
                }
                self.bind(id, deps);
            }
        }
        Ok(())
    }

    // Reserve before descending into a body: nested lifts append their own
    // functions, but references already emitted must keep their original IDs.
    fn reserve(&mut self, signature: Rc<Signature>) -> u32 {
        let i = self.functions.len() as u32;
        self.functions.push(Function {
            signature,
            locals: Vec::new(),
            ops: Vec::new(),
        });
        i
    }

    fn finish(&mut self, i: u32, body: Body) {
        let function = &mut self.functions[i as usize];
        function.locals = body.locals;
        function.ops = body.ops;
    }

    fn parameters(
        &mut self,
        captures: &[Parameter<'a>],
        params: &[Parameter<'a>],
        result: Option<Type>,
    ) -> Result<Rc<Signature>, Diagnostic> {
        self.scopes.push(HashMap::new());
        let mut index = 0;
        for (position, param) in captures.iter().chain(params).enumerate() {
            let binding = if position < captures.len() {
                Binding::Capture(index, param.ty.clone())
            } else {
                Binding::Parameter(index, param.ty.clone())
            };
            index += param.ty.width();
            if index > Signature::MAX_INPUTS {
                return Err(Diagnostic {
                    span: param.name.span,
                    error: Error::LayoutLimit,
                });
            }
            let id = self.declare(param.name, binding)?;
            self.bind(id, Vec::new());
        }
        Ok(Rc::new(Signature {
            captures: captures.iter().map(|p| p.ty.clone()).collect(),
            params: params.iter().map(|p| p.ty.clone()).collect(),
            result,
        }))
    }

    fn pure_body(
        &mut self,
        ty: &Type,
        block: &Block<'a>,
        body: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<(), Diagnostic> {
        let found = self.block_contents(block, body, deps)?;
        if found != *ty {
            return Err(Diagnostic {
                span: block.result.span,
                error: Error::ReturnMismatch {
                    expected: ty.clone(),
                    found,
                },
            });
        }
        Ok(())
    }

    fn function_body(
        &mut self,
        source: &FunctionBody<'a>,
        body: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<(), Diagnostic> {
        match source {
            FunctionBody::Pure(ty, block) => self.pure_body(ty, block, body, deps),
            FunctionBody::Unit(statements) => {
                for statement in statements {
                    match statement {
                        Statement::Const(c) => self.local(c, body)?,
                        Statement::Whisper(value) => {
                            let ty = self.resolve(value, body, deps)?;
                            if matches!(ty, Type::Func(_)) {
                                return Err(Diagnostic {
                                    span: value.span,
                                    error: Error::WhisperRelic,
                                });
                            }
                            body.ops.push(Op::Whisper(ty));
                        }
                        Statement::Call(name, args) => {
                            if self.call(*name, args, body, deps)?.is_some() {
                                return Err(Diagnostic {
                                    span: name.span,
                                    error: Error::DiscardedResult,
                                });
                            }
                        }
                    }
                }
                Ok(())
            }
        }
    }

    fn local(&mut self, c: &Constant<'a>, body: &mut Body) -> Result<(), Diagnostic> {
        let slot = body.slot(&c.ty, c.name.span)?;
        let id = self.declare(c.name, Binding::Local(slot, c.ty.clone(), c.span))?;
        let deps = self.initializer(c, body)?;
        body.store(slot, &c.ty);
        self.bind(id, deps);
        Ok(())
    }

    fn initializer(&mut self, c: &Constant<'a>, body: &mut Body) -> Result<Vec<usize>, Diagnostic> {
        // Only a read of this constant connects its initializer to a consumer.
        let mut deps = Vec::new();
        let found = self.resolve(&c.value, body, &mut deps)?;
        if found != c.ty {
            return Err(Diagnostic {
                span: c.value.span,
                error: Error::DeclarationMismatch {
                    expected: c.ty.clone(),
                    found,
                },
            });
        }
        Ok(deps)
    }

    fn block_contents(
        &mut self,
        block: &Block<'a>,
        body: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<Type, Diagnostic> {
        for local in &block.locals {
            self.local(local, body)?;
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

    fn lookup(&self, name: Name, deps: &mut Vec<usize>) -> Result<Option<Binding>, Diagnostic> {
        let Some((level, id)) = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(level, scope)| scope.get(name.text).map(|&id| (level, id)))
        else {
            // Diagnose uses of the entry point even inside its own body.
            return Ok((name.text == "main").then_some(Binding::Main));
        };
        if level != 0 && level < self.closure_scope {
            return Err(Diagnostic {
                span: name.span,
                error: Error::CaptureRequired(name.text.into()),
            });
        }
        deps.push(id);
        Ok(Some(self.declarations[id].binding.clone()))
    }

    fn closure(
        &mut self,
        closure: &Closure<'a>,
        span: Span,
        outer: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<Type, Diagnostic> {
        // The expression depends on the outer reads and on the lifted body.
        // The body's own usage root has no edges back through its captures.
        let id = self.declare(
            Name {
                text: "closure",
                span,
            },
            Binding::Closure,
        )?;
        deps.push(id);
        let mut reads = Vec::new();
        for capture in &closure.captures {
            let name = capture.name;
            let (op, found) = match self.lookup(name, deps)? {
                Some(Binding::Parameter(i, ty) | Binding::Capture(i, ty)) => (Op::Parameter(i), ty),
                Some(Binding::Local(i, ty, _)) => (Op::Read(i), ty),
                _ => {
                    return Err(Diagnostic {
                        span: name.span,
                        error: Error::InvalidCapture(name.text.into()),
                    });
                }
            };
            if !found.captures().is_empty() {
                return Err(Diagnostic {
                    span: name.span,
                    error: Error::CaptureClosure,
                });
            }
            if found != capture.ty {
                return Err(Diagnostic {
                    span: name.span,
                    error: Error::CaptureMismatch {
                        name: name.text.into(),
                        expected: capture.ty.clone(),
                        found,
                    },
                });
            }
            reads.push(op);
        }
        let previous = self.closure_scope;
        self.closure_scope = self.scopes.len();
        let signature = self.parameters(
            &closure.captures,
            &closure.params,
            Some(closure.result.clone()),
        )?;
        let i = self.reserve(signature.clone());
        let mut code = Body::function(&signature);
        let mut body_deps = Vec::new();
        self.pure_body(&closure.result, &closure.body, &mut code, &mut body_deps)?;
        self.scopes.pop();
        self.closure_scope = previous;
        self.declarations[id].dependencies = body_deps;
        self.finish(i, code);
        outer.ops.push(Op::FunctionRef(i));
        outer.ops.extend(reads);
        Ok(Type::Func(signature))
    }

    fn call(
        &mut self,
        name: Name,
        args: &[Expr<'a>],
        body: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<Option<Type>, Diagnostic> {
        let error = |error| Diagnostic {
            span: name.span,
            error,
        };
        if name.text == "invoke" {
            let Some((target, args)) = args.split_first() else {
                return Err(error(Error::MissingTarget));
            };
            let ty = self.resolve(target, body, deps)?;
            let Type::Func(sig) = ty else {
                return Err(Diagnostic {
                    span: target.span,
                    error: Error::InvalidTarget(ty),
                });
            };
            // call_indirect takes the table index last. A distinct slot keeps
            // the target safe across nested invokes in the arguments.
            let saved = if args.is_empty() && sig.captures.is_empty() {
                None
            } else {
                let target_ty = Type::Func(sig.clone());
                let slot = body.slot(&target_ty, target.span)?;
                body.store(slot, &target_ty);
                body.ops
                    .extend((slot + 1..slot + target_ty.width()).map(Op::Read));
                Some(slot)
            };
            self.arguments(name, args, &sig, body, deps)?;
            if let Some(slot) = saved {
                body.ops.push(Op::Read(slot));
            }
            let result = sig.result.clone();
            body.ops.push(Op::Invoke(sig));
            return Ok(result);
        }
        let callee = match self.lookup(name, deps)? {
            Some(Binding::Function(i, _)) => i,
            Some(
                Binding::Parameter(_, Type::Func(_))
                | Binding::Capture(_, Type::Func(_))
                | Binding::Local(_, Type::Func(_), _),
            ) => {
                return Err(error(Error::DirectRelicCall));
            }
            Some(Binding::Global(i, _)) if matches!(self.globals[i].0, Type::Func(_)) => {
                return Err(error(Error::DirectRelicCall));
            }
            Some(Binding::Parameter(..) | Binding::Capture(..)) => {
                return Err(error(Error::ParameterNotCallable(name.text.into())));
            }
            Some(Binding::Local(..) | Binding::Global(..)) => {
                return Err(error(Error::NotCallable(name.text.into())));
            }
            Some(Binding::Main) => return Err(error(Error::MainCall)),
            Some(Binding::Closure) => unreachable!("anonymous body"),
            None => return Err(error(Error::UndefinedFunction(name.text.into()))),
        };
        let sig = self.functions[callee as usize].signature.clone();
        self.arguments(name, args, &sig, body, deps)?;
        body.ops.push(Op::Call(callee));
        Ok(sig.result.clone())
    }

    fn arguments(
        &mut self,
        name: Name,
        args: &[Expr<'a>],
        sig: &Signature,
        body: &mut Body,
        deps: &mut Vec<usize>,
    ) -> Result<(), Diagnostic> {
        let count = sig.params.len();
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
        for (i, (arg, expected)) in args.iter().zip(&sig.params).enumerate() {
            let found = self.resolve(arg, body, deps)?;
            if found != *expected {
                return Err(Diagnostic {
                    span: arg.span,
                    error: Error::ArgumentMismatch {
                        name: name.text.into(),
                        position: i + 1,
                        expected: expected.clone(),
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
            ExprKind::Closure(closure) => self.closure(closure, expr.span, body, deps),
            ExprKind::Literal(value) => {
                body.ops.push(Op::Literal(*value));
                Ok(value.ty())
            }
            ExprKind::Name(name) => {
                let error = |kind: fn(String) -> Error| Diagnostic {
                    span: name.span,
                    error: kind(name.text.into()),
                };
                let ty = match self.lookup(*name, deps)? {
                    Some(Binding::Parameter(i, ty) | Binding::Capture(i, ty)) => {
                        body.ops.extend((i..i + ty.width()).map(Op::Parameter));
                        ty
                    }
                    Some(Binding::Local(i, ty, _)) => {
                        body.ops.extend((i..i + ty.width()).map(Op::Read));
                        ty
                    }
                    Some(Binding::Global(i, _)) => {
                        let (ty, values) = &self.globals[i];
                        body.ops.extend(values.iter().map(|&v| match v {
                            Value::Scalar(v) => Op::Literal(v),
                            Value::Function(i) => Op::FunctionRef(i),
                        }));
                        ty.clone()
                    }
                    Some(Binding::Function(i, _)) => {
                        let sig = &self.functions[i as usize].signature;
                        if sig.result.is_none() {
                            return Err(error(Error::UnitReference));
                        }
                        body.ops.push(Op::FunctionRef(i));
                        Type::Func(sig.clone())
                    }
                    Some(Binding::Closure) => unreachable!("anonymous body"),
                    Some(Binding::Main) => {
                        return Err(Diagnostic {
                            span: name.span,
                            error: Error::MainReference,
                        });
                    }
                    None if body.global_initializer => return Err(error(Error::Undefined)),
                    None => return Err(error(Error::UndefinedParameter)),
                };
                Ok(ty)
            }
            ExprKind::Call(name, args) => self.call(*name, args, body, deps)?.ok_or(Diagnostic {
                span: name.span,
                error: if body.global_initializer {
                    Error::GlobalEffect
                } else {
                    Error::StatementInExpression
                },
            }),
            ExprKind::Block(block) => self.child_block(block, body, deps),
            ExprKind::Neg(value) => {
                // Reserve the left operand for 0 - value until we know its width.
                let zero = body.ops.len();
                body.ops.push(Op::Literal(Literal::Int32(0)));
                let ty = self.resolve(value, body, deps)?;
                if ty == Type::Int64 {
                    body.ops[zero] = Op::Literal(Literal::Int64(0));
                }
                let result = Self::operator_result(Operator::Sub, &ty, value.span)?;
                body.ops.push(Op::Binary(Operator::Sub, ty));
                Ok(result)
            }
            ExprKind::Chain(first, rest) => {
                let ty = self.resolve(first, body, deps)?;
                for (op, rhs) in rest {
                    self.binary(first, ty.clone(), *op, rhs, body, deps)?;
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
                body.ops[header] = Op::If(expected.clone());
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

    fn operator_result(op: Operator, ty: &Type, span: Span) -> Result<Type, Diagnostic> {
        op.result(ty).ok_or(Diagnostic {
            span,
            error: if matches!(ty, Type::Func(_)) {
                Error::RelicOperand
            } else {
                Error::ExpectedInteger
            },
        })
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
        let result = Self::operator_result(op, &expected, left.span)?;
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
    fn closure_invocation_orders_hidden_inputs_before_arguments_and_slot() {
        use Op::*;
        let p = check(
            "func make(x:int32)->closure(int32)func(int32,int32)->int32{
                closure(x:int32)func(a:int32,b:int32)->int32{x+a-b}
             }
             func first()->int32{int32(8)}
             func second()->int32{int32(3)}
             func main()->unit{whisper(invoke(make(int32(2)),first(),second()));}",
        )
        .unwrap();
        assert_eq!(p.functions[0].ops, [FunctionRef(1), Parameter(0)]);
        let lifted = &p.functions[1];
        assert_eq!(
            lifted.ops,
            [
                Parameter(0),
                Parameter(1),
                Binary(Operator::Add, Type::Int32),
                Parameter(2),
                Binary(Operator::Sub, Type::Int32)
            ]
        );
        assert_eq!(
            p.main.ops,
            [
                Literal(crate::types::Literal::Int32(2)),
                Call(0),
                Bind(1),
                Bind(0),
                Read(1),
                Call(2),
                Call(3),
                Read(0),
                Invoke(lifted.signature.clone()),
                Whisper(Type::Int32)
            ]
        );
    }

    #[test]
    fn captures_resolve_only_in_the_enclosing_frame_and_respect_shadowing() {
        use Error::*;
        for (literal, error, token) in [
            (
                "closure(x:bool)func()->bool{y}",
                CaptureRequired("y".into()),
                "y",
            ),
            (
                "closure(x:bool)func()->bool{f()}",
                CaptureRequired("f".into()),
                "f",
            ),
            (
                "closure(x:bool)func()->bool{invoke(closure(y:bool)func()->bool{y})}",
                CaptureRequired("y".into()),
                "y",
            ),
            (
                "closure(x:bool,x:bool)func()->bool{x}",
                DuplicateCapture("x".into()),
                "x",
            ),
            (
                "closure(x:bool)func(x:bool)->bool{x}",
                DuplicateParameter("x".into()),
                "x",
            ),
            (
                "closure(x:bool)func()->bool{const x:bool=x;x}",
                Duplicate("x".into()),
                "x",
            ),
            (
                "closure(x:int32)func()->int32{x}",
                CaptureMismatch {
                    name: "x".into(),
                    expected: Type::Int32,
                    found: Type::Bool,
                },
                "x",
            ),
            (
                "closure(global:bool)func()->bool{global}",
                InvalidCapture("global".into()),
                "global",
            ),
            (
                "closure(named:func()->bool)func()->bool{invoke(named)}",
                InvalidCapture("named".into()),
                "named",
            ),
            (
                "closure(gone:bool)func()->bool{gone}",
                InvalidCapture("gone".into()),
                "gone",
            ),
            (
                "closure(x:bool)func()->bool{int32(1)}",
                ReturnMismatch {
                    expected: Type::Bool,
                    found: Type::Int32,
                },
                "int32(1)",
            ),
            (
                "closure(x:bool)func()->bool{effect()}",
                StatementInExpression,
                "effect",
            ),
            (
                "closure(f:func()->bool)func()->bool{f()}",
                DirectRelicCall,
                "f",
            ),
            (
                "closure(x:bool)func()->bool{future()}",
                UndefinedFunction("future".into()),
                "future",
            ),
        ] {
            let src = format!(
                "const global:bool=true; const y:bool=false; func named()->bool{{true}}
                func effect()->unit{{}} func f()->bool{{true}}
                func test(x:bool)->bool{{
                    const y:bool={{const gone:bool=false;gone}};
                    const f:func()->bool=named;
                    invoke({literal})
                }} func future()->bool{{true}} func main()->unit{{}}"
            );
            let d = &check(&src).unwrap_err()[0];
            assert_eq!(d.error, error, "{literal}");
            assert_eq!(&src[d.span.start..d.span.end], token, "{literal}");
        }
    }

    #[test]
    fn dead_closures_check_their_own_results_without_reviving_outer_dependencies() {
        let src = "const flag:bool=true;
                   func helper()->bool{flag}
                   func target()->bool{true}
                   func run(p:bool)->bool{
                       const f:func()->bool=target;
                       const dead:closure(func()->bool,bool)func(bool)->bool=
                           closure(f:func()->bool,p:bool)func(arg:bool)->bool{
                               const kept:bool=invoke(f)==helper();
                               const unused:bool=p==arg;
                               kept
                           };
                       true
                   }
                   func main()->unit{whisper(run(true));}";
        let errors = check(src).unwrap_err();
        let names: Vec<_> = errors
            .iter()
            .map(|d| &src[d.span.start..d.span.end])
            .collect();
        assert_eq!(
            names,
            [
                "flag", "helper", "target", "p", "f", "dead", "p", "arg", "unused"
            ]
        );
        assert_eq!(errors[3].error, Error::UnusedParameter("p".into()));
        assert_eq!(errors[6].error, Error::UnusedCapture("p".into()));
        assert_eq!(errors[7].error, Error::UnusedParameter("arg".into()));
    }

    #[test]
    fn closure_layout_limits_count_physical_parameters_and_scratch_locals() {
        let captures = vec!["bool"; 256].join(",");
        let ty = format!("closure({captures})func()->bool");
        let src = format!("func f(a:{ty},b:{ty},c:{ty},d:{ty})->bool{{true}}");
        assert_eq!(check(&src).unwrap_err()[0].error, Error::LayoutLimit);
        let src = format!(
            "func f(a:{ty})->unit{{{}}}",
            "whisper(invoke(a));".repeat(194)
        );
        assert_eq!(check(&src).unwrap_err()[0].error, Error::LayoutLimit);
    }

    #[test]
    fn invoke_evaluates_target_then_arguments_once_and_preserves_nested_targets() {
        use Op::*;
        let p = check(
            "func sub(a:int32,b:int32)->int32{a-b}
             func pick()->func(int32,int32)->int32{sub}
             func first()->int32{int32(8)}
             func second()->int32{int32(3)}
             func third()->int32{int32(1)}
             func main()->unit{whisper(invoke(pick(),first(),invoke(sub,second(),third())));}",
        )
        .unwrap();
        let sig = &p.functions[0].signature;
        assert_eq!(p.main.locals, vec![Type::Func(sig.clone()); 2]);
        assert_eq!(p.functions[1].ops, [FunctionRef(0)]);
        assert_eq!(
            p.main.ops,
            [
                Call(1),
                Bind(0),
                Call(2),
                FunctionRef(0),
                Bind(1),
                Call(3),
                Call(4),
                Read(1),
                Invoke(sig.clone()),
                Read(0),
                Invoke(sig.clone()),
                Whisper(Type::Int32)
            ]
        );
    }

    #[test]
    fn references_obey_scope_and_pure_value_rules_even_in_dead_code() {
        use Error::*;
        let prefix = "func id(x:bool)->bool{x} const f:func(bool)->bool=id; ";
        for (tail, error) in [
            ("func g()->bool{f(true)}", DirectRelicCall),
            ("func g(f:func(bool)->bool)->bool{f(true)}", DirectRelicCall),
            (
                "func g()->bool{const id:func(bool)->bool=id;id(true)}",
                DirectRelicCall,
            ),
            (
                "func g()->bool{if true{true}else{invoke(false)}}",
                InvalidTarget(Type::Bool),
            ),
            ("func g()->bool{invoke()}", MissingTarget),
            (
                "func g()->bool{invoke(id)}",
                ArgumentCount {
                    name: "invoke".into(),
                    expected: 1,
                    found: 0,
                },
            ),
            (
                "func g()->bool{invoke(f,true,false)}",
                ArgumentCount {
                    name: "invoke".into(),
                    expected: 1,
                    found: 2,
                },
            ),
            (
                "func g()->bool{invoke(f,int32(1))}",
                ArgumentMismatch {
                    name: "invoke".into(),
                    position: 1,
                    expected: Type::Bool,
                    found: Type::Int32,
                },
            ),
            ("func g()->bool{invoke(g)}", UndefinedParameter("g".into())),
            (
                "func g()->bool{invoke(h)} func h()->bool{true}",
                UndefinedParameter("h".into()),
            ),
            ("func g()->unit{invoke(f,true);}", DiscardedResult),
            ("func g()->unit{whisper(f);}", WhisperRelic),
            ("func g()->bool{f==id}", RelicOperand),
            ("func g()->bool{-id}", RelicOperand),
            ("func g()->bool{f+id}", RelicOperand),
            (
                "func g()->unit{} const x:bool=invoke(g);",
                UnitReference("g".into()),
            ),
            ("func main()->unit{whisper(invoke(main));}", MainReference),
            (
                "func main()->unit{} const x:bool=invoke(main);",
                MainReference,
            ),
        ] {
            assert_eq!(
                check(&format!("{prefix}{tail}")).unwrap_err()[0].error,
                error,
                "{tail}"
            );
        }
    }

    #[test]
    fn nested_signatures_must_match_in_returns_and_direct_arguments() {
        let source = "func b(x:bool)->bool{x}
                      func get()->func(bool)->bool{b}
                      func take(make:func()->func(int32)->int32)->int32{invoke(invoke(make),int32(0))}";
        for (tail, part) in [
            ("func wrong()->func()->func(int32)->int32{get}", "get"),
            ("func main()->unit{whisper(take(get));}", "get"),
        ] {
            let source = format!("{source}{tail}");
            let errors = check(&source).unwrap_err();
            let d = &errors[0];
            assert_eq!(&source[d.span.start..d.span.end], part);
            let (Error::ReturnMismatch { expected, found }
            | Error::ArgumentMismatch {
                expected, found, ..
            }) = &d.error
            else {
                panic!("{d:?}");
            };
            assert_eq!(expected.to_string(), "func() -> func(int32) -> int32");
            assert_eq!(found.to_string(), "func() -> func(bool) -> bool");
        }
    }

    #[test]
    fn unit_statements_use_exact_signatures_and_prior_declarations() {
        use Error::*;
        for (source, error) in [
            (
                "func main()->unit{later();} func later()->unit{}",
                UndefinedFunction("later".into()),
            ),
            (
                "func u()->unit{u();} func main()->unit{}",
                UndefinedFunction("u".into()),
            ),
            (
                "func u()->unit{} func main()->unit{const u:bool=true;u();}",
                NotCallable("u".into()),
            ),
            (
                "func u()->unit{} func f(u:bool)->unit{u();} func main()->unit{}",
                ParameterNotCallable("u".into()),
            ),
            (
                "func u()->unit{} func main()->unit{whisper(u);}",
                UnitReference("u".into()),
            ),
            (
                "func u()->unit{} func main()->unit{whisper(u());}",
                StatementInExpression,
            ),
            (
                "func u()->unit{} func f()->bool{u()} func main()->unit{}",
                StatementInExpression,
            ),
            (
                "func u()->unit{} func main()->unit{const v:bool=u();}",
                StatementInExpression,
            ),
            (
                "func u()->unit{} func main()->unit{whisper(if true{false}else{u()});}",
                StatementInExpression,
            ),
            (
                "func u()->unit{} const v:bool={const x:bool=u(); x}; func main()->unit{}",
                GlobalEffect,
            ),
            (
                "func f()->bool{true} func main()->unit{f();}",
                DiscardedResult,
            ),
            (
                "func u()->unit{whisper(missing);} func main()->unit{}",
                UndefinedParameter("missing".into()),
            ),
            (
                "func u()->unit{whisper(later);} const later:bool=true; func main()->unit{}",
                UndefinedParameter("later".into()),
            ),
            (
                "func u(n:bool)->unit{whisper(n);} func main()->unit{u();}",
                ArgumentCount {
                    name: "u".into(),
                    expected: 1,
                    found: 0,
                },
            ),
            (
                "func u(n:bool)->unit{whisper(n);} func main()->unit{u(int32(1));}",
                ArgumentMismatch {
                    name: "u".into(),
                    position: 1,
                    expected: Type::Bool,
                    found: Type::Int32,
                },
            ),
            (
                "func u(n:bool)->unit{const n:bool=n;whisper(n);} func main()->unit{}",
                Duplicate("n".into()),
            ),
        ] {
            assert_eq!(check(source).unwrap_err()[0].error, error, "{source}");
        }
    }

    #[test]
    fn only_main_reaches_globals_and_functions_through_unit_statements() {
        let source = "const dead:bool=true;
                      const live:bool=false;
                      func scalar()->bool{dead}
                      func print(x:bool)->unit{whisper(x);}
                      func unused(x:bool,y:bool)->unit{
                          const kept:bool=scalar()==x;
                          const gone:bool=y;
                          print(kept);
                      }
                      func show(n:bool)->unit{whisper(n);}
                      func main()->unit{const n:bool=live;show(n);}";
        let errors = check(source).unwrap_err();
        let names: Vec<_> = errors
            .iter()
            .map(|d| &source[d.span.start..d.span.end])
            .collect();
        assert_eq!(names, ["dead", "scalar", "print", "unused", "y", "gone"]);
        assert_eq!(errors[2].error, Error::UnusedUnitFunction("print".into()));
        assert_eq!(errors[4].error, Error::UnusedParameter("y".into()));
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
             func main()->unit{whisper(f(int32(4)));
             whisper({const value:bool=value; const pick:bool=pick(); value==pick});}",
        )
        .unwrap();
        assert_eq!(p.functions[1].locals, vec![Type::Int32; 3]);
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
                "func main()->unit{whisper({const x:bool=true; const x:bool=x; x});}",
                Error::Duplicate("x".into()),
            ),
            (
                "func main()->unit{whisper({const x:bool=x; x});}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func main()->unit{whisper({const a:bool=x; const x:bool=true; a});}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func main()->unit{whisper({const x:bool=true; x} == x);}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func main()->unit{whisper(if true {const x:bool=true; x} else {x});}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func f()->bool{if {const x:bool=true; x} {x} else {true}}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func f()->bool{const x:bool=true; x} func main()->unit{whisper(x);}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func x()->bool{true} func f()->bool{const x:bool=true; x()}",
                Error::NotCallable("x".into()),
            ),
            (
                "func f()->bool{{const x:bool=x; x}} const x:bool=true;",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func f()->bool{if true {false} else {const dead:bool=x; true}} const x:bool=true;",
                Error::UndefinedParameter("x".into()),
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
                "func main()->unit{whisper({const x:bool={const y:int32=int32(1); y}; x});}",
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
                "func main()->unit{whisper(if true{const a:bool=true; a}else{const b:int32=int32(1); b});}",
                "b",
                Error::BranchMismatch {
                    expected: Bool,
                    found: Int32,
                },
            ),
            (
                "func f(x:int64)->int64{x} func main()->unit{whisper(f({const y:int32=int32(1); y}));}",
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
                      } func main()->unit{}";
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
                      func main()->unit{whisper(add(left()+n, if flag {
                          const old:int32=dead({const temp:int32=extra; temp});
                          int32(0)
                      } else {const live:int32=right(); live}));}";
        let errors = check(source).unwrap_err();
        let names: Vec<_> = errors
            .iter()
            .map(|d| &source[d.span.start..d.span.end])
            .collect();
        assert_eq!(names, ["dead", "extra", "old", "temp"]);
    }

    #[test]
    fn long_local_chains_are_checked_iteratively() {
        let mut source = String::from("func main()->unit{whisper({ const x0:bool=true;");
        for n in 1..=10_000 {
            source.push_str(&format!("const x{n}:bool=x{};", n - 1));
        }
        source.push_str("x10000});}");
        check(&source).unwrap();
    }

    #[test]
    fn calls_evaluate_arguments_in_caller_scope_left_to_right() {
        use crate::types::Literal::Int32;
        use Op::*;
        let program = check(
            "func sub(a:int32,b:int32)->int32{a-b}
             func flip(a:int32,b:int32)->int32{sub(b,a)}
             func main()->unit{whisper(flip(sub(int32(7),int32(2)),int32(9)));}",
        )
        .unwrap();
        assert_eq!(program.functions[0].signature.params, vec![Type::Int32; 2]);
        assert_eq!(
            program.functions[1].ops,
            [Parameter(1), Parameter(0), Call(0)]
        );
        assert_eq!(
            program.main.ops,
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
               func main()->unit{whisper(g(int64(1),int64(2))); whisper(f()==x);}",
        )
        .unwrap();
        let source = "const x:bool=true; func f()->bool{false}
                      func g(x:bool,f:bool)->bool{x==f} func main()->unit{whisper(g(true,false));}";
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
                "func f(x:bool)->bool{x} func main()->unit{whisper(x);}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func f(x:bool)->bool{x} func g()->bool{f(x)}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func f(a:bool)->bool{a} func g()->bool{f(x)} const x:bool=true;",
                Error::UndefinedParameter("x".into()),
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
                    check(&format!("{source} func main()->unit{{whisper(g());}}")).unwrap();
                } else {
                    let errors = check(&source).unwrap_err();
                    assert_eq!(errors.len(), 1);
                    assert_eq!(
                        errors[0].error,
                        Error::ArgumentMismatch {
                            name: "f".into(),
                            position: 2,
                            expected: expected.clone(),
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
                      func live(x:bool,y:bool)->bool{x} func main()->unit{whisper(live(true,false));}";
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
             func next() -> int64 { first() + first() }
             func main()->unit{
             const a: int64 = first();
             const b: int64 = next() - a;
             whisper(b);}",
        )
        .unwrap();
        assert_eq!(p.main.locals, vec![Type::Int64; 2]);
        assert_eq!(p.functions.len(), 2);
        assert_eq!(p.functions[1].signature.result, Some(Type::Int64));
        assert_eq!(
            p.functions[1].ops,
            [Call(0), Call(0), Binary(Operator::Add, Type::Int64)]
        );
        assert_eq!(
            p.main.ops,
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
    fn only_previous_functions_and_globals_are_visible() {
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
                "const f:bool=true; func main()->unit{whisper(f());}",
                Error::NotCallable("f".into()),
            ),
            (
                "func f()->bool{true} func main()->unit{whisper(f);}",
                Error::WhisperRelic,
            ),
            (
                "func g()->bool{if true {false} else {f}} const f:bool=true;",
                Error::UndefinedParameter("f".into()),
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
                    check(&format!("{source} func main()->unit{{whisper(g());}}")).unwrap();
                } else {
                    let errors = check(&source).unwrap_err();
                    assert_eq!(errors.len(), 1);
                    assert_eq!(
                        errors[0].error,
                        Error::ReturnMismatch {
                            expected,
                            found: found.clone()
                        }
                    );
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
                      func _other()->bool{yes()} const b:bool=both(); func main()->unit{whisper(b);}";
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
        let p = check(
            "func main()->unit{const x:int32=int32(1); const y:int32=x+int32(1); whisper(y-x);}",
        )
        .unwrap();
        assert_eq!(p.main.locals, [Type::Int32, Type::Int32]);
        assert_eq!(
            p.main.ops,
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
        let p =
            check("func main()->unit{const n:int64=int64(7); whisper(-(n-int64(2)));}").unwrap();
        assert_eq!(
            p.main.ops,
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
        for (source, start, error) in [
            (
                "func main()->unit{whisper(x);}",
                26,
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func main()->unit{whisper(x);} const x:bool=true;",
                26,
                Error::UndefinedParameter("x".into()),
            ),
            ("const x:bool=x;", 13, Error::Undefined("x".into())),
        ] {
            assert_eq!(
                check(source).unwrap_err(),
                [Diagnostic {
                    span: Span {
                        start,
                        end: start + 1
                    },
                    error,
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
        let source =
            "const a:bool=false; const b:bool=a; const c:bool=b; func main()->unit{whisper(a);}";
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
        let p =
            check("func main()->unit{whisper(if int64(1) < int64(2) { true } else { false });}")
                .unwrap();
        assert_eq!(
            p.main.ops,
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
            for (left, expected) in &values {
                for (right, found) in &values {
                    let source = format!("func main()->unit{{whisper({left} {op} {right});}}");
                    let result = check(&source);
                    if *expected == Type::Bool && !matches!(op, "==" | "!=") {
                        assert_eq!(
                            result.unwrap_err()[0].error,
                            Error::ExpectedInteger,
                            "{source}"
                        );
                    } else if expected != found {
                        assert_eq!(
                            result.unwrap_err()[0].error,
                            Error::OperandMismatch {
                                expected: expected.clone(),
                                found: found.clone()
                            },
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
                Error::UndefinedParameter("missing".into()),
            ),
        ] {
            let source = format!("func main()->unit{{{source}}}");
            let start = source.find(part).unwrap();
            assert_eq!(
                check(&source).unwrap_err(),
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

use crate::diagnostic::{Diagnostic, Error};
use crate::eval::Value;
use crate::host::{self, HostFunction};
use crate::parser::{
    Block, Closure, Constant, Expr, ExprKind, FunctionBody, Item, Name, Parameter, Statement,
};
use crate::source::Span;
use crate::types::{Effects, Literal, Operator, Signature, Type};
use std::collections::HashMap;
use std::rc::Rc;

// Keep the two index spaces distinct until all requirements are known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FunctionId {
    Defined(u32),
    Import(u32),
}

/// Checked stack operations. Binary carries the operand type, If the result type.
#[derive(Debug, PartialEq, Eq)]
pub enum Op {
    Literal(Literal),
    Read(u32),
    Parameter(u32),
    Call(FunctionId),
    FunctionRef(FunctionId),
    /// Consumes the arguments followed by the saved target.
    Invoke(Rc<Signature>),
    Binary(Operator, Type),
    If(Type),
    Else,
    End,
    Bind(u32),
}

#[derive(Debug)]
pub struct Function {
    pub signature: Rc<Signature>,
    pub locals: Vec<Type>,
    pub ops: Vec<Op>,
}

#[derive(Debug)]
pub struct Program {
    pub imports: Vec<HostFunction>,
    pub start: Function,
    pub functions: Vec<Function>,
    /// Source-order names and defined function indices (before imports).
    pub exports: Vec<(String, u32)>,
}

// Declaration IDs are independent of the per-body Wasm slots.
#[derive(Clone)]
enum Binding {
    Global(usize),
    Local(u32, Type, bool),
    Parameter(u32, Type),
    Capture(u32, Type),
    Closure,
    Function(u32),
    Required(u32),
    Start,
}

struct Declaration<'a> {
    name: Name<'a>,
    binding: Binding,
    dependencies: Vec<usize>,
}

#[derive(Default)]
struct Body {
    // Only global initializers have no enclosing signature.
    effects: Option<Effects>,
    effectful_calls: usize,
    parameter_count: u32,
    locals: Vec<Type>,
    ops: Vec<Op>,
}

impl Body {
    fn function(signature: &Signature) -> Self {
        Self {
            effects: Some(signature.effects),
            parameter_count: signature.inputs().count() as u32,
            ..Self::default()
        }
    }

    fn require(&mut self, required: Effects, span: Span) -> Result<(), Diagnostic> {
        if required == Effects::EMPTY {
            return Ok(());
        }
        let Some(allowed) = self.effects else {
            return Err(Diagnostic {
                span,
                error: Error::GlobalEffect,
            });
        };
        let missing = required.without(allowed);
        if missing != Effects::EMPTY {
            return Err(Diagnostic {
                span,
                error: Error::UndeclaredEffect(missing),
            });
        }
        self.effectful_calls += 1;
        Ok(())
    }

    fn slot(&mut self, ty: &Type, span: Span) -> Result<u32, Diagnostic> {
        let slot = self.locals.len() as u32;
        // Wasm engines count parameters towards the local limit. Folded
        // initializers have no Wasm frame and use the evaluator's budget.
        if self.effects.is_some() && self.parameter_count + slot + ty.width() > 50_000 {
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
    imports: Vec<HostFunction>,
    functions: Vec<Function>,
    start: Option<Function>,
    exports: Vec<usize>,
    globals: Vec<(Type, Vec<Value>)>,
    fuel: usize,
}

pub fn analyze(items: &[Item]) -> Result<Program, Vec<Diagnostic>> {
    let mut analyzer = Analyzer {
        scopes: vec![HashMap::new()],
        closure_scope: 0,
        declarations: Vec::new(),
        imports: Vec::new(),
        functions: Vec::new(),
        start: None,
        exports: Vec::new(),
        globals: Vec::new(),
        fuel: crate::eval::BUDGET,
    };
    for item in items {
        analyzer.item(item).map_err(|e| vec![e])?;
    }
    let Some(start) = analyzer.start else {
        return Err(vec![Diagnostic {
            span: Span { start: 0, end: 0 },
            error: Error::MissingStart,
        }]);
    };
    let errors = unused(
        &analyzer.declarations,
        &analyzer.functions,
        &analyzer.exports,
    );
    if errors.is_empty() {
        let exports = analyzer
            .exports
            .into_iter()
            .map(|id| {
                let decl = &analyzer.declarations[id];
                let index = match decl.binding {
                    Binding::Start => 0,
                    Binding::Function(i) => 1 + i,
                    _ => unreachable!("only functions can be exposed"),
                };
                (decl.name.text.to_owned(), index)
            })
            .collect();
        Ok(Program {
            imports: analyzer.imports,
            start,
            exports,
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

fn unused(
    declarations: &[Declaration],
    functions: &[Function],
    roots: &[usize],
) -> Vec<Diagnostic> {
    let mut used = vec![false; declarations.len()];
    mark_used(declarations, &mut used, roots.to_vec(), |_| true);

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
            Binding::Global(_) => Error::Unused(name),
            Binding::Required(_) => Error::UnusedRequirement(name),
            Binding::Local(_, _, false) => Error::UnusedLocal(name),
            Binding::Local(_, _, true) => Error::UnusedEffectfulLocal(name),
            Binding::Function(i) if functions[i as usize].signature.result.is_none() => {
                Error::UnusedUnitFunction(name)
            }
            Binding::Function(i) if functions[i as usize].signature.effects != Effects::EMPTY => {
                Error::UnusedEffectfulFunction(name)
            }
            Binding::Function(_) => Error::UnusedFunction(name),
            Binding::Parameter(..) => Error::UnusedParameter(name),
            Binding::Capture(..) => Error::UnusedCapture(name),
            Binding::Closure => continue,
            Binding::Start => unreachable!("start is always exposed"),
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
            Item::Require {
                name,
                params,
                result,
                effects,
                module,
                field,
            } => {
                let mut names = std::collections::HashSet::new();
                for param in params {
                    if !names.insert(param.name.text) {
                        return Err(Diagnostic {
                            span: param.name.span,
                            error: Error::DuplicateParameter(param.name.text.into()),
                        });
                    }
                }
                let target = Span {
                    start: module.span.start,
                    end: field.span.end,
                };
                let function = host::lookup(module.text, field.text).ok_or_else(|| Diagnostic {
                    span: target,
                    error: Error::UnknownHost(format!("{}.{}", module.text, field.text)),
                })?;
                let signature = Signature {
                    captures: vec![],
                    params: params.iter().map(|p| p.ty.clone()).collect(),
                    result: result.clone(),
                    effects: *effects,
                };
                if signature != *function.signature {
                    return Err(Diagnostic {
                        span: target,
                        error: Error::HostSignature {
                            expected: Type::Func(function.signature),
                            found: Type::Func(signature.into()),
                        },
                    });
                }
                // Aliases share one Wasm import, in first declaration order.
                let index = self
                    .imports
                    .iter()
                    .position(|f| *f == function)
                    .unwrap_or_else(|| {
                        self.imports.push(function);
                        self.imports.len() - 1
                    });
                let id = self.declare(*name, Binding::Required(index as u32))?;
                self.bind(id, vec![]);
            }
            Item::Const(c) => {
                let id = self.declare(c.name, Binding::Global(self.globals.len()))?;
                let mut body = Body::default();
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
                exposed,
                name,
                params,
                effects,
                body,
            } => {
                let binding = if name.text == "start" {
                    if self.start.is_some() {
                        return Err(Diagnostic {
                            span: name.span,
                            error: Error::DuplicateStart,
                        });
                    }
                    Binding::Start
                } else {
                    Binding::Function(self.functions.len() as u32)
                };
                let is_start = matches!(binding, Binding::Start);
                let id = self.declare(*name, binding)?;
                if *exposed {
                    for param in params {
                        if !param.ty.is_host_scalar() {
                            return Err(Diagnostic {
                                span: param.name.span,
                                error: Error::ExportParameter(param.ty.clone()),
                            });
                        }
                    }
                    if let FunctionBody::Value(ty, _) = body
                        && !ty.is_host_scalar()
                    {
                        return Err(Diagnostic {
                            span: name.span,
                            error: Error::ExportResult(ty.clone()),
                        });
                    }
                    self.exports.push(id);
                }
                let signature = self.parameters(&[], params, body, *effects)?;
                let index = (!is_start).then(|| self.reserve(signature.clone()));
                let mut code = Body::function(&signature);
                let mut deps = Vec::new();
                self.function_body(body, &mut code, &mut deps)?;
                self.scopes.pop();
                if let Some(i) = index {
                    self.finish(i, code);
                } else {
                    self.start = Some(Function {
                        signature,
                        locals: code.locals,
                        ops: code.ops,
                    });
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
        body: &FunctionBody,
        effects: Effects,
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
            result: match body {
                FunctionBody::Value(ty, _) => Some(ty.clone()),
                FunctionBody::Unit(_) => None,
            },
            effects,
        }))
    }

    fn value_body(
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
            FunctionBody::Value(ty, block) => self.value_body(ty, block, body, deps),
            FunctionBody::Unit(statements) => {
                for statement in statements {
                    match statement {
                        Statement::Const(c) => self.local(c, body)?,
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
        let id = self.declare(c.name, Binding::Local(slot, c.ty.clone(), false))?;
        // Count across nested initializers and both arms, but not lifted bodies.
        let before = body.effectful_calls;
        let deps = self.initializer(c, body)?;
        if let Binding::Local(_, _, effectful) = &mut self.declarations[id].binding {
            *effectful = before != body.effectful_calls;
        }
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
            return Ok((name.text == "start").then_some(Binding::Start));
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
            &closure.body,
            closure.effects,
        )?;
        let i = self.reserve(signature.clone());
        let mut code = Body::function(&signature);
        let mut body_deps = Vec::new();
        self.function_body(&closure.body, &mut code, &mut body_deps)?;
        self.scopes.pop();
        self.closure_scope = previous;
        self.declarations[id].dependencies = body_deps;
        self.finish(i, code);
        outer.ops.push(Op::FunctionRef(FunctionId::Defined(i)));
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
        let (sig, target) = match self.lookup(name, deps)? {
            Some(Binding::Function(i)) => (
                self.functions[i as usize].signature.clone(),
                FunctionId::Defined(i),
            ),
            Some(Binding::Required(i)) => (
                self.imports[i as usize].signature.clone(),
                FunctionId::Import(i),
            ),
            Some(
                Binding::Parameter(_, Type::Func(_))
                | Binding::Capture(_, Type::Func(_))
                | Binding::Local(_, Type::Func(_), _),
            ) => {
                return Err(error(Error::DirectRelicCall));
            }
            Some(Binding::Global(i)) if matches!(self.globals[i].0, Type::Func(_)) => {
                return Err(error(Error::DirectRelicCall));
            }
            Some(Binding::Parameter(..) | Binding::Capture(..)) => {
                return Err(error(Error::ParameterNotCallable(name.text.into())));
            }
            Some(Binding::Local(..) | Binding::Global(..)) => {
                return Err(error(Error::NotCallable(name.text.into())));
            }
            Some(Binding::Start) => return Err(error(Error::StartCall)),
            Some(Binding::Closure) => unreachable!("anonymous body"),
            None => return Err(error(Error::UndefinedFunction(name.text.into()))),
        };
        self.arguments(name, args, &sig, body, deps)?;
        body.ops.push(Op::Call(target));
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
        body.require(sig.effects, name.span)?;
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
                    Some(Binding::Global(i)) => {
                        let (ty, values) = &self.globals[i];
                        body.ops.extend(values.iter().map(|&v| match v {
                            Value::Scalar(v) => Op::Literal(v),
                            Value::Function(i) => Op::FunctionRef(i),
                        }));
                        ty.clone()
                    }
                    Some(Binding::Function(i)) => {
                        let sig = &self.functions[i as usize].signature;
                        body.ops.push(Op::FunctionRef(FunctionId::Defined(i)));
                        Type::Func(sig.clone())
                    }
                    Some(Binding::Required(i)) => {
                        body.ops.push(Op::FunctionRef(FunctionId::Import(i)));
                        Type::Func(self.imports[i as usize].signature.clone())
                    }
                    Some(Binding::Closure) => unreachable!("anonymous body"),
                    Some(Binding::Start) => {
                        return Err(Diagnostic {
                            span: name.span,
                            error: Error::StartReference,
                        });
                    }
                    None if body.effects.is_none() => return Err(error(Error::Undefined)),
                    None => return Err(error(Error::UndefinedParameter)),
                };
                Ok(ty)
            }
            ExprKind::Call(name, args) => self.call(*name, args, body, deps)?.ok_or(Diagnostic {
                span: name.span,
                error: if body.effects.is_none() {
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
    use super::FunctionId::{Defined, Import};
    use super::*;
    use crate::source::Span;
    use crate::{lexer, parser};

    fn output_mismatch(params: Vec<Type>, result: Option<Type>, effects: Effects) -> Error {
        Error::ArgumentMismatch {
            name: "whisper".into(),
            position: 1,
            expected: Type::Bool,
            found: Type::Func(
                Signature {
                    params,
                    captures: vec![],
                    result,
                    effects,
                }
                .into(),
            ),
        }
    }

    fn check(source: &str) -> Result<Program, Vec<Diagnostic>> {
        analyze(&parser::parse(&lexer::lex(source).unwrap()).unwrap())
    }

    const OUTPUT: &str =
        "require func log(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;";
    const WIDTH: &str =
        "require func width()->int32 effects(graphics) from cult_graphics_v1.get_width;";

    #[test]
    fn graphics_requirements_match_the_complete_source_signature() {
        let rect = "require func rect(x:int32,y:int32,w:int32,h:int32,c:int32)->unit effects(graphics) from cult_graphics_v1.fill_rect;";
        for invalid in [
            WIDTH.replace("width()", "width(x:int32)"),
            WIDTH.replace("int32", "bool"),
            WIDTH.replace("int32", "int64"),
            WIDTH.replace("int32", "unit"),
            WIDTH.replace("(graphics)", "()"),
            WIDTH.replace("(graphics)", "(console)"),
            WIDTH.replace("(graphics)", "(graphics,console)"),
            OUTPUT.replace("(console)", "(console,graphics)"),
            rect.replace(",c:int32", ""),
            rect.replace("h:int32", "h:bool"),
            rect.replace("c:int32", "c:int64"),
            rect.replace("unit", "int32"),
            rect.replace("fill_rect", "clear"),
        ] {
            assert!(
                matches!(
                    check(&invalid).unwrap_err()[0].error,
                    Error::HostSignature { .. }
                ),
                "{invalid}"
            );
        }
        for target in [
            "cult_graphics_v2.get_width",
            "cult_graphics_v1.width",
            "cult_console_v1.get_width",
        ] {
            let invalid = WIDTH.replace("cult_graphics_v1.get_width", target);
            assert_eq!(
                check(&invalid).unwrap_err()[0].error,
                Error::UnknownHost(target.into())
            );
        }
    }

    #[test]
    fn graphics_queries_are_effectful_even_through_relics_and_closures() {
        for expr in [
            "width()",
            "invoke(width)",
            "if false{invoke(saved)}else{int32(0)}",
        ] {
            let src = format!(
                "{WIDTH}const saved:func()->int32 effects(graphics)=width;const n:int32={expr};"
            );
            assert_eq!(check(&src).unwrap_err()[0].error, Error::GlobalEffect);
        }
        for (tail, token) in [
            ("func f()->int32 effects(){width()}", "width"),
            ("func f()->int32 effects(console){invoke(width)}", "invoke"),
            ("func f()->unit effects(console){log(width());}", "width"),
            (
                "func f(x:int32)->int32 effects(console,graphics){
                invoke(closure(x:int32)func()->int32 effects(console){x+width()})}",
                "width",
            ),
            (
                "func f(x:int32)->int32 effects(console){
                invoke(closure(x:int32)func()->int32 effects(graphics){x+width()})}",
                "invoke",
            ),
        ] {
            let src = format!("{OUTPUT}{WIDTH}{tail}");
            let d = &check(&src).unwrap_err()[0];
            assert_eq!(
                d.error,
                Error::UndeclaredEffect(Effects::GRAPHICS),
                "{tail}"
            );
            assert_eq!(&src[d.span.start..d.span.end], token);
        }
    }

    #[test]
    fn mixed_calls_check_only_missing_effects_and_ignore_declaration_order() {
        let prefix = format!(
            "{OUTPUT}{WIDTH}
            func report()->unit effects(graphics, console){{log(width());}}
            const saved:func()->unit effects(console,graphics)=report;"
        );
        for call in ["report();", "invoke(saved);"] {
            for (allowed, missing) in [
                ("console", Effects::GRAPHICS),
                ("graphics", Effects::CONSOLE),
                ("", Effects::CONSOLE.union(Effects::GRAPHICS)),
            ] {
                let src = format!("{prefix}expose func start()->unit effects({allowed}){{{call}}}");
                assert_eq!(
                    check(&src).unwrap_err()[0].error,
                    Error::UndeclaredEffect(missing)
                );
            }
        }
        check(&format!(
            "{prefix}expose func start()->unit effects(graphics, console){{invoke(saved);}}"
        ))
        .unwrap();
    }

    #[test]
    fn host_contract_checks_source_types_before_lowering() {
        for invalid in [
            OUTPUT.replace("n:int32", ""),
            OUTPUT.replace("n:int32", "n:int32,x:int32"),
            OUTPUT.replace("n:int32", "n:bool"),
            OUTPUT.replace("n:int32", "n:int64"),
            OUTPUT.replace("n:int32", "n:func()->int32 effects()"),
            OUTPUT.replace("unit", "bool"),
            OUTPUT.replace("effects(console)", "effects()"),
        ] {
            let error = &check(&invalid).unwrap_err()[0];
            assert!(
                matches!(error.error, Error::HostSignature { .. }),
                "{invalid}"
            );
            assert_eq!(
                &invalid[error.span.start..error.span.end],
                "cult_console_v1.whisper_int32"
            );
        }
        for target in [
            "cult_console_v2.whisper_int32",
            "cult_console_v1.whisper",
            "env.whisper",
            "cult_console_v1.constructor",
        ] {
            let invalid = OUTPUT.replace("cult_console_v1.whisper_int32", target);
            assert_eq!(
                check(&invalid).unwrap_err()[0].error,
                Error::UnknownHost(target.into())
            );
        }
    }

    #[test]
    fn host_bindings_obey_declaration_order_and_ordinary_name_rules() {
        let entry = "expose func start()->unit effects(console){log(int32(1));}";
        assert_eq!(
            check(&format!("{entry}{OUTPUT}")).unwrap_err()[0].error,
            Error::UndefinedFunction("log".into())
        );
        for other in [
            OUTPUT,
            "const log:bool=true;",
            "func log()->unit effects(){}",
        ] {
            for source in [format!("{OUTPUT}{other}"), format!("{other}{OUTPUT}")] {
                assert_eq!(
                    check(&source).unwrap_err()[0].error,
                    Error::Duplicate("log".into())
                );
            }
        }
        let duplicate = OUTPUT.replace("n:int32", "n:int32,n:bool");
        assert_eq!(
            check(&duplicate).unwrap_err()[0].error,
            Error::DuplicateParameter("n".into())
        );
        let p = check(
            "func whisper(whisper:bool)->bool effects(){whisper}
                       expose func start()->unit effects(console){}
                       expose func from()->bool effects(){whisper(true)}",
        )
        .unwrap();
        assert!(p.imports.is_empty());
    }

    #[test]
    fn aliases_share_one_import_but_have_independent_usage() {
        let alias = OUTPUT.replace("log(", "show(");
        let prefix =
            format!("{OUTPUT}{alias}expose func start()->unit effects(console){{log(int32(1));}}");
        let errors = check(&format!(
            "{prefix}func dead()->unit effects(console){{show(int32(2));}}"
        ))
        .unwrap_err();
        assert!(matches!(&errors[0].error, Error::UnusedRequirement(name) if name == "show"));
        let p = check(&format!(
            "{prefix}expose func live()->unit effects(console){{show(int32(2));}}"
        ))
        .unwrap();
        assert_eq!(p.imports.len(), 1);
        assert_eq!(p.start.ops[1], Op::Call(Import(0)));
        assert_eq!(p.functions[0].ops[1], Op::Call(Import(0)));
    }

    #[test]
    fn required_relics_keep_effects_and_cannot_run_in_globals() {
        for tail in [
            "const b:bool=log(int32(1));",
            "const b:bool=if false{invoke(log,int32(1))}else{false};",
            "const f:func(int32)->unit effects(console)=log;const b:bool=invoke(f,int32(1));",
        ] {
            assert_eq!(
                check(&format!("{OUTPUT}{tail}")).unwrap_err()[0].error,
                Error::GlobalEffect
            );
        }
        for body in ["invoke(log,int32(1));", "log(int32(1));", "relay();"] {
            let src = format!(
                "{OUTPUT}func relay()->unit effects(console){{log(int32(2));}}
                               expose func start()->unit effects(){{{body}}}"
            );
            assert_eq!(
                check(&src).unwrap_err()[0].error,
                Error::UndeclaredEffect(Effects::CONSOLE)
            );
        }
        let bad = format!("{OUTPUT}const f:func(int32)->unit effects()=log;");
        assert!(matches!(
            check(&bad).unwrap_err()[0].error,
            Error::DeclarationMismatch { .. }
        ));
    }

    #[test]
    fn exports_keep_dependencies_and_main_is_an_ordinary_helper() {
        let p = check(
            "func main(x:int32)->int32 effects(){x}
            expose func twice(x:int32)->int32 effects(){main(x)+x}
            const folded:int32=twice(int32(21));
            expose func start()->unit effects(){}
            expose func answer()->int32 effects(){folded}",
        )
        .unwrap();
        assert_eq!(
            p.exports,
            [
                ("twice".into(), 2),
                ("start".into(), 0),
                ("answer".into(), 3)
            ]
        );
        assert_eq!(p.functions[2].ops, [Op::Literal(Literal::Int32(42))]);
    }

    #[test]
    fn exports_preserve_declared_effects_and_parameter_checks() {
        for body in ["show();", "invoke(show);", "whisper(true);"] {
            let src = format!(
                "expose func show()->unit effects(console){{}}
                expose func start()->unit effects(){{}}
                require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func callback()->unit effects(){{{body}}}"
            );
            assert_eq!(
                check(&src).unwrap_err()[0].error,
                Error::UndeclaredEffect(Effects::CONSOLE)
            );
        }
        let errors = check(
            "expose func start()->unit effects(){}
            expose func callback(x:bool)->unit effects(){}",
        )
        .unwrap_err();
        assert_eq!(errors[0].error, Error::UnusedParameter("x".into()));
    }

    #[test]
    fn calls_check_declared_bounds_even_in_unreachable_code() {
        let prefix = "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func out()->unit effects(console){whisper(true);}
                      func relay()->unit effects(console){out();}
                      func flag()->bool effects(console){false}";
        for (tail, token) in [
            (
                "expose func start()->unit effects(){whisper(false);}",
                "whisper",
            ),
            ("expose func start()->unit effects(){relay();}", "relay"),
            ("func dead()->unit effects(){out();}", "out"),
            (
                "func dead()->bool effects(){if true{true}else{flag()}}",
                "flag",
            ),
            (
                "func dead()->bool effects(){const x:bool=invoke(flag);false}",
                "invoke",
            ),
            (
                "func dead(f:func()->unit effects(console))->unit effects(){invoke(f);}",
                "invoke",
            ),
            (
                "expose func start()->unit effects(console){const x:bool=true;
              invoke(closure(x:bool)func()->unit effects(){whisper(x);});}",
                "whisper",
            ),
            (
                "expose func start()->unit effects(){const x:bool=true;
              invoke(closure(x:bool)func()->unit effects(console){whisper(x);});}",
                "invoke",
            ),
        ] {
            let source = format!("{prefix}{tail}");
            let d = &check(&source).unwrap_err()[0];
            assert_eq!(d.error, Error::UndeclaredEffect(Effects::CONSOLE), "{tail}");
            assert_eq!(&source[d.span.start..d.span.end], token);
        }
        check("expose func start()->unit effects(){}").unwrap();
        check("expose func start()->unit effects(console){}").unwrap();
    }

    #[test]
    fn globals_may_store_but_never_apply_effectful_relics() {
        let prefix = "func f()->bool effects(console){true}
                      const g:func()->bool effects(console)=f;";
        for expr in [
            "f()",
            "invoke(g)",
            "if false{invoke(f)}else{true}",
            "{const x:bool=false;invoke(closure(x:bool)func()->bool effects(console){x})}",
        ] {
            let source = format!("{prefix} const x:bool={expr};");
            assert_eq!(check(&source).unwrap_err()[0].error, Error::GlobalEffect);
        }
    }

    #[test]
    fn no_effect_widening_or_narrowing_even_in_returned_signatures() {
        for (a, b) in [
            ("console", ""),
            ("", "console"),
            ("graphics", "console"),
            ("graphics", "graphics,console"),
            ("console,graphics", "graphics"),
        ] {
            let source = format!(
                "func f()->bool effects({a}){{true}}
                func make()->func()->bool effects({a}) effects(){{f}}
                const g:func()->func()->bool effects({b}) effects()=make;"
            );
            assert!(matches!(
                check(&source).unwrap_err()[0].error,
                Error::DeclarationMismatch { .. }
            ));
        }
    }

    #[test]
    fn closure_invocation_orders_hidden_inputs_before_arguments_and_slot() {
        use Op::*;
        let p = check(
            "func make(x:int32)->closure(int32)func(int32,int32)->int32 effects() effects(){
                closure(x:int32)func(a:int32,b:int32)->int32 effects(){x+a-b}
             }
             func first()->int32 effects(){int32(8)}
             func second()->int32 effects(){int32(3)}
             require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(invoke(make(int32(2)),first(),second()));}",
        )
        .unwrap();
        assert_eq!(p.functions[0].ops, [FunctionRef(Defined(1)), Parameter(0)]);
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
            p.start.ops,
            [
                Literal(crate::types::Literal::Int32(2)),
                Call(Defined(0)),
                Bind(1),
                Bind(0),
                Read(1),
                Call(Defined(2)),
                Call(Defined(3)),
                Read(0),
                Invoke(lifted.signature.clone()),
                Call(Import(0))
            ]
        );
    }

    #[test]
    fn captures_resolve_only_in_the_enclosing_frame_and_respect_shadowing() {
        use Error::*;
        for (literal, error, token) in [
            (
                "closure(x:bool)func()->bool effects(){y}",
                CaptureRequired("y".into()),
                "y",
            ),
            (
                "closure(x:bool)func()->bool effects(){f()}",
                CaptureRequired("f".into()),
                "f",
            ),
            (
                "closure(x:bool)func()->bool effects(){invoke(closure(y:bool)func()->bool effects(){y})}",
                CaptureRequired("y".into()),
                "y",
            ),
            (
                "closure(x:bool,x:bool)func()->bool effects(){x}",
                DuplicateCapture("x".into()),
                "x",
            ),
            (
                "closure(x:bool)func(x:bool)->bool effects(){x}",
                DuplicateParameter("x".into()),
                "x",
            ),
            (
                "closure(x:bool)func()->bool effects(){const x:bool=x;x}",
                Duplicate("x".into()),
                "x",
            ),
            (
                "closure(x:int32)func()->int32 effects(){x}",
                CaptureMismatch {
                    name: "x".into(),
                    expected: Type::Int32,
                    found: Type::Bool,
                },
                "x",
            ),
            (
                "closure(global:bool)func()->bool effects(){global}",
                InvalidCapture("global".into()),
                "global",
            ),
            (
                "closure(named:func()->bool effects())func()->bool effects(){invoke(named)}",
                InvalidCapture("named".into()),
                "named",
            ),
            (
                "closure(gone:bool)func()->bool effects(){gone}",
                InvalidCapture("gone".into()),
                "gone",
            ),
            (
                "closure(x:bool)func()->bool effects(){int32(1)}",
                ReturnMismatch {
                    expected: Type::Bool,
                    found: Type::Int32,
                },
                "int32(1)",
            ),
            (
                "closure(x:bool)func()->bool effects(){effect()}",
                StatementInExpression,
                "effect",
            ),
            (
                "closure(f:func()->bool effects())func()->bool effects(){f()}",
                DirectRelicCall,
                "f",
            ),
            (
                "closure(x:bool)func()->bool effects(){future()}",
                UndefinedFunction("future".into()),
                "future",
            ),
        ] {
            let src = format!(
                "const global:bool=true; const y:bool=false; func named()->bool effects(){{true}}
                func effect()->unit effects(){{}} func f()->bool effects(){{true}}
                func test(x:bool)->bool effects(){{
                    const y:bool={{const gone:bool=false;gone}};
                    const f:func()->bool effects()=named;
                    invoke({literal})
                }} func future()->bool effects(){{true}} expose func start()->unit effects(console){{}}"
            );
            let d = &check(&src).unwrap_err()[0];
            assert_eq!(d.error, error, "{literal}");
            assert_eq!(&src[d.span.start..d.span.end], token, "{literal}");
        }
    }

    #[test]
    fn dead_closures_check_their_own_results_without_reviving_outer_dependencies() {
        let src = "const flag:bool=true;
                   func helper()->bool effects(){flag}
                   func target()->bool effects(){true}
                   func run(p:bool)->bool effects(){
                       const f:func()->bool effects()=target;
                       const dead:closure(func()->bool effects(),bool)func(bool)->bool effects()=
                           closure(f:func()->bool effects(),p:bool)func(arg:bool)->bool effects(){
                               const kept:bool=invoke(f)==helper();
                               const unused:bool=p==arg;
                               kept
                           };
                       true
                   }
                   require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(run(true));}";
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
        let ty = format!("closure({captures})func()->bool effects()");
        let src = format!("func f(a:{ty},b:{ty},c:{ty},d:{ty})->bool effects(){{true}}");
        assert_eq!(check(&src).unwrap_err()[0].error, Error::LayoutLimit);
        let src = format!(
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func f(a:{ty})->unit effects(console){{{}}}",
            "whisper(invoke(a));".repeat(194)
        );
        assert_eq!(check(&src).unwrap_err()[0].error, Error::LayoutLimit);
    }

    #[test]
    fn invoke_evaluates_target_then_arguments_once_and_preserves_nested_targets() {
        use Op::*;
        let p = check(
            "func sub(a:int32,b:int32)->int32 effects(){a-b}
             func pick()->func(int32,int32)->int32 effects() effects(){sub}
             func first()->int32 effects(){int32(8)}
             func second()->int32 effects(){int32(3)}
             func third()->int32 effects(){int32(1)}
             require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(invoke(pick(),first(),invoke(sub,second(),third())));}",
        )
        .unwrap();
        let sig = &p.functions[0].signature;
        assert_eq!(p.start.locals, vec![Type::Func(sig.clone()); 2]);
        assert_eq!(p.functions[1].ops, [FunctionRef(Defined(0))]);
        assert_eq!(
            p.start.ops,
            [
                Call(Defined(1)),
                Bind(0),
                Call(Defined(2)),
                FunctionRef(Defined(0)),
                Bind(1),
                Call(Defined(3)),
                Call(Defined(4)),
                Read(1),
                Invoke(sig.clone()),
                Read(0),
                Invoke(sig.clone()),
                Call(Import(0))
            ]
        );
    }

    #[test]
    fn references_obey_scope_and_pure_value_rules_even_in_dead_code() {
        use Error::*;
        let prefix = "func id(x:bool)->bool effects(){x} const f:func(bool)->bool effects()=id; ";
        for (tail, error) in [
            ("func g()->bool effects(){f(true)}", DirectRelicCall),
            (
                "func g(f:func(bool)->bool effects())->bool effects(){f(true)}",
                DirectRelicCall,
            ),
            (
                "func g()->bool effects(){const id:func(bool)->bool effects()=id;id(true)}",
                DirectRelicCall,
            ),
            (
                "func g()->bool effects(){if true{true}else{invoke(false)}}",
                InvalidTarget(Type::Bool),
            ),
            ("func g()->bool effects(){invoke()}", MissingTarget),
            (
                "func g()->bool effects(){invoke(id)}",
                ArgumentCount {
                    name: "invoke".into(),
                    expected: 1,
                    found: 0,
                },
            ),
            (
                "func g()->bool effects(){invoke(f,true,false)}",
                ArgumentCount {
                    name: "invoke".into(),
                    expected: 1,
                    found: 2,
                },
            ),
            (
                "func g()->bool effects(){invoke(f,int32(1))}",
                ArgumentMismatch {
                    name: "invoke".into(),
                    position: 1,
                    expected: Type::Bool,
                    found: Type::Int32,
                },
            ),
            (
                "func g()->bool effects(){invoke(g)}",
                UndefinedParameter("g".into()),
            ),
            (
                "func g()->bool effects(){invoke(h)} func h()->bool effects(){true}",
                UndefinedParameter("h".into()),
            ),
            (
                "func g()->unit effects(console){invoke(f,true);}",
                DiscardedResult,
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func g()->unit effects(console){whisper(f);}",
                output_mismatch(vec![Type::Bool], Some(Type::Bool), Effects::EMPTY),
            ),
            ("func g()->bool effects(){f==id}", RelicOperand),
            ("func g()->bool effects(){-id}", RelicOperand),
            ("func g()->bool effects(){f+id}", RelicOperand),
            (
                "func g()->unit effects(console){} const x:bool=invoke(g);",
                GlobalEffect,
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(invoke(start));}",
                StartReference,
            ),
            (
                "expose func start()->unit effects(console){} const x:bool=invoke(start);",
                StartReference,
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
        let source = "func b(x:bool)->bool effects(){x}
                      func get()->func(bool)->bool effects() effects(){b}
                      func take(make:func()->func(int32)->int32 effects() effects())->int32 effects(){invoke(invoke(make),int32(0))}";
        for (tail, part) in [
            (
                "func wrong()->func()->func(int32)->int32 effects() effects() effects(){get}",
                "get",
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(take(get));}",
                "get",
            ),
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
            assert_eq!(
                expected.to_string(),
                "func() -> func(int32) -> int32 effects() effects()"
            );
            assert_eq!(
                found.to_string(),
                "func() -> func(bool) -> bool effects() effects()"
            );
        }
    }

    #[test]
    fn unit_statements_use_exact_signatures_and_prior_declarations() {
        use Error::*;
        for (source, error) in [
            (
                "expose func start()->unit effects(console){later();} func later()->unit effects(console){}",
                UndefinedFunction("later".into()),
            ),
            (
                "func u()->unit effects(console){u();} expose func start()->unit effects(console){}",
                UndefinedFunction("u".into()),
            ),
            (
                "func u()->unit effects(console){} expose func start()->unit effects(console){const u:bool=true;u();}",
                NotCallable("u".into()),
            ),
            (
                "func u()->unit effects(console){} func f(u:bool)->unit effects(console){u();} expose func start()->unit effects(console){}",
                ParameterNotCallable("u".into()),
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func u()->unit effects(console){} expose func start()->unit effects(console){whisper(u);}",
                output_mismatch(vec![], None, Effects::CONSOLE),
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func u()->unit effects(console){} expose func start()->unit effects(console){whisper(u());}",
                StatementInExpression,
            ),
            (
                "func u()->unit effects(){} func f()->bool effects(){u()} expose func start()->unit effects(console){}",
                StatementInExpression,
            ),
            (
                "func u()->unit effects(console){} expose func start()->unit effects(console){const v:bool=u();}",
                StatementInExpression,
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func u()->unit effects(console){} expose func start()->unit effects(console){whisper(if true{false}else{u()});}",
                StatementInExpression,
            ),
            (
                "func u()->unit effects(console){} const v:bool={const x:bool=u(); x}; expose func start()->unit effects(console){}",
                GlobalEffect,
            ),
            (
                "func f()->bool effects(){true} expose func start()->unit effects(console){f();}",
                DiscardedResult,
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func u()->unit effects(console){whisper(missing);} expose func start()->unit effects(console){}",
                UndefinedParameter("missing".into()),
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func u()->unit effects(console){whisper(later);} const later:bool=true; expose func start()->unit effects(console){}",
                UndefinedParameter("later".into()),
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func u(n:bool)->unit effects(console){whisper(n);} expose func start()->unit effects(console){u();}",
                ArgumentCount {
                    name: "u".into(),
                    expected: 1,
                    found: 0,
                },
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func u(n:bool)->unit effects(console){whisper(n);} expose func start()->unit effects(console){u(int32(1));}",
                ArgumentMismatch {
                    name: "u".into(),
                    position: 1,
                    expected: Type::Bool,
                    found: Type::Int32,
                },
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func u(n:bool)->unit effects(console){const n:bool=n;whisper(n);} expose func start()->unit effects(console){}",
                Duplicate("n".into()),
            ),
        ] {
            assert_eq!(check(source).unwrap_err()[0].error, error, "{source}");
        }
    }

    #[test]
    fn start_reaches_globals_and_functions_through_unit_statements() {
        let source = "const dead:bool=true;
                      const live:bool=false;
                      func scalar()->bool effects(){dead}
                      require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func print(x:bool)->unit effects(console){whisper(x);}
                      func unused(x:bool,y:bool)->unit effects(console){
                          const kept:bool=scalar()==x;
                          const gone:bool=y;
                          print(kept);
                      }
                      func show(n:bool)->unit effects(console){whisper(n);}
                      expose func start()->unit effects(console){const n:bool=live;show(n);}";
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
             func pick()->bool effects(){true}
             func f(x:int32)->int32 effects(){
                 const value:int32=x;
                 {const x:int32=x-value; {const x:int32=x+value; x}} + x
             }
             require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
             require func whisper_bool(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
             expose func start()->unit effects(console){whisper(f(int32(4)));
             whisper_bool({const value:bool=value; const pick:bool=pick(); value==pick});}",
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
                "func f(x:bool)->bool effects(){const x:bool=true; x}",
                Error::Duplicate("x".into()),
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper({const x:bool=true; const x:bool=x; x});}",
                Error::Duplicate("x".into()),
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper({const x:bool=x; x});}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper({const a:bool=x; const x:bool=true; a});}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper({const x:bool=true; x} == x);}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(if true {const x:bool=true; x} else {x});}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func f()->bool effects(){if {const x:bool=true; x} {x} else {true}}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func f()->bool effects(){const x:bool=true; x} require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(x);}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func x()->bool effects(){true} func f()->bool effects(){const x:bool=true; x()}",
                Error::NotCallable("x".into()),
            ),
            (
                "func f()->bool effects(){{const x:bool=x; x}} const x:bool=true;",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func f()->bool effects(){if true {false} else {const dead:bool=x; true}} const x:bool=true;",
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
                "func f()->bool effects(){if true{true}else{const dead:int32=int64(1); true}}",
                "int64(1)",
                Error::DeclarationMismatch {
                    expected: Int32,
                    found: Int64,
                },
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper({const x:bool={const y:int32=int32(1); y}; x});}",
                "{const y:int32=int32(1); y}",
                Error::DeclarationMismatch {
                    expected: Bool,
                    found: Int32,
                },
            ),
            (
                "func f()->int32 effects(){const x:bool=false; x}",
                "x",
                Error::ReturnMismatch {
                    expected: Int32,
                    found: Bool,
                },
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(if true{const a:bool=true; a}else{const b:int32=int32(1); b});}",
                "b",
                Error::BranchMismatch {
                    expected: Bool,
                    found: Int32,
                },
            ),
            (
                "func f(x:int64)->int64 effects(){x} require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){whisper(f({const y:int32=int32(1); y}));}",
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
        let source = "func id(n:bool)->bool effects(){n}
                      func old(x:bool,y:bool)->bool effects(){
                          const keep:bool=id(x);
                          const first:bool=y;
                          const second:bool={const nested:bool=first; id(nested)};
                          if true {const _unused:bool=false; true} else {keep}
                      } expose func start()->unit effects(console){}";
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
            assert!(matches!(d.error, Error::UnusedLocal(_)));
        }
    }

    #[test]
    fn nested_dead_calls_do_not_hide_live_operands_conditions_or_sibling_arguments() {
        let source = "func dead(v:int32)->int32 effects(){v}
                      func add(a:int32,b:int32)->int32 effects(){a+b}
                      func left()->int32 effects(){int32(1)}
                      func right()->int32 effects(){int32(2)}
                      const n:int32=int32(3);
                      const extra:int32=int32(4);
                      const flag:bool=true;
                      require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(add(left()+n, if flag {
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
        let mut source = String::from(
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper({ const x0:bool=true;",
        );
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
            "func sub(a:int32,b:int32)->int32 effects(){a-b}
             func flip(a:int32,b:int32)->int32 effects(){sub(b,a)}
             require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(flip(sub(int32(7),int32(2)),int32(9)));}",
        )
        .unwrap();
        assert_eq!(program.functions[0].signature.params, vec![Type::Int32; 2]);
        assert_eq!(
            program.functions[1].ops,
            [Parameter(1), Parameter(0), Call(Defined(0))]
        );
        assert_eq!(
            program.start.ops,
            [
                Literal(Int32(7)),
                Literal(Int32(2)),
                Call(Defined(0)),
                Literal(Int32(9)),
                Call(Defined(1)),
                Call(Import(0))
            ]
        );
    }

    #[test]
    fn parameters_shadow_constants_and_functions_only_inside_their_body() {
        check(
            "const x:bool=true; func f()->bool effects(){true}
               func g(x:int64,f:int64)->int64 effects(){x-f}
               require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
               require func whisper_bool(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
               expose func start()->unit effects(console){whisper(g(int64(1),int64(2))); whisper_bool(f()==x);}",
        )
        .unwrap();
        let source = "const x:bool=true; func f()->bool effects(){false}
                      func g(x:bool,f:bool)->bool effects(){x==f} require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(g(true,false));}";
        let errors = check(source).unwrap_err();
        assert_eq!(errors.len(), 2);
        assert!(matches!(errors[0].error, Error::Unused(_)));
        assert!(matches!(errors[1].error, Error::UnusedFunction(_)));

        for (source, error) in [
            (
                "func f(x:bool,x:int64)->bool effects(){x}",
                Error::DuplicateParameter("x".into()),
            ),
            (
                "func x()->bool effects(){true} func f(x:bool)->bool effects(){x()}",
                Error::ParameterNotCallable("x".into()),
            ),
            (
                "func f(x:bool)->bool effects(){x} require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(x);}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func f(x:bool)->bool effects(){x} func g()->bool effects(){f(x)}",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func f(a:bool)->bool effects(){a} func g()->bool effects(){f(x)} const x:bool=true;",
                Error::UndefinedParameter("x".into()),
            ),
            (
                "func x(a:bool)->bool effects(){x(a)}",
                Error::UndefinedFunction("x".into()),
            ),
            (
                "func f(a:bool)->bool effects(){x(a)} func x(a:bool)->bool effects(){a}",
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
                    "func f(a:bool,b:{expected})->bool effects(){{if a{{true}}else{{b==b}}}}
                     func g()->bool effects(){{if true{{true}}else{{f(false,{arg})}}}}"
                );
                if found == expected {
                    check(&format!(
                        "{source} require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{whisper(g());}}"
                    ))
                    .unwrap();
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
                "func f(x:bool)->bool effects(){{x}} func g()->bool effects(){{if false{{f({args})}}else{{true}}}}"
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
        let source = "func id(x:bool)->bool effects(){x}
                      func dead(_:bool,a:bool,b:bool,_c:int32)->bool effects(){if false{id(a)}else{b}}
                      func live(x:bool,y:bool)->bool effects(){x} require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(live(true,false));}";
        let errors = check(source).unwrap_err();
        assert_eq!(errors.len(), 5);
        assert!(matches!(errors[0].error, Error::UnusedFunction(_)));
        assert!(matches!(errors[1].error, Error::UnusedFunction(_)));
        for (diagnostic, name) in errors[2..].iter().zip(["_", "_c", "y"]) {
            assert_eq!(diagnostic.error, Error::UnusedParameter(name.into()));
            assert_eq!(&source[diagnostic.span.start..diagnostic.span.end], name);
        }
    }

    #[test]
    fn calls_and_local_reads_use_independent_indices() {
        use Op::*;
        let p = check(
            "func first() -> int64 effects() { int64(1) }
             func next() -> int64 effects() { first() + first() }
             require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){
             const a: int64 = first();
             const b: int64 = next() - a;
             whisper(b);}",
        )
        .unwrap();
        assert_eq!(p.start.locals, vec![Type::Int64; 2]);
        assert_eq!(p.functions.len(), 2);
        assert_eq!(p.functions[1].signature.result, Some(Type::Int64));
        assert_eq!(
            p.functions[1].ops,
            [
                Call(Defined(0)),
                Call(Defined(0)),
                Binary(Operator::Add, Type::Int64)
            ]
        );
        assert_eq!(
            p.start.ops,
            [
                Call(Defined(0)),
                Bind(0),
                Call(Defined(1)),
                Read(0),
                Binary(Operator::Sub, Type::Int64),
                Bind(1),
                Read(1),
                Call(Import(0))
            ]
        );
    }

    #[test]
    fn only_previous_functions_and_globals_are_visible() {
        for (source, error) in [
            (
                "func f()->bool effects(){f()}",
                Error::UndefinedFunction("f".into()),
            ),
            (
                "func g()->bool effects(){f()} func f()->bool effects(){true}",
                Error::UndefinedFunction("f".into()),
            ),
            (
                "const x:bool=f(); func f()->bool effects(){true}",
                Error::UndefinedFunction("f".into()),
            ),
            (
                "func f()->bool effects(){true} func f()->bool effects(){false}",
                Error::Duplicate("f".into()),
            ),
            (
                "func f()->bool effects(){true} const f:bool=false;",
                Error::Duplicate("f".into()),
            ),
            (
                "const f:bool=true; func f()->bool effects(){false}",
                Error::Duplicate("f".into()),
            ),
            (
                "const f:bool=true; require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(f());}",
                Error::NotCallable("f".into()),
            ),
            (
                "func f()->bool effects(){true} require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(f);}",
                output_mismatch(vec![], Some(Type::Bool), Effects::EMPTY),
            ),
            (
                "func g()->bool effects(){if true {false} else {f}} const f:bool=true;",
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
                let source = format!(
                    "func f()->{found} effects(){{{value}}} func g()->{expected} effects(){{f()}}"
                );
                if found == expected {
                    check(&format!(
                        "{source} require func whisper(n:{expected})->unit effects(console) from cult_console_v1.whisper_{expected}; expose func start()->unit effects(console){{whisper(g());}}"
                    ))
                    .unwrap();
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
        let source = "func yes()->bool effects(){true} func no()->bool effects(){false}
                      func dead()->bool effects(){no()} const a:bool=dead();
                      func both()->bool effects(){if true {yes()} else {no()}}
                      func _other()->bool effects(){yes()} const b:bool=both(); require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(b);}";
        let errors = check(source).unwrap_err();
        let names = errors
            .iter()
            .map(|d| &source[d.span.start..d.span.end])
            .collect::<Vec<_>>();
        assert_eq!(names, ["dead", "a", "_other"]);
        assert!(matches!(errors[0].error, Error::UnusedFunction(_)));
        assert!(matches!(errors[1].error, Error::Unused(_)));
    }

    #[test]
    fn resolves_names_to_locals_in_declaration_order() {
        use crate::types::Literal::Int32;
        use Op::*;
        let p = check(
            "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){const x:int32=int32(1); const y:int32=x+int32(1); whisper(y-x);}",
        )
        .unwrap();
        assert_eq!(p.start.locals, [Type::Int32, Type::Int32]);
        assert_eq!(
            p.start.ops,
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
                Call(Import(0))
            ]
        );
    }

    #[test]
    fn negation_subtracts_the_whole_group_from_zero() {
        use crate::types::Literal::Int64;
        use Op::*;
        let p = check(
            "require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){const n:int64=int64(7); whisper(-(n-int64(2)));}",
        )
        .unwrap();
        assert_eq!(
            p.start.ops,
            [
                Literal(Int64(7)),
                Bind(0),
                Literal(Int64(0)),
                Read(0),
                Literal(Int64(2)),
                Binary(Operator::Sub, Type::Int64),
                Binary(Operator::Sub, Type::Int64),
                Call(Import(0))
            ]
        );
    }

    #[test]
    fn scope_starts_after_declaration_and_forbids_redefinition() {
        for (source, start, error) in [
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(x);}",
                138,
                Error::UndefinedParameter("x".into()),
            ),
            (
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(x);} const x:bool=true;",
                138,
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
        let source = "const a:bool=false; const b:bool=a; const c:bool=b; require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(a);}";
        let errors = check(source).unwrap_err();
        assert_eq!(errors.len(), 2);
        for (diagnostic, expected) in errors.iter().zip(["b", "c"]) {
            assert_eq!(diagnostic.error, Error::Unused(expected.into()));
            assert_eq!(
                &source[diagnostic.span.start..diagnostic.span.end],
                expected
            );
        }
    }

    #[test]
    fn comparisons_and_if_carry_distinct_operand_and_result_types() {
        use crate::types::Literal::{Bool, Int64};
        use Op::*;
        let p =
            check("require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(if int64(1) < int64(2) { true } else { false });}")
                .unwrap();
        assert_eq!(
            p.start.ops,
            [
                Literal(Int64(1)),
                Literal(Int64(2)),
                Binary(Operator::Lt, Type::Int64),
                If(Type::Bool),
                Literal(Bool(true)),
                Else,
                Literal(Bool(false)),
                End,
                Call(Import(0))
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
                    let output = if matches!(op, "+" | "-") {
                        expected
                    } else {
                        &Type::Bool
                    };
                    let source = format!(
                        "require func whisper(n:{output})->unit effects(console) from cult_console_v1.whisper_{output}; expose func start()->unit effects(console){{whisper({left} {op} {right});}}"
                    );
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
            let source = format!(
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{{source}}}"
            );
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

    #[test]
    fn dead_relics_do_not_count_as_requirement_uses() {
        let dead =
            "require func old(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;";
        let live = "require func send(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;\r\n\
                    expose func start()->unit effects(console){send(int32(1));}";
        let source =
            format!("  {dead}\r\nconst gone:func(bool)->unit effects(console)=old;\r\n{live}");
        let errors = check(&source).unwrap_err();
        assert!(matches!(errors[0].error, Error::UnusedRequirement(_)));
        assert_eq!(check(live).unwrap().imports.len(), 1);
    }

    #[test]
    fn keeps_external_roots_and_their_private_dependencies() {
        let live = "expose func start()->unit effects(){}
const n:int32=int32(42);
func helper()->int32 effects(){n}
expose func answer()->int32 effects(){helper()}
require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func on_click()->unit effects(console){whisper(n);}";
        let src = format!("func dead()->bool effects(){{false}}\n{live}");
        assert_eq!(check(&src).unwrap_err().len(), 1);
        check(live).unwrap();
    }

    #[test]
    fn unused_nested_initializers_report_declared_effects() {
        for expr in [
            "f()",
            "invoke(f)",
            "if true{false}else{f()}",
            "{const x:bool=invoke(f);x}",
            "{const x:bool=f();false}",
        ] {
            let src = format!(
                "func f()->bool effects(console){{true}}
                require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{
                    const dead:bool=false; const gone:bool={expr}; whisper(f());
                }}"
            );
            let errors = check(&src).unwrap_err();
            assert!(
                errors
                    .iter()
                    .any(|d| d.error == Error::UnusedEffectfulLocal("gone".into()))
            );
        }
    }

    #[test]
    fn storing_a_console_relic_is_effect_free() {
        let src = "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func f()->unit effects(console){whisper(true);}
                   expose func start()->unit effects(console){const dead:func()->unit effects(console)=f;f();}";
        assert_eq!(
            check(src).unwrap_err()[0].error,
            Error::UnusedLocal("dead".into())
        );
    }

    #[test]
    fn dead_closures_still_report_unused_captures() {
        let src = "func old()->bool effects(){true}\r\nrequire func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){\r\n\
                   \tconst x:bool=old();\r\n\
                   \tconst gone:closure(bool)func()->bool effects()=closure(x:bool)func()->bool effects(){\r\n\
                   \t\tconst dead:bool=true; x\r\n\t};\r\n\
                   \tconst y:bool=false;\r\n\
                   \twhisper(invoke(closure(y:bool)func()->bool effects(){const a:bool=true;y}));\r\n}";
        let bad = src.replace("true; x", "x; true");
        let errors = check(&bad).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|d| d.error == Error::UnusedCapture("x".into()))
        );
    }

    #[test]
    fn dead_references_do_not_retain_functions_or_hide_unused_parameters() {
        let live = "func yes()->bool effects(){true}\nfunc no()->bool effects(){false}\n\
                    const choice:func()->bool effects()=if true{yes}else{no};\n";
        let dead = "func old()->bool effects(){false}\nfunc factory()->func()->bool effects() effects(){old}\n\
                    const gone:func()->bool effects()=factory();\n";
        let start = "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(invoke(choice));}";
        let source = format!(
            "{live}{dead}require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{const local:func()->bool effects()=gone;whisper(invoke(choice));}}"
        );
        let errors = check(&source).unwrap_err();
        let names: Vec<_> = errors
            .iter()
            .map(|d| &source[d.span.start..d.span.end])
            .collect();
        assert_eq!(names, ["old", "factory", "gone", "local"]);

        let source = format!(
            "{live}func dead(f:func()->bool effects())->bool effects(){{const x:bool=invoke(f);true}}{start}"
        );
        let errors = check(&source).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|d| d.error == Error::UnusedParameter("f".into()))
        );
    }

    #[test]
    fn unused_diagnostics_include_nested_declarations_and_siblings() {
        let source = concat!(
            "func old()->bool effects(){const ignored:bool=false; true}\r\n",
            "const outer:bool={const a:bool=true; const b:bool=a; b};\r\n",
            "func live(p:bool)->bool effects(){\r\n",
            "\tconst shared:bool=p;\r\n",
            "\tconst dead:bool={const mid:bool={const inner:bool=shared; inner}; mid};\r\n",
            "\tconst next:bool=dead;\r\n",
            "\tif shared {const unused:bool=true; shared} else {false}\r\n",
            "}\r\nrequire func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(live(true));}",
        );
        let errors = check(source).unwrap_err();
        let names: Vec<_> = errors
            .iter()
            .map(|d| &source[d.span.start..d.span.end])
            .collect();
        assert_eq!(
            names,
            [
                "old", "ignored", "outer", "a", "b", "dead", "mid", "inner", "next", "unused"
            ]
        );
    }

    #[test]
    fn parameter_read_only_in_a_dead_nested_chain_is_unused() {
        for call in ["", "whisper(f(true));"] {
            let source = format!(
                "func f(p:bool)->bool effects(){{const dead:bool={{const x:bool=p; x}}; true}}require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{{call}}}"
            );
            let errors = check(&source).unwrap_err();
            assert!(
                errors
                    .iter()
                    .any(|d| d.error == Error::UnusedParameter("p".into()))
            );
        }
    }

    #[test]
    fn unused_parameters_are_reported_even_in_unused_functions() {
        for call in ["", "whisper(f(true,false));"] {
            let source = format!(
                "const dead:bool=true; require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
                 func f(x:bool,_y:bool)->bool effects(){{x}} expose func start()->unit effects(console){{{call}}}"
            );
            let errors = check(&source).unwrap_err();
            assert!(matches!(errors[0].error, Error::Unused(_)));
            assert_eq!(
                errors.last().unwrap().error,
                Error::UnusedParameter("_y".into())
            );
        }
    }

    #[test]
    fn argument_dependencies_follow_only_live_consumers() {
        let live = "func id(x:bool)->bool effects(){x}\nfunc yes()->bool effects(){true}\nconst flag:bool=false;\n";
        let dead = "func no()->bool effects(){false}\nfunc g(x:bool)->bool effects(){id(x==no())}\n\
                    const extra:bool=true;\nconst unused:bool=g(id(extra));\n";
        let output = "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(id(if flag {yes()} else {false}));}";
        let source = format!("{live}{dead}{output}");
        assert_eq!(check(&source).unwrap_err().len(), 4);
    }

    #[test]
    fn reports_adjacent_unused_functions_and_constants() {
        let live = "func live()->bool effects(){true}";
        let source = format!(
            "{live}require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func dead()->bool effects(){{\r\n live()\r\n}}const x:bool=dead();expose func start()->unit effects(console){{whisper(live());}}"
        );
        let errors = check(&source).unwrap_err();
        assert_eq!(errors.len(), 2);
    }

    #[test]
    fn condition_and_both_arms_are_unused_with_their_only_consumer() {
        let source = "const flag:bool=false;\nconst a:int64=int64(4);\nconst b:int64=int64(8);\n\
                      const unused:int64=if flag { a } else { b };\nrequire func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(true);}";
        let errors = check(source).unwrap_err();
        assert_eq!(errors.len(), 4);
    }
}

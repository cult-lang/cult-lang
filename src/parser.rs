use crate::diagnostic::{Diagnostic, Error};
use crate::lexer::{Kind, Token};
use crate::source::Span;
use crate::types::{Effects, Literal, Operator, Signature, Type};

#[derive(Clone, Copy, Debug)]
pub struct Name<'a> {
    pub text: &'a str,
    pub span: Span,
}

#[derive(Debug)]
pub struct Parameter<'a> {
    pub name: Name<'a>,
    pub ty: Type,
}

#[derive(Debug)]
pub struct Constant<'a> {
    pub name: Name<'a>,
    pub ty: Type,
    pub value: Expr<'a>,
    pub span: Span,
}

#[derive(Debug)]
pub struct Block<'a> {
    pub locals: Vec<Constant<'a>>,
    pub result: Expr<'a>,
    pub span: Span,
}

#[derive(Debug)]
pub struct Closure<'a> {
    pub captures: Vec<Parameter<'a>>,
    pub params: Vec<Parameter<'a>>,
    pub effects: Effects,
    pub body: FunctionBody<'a>,
}

#[derive(Debug)]
pub enum Item<'a> {
    Const(Constant<'a>),
    Require {
        name: Name<'a>,
        params: Vec<Parameter<'a>>,
        result: Option<Type>,
        effects: Effects,
        module: Name<'a>,
        field: Name<'a>,
        span: Span,
    },
    Function {
        exposed: bool,
        name: Name<'a>,
        params: Vec<Parameter<'a>>,
        effects: Effects,
        body: FunctionBody<'a>,
        span: Span,
    },
}

#[derive(Debug)]
pub enum FunctionBody<'a> {
    Value(Type, Block<'a>),
    Unit(Vec<Statement<'a>>),
}

#[derive(Debug)]
pub enum Statement<'a> {
    Const(Constant<'a>),
    Call(Name<'a>, Vec<Expr<'a>>),
}

#[derive(Debug)]
pub struct Expr<'a> {
    pub kind: ExprKind<'a>,
    pub span: Span,
}

#[derive(Debug)]
pub enum ExprKind<'a> {
    Literal(Literal),
    Name(Name<'a>),
    Call(Name<'a>, Vec<Expr<'a>>),
    Neg(Box<Expr<'a>>),
    Closure(Box<Closure<'a>>),
    // A flat chain keeps even long sequences of + and - iterative and left associative.
    Chain(Box<Expr<'a>>, Vec<(Operator, Expr<'a>)>),
    Compare(Box<Expr<'a>>, Operator, Box<Expr<'a>>),
    Block(Box<Block<'a>>),
    If(Box<Expr<'a>>, Box<Block<'a>>, Box<Block<'a>>),
}

pub fn parse<'a>(tokens: &[Token<'a>]) -> Result<Vec<Item<'a>>, Diagnostic> {
    let mut parser = Parser { tokens };
    let mut items = Vec::new();
    while parser.peek().kind != Kind::Eof {
        items.push(parser.item()?);
    }
    Ok(items)
}

struct Parser<'t, 'a> {
    tokens: &'t [Token<'a>],
}

// Preserve E0010 for unsupported widths like i64(1) and int128(1).
// An ordinary call such as add(1, 2) should highlight the bare integer.
fn looks_like_integer_width(name: &str) -> bool {
    let prefix = name.trim_end_matches(|c: char| c.is_ascii_digit());
    prefix != name && matches!(prefix, "i" | "int" | "u" | "uint")
}

impl<'a> Parser<'_, 'a> {
    // The lexer always supplies a final EOF token. Never consume it.
    fn peek(&self) -> Token<'a> {
        self.tokens[0]
    }

    fn advance(&mut self) -> Token<'a> {
        let token = self.peek();
        self.tokens = &self.tokens[1..];
        token
    }

    fn error(&self, error: Error) -> Diagnostic {
        Diagnostic {
            span: self.peek().span,
            error,
        }
    }

    fn expect(&mut self, symbol: char) -> Result<Span, Diagnostic> {
        if self.peek().kind != Kind::Symbol(symbol) {
            return Err(self.error(Error::ExpectedSymbol(symbol)));
        }
        Ok(self.advance().span)
    }

    fn name(&mut self) -> Result<Name<'a>, Diagnostic> {
        let Kind::Name(text) = self.peek().kind else {
            return Err(self.error(Error::ExpectedName));
        };
        Ok(Name {
            text,
            span: self.advance().span,
        })
    }

    fn callee(&mut self) -> Result<Name<'a>, Diagnostic> {
        if self.peek().kind == Kind::Invoke {
            return Ok(Name {
                text: "invoke",
                span: self.advance().span,
            });
        }
        self.name()
    }

    fn arrow(&mut self) -> Result<(), Diagnostic> {
        if self.peek().kind != Kind::Arrow {
            return Err(self.error(Error::MissingReturnType));
        }
        self.advance();
        Ok(())
    }

    fn ty(&mut self, depth: usize) -> Result<Type, Diagnostic> {
        let ty = match self.peek().kind {
            Kind::Int32 => Type::Int32,
            Kind::Int64 => Type::Int64,
            Kind::BoolType => Type::Bool,
            Kind::Unit => return Err(self.error(Error::UnitType)),
            Kind::Name("func") | Kind::Closure => {
                if depth >= 64 {
                    return Err(self.error(Error::TypeTooDeep));
                }
                let captures = if self.peek().kind == Kind::Closure {
                    self.captures(|p| p.capture_type(depth + 1))?
                } else {
                    Vec::new()
                };
                self.advance();
                self.expect('(')?;
                let mut width = captures.len() as u32;
                let (params, _) = self.list(|p| {
                    let span = p.peek().span;
                    let ty = p.ty(depth + 1)?;
                    width += ty.width();
                    if width > Signature::MAX_INPUTS {
                        return Err(Diagnostic {
                            span,
                            error: Error::LayoutLimit,
                        });
                    }
                    Ok(ty)
                })?;
                self.arrow()?;
                let (result, effects) = self.result(depth + 1)?;
                return Ok(Type::Func(
                    Signature {
                        captures,
                        params,
                        result,
                        effects,
                    }
                    .into(),
                ));
            }
            _ => return Err(self.error(Error::ExpectedType)),
        };
        self.advance();
        Ok(ty)
    }

    fn result(&mut self, depth: usize) -> Result<(Option<Type>, Effects), Diagnostic> {
        let ty = if self.peek().kind == Kind::Unit {
            self.advance();
            None
        } else {
            Some(self.ty(depth)?)
        };
        if self.peek().kind != Kind::Name("effects") {
            return Err(self.error(Error::MissingEffects));
        }
        self.advance();
        self.expect('(')?;
        let mut effects = Effects::EMPTY;
        self.list(|p| {
            let effect = match p.peek().kind {
                Kind::Name("console") => Effects::CONSOLE,
                Kind::Name("graphics") => Effects::GRAPHICS,
                Kind::Name(other) => return Err(p.error(Error::UnknownEffect(other.into()))),
                _ => return Err(p.error(Error::ExpectedEffect)),
            };
            let combined = effects.union(effect);
            if combined == effects {
                return Err(p.error(Error::DuplicateEffect(effect.names())));
            }
            p.advance();
            effects = combined;
            Ok(())
        })?;
        Ok((ty, effects))
    }

    fn capture_type(&mut self, depth: usize) -> Result<Type, Diagnostic> {
        if self.peek().kind == Kind::Closure {
            return Err(self.error(Error::CaptureClosure));
        }
        self.ty(depth)
    }

    // Both forms require a nonempty environment followed by contextual `func`.
    fn captures<T>(
        &mut self,
        item: impl Fn(&mut Self) -> Result<T, Diagnostic>,
    ) -> Result<Vec<T>, Diagnostic> {
        self.advance();
        self.expect('(')?;
        if self.peek().kind == Kind::Symbol(')') {
            return Err(self.error(Error::EmptyCapture));
        }
        let mut count = 0;
        let (captures, _) = self.list(|p| {
            count += 1;
            if count > 256 {
                return Err(p.error(Error::CaptureLimit));
            }
            item(p)
        })?;
        if self.peek().kind != Kind::Name("func") {
            return Err(self.error(Error::ExpectedFunc));
        }
        Ok(captures)
    }

    fn parameter(&mut self) -> Result<Parameter<'a>, Diagnostic> {
        let name = self.typed_name()?;
        Ok(Parameter {
            name,
            ty: self.ty(0)?,
        })
    }

    fn binding_name(&mut self) -> Result<Name<'a>, Diagnostic> {
        if self.peek().kind == Kind::Name("start") {
            return Err(self.error(Error::ReservedStart));
        }
        self.name()
    }

    fn typed_name(&mut self) -> Result<Name<'a>, Diagnostic> {
        let name = self.binding_name()?;
        if self.peek().kind != Kind::Symbol(':') {
            return Err(self.error(Error::MissingParameterType));
        }
        self.advance();
        Ok(name)
    }

    fn closure(&mut self, depth: usize) -> Result<(Closure<'a>, usize), Diagnostic> {
        let captures = self.captures(|p| {
            let name = p.typed_name()?;
            Ok(Parameter {
                name,
                ty: p.capture_type(0)?,
            })
        })?;
        self.advance();
        self.expect('(')?;
        let (params, _) = self.list(Self::parameter)?;
        self.arrow()?;
        let (effects, body, end) = self.function_body(depth + 1)?;
        Ok((
            Closure {
                captures,
                params,
                effects,
                body,
            },
            end,
        ))
    }

    // The caller consumed '('. A comma always requires another item.
    fn list<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T, Diagnostic>,
    ) -> Result<(Vec<T>, Span), Diagnostic> {
        let mut items = Vec::new();
        while !matches!(self.peek().kind, Kind::Symbol(')') | Kind::Eof) {
            if !items.is_empty() {
                if self.peek().kind != Kind::Symbol(',') {
                    return Err(self.error(Error::ExpectedSeparator));
                }
                let comma = self.advance();
                if self.peek().kind == Kind::Symbol(')') {
                    return Err(Diagnostic {
                        span: comma.span,
                        error: Error::TrailingComma,
                    });
                }
            }
            items.push(item(self)?);
        }
        Ok((items, self.expect(')')?))
    }

    fn item(&mut self) -> Result<Item<'a>, Diagnostic> {
        match self.peek().kind {
            Kind::Const => self.constant(0).map(Item::Const).map_err(|mut diagnostic| {
                if diagnostic.error == Error::StatementInExpression {
                    diagnostic.error = Error::GlobalEffect;
                }
                diagnostic
            }),
            // `func` remains a valid name in existing constant declarations.
            Kind::Require | Kind::Expose | Kind::Name("func") => {
                let first = self.advance();
                let start = first.span.start;
                let exposed = first.kind == Kind::Expose;
                let required = first.kind == Kind::Require;
                if exposed || required {
                    if self.peek().kind != Kind::Name("func") {
                        return Err(self.error(if required {
                            Error::ExpectedRequireFunc
                        } else {
                            Error::ExpectedExposeFunc
                        }));
                    }
                    self.advance();
                }
                let name = if required {
                    self.binding_name()?
                } else {
                    self.name()?
                };
                if name.text == "start" && !exposed {
                    return Err(Diagnostic {
                        span: name.span,
                        error: Error::PrivateStart,
                    });
                }
                self.expect('(')?;
                let (params, _) = self.list(Self::parameter)?;
                self.arrow()?;
                if required {
                    let (result, effects) = self.result(0)?;
                    if self.peek().kind != Kind::Name("from") {
                        return Err(self.error(Error::ExpectedFrom));
                    }
                    self.advance();
                    let module = self.name()?;
                    self.expect('.')?;
                    let field = self.name()?;
                    let end = self.expect(';')?.end;
                    return Ok(Item::Require {
                        name,
                        params,
                        result,
                        effects,
                        module,
                        field,
                        span: Span { start, end },
                    });
                }
                let unit = self.peek().kind == Kind::Unit;
                if name.text == "start" && (!params.is_empty() || !unit) {
                    return Err(Diagnostic {
                        span: name.span,
                        error: Error::StartSignature,
                    });
                }
                let (effects, body, end) = self.function_body(0)?;
                Ok(Item::Function {
                    exposed,
                    name,
                    params,
                    effects,
                    body,
                    span: Span { start, end },
                })
            }
            Kind::Invoke => Err(self.error(Error::TopLevelStatement)),
            Kind::Name(_) if self.tokens[1].kind == Kind::Symbol('(') => {
                Err(self.error(Error::TopLevelStatement))
            }
            _ => Err(self.error(Error::ExpectedStatement)),
        }
    }

    fn function_body(
        &mut self,
        depth: usize,
    ) -> Result<(Effects, FunctionBody<'a>, usize), Diagnostic> {
        let (result, effects) = self.result(0)?;
        if let Some(ty) = result {
            let block = self.block(depth)?;
            let end = block.span.end;
            return Ok((effects, FunctionBody::Value(ty, block), end));
        }
        self.expect('{')?;
        let mut statements = Vec::new();
        while !matches!(self.peek().kind, Kind::Symbol('}') | Kind::Eof) {
            statements.push(self.statement(depth)?);
        }
        Ok((
            effects,
            FunctionBody::Unit(statements),
            self.expect('}')?.end,
        ))
    }

    fn statement(&mut self, depth: usize) -> Result<Statement<'a>, Diagnostic> {
        match self.peek().kind {
            Kind::Const => Ok(Statement::Const(self.constant(depth)?)),
            Kind::Name(_) | Kind::Invoke if self.tokens[1].kind == Kind::Symbol('(') => {
                let name = self.callee()?;
                self.advance();
                let (args, _) = self.list(|p| p.expression(depth + 1))?;
                if self.peek().kind == Kind::Symbol('(') {
                    return Err(self.error(Error::DirectRelicCall));
                }
                self.expect(';')?;
                Ok(Statement::Call(name, args))
            }
            _ => Err(self.error(Error::ExpectedUnitStatement)),
        }
    }

    fn constant(&mut self, depth: usize) -> Result<Constant<'a>, Diagnostic> {
        let start = self.advance().span.start;
        let name = self.binding_name()?;
        if self.peek().kind != Kind::Symbol(':') {
            return Err(self.error(Error::MissingAnnotation));
        }
        self.advance();
        let ty = self.ty(0)?;
        self.expect('=')?;
        let value = self.expression(depth)?;
        let end = self.expect(';')?.end;
        Ok(Constant {
            name,
            ty,
            value,
            span: Span { start, end },
        })
    }

    fn block(&mut self, depth: usize) -> Result<Block<'a>, Diagnostic> {
        let start = self.expect('{')?.start;
        let mut locals = Vec::new();
        while self.peek().kind == Kind::Const {
            locals.push(self.constant(depth)?);
        }
        let result = self.expression(depth)?;
        if matches!(result.kind, ExprKind::Call(..)) && self.peek().kind == Kind::Symbol(';') {
            return Err(self.error(Error::StatementInExpression));
        }
        let end = self.expect('}')?.end;
        Ok(Block {
            locals,
            result,
            span: Span { start, end },
        })
    }

    fn expression(&mut self, depth: usize) -> Result<Expr<'a>, Diagnostic> {
        let left = self.sum(depth)?;
        let Kind::Compare(op) = self.peek().kind else {
            return Ok(left);
        };
        self.advance();
        let right = self.sum(depth)?;
        if matches!(self.peek().kind, Kind::Compare(_)) {
            return Err(self.error(Error::ChainedComparison));
        }
        Ok(Expr {
            span: Span {
                start: left.span.start,
                end: right.span.end,
            },
            kind: ExprKind::Compare(Box::new(left), op, Box::new(right)),
        })
    }

    fn sum(&mut self, depth: usize) -> Result<Expr<'a>, Diagnostic> {
        let first = self.operand(depth)?;
        let mut rest = Vec::new();
        loop {
            let op = match self.peek().kind {
                Kind::Symbol('+') => Operator::Add,
                Kind::Symbol('-') => Operator::Sub,
                _ => break,
            };
            self.advance();
            rest.push((op, self.operand(depth)?));
        }
        let Some((_, last)) = rest.last() else {
            return Ok(first);
        };
        Ok(Expr {
            span: Span {
                start: first.span.start,
                end: last.span.end,
            },
            kind: ExprKind::Chain(Box::new(first), rest),
        })
    }

    fn operand(&mut self, depth: usize) -> Result<Expr<'a>, Diagnostic> {
        if depth > 64 {
            return Err(self.error(Error::TooDeep));
        }
        let token = self.peek();
        let mut span = token.span;
        let kind = match token.kind {
            Kind::Unit => return Err(self.error(Error::UnitType)),
            Kind::Integer(_) => return Err(self.error(Error::BareInteger)),
            Kind::BoolType => return Err(self.error(Error::ExpectedBoolLiteral)),
            Kind::Int32 | Kind::Int64 => {
                let ty = self.ty(0)?;
                let value = self.integer(ty)?;
                span.end = self.expect(')')?.end;
                ExprKind::Literal(value)
            }
            Kind::Bool(value) => {
                self.advance();
                ExprKind::Literal(Literal::Bool(value))
            }
            Kind::Closure => {
                let (closure, end) = self.closure(depth)?;
                span.end = end;
                ExprKind::Closure(Box::new(closure))
            }
            Kind::Symbol('-') => {
                self.advance();
                if matches!(self.peek().kind, Kind::Integer(_)) {
                    span.end = self.peek().span.end;
                    return Err(Diagnostic {
                        span,
                        error: Error::BareInteger,
                    });
                }
                let inner = self.operand(depth + 1)?;
                span.end = inner.span.end;
                ExprKind::Neg(Box::new(inner))
            }
            Kind::Name(_) | Kind::Invoke => {
                let name = self.callee()?;
                if token.kind == Kind::Invoke || self.peek().kind == Kind::Symbol('(') {
                    self.expect('(')?;
                    if matches!(self.peek().kind, Kind::Integer(_))
                        && looks_like_integer_width(name.text)
                    {
                        return Err(Diagnostic {
                            span,
                            error: Error::ExpectedType,
                        });
                    }
                    let (args, close) = self.list(|p| p.expression(depth + 1))?;
                    span.end = close.end;
                    ExprKind::Call(name, args)
                } else {
                    ExprKind::Name(name)
                }
            }
            Kind::Symbol('(') => {
                self.advance();
                let inner = self.expression(depth + 1)?;
                span.end = self.expect(')')?.end;
                inner.kind
            }
            Kind::Symbol('{') => {
                let block = self.block(depth + 1)?;
                span = block.span;
                ExprKind::Block(Box::new(block))
            }
            Kind::If => {
                self.advance();
                let condition = self.expression(depth + 1)?;
                let yes = self.block(depth + 1)?;
                if self.peek().kind != Kind::Else {
                    return Err(self.error(Error::MissingElse));
                }
                self.advance();
                let no = self.block(depth + 1)?;
                span.end = no.span.end;
                ExprKind::If(Box::new(condition), Box::new(yes), Box::new(no))
            }
            _ => return Err(self.error(Error::ExpectedOperand)),
        };
        if self.peek().kind == Kind::Symbol('(') {
            return Err(self.error(Error::DirectRelicCall));
        }
        Ok(Expr { kind, span })
    }

    fn integer(&mut self, ty: Type) -> Result<Literal, Diagnostic> {
        self.expect('(')?;
        let start = self.peek().span.start;
        let negative = self.peek().kind == Kind::Symbol('-');
        if negative {
            self.advance();
        }
        let Kind::Integer(digits) = self.peek().kind else {
            return Err(self.error(Error::ExpectedDecimal));
        };
        let end = self.advance().span.end;
        if !matches!(self.peek().kind, Kind::Symbol(')') | Kind::Eof) {
            return Err(self.error(Error::ExpectedDecimal));
        }
        // Apply the sign in a wider type so both signed minima are representable.
        let number = digits
            .parse::<i128>()
            .ok()
            .map(|n| if negative { -n } else { n });
        number
            .and_then(|n| match ty {
                Type::Int32 => i32::try_from(n).ok().map(Literal::Int32),
                Type::Int64 => i64::try_from(n).ok().map(Literal::Int64),
                Type::Bool | Type::Func(_) => unreachable!(),
            })
            .ok_or(Diagnostic {
                span: Span { start, end },
                error: Error::OutOfRange(ty),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    fn unit(statements: &str) -> String {
        format!("expose func start()->unit effects(console){{{statements}}}")
    }

    #[test]
    fn requirement_keeps_source_signature_path_and_deletion_span() {
        let source =
            "  require func whisper(a:bool,b:int64)->int32 effects() from device_v2 . read; ";
        let ast = parse(&lex(source).unwrap()).unwrap();
        let [
            Item::Require {
                name,
                params,
                result,
                effects,
                module,
                field,
                span,
            },
        ] = ast.as_slice()
        else {
            panic!()
        };
        assert_eq!(
            (name.text, module.text, field.text),
            ("whisper", "device_v2", "read")
        );
        assert_eq!(params[0].ty, Type::Bool);
        assert_eq!(params[1].ty, Type::Int64);
        assert_eq!(*result, Some(Type::Int32));
        assert_eq!(*effects, Effects::EMPTY);
        assert_eq!(&source[span.start..span.end], source.trim());
    }

    #[test]
    fn requirements_need_an_explicit_signature_and_path() {
        for (tail, error) in [
            ("other", Error::ExpectedRequireFunc),
            ("func start()", Error::ReservedStart),
            ("func f(n)", Error::MissingParameterType),
            ("func f()", Error::MissingReturnType),
            ("func f()->unit from a.b;", Error::MissingEffects),
            ("func f()->unit effects() {}", Error::ExpectedFrom),
            (
                "func f()->unit effects() from a;",
                Error::ExpectedSymbol('.'),
            ),
            ("func f()->unit effects() from a.;", Error::ExpectedName),
            (
                "func f()->unit effects() from a.b",
                Error::ExpectedSymbol(';'),
            ),
        ] {
            let source = format!("require {tail}");
            assert_eq!(parse(&lex(&source).unwrap()).unwrap_err().error, error);
        }
        let source = unit("require func f()->unit effects() from a.b;");
        assert_eq!(
            parse(&lex(&source).unwrap()).unwrap_err().error,
            Error::ExpectedUnitStatement
        );
    }

    fn single_output<'a>(item: &'a Item<'a>) -> &'a Expr<'a> {
        let Item::Function {
            body: FunctionBody::Unit(statements),
            ..
        } = item
        else {
            panic!()
        };
        let [Statement::Call(_, args)] = statements.as_slice() else {
            panic!()
        };
        &args[0]
    }

    #[test]
    fn closure_annotations_and_expressions_keep_distinct_spans() {
        let expr = "closure(func:int32,f:func(int32)->bool effects()) func(n:int32)->bool effects() {invoke(f,func+n)}";
        let source = format!(
            "const c:closure(int32,func(int32)->bool effects())func(int32)->bool effects()={expr};"
        );
        let ast = parse(&lex(&source).unwrap()).unwrap();
        let Item::Const(c) = &ast[0] else { panic!() };
        let ExprKind::Closure(literal) = &c.value.kind else {
            panic!()
        };
        let text = |s: Span| &source[s.start..s.end];
        assert_eq!(
            c.ty.to_string(),
            "closure(int32, func(int32) -> bool effects()) func(int32) -> bool effects()"
        );
        assert_eq!(text(c.value.span), expr);
        assert_eq!(text(literal.captures[0].name.span), "func");
        assert_eq!(text(literal.captures[1].name.span), "f");
        assert_eq!(text(literal.params[0].name.span), "n");
        let FunctionBody::Value(_, block) = &literal.body else {
            panic!()
        };
        assert_eq!(text(block.span), "{invoke(f,func+n)}");
        assert_eq!(text(block.result.span), "invoke(f,func+n)");
        for end in 1..source.len() {
            let prefix = &source[..end];
            if let Ok(tokens) = lex(prefix) {
                let e = parse(&tokens).unwrap_err();
                assert!(prefix.get(e.span.start..e.span.end).is_some());
            }
        }
    }

    #[test]
    fn malformed_capture_lists_and_bodies_point_to_the_offending_token() {
        for (src, error, token) in [
            ("const closure:bool=true;", Error::ExpectedName, "closure"),
            (
                "const c:closure()func()->bool effects()=x;",
                Error::EmptyCapture,
                ")",
            ),
            (
                "const c:closure(x:bool)func()->bool effects()=x;",
                Error::ExpectedType,
                "x",
            ),
            (
                "const c:closure(bool,)func()->bool effects()=x;",
                Error::TrailingComma,
                ",",
            ),
            (
                "const c:closure(bool)fn()->bool effects()=x;",
                Error::ExpectedFunc,
                "fn",
            ),
            (
                "const c:closure(closure(bool)func()->bool effects())func()->bool effects()=x;",
                Error::CaptureClosure,
                "closure",
            ),
            (
                "const c:closure(bool)func()->unit=x;",
                Error::MissingEffects,
                "=",
            ),
            (
                "const c:bool=closure()func()->bool effects(){true};",
                Error::EmptyCapture,
                ")",
            ),
            (
                "const c:bool=closure(x)func()->bool effects(){x};",
                Error::MissingParameterType,
                ")",
            ),
            (
                "const c:bool=closure(x:bool,)func()->bool effects(){x};",
                Error::TrailingComma,
                ",",
            ),
            (
                "const c:bool=closure(x:bool)func()->unit{};",
                Error::MissingEffects,
                "{",
            ),
            (
                "const c:bool=closure(x:bool)func()->bool effects(){};",
                Error::ExpectedOperand,
                "}",
            ),
            (
                "const c:bool=closure(x:bool)func()->bool effects(){x}();",
                Error::DirectRelicCall,
                "(",
            ),
        ] {
            let d = parse(&lex(src).unwrap()).unwrap_err();
            assert_eq!(d.error, error, "{src}");
            assert_eq!(&src[d.span.start..d.span.end], token, "{src}");
        }
    }

    #[test]
    fn closure_nesting_and_layout_are_bounded_even_on_unterminated_input() {
        for (prefix, repeated, error) in [
            (
                "const c:bool=",
                "closure(x:bool)func()->bool effects(){",
                Error::TooDeep,
            ),
            ("const c:", "closure(bool)func()->", Error::TypeTooDeep),
            ("const c:", "closure(func(", Error::TypeTooDeep),
            ("const c:closure(", "bool,", Error::CaptureLimit),
            ("const c:bool=closure(", "x:bool,", Error::CaptureLimit),
            (
                "const c:closure(bool)func(",
                "closure(bool)func()->bool effects(),",
                Error::LayoutLimit,
            ),
        ] {
            let src = format!("{prefix}{}", repeated.repeat(10_000));
            assert_eq!(parse(&lex(&src).unwrap()).unwrap_err().error, error);
        }
        let src = format!(
            "const c:{}bool{}=x;",
            "closure(bool)func()->".repeat(64),
            " effects()".repeat(64)
        );
        parse(&lex(&src).unwrap()).unwrap();
    }

    #[test]
    fn function_annotations_require_explicit_signatures() {
        let source =
            "const f:func(func()->int64 effects(),bool)->func(int32)->bool effects() effects()=g;";
        let ast = parse(&lex(source).unwrap()).unwrap();
        let [Item::Const(c)] = ast.as_slice() else {
            panic!()
        };
        assert_eq!(
            c.ty.to_string(),
            "func(func() -> int64 effects(), bool) -> func(int32) -> bool effects() effects()"
        );
        for (ty, error) in [
            ("func", Error::ExpectedSymbol('(')),
            ("func(bool)", Error::MissingReturnType),
            ("func()->", Error::ExpectedType),
            ("func(a:bool)->bool effects()", Error::ExpectedType),
            ("func(bool,)->bool effects()", Error::TrailingComma),
            ("func(unit)->bool effects()", Error::UnitType),
            ("func(func()->unit)->bool effects()", Error::MissingEffects),
            (
                "func()->func(int32)->unit effects(console)",
                Error::MissingEffects,
            ),
        ] {
            let source = format!("const f:{ty}=g;");
            assert_eq!(
                parse(&lex(&source).unwrap()).unwrap_err().error,
                error,
                "{ty}"
            );
        }
    }

    #[test]
    fn effect_annotation_errors_point_at_the_first_offending_token() {
        for (source, error, token) in [
            ("expose func start()->unit {}", Error::MissingEffects, "{"),
            ("func f()->bool", Error::MissingEffects, ""),
            (
                "func f(g:func()->bool)->bool effects(){true}",
                Error::MissingEffects,
                ")",
            ),
            (
                "const x:closure(bool)func()->bool=g;",
                Error::MissingEffects,
                "=",
            ),
            (
                "const x:bool=closure(a:bool)func()->bool{a};",
                Error::MissingEffects,
                "{",
            ),
            (
                "expose func start()->unit effects(io){}",
                Error::UnknownEffect("io".into()),
                "io",
            ),
            (
                "expose func start()->unit effects(whisper){}",
                Error::UnknownEffect("whisper".into()),
                "whisper",
            ),
            (
                "const f:func()->unit effects(console,console)=x;",
                Error::DuplicateEffect("console"),
                "console",
            ),
            (
                "expose func start()->unit effects(graphics,console,graphics){}",
                Error::DuplicateEffect("graphics"),
                "graphics",
            ),
            (
                "func f()->unit effects(graphics,Graphics){}",
                Error::UnknownEffect("Graphics".into()),
                "Graphics",
            ),
            (
                "expose func start()->unit effects(console,){}",
                Error::TrailingComma,
                ",",
            ),
        ] {
            let d = parse(&lex(source).unwrap()).unwrap_err();
            assert_eq!(d.error, error, "{source}");
            assert_eq!(&source[d.span.start..d.span.end], token);
            if matches!(error, Error::DuplicateEffect(_)) {
                assert_eq!(d.span.start, source.rfind(token).unwrap());
            }
        }
    }

    #[test]
    fn type_depth_is_bounded_along_parameters_and_results() {
        for (open, close) in [("func(", ")->bool effects()"), ("func()->", " effects()")] {
            for n in [64, 65, 10_000] {
                let source = format!("const f:{}bool{}=g;", open.repeat(n), close.repeat(n));
                let ast = parse(&lex(&source).unwrap());
                if n == 64 {
                    ast.unwrap();
                } else {
                    assert_eq!(ast.unwrap_err().error, Error::TypeTooDeep);
                }
            }
        }
        let source = format!(
            "func id(b:bool)->bool effects(){{b}}
             require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
             expose func start()->unit effects(console){{whisper({}true{});}}",
            "invoke(id,".repeat(63),
            ")".repeat(63)
        );
        crate::check(&source).unwrap();
        let source = source.replace("true", "invoke(id,true)");
        assert_eq!(crate::check(&source).unwrap_err()[0].error, Error::TooDeep);
    }

    #[test]
    fn start_is_reserved_in_every_binding_position() {
        for src in [
            "const start:bool=true;",
            "func f(start:bool)->bool effects(){start}",
            "expose func start()->unit effects(){const start:bool=true;}",
            "func f()->bool effects(){{const start:bool=true; start}}",
            "const f:bool=closure(start:bool)func()->bool effects(){true};",
            "const f:bool=closure(x:bool)func(start:bool)->bool effects(){true};",
        ] {
            let d = parse(&lex(src).unwrap()).unwrap_err();
            assert_eq!(d.error, Error::ReservedStart);
            assert_eq!(&src[d.span.start..d.span.end], "start");
        }
    }

    #[test]
    fn unit_statements_preserve_order_and_call_spans() {
        let source = unit("print(true); const n:int32=int32(2); whisper(n); finish();");
        let ast = parse(&lex(&source).unwrap()).unwrap();
        let [
            Item::Function {
                name,
                body: FunctionBody::Unit(statements),
                span,
                exposed: true,
                ..
            },
        ] = ast.as_slice()
        else {
            panic!()
        };
        assert_eq!(name.text, "start");
        assert_eq!(&source[span.start..span.end], source);
        let [
            Statement::Call(print, args),
            Statement::Const(n),
            Statement::Call(_, values),
            Statement::Call(finish, empty),
        ] = statements.as_slice()
        else {
            panic!()
        };
        assert_eq!(&source[print.span.start..print.span.end], "print");
        assert_eq!(&source[args[0].span.start..args[0].span.end], "true");
        assert_eq!(&source[n.span.start..n.span.end], "const n:int32=int32(2);");
        assert_eq!(&source[values[0].span.start..values[0].span.end], "n");
        assert_eq!(finish.text, "finish");
        assert!(empty.is_empty());
    }

    #[test]
    fn unit_is_return_only_and_statement_bodies_have_no_result() {
        for (source, error) in [
            ("const x:unit=true;", Error::UnitType),
            ("func f(x:unit)->unit effects(console){}", Error::UnitType),
            (
                "expose func start()->unit effects(console){const x:unit=true;}",
                Error::UnitType,
            ),
            (
                "expose func start()->unit effects(console){whisper(unit);}",
                Error::UnitType,
            ),
            (
                "expose func start()->unit effects(console){true}",
                Error::ExpectedUnitStatement,
            ),
            (
                "expose func start()->unit effects(console){int32(1);}",
                Error::ExpectedUnitStatement,
            ),
            (
                "expose func start()->unit effects(console){(f());}",
                Error::ExpectedUnitStatement,
            ),
            (
                "expose func start()->unit effects(console){f()}",
                Error::ExpectedSymbol(';'),
            ),
            (
                "expose func start()->unit effects(console){f(true,);}",
                Error::TrailingComma,
            ),
            (
                "expose func start()->unit effects(console){whisper(false)}",
                Error::ExpectedSymbol(';'),
            ),
            (
                "expose func start()->unit effects(console){func nested()->unit effects(console){}}",
                Error::ExpectedUnitStatement,
            ),
            (
                "expose func start()->unit effects(console){if true{true}else{false}}",
                Error::ExpectedUnitStatement,
            ),
            (
                "expose func start()->unit effects(console){whisper({print(); true});}",
                Error::StatementInExpression,
            ),
            (
                "expose func start()->unit effects(console){whisper(false);",
                Error::ExpectedSymbol('}'),
            ),
            (
                "expose func start()->unit effects(console){};",
                Error::ExpectedStatement,
            ),
        ] {
            assert_eq!(
                parse(&lex(source).unwrap()).unwrap_err().error,
                error,
                "{source}"
            );
        }
    }

    #[test]
    fn block_declarations_and_results_keep_separate_spans() {
        let source = "func f()->bool effects(){const x:bool={ true }; if x {const y:bool=x; y} else {false}}";
        let ast = parse(&lex(source).unwrap()).unwrap();
        let [
            Item::Function {
                body: FunctionBody::Value(_, body),
                ..
            },
        ] = ast.as_slice()
        else {
            panic!()
        };
        let text = |s: Span| &source[s.start..s.end];
        assert_eq!(text(body.span), &source[24..]);
        let [x] = body.locals.as_slice() else {
            panic!()
        };
        assert_eq!(text(x.span), "const x:bool={ true };");
        assert_eq!(text(x.name.span), "x");
        assert_eq!(text(x.value.span), "{ true }");
        let ExprKind::Block(inner) = &x.value.kind else {
            panic!()
        };
        assert_eq!(text(inner.result.span), "true");
        let ExprKind::If(_, yes, no) = &body.result.kind else {
            panic!()
        };
        assert_eq!(text(yes.span), "{const y:bool=x; y}");
        assert_eq!(text(yes.locals[0].span), "const y:bool=x;");
        assert_eq!(text(yes.result.span), "y");
        assert_eq!(text(no.span), "{false}");
        assert_eq!(
            text(body.result.span),
            "if x {const y:bool=x; y} else {false}"
        );
    }

    #[test]
    fn all_blocks_require_typed_declarations_then_one_unterminated_result() {
        for (contents, error, token) in [
            ("const x = true; x", Error::MissingAnnotation, "="),
            ("const x: = true; x", Error::ExpectedType, "="),
            ("const x:bool=true x", Error::ExpectedSymbol(';'), "x"),
            ("const x:int32=1; x", Error::BareInteger, "1"),
            ("const x:bool=true;", Error::ExpectedOperand, "}"),
            ("const x:bool=true; x;", Error::ExpectedSymbol('}'), ";"),
            (
                "const x:bool=true; x=false",
                Error::ExpectedSymbol('}'),
                "=",
            ),
            (
                "const x:bool=true; whisper(x); x",
                Error::StatementInExpression,
                ";",
            ),
            (
                "func g()->bool effects(){true} g()",
                Error::ExpectedSymbol('}'),
                "g",
            ),
            (
                "true const x:bool=false; x",
                Error::ExpectedSymbol('}'),
                "const",
            ),
        ] {
            for source in [
                format!("func f()->bool effects(){{{contents}}}"),
                unit(&format!("whisper({{{contents}}});")),
                unit(&format!("whisper(if true{{{contents}}}else{{false}});")),
                unit(&format!("whisper(if false{{true}}else{{{contents}}});")),
            ] {
                let diagnostic = parse(&lex(&source).unwrap()).unwrap_err();
                assert_eq!(diagnostic.error, error, "{source}");
                assert_eq!(
                    &source[diagnostic.span.start..diagnostic.span.end],
                    token,
                    "{source}"
                );
            }
        }
    }

    #[test]
    fn function_and_call_spans_include_delimiters_but_names_do_not() {
        let source = "func ready() -> bool effects() { true }\nexpose func start()->unit effects(console){whisper(ready ( ));}";
        let ast = parse(&lex(source).unwrap()).unwrap();
        let [
            Item::Function {
                params,
                name,
                body: FunctionBody::Value(Type::Bool, body),
                span,
                effects: Effects::EMPTY,
                exposed: false,
            },
            start,
        ] = ast.as_slice()
        else {
            panic!("{ast:?}");
        };
        assert_eq!(
            &source[span.start..span.end],
            "func ready() -> bool effects() { true }"
        );
        assert_eq!(&source[name.span.start..name.span.end], "ready");
        assert!(params.is_empty());
        assert_eq!(
            &source[body.result.span.start..body.result.span.end],
            "true"
        );
        let call = single_output(start);
        let ExprKind::Call(target, args) = &call.kind else {
            panic!()
        };
        assert!(args.is_empty());
        assert_eq!(&source[call.span.start..call.span.end], "ready ( )");
        assert_eq!(&source[target.span.start..target.span.end], "ready");
    }

    #[test]
    fn parameter_names_and_argument_expressions_keep_their_own_spans() {
        let source = "func f(a: int64, flag: bool) -> int64 effects() { a }
                      expose func start()->unit effects(console){whisper(f( -n + g(n, true), (x != y) ));}";
        let ast = parse(&lex(source).unwrap()).unwrap();
        let [Item::Function { params, .. }, start] = ast.as_slice() else {
            panic!("{ast:?}");
        };
        let text = |s: Span| &source[s.start..s.end];
        assert_eq!(params.len(), 2);
        assert_eq!(
            (text(params[0].name.span), params[0].ty.clone()),
            ("a", Type::Int64)
        );
        assert_eq!(
            (text(params[1].name.span), params[1].ty.clone()),
            ("flag", Type::Bool)
        );
        let call = single_output(start);
        let ExprKind::Call(target, args) = &call.kind else {
            panic!()
        };
        assert_eq!(text(target.span), "f");
        assert_eq!(text(call.span), "f( -n + g(n, true), (x != y) )");
        assert_eq!(args.len(), 2);
        assert_eq!(text(args[0].span), "-n + g(n, true)");
        assert_eq!(text(args[1].span), "(x != y)");
    }

    #[test]
    fn functions_require_parentheses_a_type_and_a_result() {
        for (source, error) in [
            (
                "func f -> bool effects() { true }",
                Error::ExpectedSymbol('('),
            ),
            (
                "func f(x) -> bool effects() { x }",
                Error::MissingParameterType,
            ),
            ("func f(x bool)", Error::MissingParameterType),
            ("func f(: bool)", Error::ExpectedName),
            ("func f(bool: bool)", Error::ExpectedName),
            ("func f(x:)", Error::ExpectedType),
            ("func f(x: int16)", Error::ExpectedType),
            ("func f(x: bool y: bool)", Error::ExpectedSeparator),
            ("func f(x: bool,)", Error::TrailingComma),
            ("func f(,x: bool)", Error::ExpectedName),
            ("func f(x: bool,,y: bool)", Error::ExpectedName),
            (
                "func f(x: bool) -> bool effects() { x = false }",
                Error::ExpectedSymbol('}'),
            ),
            (
                "func f(x: bool) -> bool effects() { const a: bool = x; }",
                Error::ExpectedOperand,
            ),
            ("func f() { true }", Error::MissingReturnType),
            ("func f() - > bool { true }", Error::MissingReturnType),
            ("func f() -> { true }", Error::ExpectedType),
            ("func f() -> i32 { int32(1) }", Error::ExpectedType),
            ("func f() -> int32 effects() { 1 }", Error::BareInteger),
            ("func f() -> bool effects() {}", Error::ExpectedOperand),
            (
                "func f() -> bool effects() { true; }",
                Error::ExpectedSymbol('}'),
            ),
            (
                "func f() -> bool effects() { true false }",
                Error::ExpectedSymbol('}'),
            ),
            (
                "func f() -> bool effects() { true };",
                Error::ExpectedStatement,
            ),
            (
                "expose func start()->unit effects(console){whisper(f(true false));}",
                Error::ExpectedSeparator,
            ),
            (
                "expose func start()->unit effects(console){whisper(f(true,));}",
                Error::TrailingComma,
            ),
            (
                "expose func start()->unit effects(console){whisper(f(,true));}",
                Error::ExpectedOperand,
            ),
            (
                "expose func start()->unit effects(console){whisper(f(true,,false));}",
                Error::ExpectedOperand,
            ),
            (
                "expose func start()->unit effects(console){whisper(f(x: true));}",
                Error::ExpectedSeparator,
            ),
            (
                "expose func start()->unit effects(console){whisper(f(",
                Error::ExpectedSymbol(')'),
            ),
        ] {
            assert_eq!(
                parse(&lex(source).unwrap()).unwrap_err().error,
                error,
                "{source}"
            );
        }
    }

    #[test]
    fn arithmetic_is_a_left_to_right_chain_tighter_than_comparison() {
        let source = unit("whisper(int32(9)-int32(4)-(int32(2)+int32(1)) >= int32(2));");
        let ast = parse(&lex(&source).unwrap()).unwrap();
        let expr = single_output(&ast[0]);
        let ExprKind::Compare(left, Operator::Ge, _) = &expr.kind else {
            panic!()
        };
        let ExprKind::Chain(first, rest) = &left.kind else {
            panic!()
        };
        assert!(matches!(first.kind, ExprKind::Literal(Literal::Int32(9))));
        assert_eq!(rest.len(), 2);
        assert!(rest.iter().all(|(op, _)| *op == Operator::Sub));
        assert!(matches!(
            rest[0].1.kind,
            ExprKind::Literal(Literal::Int32(4))
        ));
        assert!(matches!(rest[1].1.kind, ExprKind::Chain(_, _)));
    }

    #[test]
    fn signed_literal_limits() {
        for (source, expected) in [
            ("int32(-2147483648)", Literal::Int32(i32::MIN)),
            ("int32(2147483647)", Literal::Int32(i32::MAX)),
            ("int64(-9223372036854775808)", Literal::Int64(i64::MIN)),
            ("int64(9223372036854775807)", Literal::Int64(i64::MAX)),
        ] {
            let source = unit(&format!("whisper({source});"));
            let ast = parse(&lex(&source).unwrap()).unwrap();
            let value = single_output(&ast[0]);
            assert!(matches!(value.kind, ExprKind::Literal(n) if n == expected));
        }
        for (ty, n) in [
            (Type::Int32, "2147483648"),
            (Type::Int32, "-2147483649"),
            (Type::Int32, "999999999999999999999999999999"),
            (Type::Int64, "9223372036854775808"),
            (Type::Int64, "-9223372036854775809"),
            (
                Type::Int64,
                "-999999999999999999999999999999999999999999999999999",
            ),
        ] {
            let source = unit(&format!("whisper({ty}({n}));"));
            let start = source.find(n).unwrap();
            assert_eq!(
                parse(&lex(&source).unwrap()).unwrap_err(),
                Diagnostic {
                    span: Span {
                        start,
                        end: start + n.len()
                    },
                    error: Error::OutOfRange(ty),
                }
            );
        }
    }

    #[test]
    fn missing_semicolon_points_at_eof() {
        assert_eq!(
            parse(&lex("expose func start()->unit effects(console){whisper(int32(1))").unwrap())
                .unwrap_err(),
            Diagnostic {
                span: Span { start: 60, end: 60 },
                error: Error::ExpectedSymbol(';'),
            }
        );
    }

    #[test]
    fn syntax_errors_point_to_the_unexpected_token() {
        for (source, start, end, error) in [
            ("x = true;", 0, 1, Error::ExpectedStatement),
            ("const require: bool=true;", 6, 13, Error::ExpectedName),
            ("const x: bool true;", 14, 18, Error::ExpectedSymbol('=')),
            ("whisper(int32(1)+);", 17, 18, Error::ExpectedOperand),
            ("whisper((true);", 14, 15, Error::ExpectedSeparator),
            ("const x = true;", 8, 9, Error::MissingAnnotation),
            ("const x: = true;", 9, 10, Error::ExpectedType),
            ("const x: int16 = int32(1);", 9, 14, Error::ExpectedType),
            ("whisper(i64(1));", 8, 11, Error::ExpectedType),
            ("whisper(int128(1));", 8, 14, Error::ExpectedType),
            ("whisper(add(10, 20));", 12, 14, Error::BareInteger),
            ("whisper(intFoo(-1));", 15, 17, Error::BareInteger),
            ("whisper(f(true, 2));", 16, 17, Error::BareInteger),
            ("func f(x, y: bool)", 8, 9, Error::MissingParameterType),
            ("func f(x: xyz)", 10, 13, Error::ExpectedType),
            ("whisper(bool(true));", 8, 12, Error::ExpectedBoolLiteral),
            ("whisper(123);", 8, 11, Error::BareInteger),
            ("whisper(-123);", 8, 12, Error::BareInteger),
            (
                "whisper(true == false != true);",
                22,
                24,
                Error::ChainedComparison,
            ),
            ("whisper(a < b <= c);", 14, 16, Error::ChainedComparison),
            ("whisper(a < b == c);", 14, 16, Error::ChainedComparison),
            ("whisper(if true { false });", 25, 26, Error::MissingElse),
        ] {
            let (source, offset) = if source.starts_with("whisper") {
                (
                    unit(source),
                    "expose func start()->unit effects(console){".len(),
                )
            } else {
                (source.into(), 0)
            };
            assert_eq!(
                parse(&lex(&source).unwrap()).unwrap_err(),
                Diagnostic {
                    span: Span {
                        start: offset + start,
                        end: offset + end
                    },
                    error
                },
                "{source}"
            );
        }
    }

    #[test]
    fn literal_constructors_are_never_casts_or_general_expressions() {
        for ty in ["int32", "int64"] {
            for argument in [
                "",
                "x",
                "true",
                "int32(3)",
                "int64(3)",
                "(3)",
                "--1",
                "+2",
                "1 + 2",
                "-x",
                "if true { x } else { y }",
            ] {
                let source = unit(&format!("whisper({ty}({argument}));"));
                assert_eq!(
                    parse(&lex(&source).unwrap()).unwrap_err().error,
                    Error::ExpectedDecimal,
                    "{source}"
                );
            }
        }
    }

    #[test]
    fn annotations_and_widths_are_independent_and_required_everywhere() {
        for (source, error) in [
            ("const n = int64(1);", Error::MissingAnnotation),
            ("const n = 1;", Error::MissingAnnotation),
            ("const n: i32 = int32(1);", Error::ExpectedType),
            ("const n: boolean = true;", Error::ExpectedType),
            ("const n: Int64 = int64(1);", Error::ExpectedType),
            ("const n: int32 = 1;", Error::BareInteger),
            ("const n: int64 = -1;", Error::BareInteger),
            ("whisper(-123);", Error::BareInteger),
            ("whisper((1));", Error::BareInteger),
            ("whisper(int64(2) + 1);", Error::BareInteger),
            ("whisper(int32(1) < 2);", Error::BareInteger),
            ("whisper(if 1 { true } else { false });", Error::BareInteger),
            (
                "whisper(if true { 1 } else { int32(2) });",
                Error::BareInteger,
            ),
            (
                "whisper(if true { int32(2) } else { 1 });",
                Error::BareInteger,
            ),
        ] {
            assert_eq!(
                parse(&lex(&unit(source)).unwrap()).unwrap_err().error,
                error,
                "{source}"
            );
        }
    }

    #[test]
    fn if_arms_require_a_final_expression() {
        for arm in [
            "",
            "true;",
            "true false",
            "whisper(true);",
            "const x: bool = true;",
        ] {
            for expr in [
                format!("if true {{ {arm} }} else {{ true }}"),
                format!("if false {{ false }} else {{ {arm} }}"),
            ] {
                let source = unit(&format!("whisper({expr});"));
                assert!(parse(&lex(&source).unwrap()).is_err(), "{source}");
            }
        }
    }

    #[test]
    fn every_truncated_list_and_block_reports_a_valid_span() {
        for source in [
            "func f(x: bool, n: int32) -> bool effects() { x }",
            "expose func start()->unit effects(console){whisper(f(true, g(int32(-1), false)));}",
            "func f(x: bool) -> bool effects() { const a: bool = {const b: bool=x; b}; a }",
            "expose func start()->unit effects(console){whisper(if {const x:bool=true; x} {false} else {const y:bool=true; y});}",
        ] {
            parse(&lex(source).unwrap()).unwrap();
            for end in 1..source.len() {
                let prefix = &source[..end];
                let error = parse(&lex(prefix).unwrap()).unwrap_err();
                assert!(
                    error.span.start <= error.span.end && error.span.end <= end,
                    "{prefix}"
                );
            }
        }
    }

    #[test]
    fn explicit_blocks_and_initializers_share_the_nesting_limit() {
        for (open, close) in [("{", "}"), ("{const x:bool=", "; x}")] {
            let nested = |n| {
                unit(&format!(
                    "whisper({}true{});",
                    open.repeat(n),
                    close.repeat(n)
                ))
            };
            crate::check(&format!(
                "require func whisper(b:bool)->unit effects(console) from cult_console_v1.whisper_bool; {}",
                nested(63)
            )).unwrap();
            for source in [
                nested(64),
                nested(10_000),
                nested(63).replace("true", "(true)"),
            ] {
                let error = parse(&lex(&source).unwrap()).unwrap_err();
                assert_eq!(error.error, Error::TooDeep);
                assert!(error.span.end <= source.len());
            }
        }
    }

    #[test]
    fn call_arguments_share_the_expression_depth_limit() {
        let nested = |n| {
            format!(
                "func f(x:bool)->bool effects(){{x}} expose func start()->unit effects(console){{whisper({}true{});}}",
                "f(".repeat(n),
                ")".repeat(n)
            )
        };
        crate::check(&format!(
            "require func whisper(b:bool)->unit effects(console) from cult_console_v1.whisper_bool; {}",
            nested(63)
        )).unwrap();
        for source in [
            nested(64),
            nested(10_000),
            nested(63).replace("true", "(true)"),
        ] {
            assert_eq!(
                parse(&lex(&source).unwrap()).unwrap_err().error,
                Error::TooDeep
            );
        }
    }

    #[test]
    fn only_recursive_nesting_is_limited() {
        let nested = unit(&format!(
            "whisper({}int32(1){});",
            "(".repeat(65),
            ")".repeat(65)
        ));
        assert_eq!(
            parse(&lex(&nested).unwrap()).unwrap_err().error,
            Error::TooDeep
        );
        let flat = unit(&format!("whisper(int32(0){});", "+int32(1)".repeat(10_000)));
        crate::check(&format!("require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; {flat}")).unwrap();
    }
}

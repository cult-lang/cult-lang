use crate::diagnostic::{Diagnostic, Error};
use crate::lexer::{Kind, Token};
use crate::source::Span;

#[derive(Clone, Copy, Debug)]
pub struct Name<'a> {
    pub text: &'a str,
    pub span: Span,
}

#[derive(Debug)]
pub enum Statement<'a> {
    Const {
        name: Name<'a>,
        value: Expr<'a>,
        span: Span,
    },
    Whisper(Expr<'a>),
}

#[derive(Debug, PartialEq)]
pub enum Operator {
    Add,
    Sub,
}

#[derive(Debug)]
pub enum Expr<'a> {
    Integer(i32),
    Name(Name<'a>),
    Neg(Box<Expr<'a>>),
    // A flat chain keeps even long sequences of + and - iterative and left associative.
    Chain(Box<Expr<'a>>, Vec<(Operator, Expr<'a>)>),
}

pub fn parse<'a>(tokens: &[Token<'a>]) -> Result<Vec<Statement<'a>>, Diagnostic> {
    let mut parser = Parser { tokens };
    let mut statements = Vec::new();
    while parser.peek().kind != Kind::Eof {
        statements.push(parser.statement()?);
    }
    Ok(statements)
}

struct Parser<'t, 'a> {
    tokens: &'t [Token<'a>],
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

    fn statement(&mut self) -> Result<Statement<'a>, Diagnostic> {
        match self.peek().kind {
            Kind::Const => {
                let start = self.advance().span.start;
                let Kind::Name(text) = self.peek().kind else {
                    return Err(self.error(Error::ExpectedName));
                };
                let name = Name {
                    text,
                    span: self.advance().span,
                };
                self.expect('=')?;
                let value = self.expression(0)?;
                let end = self.expect(';')?.end;
                Ok(Statement::Const {
                    name,
                    value,
                    span: Span { start, end },
                })
            }
            Kind::Whisper => {
                self.advance();
                self.expect('(')?;
                let value = self.expression(0)?;
                self.expect(')')?;
                self.expect(';')?;
                Ok(Statement::Whisper(value))
            }
            _ => Err(self.error(Error::ExpectedStatement)),
        }
    }

    fn expression(&mut self, depth: usize) -> Result<Expr<'a>, Diagnostic> {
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
        if rest.is_empty() {
            Ok(first)
        } else {
            Ok(Expr::Chain(Box::new(first), rest))
        }
    }

    fn operand(&mut self, depth: usize) -> Result<Expr<'a>, Diagnostic> {
        if depth > 64 {
            return Err(self.error(Error::TooDeep));
        }
        let start = self.peek().span.start;
        let negative = self.peek().kind == Kind::Symbol('-');
        if negative {
            self.advance();
        }
        match self.peek().kind {
            // Apply the sign before narrowing so -2147483648 is a valid literal.
            Kind::Integer(digits) => {
                let end = self.advance().span.end;
                digits
                    .parse::<i64>()
                    .ok()
                    .and_then(|n| i32::try_from(if negative { -n } else { n }).ok())
                    .map(Expr::Integer)
                    .ok_or(Diagnostic {
                        span: Span { start, end },
                        error: Error::OutOfRange,
                    })
            }
            _ if negative => Ok(Expr::Neg(Box::new(self.operand(depth + 1)?))),
            Kind::Name(text) => Ok(Expr::Name(Name {
                text,
                span: self.advance().span,
            })),
            Kind::Symbol('(') => {
                self.advance();
                let inner = self.expression(depth + 1)?;
                self.expect(')')?;
                Ok(inner)
            }
            _ => Err(self.error(Error::ExpectedOperand)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    #[test]
    fn arithmetic_is_a_left_to_right_chain_with_nested_groups() {
        let ast = parse(&lex("whisper(9-4-(2+1));").unwrap()).unwrap();
        let [Statement::Whisper(Expr::Chain(first, rest))] = ast.as_slice() else {
            panic!()
        };
        assert!(matches!(**first, Expr::Integer(9)));
        assert!(matches!(
            rest.as_slice(),
            [
                (Operator::Sub, Expr::Integer(4)),
                (Operator::Sub, Expr::Chain(_, _))
            ]
        ));
    }

    #[test]
    fn signed_literal_limits() {
        let ast = parse(&lex("whisper(-2147483648); whisper(2147483647);").unwrap()).unwrap();
        assert!(matches!(
            ast.as_slice(),
            [
                Statement::Whisper(Expr::Integer(i32::MIN)),
                Statement::Whisper(Expr::Integer(i32::MAX))
            ]
        ));
        for n in [
            "2147483648",
            "-2147483649",
            "999999999999999999999999999999",
        ] {
            let source = format!("whisper({n});");
            assert_eq!(
                parse(&lex(&source).unwrap()).unwrap_err(),
                Diagnostic {
                    span: Span {
                        start: 8,
                        end: 8 + n.len()
                    },
                    error: Error::OutOfRange,
                }
            );
        }
    }

    #[test]
    fn missing_semicolon_points_at_eof() {
        assert_eq!(
            parse(&lex("whisper(1)").unwrap()).unwrap_err(),
            Diagnostic {
                span: Span { start: 10, end: 10 },
                error: Error::ExpectedSymbol(';'),
            }
        );
    }

    #[test]
    fn syntax_errors_point_to_the_unexpected_token() {
        for (source, start, end, error) in [
            ("x = 2;", 0, 1, Error::ExpectedStatement),
            ("const whisper=1;", 6, 13, Error::ExpectedName),
            ("const x 123;", 8, 11, Error::ExpectedSymbol('=')),
            ("whisper(1+);", 10, 11, Error::ExpectedOperand),
            ("whisper((1);", 11, 12, Error::ExpectedSymbol(')')),
        ] {
            assert_eq!(
                parse(&lex(source).unwrap()).unwrap_err(),
                Diagnostic {
                    span: Span { start, end },
                    error
                },
                "{source}"
            );
        }
    }

    #[test]
    fn only_recursive_nesting_is_limited() {
        let nested = format!("whisper({}1{});", "(".repeat(65), ")".repeat(65));
        assert_eq!(
            parse(&lex(&nested).unwrap()).unwrap_err().error,
            Error::TooDeep
        );
        let flat = format!("whisper(0{});", "+1".repeat(10_000));
        parse(&lex(&flat).unwrap()).unwrap();
    }
}

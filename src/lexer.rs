use crate::diagnostic::{Diagnostic, Error};
use crate::source::Span;
use crate::types::Operator;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind<'a> {
    Const,
    Expose,
    Require,
    Invoke,
    Closure,
    Unit,
    If,
    Else,
    Int32,
    Int64,
    BoolType,
    Bool(bool),
    Compare(Operator),
    Arrow,
    Name(&'a str),
    Integer(&'a str),
    Symbol(char),
    Eof,
}

#[derive(Clone, Copy, Debug)]
pub struct Token<'a> {
    pub kind: Kind<'a>,
    pub span: Span,
}

pub fn lex(source: &str) -> Result<Vec<Token<'_>>, Diagnostic> {
    let mut tokens = Vec::new();
    let mut chars = source.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        let mut span = Span {
            start,
            end: start + c.len_utf8(),
        };
        let kind = match c {
            c if c.is_ascii_whitespace() => continue,
            '-' if chars.next_if(|&(_, next)| next == '>').is_some() => {
                span.end += 1;
                Kind::Arrow
            }
            '=' | '!' | '<' | '>' if chars.next_if(|&(_, next)| next == '=').is_some() => {
                span.end += 1;
                Kind::Compare(match c {
                    '=' => Operator::Eq,
                    '!' => Operator::Ne,
                    '<' => Operator::Le,
                    '>' => Operator::Ge,
                    _ => unreachable!(),
                })
            }
            '<' => Kind::Compare(Operator::Lt),
            '>' => Kind::Compare(Operator::Gt),
            '=' | '+' | '-' | '(' | ')' | ';' | ':' | ',' | '{' | '}' | '.' => Kind::Symbol(c),
            'a'..='z' | 'A'..='Z' | '_' | '0'..='9' => {
                while chars
                    .next_if(|(_, c)| c.is_ascii_alphanumeric() || *c == '_')
                    .is_some()
                {
                    span.end += 1;
                }
                let word = &source[start..span.end];
                match word {
                    "const" => Kind::Const,
                    "expose" => Kind::Expose,
                    "export" => {
                        return Err(Diagnostic {
                            span,
                            error: Error::ReservedExport,
                        });
                    }
                    "import" => {
                        return Err(Diagnostic {
                            span,
                            error: Error::ReservedImport,
                        });
                    }
                    "require" => Kind::Require,
                    "invoke" => Kind::Invoke,
                    "closure" => Kind::Closure,
                    "unit" => Kind::Unit,
                    "if" => Kind::If,
                    "else" => Kind::Else,
                    "int32" => Kind::Int32,
                    "int64" => Kind::Int64,
                    "bool" => Kind::BoolType,
                    "true" => Kind::Bool(true),
                    "false" => Kind::Bool(false),
                    _ if c.is_ascii_digit() => {
                        if !word.bytes().all(|b| b.is_ascii_digit()) {
                            return Err(Diagnostic {
                                span,
                                error: Error::InvalidInteger,
                            });
                        }
                        Kind::Integer(word)
                    }
                    _ => Kind::Name(word),
                }
            }
            _ => {
                return Err(Diagnostic {
                    span,
                    error: Error::InvalidToken(c),
                });
            }
        };
        tokens.push(Token { kind, span });
    }
    let end = source.len();
    tokens.push(Token {
        kind: Kind::Eof,
        span: Span { start: end, end },
    });
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;

    #[test]
    fn require_is_reserved_and_host_paths_are_plain_names() {
        let tokens = lex("require whisper from console_v1.output require2").unwrap();
        assert_eq!(
            tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [
                Require,
                Name("whisper"),
                Name("from"),
                Name("console_v1"),
                Symbol('.'),
                Name("output"),
                Name("require2"),
                Eof
            ]
        );
        assert_eq!(lex("import").unwrap_err().error, Error::ReservedImport);
    }

    #[test]
    fn effect_names_are_contextual() {
        let tokens = lex("effects(console, graphics) cult_graphics_v1.fill_rect").unwrap();
        assert_eq!(tokens[0].kind, Name("effects"));
        assert_eq!(tokens[2].kind, Name("console"));
        assert_eq!(tokens[2].span, Span { start: 8, end: 15 });
        assert_eq!(tokens[4].kind, Name("graphics"));
        assert_eq!(tokens[6].kind, Name("cult_graphics_v1"));
        assert_eq!(tokens[8].kind, Name("fill_rect"));
    }

    #[test]
    fn closure_is_reserved_but_func_stays_contextual() {
        let tokens = lex("closure closure2 func").unwrap();
        assert_eq!(tokens[0].kind, Closure);
        assert_eq!(tokens[0].span, Span { start: 0, end: 7 });
        assert_eq!(tokens[1].kind, Name("closure2"));
        assert_eq!(tokens[2].kind, Name("func"));
    }

    #[test]
    fn nested_blocks_preserve_braces_and_contextual_names() {
        let source = "{const func:bool={true};func}";
        let tokens = lex(source).unwrap();
        assert_eq!(
            tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [
                Symbol('{'),
                Const,
                Name("func"),
                Symbol(':'),
                BoolType,
                Symbol('='),
                Symbol('{'),
                Bool(true),
                Symbol('}'),
                Symbol(';'),
                Name("func"),
                Symbol('}'),
                Eof
            ]
        );
        assert_eq!(tokens[6].span, Span { start: 17, end: 18 });
        assert_eq!(tokens[9].span, Span { start: 23, end: 24 });
        assert_eq!(tokens[11].span.end, source.len());
    }

    #[test]
    fn commas_separate_adjacent_words() {
        let tokens = lex("a,b").unwrap();
        assert_eq!(tokens[1].kind, Symbol(','));
        assert_eq!(tokens[1].span, Span { start: 1, end: 2 });
        assert_eq!(tokens[2].kind, Name("b"));
    }

    #[test]
    fn words_punctuation_and_offsets() {
        let tokens =
            lex("const _a2:int32=int32(10);\nexpose func start()->unit effects(console){whisper(_a2-int32(1)+int32(2));}")
                .unwrap();
        assert_eq!(
            tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [
                Const,
                Name("_a2"),
                Symbol(':'),
                Int32,
                Symbol('='),
                Int32,
                Symbol('('),
                Integer("10"),
                Symbol(')'),
                Symbol(';'),
                Expose,
                Name("func"),
                Name("start"),
                Symbol('('),
                Symbol(')'),
                Arrow,
                Unit,
                Name("effects"),
                Symbol('('),
                Name("console"),
                Symbol(')'),
                Symbol('{'),
                Name("whisper"),
                Symbol('('),
                Name("_a2"),
                Symbol('-'),
                Int32,
                Symbol('('),
                Integer("1"),
                Symbol(')'),
                Symbol('+'),
                Int32,
                Symbol('('),
                Integer("2"),
                Symbol(')'),
                Symbol(')'),
                Symbol(';'),
                Symbol('}'),
                Eof
            ]
        );
        assert_eq!(tokens[22].span, Span { start: 70, end: 77 });
    }

    #[test]
    fn arrow_requires_adjacent_characters_and_fn_is_contextual() {
        let tokens = lex("func func2()->int32 - > fn").unwrap();
        assert_eq!(tokens[4].span, Span { start: 12, end: 14 });
        assert_eq!(
            tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [
                Name("func"),
                Name("func2"),
                Symbol('('),
                Symbol(')'),
                Arrow,
                Int32,
                Symbol('-'),
                Compare(Operator::Gt),
                Name("fn"),
                Eof
            ]
        );
    }

    #[test]
    fn comparisons_are_single_tokens_distinct_from_assignment() {
        use crate::types::Operator::*;
        let tokens = lex("= == != < <= > >= if { true } else { false } bool int64 int64x").unwrap();
        assert_eq!(tokens[2].span, Span { start: 5, end: 7 });
        assert_eq!(
            tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [
                Symbol('='),
                Compare(Eq),
                Compare(Ne),
                Compare(Lt),
                Compare(Le),
                Compare(Gt),
                Compare(Ge),
                If,
                Symbol('{'),
                Bool(true),
                Symbol('}'),
                Else,
                Symbol('{'),
                Bool(false),
                Symbol('}'),
                BoolType,
                Int64,
                Name("int64x"),
                Eof
            ]
        );
        assert_eq!(lex("!").unwrap_err().error, Error::InvalidToken('!'));
    }

    #[test]
    fn keywords_require_an_exact_match_and_eof_follows_trailing_space() {
        let source =
            "const2 whisper_ Const unit unit2 start invoke invoke2 expose expose2 export2 main\r\n";
        let tokens = lex(source).unwrap();
        assert_eq!(
            tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [
                Name("const2"),
                Name("whisper_"),
                Name("Const"),
                Unit,
                Name("unit2"),
                Name("start"),
                Invoke,
                Name("invoke2"),
                Expose,
                Name("expose2"),
                Name("export2"),
                Name("main"),
                Eof
            ]
        );
        let end = source.len();
        assert_eq!(tokens.last().unwrap().span, Span { start: end, end });
    }

    #[test]
    fn bad_tokens_cover_the_whole_character_or_literal() {
        assert_eq!(
            lex(" é").unwrap_err(),
            Diagnostic {
                span: Span { start: 1, end: 3 },
                error: Error::InvalidToken('é'),
            }
        );
        assert_eq!(
            lex("12a_3").unwrap_err(),
            Diagnostic {
                span: Span { start: 0, end: 5 },
                error: Error::InvalidInteger,
            }
        );
    }
}

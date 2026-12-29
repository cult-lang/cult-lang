use crate::diagnostic::{Diagnostic, Error};
use crate::source::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind<'a> {
    Const,
    Whisper,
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
            '=' | '+' | '-' | '(' | ')' | ';' => Kind::Symbol(c),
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
                    "whisper" => Kind::Whisper,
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
    fn words_punctuation_and_offsets() {
        let tokens = lex("const _a2=10;\nwhisper(_a2-1+2);").unwrap();
        assert_eq!(
            tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [
                Const,
                Name("_a2"),
                Symbol('='),
                Integer("10"),
                Symbol(';'),
                Whisper,
                Symbol('('),
                Name("_a2"),
                Symbol('-'),
                Integer("1"),
                Symbol('+'),
                Integer("2"),
                Symbol(')'),
                Symbol(';'),
                Eof
            ]
        );
        assert_eq!(tokens[5].span, Span { start: 14, end: 21 });
    }

    #[test]
    fn keywords_require_an_exact_match_and_eof_follows_trailing_space() {
        let source = "const2 whisper_ Const\r\n";
        let tokens = lex(source).unwrap();
        assert_eq!(
            tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [Name("const2"), Name("whisper_"), Name("Const"), Eof]
        );
        let end = source.len();
        assert_eq!(tokens[3].span, Span { start: end, end });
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

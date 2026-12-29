use crate::source::Span;
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Unused { name: String, declaration: Span },
    InvalidToken(char),
    ExpectedSymbol(char),
    ExpectedName,
    ExpectedStatement,
    ExpectedOperand,
    Undefined(String),
    Duplicate(String),
    InvalidInteger,
    OutOfRange,
    TooDeep,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub span: Span,
    pub error: Error,
}

impl Diagnostic {
    pub fn render(&self, path: &Path, source: &str) -> String {
        let (code, message, help) = match &self.error {
            Error::Unused { name, .. } => (
                "E0001",
                format!("unused constant `{name}`"),
                "use the value in `whisper` or remove the declaration with `cult fix`",
            ),
            Error::InvalidToken(c) => (
                "E0002",
                format!("unexpected character `{}`", c.escape_debug()),
                "use ASCII names, decimal digits, or Cult punctuation: = ; ( ) + -",
            ),
            Error::ExpectedSymbol(symbol) => (
                "E0003",
                format!("expected `{symbol}`"),
                match symbol {
                    ';' => "end each statement with a semicolon",
                    '=' => "use `const name = expression;`",
                    _ => "balance parentheses and use `whisper(expression);`",
                },
            ),
            Error::ExpectedName => (
                "E0003",
                "expected a constant name".into(),
                "choose a name starting with a letter or `_` other than `const` or `whisper`",
            ),
            Error::ExpectedStatement => (
                "E0003",
                "expected `const` or `whisper`".into(),
                "use `const name = expression;` or `whisper(expression);`",
            ),
            Error::ExpectedOperand => (
                "E0003",
                "expected an integer, a constant name, or `(`".into(),
                "provide an expression such as `1` or `a + 5`",
            ),
            Error::Undefined(name) => (
                "E0004",
                format!("undefined constant `{name}`"),
                "check the spelling or declare the constant before this use",
            ),
            Error::Duplicate(name) => (
                "E0005",
                format!("duplicate constant `{name}`"),
                "choose a different name or remove the second declaration",
            ),
            Error::InvalidInteger => (
                "E0006",
                "invalid integer literal".into(),
                "use decimal digits without separators or suffixes",
            ),
            Error::OutOfRange => (
                "E0007",
                "integer literal outside the i32 range".into(),
                "use a value from -2147483648 to 2147483647",
            ),
            Error::TooDeep => (
                "E0008",
                "expression nested too deeply".into(),
                "split the expression into smaller constant declarations",
            ),
        };
        let (line, column) = self.span.line_column(source);
        let (text, marker) = self.span.snippet(source);
        let gutter = " ".repeat(line.to_string().len());
        format!(
            "error[{code}]: {message}\n --> {}:{line}:{column}\n{gutter} |\n{line} | {text}\n{gutter} | {marker}\n{gutter} = help: {help}",
            path.display()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_errors_keep_their_public_codes() {
        use Error::*;
        let span = Span { start: 0, end: 1 };
        for (error, code) in [
            (
                Unused {
                    name: "x".into(),
                    declaration: span,
                },
                "E0001",
            ),
            (InvalidToken('*'), "E0002"),
            (ExpectedSymbol(';'), "E0003"),
            (ExpectedName, "E0003"),
            (ExpectedStatement, "E0003"),
            (ExpectedOperand, "E0003"),
            (Undefined("x".into()), "E0004"),
            (Duplicate("x".into()), "E0005"),
            (InvalidInteger, "E0006"),
            (OutOfRange, "E0007"),
            (TooDeep, "E0008"),
        ] {
            let text = Diagnostic { span, error }.render(Path::new("test.cult"), "x");
            assert!(text.starts_with(&format!("error[{code}]: ")), "{text}");
        }
    }

    #[test]
    fn render_aligns_tabs_and_two_digit_line_numbers_on_crlf_input() {
        let source = "\r\n".repeat(9) + "\twhisper(missing);\r\n";
        let diagnostic = Diagnostic {
            span: Span { start: 27, end: 34 },
            error: Error::Undefined("missing".into()),
        };
        assert_eq!(
            diagnostic.render(Path::new("test.cult"), &source),
            concat!(
                "error[E0004]: undefined constant `missing`\n",
                " --> test.cult:10:10\n",
                "   |\n",
                "10 | \twhisper(missing);\n",
                "   | \t        ^^^^^^^\n",
                "   = help: check the spelling or declare the constant before this use"
            )
        );
    }
}

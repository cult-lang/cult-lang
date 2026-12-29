/// Half-open byte range in the original UTF-8 source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn line_column(self, source: &str) -> (usize, usize) {
        let before = &source[..self.start];
        let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap().chars().count() + 1;
        (line, column)
    }

    pub fn snippet(self, source: &str) -> (&str, String) {
        let start = source[..self.start].rfind('\n').map_or(0, |i| i + 1);
        let line = source[start..]
            .split('\n')
            .next()
            .unwrap()
            .trim_end_matches('\r');
        let padding: String = source[start..self.start]
            .chars()
            .map(|c| if c == '\t' { '\t' } else { ' ' })
            .collect();
        let width = source[self.start..self.end]
            .split('\n')
            .next()
            .unwrap()
            .trim_end_matches('\r')
            .chars()
            .count();
        (line, padding + &"^".repeat(width.max(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_count_characters_and_eof_has_a_caret() {
        let source = "a\r\n\téx\n";
        let span = Span { start: 6, end: 7 };
        assert_eq!(span.line_column(source), (2, 3));
        assert_eq!(span.snippet(source), ("\téx", "\t ^".to_owned()));
        let eof = Span { start: 8, end: 8 };
        assert_eq!(eof.line_column(source), (3, 1));
        assert_eq!(eof.snippet(source), ("", "^".to_owned()));
    }

    #[test]
    fn multiline_highlight_stops_at_the_first_line_in_character_units() {
        for source in ["aéß\nnext", "aéß\r\nnext"] {
            let span = Span {
                start: 1,
                end: source.len(),
            };
            assert_eq!(span.snippet(source), ("aéß", " ^^".to_owned()));
        }
    }
}

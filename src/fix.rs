use crate::diagnostic::{Diagnostic, Error};

/// All current initializers are pure and non-trapping. Only remove declarations
/// after successful resolution, in the source order supplied by analysis.
pub fn remove_unused(source: &str, errors: &[Diagnostic]) -> Option<String> {
    let mut fixed = String::new();
    let mut cursor = 0;
    for diagnostic in errors {
        let Error::Unused { declaration, .. } = &diagnostic.error else {
            return None;
        };
        let mut start = declaration.start;
        let mut end = declaration.end;
        // Include indentation and the line ending only for standalone declarations.
        let before = &source[..start];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        let line_end = source[end..]
            .find('\n')
            .map_or(source.len(), |i| end + i + 1);
        if source[line_start..start].trim().is_empty() && source[end..line_end].trim().is_empty() {
            start = line_start;
            end = line_end;
        }
        fixed.push_str(&source[cursor..start]);
        cursor = end;
    }
    fixed.push_str(&source[cursor..]);
    Some(fixed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check;

    #[test]
    fn removes_only_dead_declarations_and_keeps_surrounding_bytes() {
        let source = concat!(
            "const live = 1;\r\n",
            "\tconst first = live +\r\n  2;  \r\n",
            "\r\n",
            "whisper(live);  const last=first;\twhisper(-live);",
        );
        let fixed = remove_unused(source, &check(source).unwrap_err()).unwrap();
        assert_eq!(
            fixed,
            "const live = 1;\r\n\r\nwhisper(live);  \twhisper(-live);"
        );
        check(&fixed).unwrap();
        assert_eq!(remove_unused(&fixed, &[]).unwrap(), fixed);
    }

    #[test]
    fn a_non_unused_error_vetoes_the_entire_edit() {
        let source = "const x=1;";
        let mut errors = check(source).unwrap_err();
        assert_eq!(remove_unused(source, &errors).as_deref(), Some(""));
        // Even a later error must prevent committing a partial edit.
        errors.push(Diagnostic {
            span: errors[0].span,
            error: Error::Duplicate("x".into()),
        });
        assert_eq!(remove_unused(source, &errors), None);
    }
}

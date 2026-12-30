use crate::diagnostic::{Diagnostic, Error};

/// Requirements have no initializer; deleting unused ones only narrows access.
/// Otherwise only effect-free initializers and pure value functions are eligible.
/// Any other diagnostic vetoes the entire edit, even inside dead code.
pub fn remove_unused(source: &str, errors: &[Diagnostic]) -> Option<String> {
    let mut fixed = String::new();
    let mut cursor = 0;
    for diagnostic in errors {
        let declaration = match &diagnostic.error {
            Error::Unused { declaration, .. }
            | Error::UnusedRequirement { declaration, .. }
            | Error::UnusedLocal { declaration, .. }
            | Error::UnusedFunction { declaration, .. } => declaration,
            _ => return None,
        };
        // An enclosing unused declaration already removed this entire subtree.
        // Check the error kind first: even a nested unused parameter vetoes edits.
        if declaration.end <= cursor {
            continue;
        }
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
        if start < cursor {
            return None; // Only fully nested deletions may overlap.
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
    fn removing_unused_requirements_never_executes_or_removes_live_calls() {
        let dead =
            "require func old(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;";
        let live = "require func send(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;\r\n\
                    expose func start()->unit effects(console){send(int32(1));}";
        let source =
            format!("  {dead}\r\nconst gone:func(bool)->unit effects(console)=old;\r\n{live}");
        let errors = check(&source).unwrap_err();
        assert!(matches!(errors[0].error, Error::UnusedRequirement { .. }));
        assert_eq!(remove_unused(&source, &errors).as_deref(), Some(live));
        assert_eq!(check(live).unwrap().imports.len(), 1);
        let blocked = format!("{source}func dead()->unit effects(console){{old(true);}}");
        assert_eq!(remove_unused(&blocked, &check(&blocked).unwrap_err()), None);
    }

    #[test]
    fn keeps_external_roots_and_their_private_dependencies() {
        let live = "expose func start()->unit effects(){}
const n:int32=int32(42);
func helper()->int32 effects(){n}
expose func answer()->int32 effects(){helper()}
require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func on_click()->unit effects(console){whisper(n);}";
        let src = format!("func dead()->bool effects(){{false}}\n{live}");
        let fixed = remove_unused(&src, &check(&src).unwrap_err()).unwrap();
        assert_eq!(fixed, live);
        check(&fixed).unwrap();
    }

    #[test]
    fn declared_effects_veto_deletion_through_nested_initializers() {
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
            assert_eq!(remove_unused(&src, &errors), None);
        }
    }

    #[test]
    fn storing_a_console_relic_is_effect_free() {
        let src = "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func f()->unit effects(console){whisper(true);}
                   expose func start()->unit effects(console){const dead:func()->unit effects(console)=f;f();}";
        let fixed = remove_unused(src, &check(src).unwrap_err()).unwrap();
        assert!(!fixed.contains("dead"));
        check(&fixed).unwrap();
    }

    #[test]
    fn dead_closure_deletions_cover_nested_spans_but_captures_can_veto() {
        let src = "func old()->bool effects(){true}\r\nrequire func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){\r\n\
                   \tconst x:bool=old();\r\n\
                   \tconst gone:closure(bool)func()->bool effects()=closure(x:bool)func()->bool effects(){\r\n\
                   \t\tconst dead:bool=true; x\r\n\t};\r\n\
                   \tconst y:bool=false;\r\n\
                   \twhisper(invoke(closure(y:bool)func()->bool effects(){const a:bool=true;y}));\r\n}";
        let fixed = remove_unused(src, &check(src).unwrap_err()).unwrap();
        assert_eq!(
            fixed,
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){\r\n\tconst y:bool=false;\r\n\
                            \twhisper(invoke(closure(y:bool)func()->bool effects(){y}));\r\n}"
        );
        check(&fixed).unwrap();
        let bad = src.replace("true; x", "x; true");
        let errors = check(&bad).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|d| d.error == Error::UnusedCapture("x".into()))
        );
        assert_eq!(remove_unused(&bad, &errors), None);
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
        let fixed = remove_unused(&source, &errors).unwrap();
        assert_eq!(fixed, format!("{live}{start}"));
        check(&fixed).unwrap();

        let source = format!(
            "{live}func dead(f:func()->bool effects())->bool effects(){{const x:bool=invoke(f);true}}{start}"
        );
        let errors = check(&source).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|d| d.error == Error::UnusedParameter("f".into()))
        );
        assert_eq!(remove_unused(&source, &errors), None);
    }

    #[test]
    fn unused_unit_helpers_and_parameters_block_even_unrelated_deletions() {
        for body in [
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func dead()->unit effects(console){whisper(true);} expose func start()->unit effects(console){}",
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func show(n:bool)->unit effects(console){const dead:bool=n;whisper(true);} expose func start()->unit effects(console){show(false);}",
        ] {
            let source = format!("const old:bool=false;\n{body}");
            let errors = check(&source).unwrap_err();
            assert!(matches!(errors[0].error, Error::Unused { .. }));
            assert_eq!(remove_unused(&source, &errors), None);
        }
    }

    #[test]
    fn enclosing_deletions_cover_nested_declarations_without_skipping_siblings() {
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
        let fixed = remove_unused(source, &errors).unwrap();
        assert_eq!(
            fixed,
            concat!(
                "func live(p:bool)->bool effects(){\r\n",
                "\tconst shared:bool=p;\r\n",
                "\tif shared { shared} else {false}\r\n",
                "}\r\nrequire func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(live(true));}",
            )
        );
        check(&fixed).unwrap();
        assert_eq!(remove_unused(&fixed, &[]).unwrap(), fixed);
    }

    #[test]
    fn unused_parameter_in_a_dead_nested_chain_blocks_all_deletions() {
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
            assert_eq!(remove_unused(&source, &errors), None);
        }
    }

    #[test]
    fn unused_parameters_block_even_whole_declaration_deletions() {
        for call in ["", "whisper(f(true,false));"] {
            let source = format!(
                "const dead:bool=true; require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
                 func f(x:bool,_y:bool)->bool effects(){{x}} expose func start()->unit effects(console){{{call}}}"
            );
            let errors = check(&source).unwrap_err();
            assert!(matches!(errors[0].error, Error::Unused { .. }));
            assert_eq!(
                errors.last().unwrap().error,
                Error::UnusedParameter("_y".into())
            );
            assert_eq!(remove_unused(&source, &errors), None);
        }
    }

    #[test]
    fn argument_dependencies_follow_only_live_consumers() {
        let live = "func id(x:bool)->bool effects(){x}\nfunc yes()->bool effects(){true}\nconst flag:bool=false;\n";
        let dead = "func no()->bool effects(){false}\nfunc g(x:bool)->bool effects(){id(x==no())}\n\
                    const extra:bool=true;\nconst unused:bool=g(id(extra));\n";
        let output = "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(id(if flag {yes()} else {false}));}";
        let source = format!("{live}{dead}{output}");
        let fixed = remove_unused(&source, &check(&source).unwrap_err()).unwrap();
        assert_eq!(fixed, format!("{live}{output}"));
        check(&fixed).unwrap();
    }

    #[test]
    fn removes_only_dead_declarations_and_keeps_surrounding_bytes() {
        let source = concat!(
            "const live: int32 = int32(1);\r\n",
            "\tconst first: int32 = live +\r\n  int32(2);  \r\n",
            "\r\n",
            "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(live);  const last:int32=first;\twhisper(-live);}",
        );
        let fixed = remove_unused(source, &check(source).unwrap_err()).unwrap();
        assert_eq!(
            fixed,
            "const live: int32 = int32(1);\r\n\r\nrequire func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(live);  \twhisper(-live);}"
        );
        check(&fixed).unwrap();
        assert_eq!(remove_unused(&fixed, &[]).unwrap(), fixed);
    }

    #[test]
    fn removes_adjacent_functions_and_constants_without_touching_live_calls() {
        let live = "func live()->bool effects(){true}";
        let source = format!(
            "{live}require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func dead()->bool effects(){{\r\n live()\r\n}}const x:bool=dead();expose func start()->unit effects(console){{whisper(live());}}"
        );
        let errors = check(&source).unwrap_err();
        assert_eq!(errors.len(), 2);
        let fixed = remove_unused(&source, &errors).unwrap();
        assert_eq!(
            fixed,
            format!(
                "{live}require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{whisper(live());}}"
            )
        );
        check(&fixed).unwrap();
    }

    #[test]
    fn a_non_unused_error_vetoes_the_entire_edit() {
        let source = "const x:bool=true;\nexpose func start()->unit effects(console){}";
        let mut errors = check(source).unwrap_err();
        assert_eq!(
            remove_unused(source, &errors).as_deref(),
            Some("expose func start()->unit effects(console){}")
        );
        // Even a later error must prevent committing a partial edit.
        errors.push(Diagnostic {
            span: errors[0].span,
            error: Error::Duplicate("x".into()),
        });
        assert_eq!(remove_unused(source, &errors), None);
    }

    #[test]
    fn unused_condition_and_both_arms_are_removed_with_their_only_consumer() {
        let source = "const flag:bool=false;\nconst a:int64=int64(4);\nconst b:int64=int64(8);\n\
                      const unused:int64=if flag { a } else { b };\nrequire func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(true);}";
        let errors = check(source).unwrap_err();
        assert_eq!(errors.len(), 4);
        assert_eq!(
            remove_unused(source, &errors).unwrap(),
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(true);}"
        );
    }
}

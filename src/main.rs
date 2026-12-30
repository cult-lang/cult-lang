mod analysis;
mod codegen;
mod diagnostic;
mod eval;
mod fix;
mod lexer;
mod parser;
mod source;
mod types;

use analysis::Program;
use diagnostic::Diagnostic;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};

fn check(source: &str) -> Result<Program, Vec<Diagnostic>> {
    let tokens = lexer::lex(source).map_err(|e| vec![e])?;
    let ast = parser::parse(&tokens).map_err(|e| vec![e])?;
    analysis::analyze(&ast)
}

enum Command {
    Check,
    Fix,
    Build(PathBuf),
}

fn arguments(args: &[OsString]) -> Option<(&Path, Command)> {
    let [command, file, options @ ..] = args else {
        return None;
    };
    let input = Path::new(file);
    let command = match (command.to_str()?, options) {
        ("check", []) => Command::Check,
        ("fix", []) => Command::Fix,
        ("build", []) => Command::Build(input.with_extension("wasm")),
        ("build", [flag, output]) if flag == "-o" => Command::Build(output.into()),
        _ => return None,
    };
    Some((input, command))
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let Some((input, command)) = arguments(&args) else {
        eprintln!(
            "usage: cult check <file>\n       cult fix <file>\n       cult build <file> [-o path]"
        );
        return ExitCode::from(2);
    };
    run(input, command).unwrap_or_else(|err| {
        eprintln!("cult: {err}");
        ExitCode::FAILURE
    })
}

fn run(input: &Path, command: Command) -> io::Result<ExitCode> {
    let source = fs::read_to_string(input).map_err(|e| path_error(input, e))?;
    match check(&source) {
        Ok(program) => {
            if let Command::Build(output) = command {
                if output.try_exists()? && output.canonicalize()? == input.canonicalize()? {
                    return Err(io::Error::other("output would overwrite the source file"));
                }
                replace(&output, &codegen::emit(&program)).map_err(|e| path_error(&output, e))?;
            }
        }
        Err(errors) => {
            if matches!(command, Command::Fix)
                && let Some(fixed) = fix::remove_unused(&source, &errors)
            {
                if check(&fixed).is_err() {
                    return Err(io::Error::other(
                        "fixed source failed to check; no changes made",
                    ));
                }
                replace(&input.canonicalize()?, fixed.as_bytes())
                    .map_err(|e| path_error(input, e))?;
                return Ok(ExitCode::SUCCESS);
            }
            for error in errors {
                eprintln!("{}", error.render(input, &source));
            }
            return Ok(ExitCode::FAILURE);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn path_error(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

// Write beside the destination so a failed write or rename leaves it intact.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_file_name(format!(".cult-{}.tmp", process::id()));
    let mut file = File::create_new(&temp)?;
    let result = (|| {
        if path.try_exists()? {
            let metadata = path.symlink_metadata()?;
            if !metadata.is_file() || metadata.permissions().readonly() {
                return Err(io::Error::other("expected a writable regular file"));
            }
            file.set_permissions(metadata.permissions())?;
        }
        file.write_all(bytes)?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::Error;

    #[test]
    fn routes_commands_and_resolves_build_paths() {
        let route = |args: &[&str]| {
            let args: Vec<_> = args.iter().map(OsString::from).collect();
            let (file, command) = arguments(&args).unwrap();
            assert_eq!(file, Path::new("dir/a.b.cult"));
            command
        };
        assert!(matches!(route(&["check", "dir/a.b.cult"]), Command::Check));
        assert!(matches!(route(&["fix", "dir/a.b.cult"]), Command::Fix));
        assert!(matches!(route(&["build", "dir/a.b.cult"]),
            Command::Build(path) if path == Path::new("dir/a.b.wasm")));
        assert!(
            matches!(route(&["build", "dir/a.b.cult", "-o", "out file"]),
            Command::Build(path) if path == Path::new("out file"))
        );
    }

    #[test]
    fn rejects_unknown_commands_missing_paths_and_stray_options() {
        for args in [
            &[][..],
            &["check"],
            &["run", "a.cult"],
            &["check", "a.cult", "-o", "out"],
            &["fix", "a.cult", "extra"],
            &["build", "a.cult", "-o"],
            &["build", "a.cult", "-x", "out"],
        ] {
            let args: Vec<_> = args.iter().map(OsString::from).collect();
            assert!(arguments(&args).is_none(), "{args:?}");
        }
    }

    #[test]
    fn pipeline_stops_before_unused_checks_on_other_errors() {
        for (tail, expected) in [
            ("whisper(int32(1)*int32(2));", Error::InvalidToken('*')),
            ("whisper();", Error::ExpectedOperand),
            ("whisper(y);", Error::UndefinedParameter("y".into())),
        ] {
            let errors = check(&format!(
                "const x: int32 = int32(1); expose func start()->unit effects(console){{{tail}}}"
            ))
            .unwrap_err();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].error, expected);
        }
    }

    #[test]
    fn every_nonempty_truncation_reports_a_renderable_error_without_panicking() {
        // The program is incomplete until the closing brace of start.
        let program = "const value: int64 = int64(-9223372036854775808);\r\n\
                       expose func start()->unit effects(console){whisper(if value < int64(0) { -(value+int64(1)) } else { value });}";
        assert!(check(program).is_ok());
        for end in 1..program.len() {
            let prefix = &program[..end];
            let errors = check(prefix).unwrap_err();
            assert!(!errors.is_empty(), "{prefix:?}");
            for error in errors {
                assert!(error.span.start <= error.span.end && error.span.end <= end);
                assert!(error.render(Path::new("test.cult"), prefix).contains('^'));
            }
        }
    }
}

mod analysis;
mod codegen;
mod diagnostic;
mod eval;
mod fix;
mod host;
mod launcher;
mod lexer;
mod parser;
mod source;
mod types;

use analysis::Program;
use diagnostic::Diagnostic;
use launcher::Host;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};
use std::thread;

fn check(source: &str) -> Result<Program, Vec<Diagnostic>> {
    let tokens = lexer::lex(source).map_err(|e| vec![e])?;
    let ast = parser::parse(&tokens).map_err(|e| vec![e])?;
    analysis::analyze(&ast)
}

enum Command {
    Check,
    Run(Host),
    Bundle(Host, PathBuf),
    Fix,
    Build(PathBuf),
}

fn arguments(args: &[OsString]) -> Result<(&Path, Command), &'static str> {
    let [command, file, options @ ..] = args else {
        return Err(match args.first().and_then(|arg| arg.to_str()) {
            None => "expected a command",
            Some("check" | "fix" | "run" | "build" | "bundle") => "expected a source file",
            _ => "unknown command",
        });
    };
    let input = Path::new(file);
    let command = match (command.to_str().unwrap_or_default(), options) {
        ("check", []) => Command::Check,
        ("fix", []) => Command::Fix,
        ("build", []) => Command::Build(input.with_extension("wasm")),
        ("build", [flag, output]) if flag == "-o" => Command::Build(output.into()),
        (action @ ("run" | "bundle"), mut rest) => {
            let mut host = None;
            let mut output = None;
            while let [flag, value, tail @ ..] = rest {
                match flag.to_str() {
                    Some("--host") if host.is_none() => {
                        host = Some(match value.to_str() {
                            Some("node") => Host::Node,
                            Some("wasmi") => Host::Wasmi,
                            _ => return Err("invalid host; expected `node` or `wasmi`"),
                        });
                    }
                    Some("-o") if action == "bundle" && output.is_none() => {
                        if value.is_empty() || value == "--host" || value == "-o" {
                            return Err("expected an output directory after `-o`");
                        }
                        output = Some(PathBuf::from(value));
                    }
                    _ => return Err("unexpected or repeated option"),
                }
                rest = tail;
            }
            if !rest.is_empty() {
                return Err("unexpected option or missing option value");
            }
            let host = host.unwrap_or(Host::Node);
            if action == "bundle" {
                Command::Bundle(
                    host,
                    output.unwrap_or_else(|| input.with_extension("bundle")),
                )
            } else {
                Command::Run(host)
            }
        }
        _ => return Err("invalid command or options"),
    };
    Ok((input, command))
}

const VERSION: &str = env!("CULT_VERSION");
const HELP: &str = "\
Cult compiles a single source file to WebAssembly.

Usage: cult <command> [arguments]

  check <file>                         Check without writing files.
  fix <file>                           Remove unused declarations in place.
  build <file> [-o path]               Write a WebAssembly module.
  run <file> [--host name]             Compile and run the program.
  bundle <file> [--host name] [-o dir] Package app.wasm with a launcher.
  version                              Print the build version (e.g. v0.1.0).
  --version                            Use the legacy format (e.g. cult 0.1.0).
  help                                 Show this help.

Options:
  -o path             Choose the output file (build) or a new directory (bundle).
                      By default, hello.cult becomes hello.wasm or hello.bundle.
  --host node|wasmi   Use Node.js (default) or the cult-host-wasmi executable
                      installed beside cult.

Examples:
  cult check examples/hello.cult
  cult build examples/hello.cult -o hello.wasm
  cult run examples/hello.cult --host wasmi
  cult bundle examples/hello.cult -o hello.bundle";

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args == ["help"] {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if args == ["version"] {
        println!("{VERSION}");
        return ExitCode::SUCCESS;
    }
    if args == ["--version"] {
        println!("cult {}", VERSION.trim_start_matches('v'));
        return ExitCode::SUCCESS;
    }
    let (input, command) = match arguments(&args) {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!(
                "cult: {e}
usage: cult check <file>
       cult fix <file>
       cult build <file> [-o path]
       cult run <file> [--host node|wasmi]
       cult bundle <file> [--host node|wasmi] [-o dir]
       cult version
       cult --version
       cult help"
            );
            return ExitCode::from(2);
        }
    };
    // Debug builds can exhaust the 1 MiB Windows main stack before the parser
    // reaches its 64-level limit. Give the whole compiler the same stack on all targets.
    let result = thread::scope(|scope| {
        let compiler = thread::Builder::new()
            .name("compiler".into())
            .stack_size(8 * 1024 * 1024)
            .spawn_scoped(scope, || run(input, command))?;
        compiler
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    });
    result.unwrap_or_else(|err| {
        eprintln!("cult: {err}");
        ExitCode::FAILURE
    })
}

fn run(input: &Path, command: Command) -> io::Result<ExitCode> {
    let source = fs::read_to_string(input).map_err(|e| path_error(input, e))?;
    match check(&source) {
        Ok(program) => match command {
            Command::Check | Command::Fix => {}
            Command::Run(host) => host.run(&codegen::emit(&program))?,
            Command::Bundle(host, dir) => {
                host.bundle(&dir, &codegen::emit(&program))
                    .map_err(|e| path_error(&dir, e))?;
            }
            Command::Build(output) => {
                if output.try_exists()? && output.canonicalize()? == input.canonicalize()? {
                    return Err(io::Error::other("output would overwrite the source file"));
                }
                replace(&output, &codegen::emit(&program)).map_err(|e| path_error(&output, e))?;
            }
        },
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
        assert!(matches!(
            route(&["run", "dir/a.b.cult"]),
            Command::Run(Host::Node)
        ));
        assert!(
            matches!(route(&["bundle", "dir/a.b.cult", "--host", "wasmi"]),
            Command::Bundle(Host::Wasmi, path) if path == Path::new("dir/a.b.bundle"))
        );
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
            &["run", "a.cult", "extra"],
            &["check", "a.cult", "-o", "out"],
            &["fix", "a.cult", "extra"],
            &["build", "a.cult", "-o"],
            &["build", "a.cult", "-x", "out"],
        ] {
            let args: Vec<_> = args.iter().map(OsString::from).collect();
            assert!(arguments(&args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn pipeline_stops_before_unused_checks_on_other_errors() {
        for (tail, expected) in [
            ("whisper(int32(1)*int32(2));", Error::InvalidToken('*')),
            (
                "whisper();",
                Error::ArgumentCount {
                    name: "whisper".into(),
                    expected: 1,
                    found: 0,
                },
            ),
            ("whisper(y);", Error::UndefinedParameter("y".into())),
        ] {
            let errors = check(&format!(
                "const x: int32 = int32(1); require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{{tail}}}"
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
                       require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){whisper(if value < int64(0) { -(value+int64(1)) } else { value });}";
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

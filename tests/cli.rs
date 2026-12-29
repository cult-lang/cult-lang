use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

struct Case(PathBuf);

impl Case {
    fn new(source: &str) -> Self {
        let name = format!(
            "{}-{}",
            process::id(),
            std::thread::current().name().unwrap()
        );
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("main.cult"), source).unwrap();
        Self(dir)
    }

    fn cult(&self, args: &[&str], code: i32) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_cult"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {stderr}");
        assert!(output.stdout.is_empty());
        if code == 0 {
            assert!(stderr.is_empty(), "{stderr}");
        }
        stderr
    }

    fn source(&self) -> String {
        fs::read_to_string(self.0.join("main.cult")).unwrap()
    }

    fn execute(&self) -> String {
        let result = Command::new("node")
            .arg("tests/host.mjs")
            .arg(self.0.join("main.wasm"))
            .output()
            .expect("Node.js is required for Wasm execution tests");
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn sample_is_compact_deterministic_and_executable() {
    let case = Case::new(include_str!("../examples/hello.cult"));
    case.cult(&["check", "main.cult"], 0);
    assert!(!case.0.join("main.wasm").exists());
    case.cult(&["build", "main.cult"], 0);
    case.cult(&["build", "main.cult", "-o", "again.wasm"], 0);
    let module = fs::read(case.0.join("main.wasm")).unwrap();
    assert_eq!(module.len(), 75);
    assert_eq!(module, fs::read(case.0.join("again.wasm")).unwrap());
    assert_eq!(case.execute(), "12\n");
}

#[test]
fn arithmetic_groups_wraps_and_preserves_output_order() {
    let case = Case::new(
        "whisper(10-3-2);
         whisper(10-(3-2));
         whisper(2147483647+1);
         whisper(-2147483648-1);
         whisper(-(-2147483648));
         whisper(2--3);
         whisper(-(1+2));",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(),
        "5\n9\n-2147483648\n2147483647\n-2147483648\n5\n-3\n"
    );
}

#[test]
fn multibyte_section_lengths_and_local_indices() {
    let mut source = String::from("const x0 = 0;\n");
    for i in 1..=130 {
        source.push_str(&format!("const x{i} = x{} + 1;\n", i - 1));
    }
    source.push_str("whisper(-x130);");
    let case = Case::new(&source);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(), "-130\n");
}

#[test]
fn unused_prevents_build_and_preserves_existing_output() {
    let case = Case::new("whisper(1);\r\n    const limit = 10;\r\n");
    let expected = concat!(
        "error[E0001]: unused constant `limit`\n",
        " --> main.cult:2:11\n",
        "  |\n",
        "2 |     const limit = 10;\n",
        "  |           ^^^^^\n",
        "  = help: use the value in `whisper` or remove the declaration with `cult fix`\n"
    );
    assert_eq!(case.cult(&["check", "main.cult"], 1), expected);
    assert_eq!(case.cult(&["build", "main.cult"], 1), expected);
    let path = case.0.join("main.wasm");
    assert!(!path.exists());
    fs::write(&path, b"original").unwrap();
    assert_eq!(
        case.cult(&["build", "main.cult", "-o", "main.wasm"], 1),
        expected
    );
    assert_eq!(fs::read(path).unwrap(), b"original");
}

#[test]
fn diagnostic_highlights_the_signed_literal() {
    let case = Case::new("whisper(-2147483649);");
    assert_eq!(
        case.cult(&["check", "main.cult"], 1),
        concat!(
            "error[E0007]: integer literal outside the i32 range\n",
            " --> main.cult:1:9\n",
            "  |\n",
            "1 | whisper(-2147483649);\n",
            "  |         ^^^^^^^^^^^\n",
            "  = help: use a value from -2147483648 to 2147483647\n"
        )
    );
}

#[test]
fn invalid_programs_are_never_fixed_or_built() {
    let nested = format!("whisper({}1{});", "(".repeat(65), ")".repeat(65));
    for (bad, code, column) in [
        ("whisper(1 * 2);", "E0002", 11),
        ("whisper(1)", "E0003", 11),
        ("const y=whisper(1);", "E0003", 9),
        ("whisper(y); const y=0;", "E0004", 9),
        ("const x=2;", "E0005", 7),
        ("whisper(0xff);", "E0006", 9),
        ("whisper(-2147483649);", "E0007", 9),
        (nested.as_str(), "E0008", 74),
    ] {
        let source = format!("const x=1;\n{bad}");
        let case = Case::new(&source);
        let previous = case.0.join("kept.wasm");
        fs::write(&previous, b"previous build").unwrap();
        for args in [
            &["build", "main.cult"][..],
            &["build", "main.cult", "-o", "kept.wasm"],
            &["check", "main.cult"],
            &["fix", "main.cult"],
        ] {
            let text = case.cult(args, 1);
            assert!(text.starts_with(&format!("error[{code}]")), "{text}");
            assert!(
                text.contains(&format!(" --> main.cult:2:{column}\n")),
                "{text}"
            );
            assert_eq!(case.source(), source);
            assert_eq!(fs::read(&previous).unwrap(), b"previous build");
            assert!(!case.0.join("main.wasm").exists());
        }
    }
}

#[test]
fn fix_removes_only_dead_chains_and_is_idempotent() {
    let case = Case::new(concat!(
        "const a = 3;\r\n",
        "  const b = a +\r\n  2147483647;\r\n",
        "const c = b - 1;\r\n",
        "whisper(a);const d = 0;whisper(a + 1);\r\n",
    ));
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(
            case.source(),
            "const a = 3;\r\nwhisper(a);whisper(a + 1);\r\n"
        );
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(), "3\n4\n");
}

#[test]
fn fix_can_leave_an_empty_program() {
    let case = Case::new("const a=1;\nconst b=a;");
    case.cult(&["fix", "main.cult"], 0);
    assert_eq!(case.source(), "");
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(), "");
}

#[test]
fn cli_refuses_bad_arguments_and_source_overwrite() {
    let case = Case::new("whisper(42);");
    assert!(
        case.cult(&["build", "main.cult", "-o"], 2)
            .contains("usage:")
    );
    case.cult(&["build", "main.cult", "-o", "./main.cult"], 1);
    assert_eq!(case.source(), "whisper(42);");
    fs::create_dir(case.0.join("main.wasm")).unwrap();
    case.cult(&["build", "main.cult"], 1);
    assert_eq!(fs::read_dir(&case.0).unwrap().count(), 2);
}

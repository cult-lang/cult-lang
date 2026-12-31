use super::Case;
use std::fs;
use std::path::Path;
use std::process::Command;

mod abi;
mod graphics;

pub(super) use abi::execute;

const CULT: &str = env!("CARGO_BIN_EXE_cult");
const WASMI: &str = env!("CARGO_BIN_EXE_cult-host-wasmi");

pub(super) fn assert_output(cmd: &mut Command, expected: &[u8]) {
    let out = cmd.output().unwrap();
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, expected, "{cmd:?}");
}

fn failure(cmd: &mut Command, message: &str) {
    let out = cmd.output().unwrap();
    assert!(!out.status.success(), "{cmd:?}");
    assert!(out.stdout.is_empty(), "{cmd:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains(message), "{cmd:?}: {stderr}");
}

// Interleave imports and definitions, including an exported function before
// start, a folded imported relic, a lifted closure, and an alias of import 0.
const APP: &str = "
require func send(n: int64) -> unit effects(console) from cult_console_v1.whisper_int64;
const saved: func(int64) -> unit effects(console) = send;
expose func more(n: int64) -> unit effects(console) { invoke(saved, n); }
require func flag(n: bool) -> unit effects(console) from cult_console_v1.whisper_bool;
func render(f: func(bool) -> unit effects(console)) -> unit effects(console) {
    invoke(closure(f: func(bool) -> unit effects(console)) func() -> unit effects(console) {
        invoke(f, true);
    });
}
require func log(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;
require func again(v: int64) -> unit effects(console) from cult_console_v1.whisper_int64;
expose func start() -> unit effects(console) {
    log(int32(-2147483648));
    invoke(more, int64(-9223372036854775808));
    again(int64(9223372036854775807));
    render(flag);
    flag(false);
    invoke(log, int32(2147483647));
}
expose func unused_callback() -> unit effects(console) { send(int64(99)); }
";
const OUTPUT: &[u8] =
    b"-2147483648\n-9223372036854775808\n9223372036854775807\ntrue\nfalse\n2147483647\n";

#[test]
fn run_and_relocated_bundles_share_build_bytes_and_stdout() {
    let case = Case::new(APP);
    let dir = &case.0;
    fs::rename(dir.join("main.cult"), dir.join("my app.cult")).unwrap();
    for options in [&[][..], &["--host", "wasmi"]] {
        assert_output(
            Command::new(CULT)
                .current_dir(dir)
                .env("PATH", "")
                .args(["run", "my app.cult"])
                .args(options),
            OUTPUT,
        );
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }
    case.cult(&["build", "my app.cult"], 0);
    let wasm = fs::read(dir.join("my app.wasm")).unwrap();
    case.cult(&["bundle", "my app.cult"], 0);
    case.cult(
        &["bundle", "my app.cult", "-o", "new dir", "--host", "wasmi"],
        0,
    );
    fs::rename(dir.join("new dir"), dir.join("moved bundle")).unwrap();
    for bundle in [dir.join("my app.bundle"), dir.join("moved bundle")] {
        assert_eq!(fs::read_dir(&bundle).unwrap().count(), 2);
        assert_eq!(fs::read(bundle.join("app.wasm")).unwrap(), wasm);
        let path = bundle.join(Path::new(WASMI).file_name().unwrap());
        assert_eq!(
            fs::metadata(&path).unwrap().permissions(),
            fs::metadata(WASMI).unwrap().permissions()
        );
        assert!(fs::read(&path).unwrap() == fs::read(WASMI).unwrap());
        let mut launcher = Command::new(path);
        launcher.env("PATH", "");
        assert_output(launcher.current_dir(dir), OUTPUT);
        fs::remove_file(bundle.join("app.wasm")).unwrap();
        assert_output(launcher.arg("my app.wasm"), OUTPUT);
    }
    assert_eq!(fs::read(dir.join("my app.wasm")).unwrap(), wasm);
    assert_eq!(fs::read_to_string(dir.join("my app.cult")).unwrap(), APP);
}

#[test]
fn requirements_and_effects_are_checked_before_launch_or_writes() {
    let req =
        "require func say(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;";
    let entry = "expose func start()->unit effects(console){say(int32(1));}";
    for (decl, body, code) in [
        (String::new(), entry.replace("say", "whisper"), "E0004"),
        (req.replace("from", "via"), entry.into(), "E0003"),
        (req.replace("v1", "v2"), entry.into(), "E0060"),
        (req.replace("whisper_int32", "read"), entry.into(), "E0060"),
        (req.replace(":int32", ":bool"), entry.into(), "E0061"),
        (req.replace("unit", "int32"), entry.into(), "E0061"),
        (req.replace("(console)", "()"), entry.into(), "E0061"),
        (req.replace("effects(console)", ""), entry.into(), "E0051"),
        (req.into(), entry.replace("int32(1)", "true"), "E0032"),
        (
            req.into(),
            entry.replace("say(", "const x:bool=say("),
            "E0040",
        ),
        (req.into(), entry.replace("(console)", "()"), "E0054"),
        (req.into(), entry.replace("say(int32(1));", ""), "E0062"),
        (req.into(), entry.replace("expose ", ""), "E0055"),
        (req.into(), String::new(), "E0034"),
    ] {
        let src = format!("{decl}\n{body}");
        let case = Case::new(&src);
        let wasm = case.0.join("main.wasm");
        fs::write(&wasm, b"previous").unwrap();
        for action in ["run", "bundle"] {
            let err = case.cult(&[action, "main.cult"], 1);
            assert!(err.starts_with(&format!("error[{code}]")), "{src}: {err}");
            if code == "E0061" {
                assert!(
                    err.contains("expected `func(int32) -> unit effects(console)`"),
                    "{err}"
                );
            }
        }
        case.cult(&["build", "main.cult"], 1);
        assert_eq!(case.source(), src);
        assert_eq!(fs::read(&wasm).unwrap(), b"previous");
        assert_eq!(fs::read_dir(&case.0).unwrap().count(), 2);
    }
}

#[test]
fn effects_and_ordinary_whisper_names_grant_no_imports() {
    let source = "func whisper(n:bool)->bool effects(){n}
                  expose func start()->unit effects(console){}
                  expose func test()->bool effects(){whisper(true)}";
    let case = Case::new(&format!(
        "require func _out(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;\n{source}"
    ));
    assert!(
        case.cult(&["check", "main.cult"], 1)
            .contains("unused requirement `_out`")
    );
    case.cult(&["fix", "main.cult"], 0);
    assert_eq!(case.source(), source);
    case.cult(&["build", "main.cult"], 0);
    case.cult(&["run", "main.cult"], 0);
    let bytes = fs::read(case.0.join("main.wasm")).unwrap();
    assert!(!bytes.windows(15).any(|w| w == b"cult_console_v1"));
}

#[test]
fn invalid_options_and_occupied_destinations_leave_files_intact() {
    let case = Case::new(APP);
    for args in [
        &["run", "main.cult", "--host"][..],
        &["run", "main.cult", "--host", "browser"],
        &["bundle", "main.cult", "--host", "unknown"],
        &["build", "main.cult", "--host", "wasmi"],
        &["run", "main.cult", "-o", "out"],
        &["bundle", "main.cult", "-o"],
        &["bundle", "main.cult", "-o", "--host"],
        &["bundle", "main.cult", "-o", "out", "-o", "other"],
        &["run", "main.cult", "--host", "wasmi", "--host", "wasmi"],
    ] {
        assert!(case.cult(args, 2).contains("--host wasmi"));
    }
    for action in ["run", "bundle"] {
        let err = case.cult(&[action, "main.cult", "--host", "node"], 2);
        assert!(err.starts_with("cult: invalid host; expected `wasmi`"));
    }
    assert_eq!(fs::read_dir(&case.0).unwrap().count(), 1);
    let dest = case.0.join("main.bundle");
    fs::create_dir(&dest).unwrap();
    case.cult(&["bundle", "main.cult"], 1);
    fs::write(dest.join("app.wasm"), b"keep").unwrap();
    for path in ["main.bundle", "main.cult", "."] {
        assert!(
            case.cult(&["bundle", "main.cult", "--host", "wasmi", "-o", path], 1)
                .contains("already exists")
        );
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&dest, case.0.join("link")).unwrap();
        case.cult(&["bundle", "main.cult", "-o", "link"], 1);
    }
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
    assert_eq!(fs::read(dest.join("app.wasm")).unwrap(), b"keep");
    assert_eq!(case.source(), APP);
}

fn isolated_compiler(dir: &Path) -> std::path::PathBuf {
    let isolated = dir.join(Path::new(CULT).file_name().unwrap());
    // On Linux a parallel fork can inherit a writable descriptor to a copy
    // and cause ETXTBSY. Elsewhere use a distinct file so current_exe cannot
    // resolve another hard link back to the real companion.
    #[cfg(target_os = "linux")]
    fs::hard_link(CULT, &isolated).unwrap();
    #[cfg(not(target_os = "linux"))]
    fs::copy(CULT, &isolated).unwrap();
    isolated
}

#[cfg(unix)]
#[test]
fn non_executable_companion_cannot_run_or_be_bundled() {
    use std::os::unix::fs::PermissionsExt;
    let case = Case::new(APP);
    let isolated = isolated_compiler(&case.0);
    let adapter = case.0.join("cult-host-wasmi");
    fs::copy(WASMI, &adapter).unwrap();
    fs::set_permissions(&adapter, fs::Permissions::from_mode(0o600)).unwrap();
    for action in ["run", "bundle"] {
        failure(
            Command::new(&isolated)
                .current_dir(&case.0)
                .args([action, "main.cult"]),
            "not executable",
        );
    }
    assert!(!case.0.join("main.bundle").exists());
}

#[test]
fn missing_companion_does_not_fall_back_or_create_output() {
    let case = Case::new(APP);
    let isolated = isolated_compiler(&case.0);
    // Even if the real companion is on PATH, isolated cult has no sibling.
    for action in ["run", "bundle"] {
        failure(
            Command::new(&isolated)
                .current_dir(&case.0)
                .env("PATH", Path::new(CULT).parent().unwrap())
                .args([action, "main.cult"]),
            "missing Wasmi adapter",
        );
    }
    assert_eq!(fs::read_dir(&case.0).unwrap().count(), 2);
    assert_eq!(case.source(), APP);
}

#[cfg(target_os = "linux")]
#[test]
fn short_bundle_write_removes_only_its_partial_output() {
    let case = Case::new(include_str!("../../examples/hello.cult"));
    // Allow app.wasm, then fail writing the larger adapter with EFBIG.
    failure(
        Command::new("bash").current_dir(&case.0).args([
            "-c",
            "trap '' XFSZ; ulimit -f 1; exec \"$@\"",
            "test",
            CULT,
            "bundle",
            "main.cult",
        ]),
        "main.bundle",
    );
    assert_eq!(fs::read_dir(&case.0).unwrap().count(), 1);
}

#[test]
fn adapter_rejects_incompatible_wasm_before_any_output() {
    let case = Case::new(
        "require func send(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
        expose func start()->unit effects(console){send(int64(42));}
        expose func other()->bool effects(){true}",
    );
    case.cult(&["build", "main.cult"], 0);
    let path = case.0.join("main.wasm");
    let original = fs::read(&path).unwrap();
    let change = |from: &[u8], to: &[u8]| {
        let mut bytes = original.clone();
        let offset = bytes.windows(from.len()).position(|w| w == from).unwrap();
        bytes.splice(offset..offset + from.len(), to.iter().copied());
        bytes
    };
    for bytes in [
        change(b"cult_console_v1", b"cult_console_v2"),
        change(b"whisper_int64", b"whisper_int32"),
        change(b"whisper_int64", b"unknown_field"),
        change(b"start", b"entry"),
        change(b"start\0\x01", b"start\0\x02"), // returns i32
        // Insert a valid automatic start section before code.
        change(b"other\0\x02", b"other\0\x02\x08\x01\x01"),
    ] {
        wasmi::Module::new(&wasmi::Engine::default(), &bytes).unwrap();
        fs::write(&path, &bytes).unwrap();
        failure(Command::new(WASMI).arg(&path), "Cult Wasmi host:");
    }
    fs::write(&path, b"bad module").unwrap();
    failure(Command::new(WASMI).arg(&path), "Cult Wasmi host:");
}

#[test]
fn adapter_checks_even_unused_exports_before_start() {
    let case = Case::new(
        "require func log(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
         expose func start()->unit effects(console){invoke(log,int32(42));}
         expose func other(x:int32)->int32 effects(){x}",
    );
    case.cult(&["build", "main.cult"], 0);
    let path = case.0.join("main.wasm");
    let original = fs::read(&path).unwrap();
    for (from, to, error) in [
        // Expose the private table instead of the callback.
        (
            &b"other\0\x02"[..],
            &b"other\x01\0"[..],
            "expected function export",
        ),
        // The identity body still validates with an f32 -> f32 signature.
        (
            b"\x60\x01\x7f\x01\x7f",
            b"\x60\x01\x7d\x01\x7d",
            "invalid export signature",
        ),
    ] {
        let mut wasm = original.clone();
        let pos = wasm.windows(from.len()).position(|w| w == from).unwrap();
        wasm[pos..pos + from.len()].copy_from_slice(to);
        wasmi::Module::new(&wasmi::Engine::default(), &wasm).unwrap();
        fs::write(&path, wasm).unwrap();
        failure(Command::new(WASMI).arg(&path), error);
    }
}

#[test]
fn adapter_rejects_noncanonical_bool_in_valid_wasm() {
    let case = Case::new(
        "require func flag(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
         expose func start()->unit effects(console){flag(true);}",
    );
    case.cult(&["build", "main.cult"], 0);
    let path = case.0.join("main.wasm");
    let mut wasm = fs::read(&path).unwrap();
    let pos = wasm
        .windows(4)
        .position(|w| w == b"\x41\x01\x10\x00")
        .unwrap();
    wasm[pos + 1] = 2; // i32.const 2; call whisper_bool
    fs::write(&path, wasm).unwrap();
    failure(
        Command::new(WASMI).arg(path),
        "expected bool encoded as 0 or 1",
    );
}

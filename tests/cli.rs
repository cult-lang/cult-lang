use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

mod hosts;

#[test]
fn version_is_built_in_and_legacy_output_matches() {
    let version = env!("CULT_VERSION");
    for (arg, expected) in [
        ("version", format!("{version}\n")),
        (
            "--version",
            format!("cult {}\n", version.strip_prefix('v').unwrap()),
        ),
    ] {
        hosts::assert_output(
            Command::new(env!("CARGO_BIN_EXE_cult"))
                .env("PATH", "")
                .arg(arg),
            expected.as_bytes(),
        );
    }
}

#[test]
fn help_lists_commands_and_usage_errors_stay_on_stderr() {
    let out = Command::new(env!("CARGO_BIN_EXE_cult"))
        .arg("help")
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty());
    let help = String::from_utf8(out.stdout).unwrap();
    for text in [
        "check <file>",
        "fix <file>",
        "build <file>",
        "run <file>",
        "bundle <file>",
        "version",
        "--version",
        "help",
        "--host node|wasmi",
        "-o path",
        "hello.wasm",
        "hello.bundle",
        "cult run examples/hello.cult --host wasmi",
    ] {
        assert!(help.contains(text), "{text}");
    }
    let case = Case::new("");
    for args in [
        &[][..],
        &["--help"],
        &["help", "check"],
        &["version", "--help"],
        &["--version", "main.cult"],
        &["run", "main.cult", "--host", "other"],
    ] {
        let err = case.cult(args, 2);
        assert!(err.starts_with("cult: ") && err.contains("usage:") && err.contains("cult help"));
    }
}

struct Case(PathBuf);

impl Case {
    fn new(source: &str) -> Self {
        let name = format!(
            "{}-{}",
            process::id(),
            std::thread::current().name().unwrap().replace("::", "-")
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

    fn execute(&self, imports: &[&str]) -> String {
        let result = Command::new("node")
            .arg("tests/host.mjs")
            .arg(self.0.join("main.wasm"))
            .args(imports)
            .output()
            .expect("Node.js is required for Wasm execution tests");
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        // Compare both shipping adapters against the independent ABI checks.
        for host in hosts::HOSTS {
            hosts::assert_output(
                hosts::adapter(host).arg(self.0.join("main.wasm")),
                &result.stdout,
            );
        }
        String::from_utf8(result.stdout).unwrap()
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn explicit_exports_run_independently_and_survive_fix() {
    let source = concat!(
        include_str!("../examples/exports.cult"),
        "\nexpose func Choose(flag:bool,x:int64)->int64 effects(){if flag{x}else{-x}}
         expose func main(x:int32)->bool effects(){x==int32(42)}"
    );
    let case = Case::new(&format!("const dead:bool=true;\n{source}"));
    case.cult(&["fix", "main.cult"], 0);
    assert_eq!(case.source(), source);
    case.cult(&["check", "main.cult"], 0);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["--callbacks", "whisper_int32"]), "42\n");
}

#[test]
fn export_errors_are_actionable_and_block_edits() {
    for (src, code, help) in [
        (
            "func main()->unit effects(){}",
            "E0034",
            "migrate `func main` to `expose func start`",
        ),
        (
            "expose func main()->unit effects(){}",
            "E0034",
            "missing entry function `start`",
        ),
        (
            "func start()->unit effects(){}",
            "E0055",
            "requires `expose`",
        ),
        (
            "export func start()->unit effects(){}",
            "E0059",
            "`export` is reserved for future Cult modules",
        ),
        (
            "expose func start()->unit effects(){} export func other()->unit effects(){}",
            "E0059",
            "use `expose func`",
        ),
        ("export start", "E0059", "`export` is reserved"),
        (
            "expose expose func start()->unit effects(){}",
            "E0057",
            "expected `func`",
        ),
        ("const start:bool=false;", "E0056", "reserved"),
        (
            "expose func f(x:func()->bool effects())->unit effects(){}",
            "E0058",
            "parameter type `func",
        ),
        (
            "expose func f()->func()->unit effects() effects(){f}",
            "E0058",
            "result type `func",
        ),
        (
            "expose func f(x:closure(bool)func()->unit effects())->unit effects(){}",
            "E0058",
            "parameter type `closure",
        ),
        (
            "expose func f()->closure(bool)func()->bool effects() effects(){f}",
            "E0058",
            "result type `closure",
        ),
        (
            "expose func f()->unit effects(){} expose func f()->unit effects(){}",
            "E0005",
            "`f`",
        ),
    ] {
        let case = Case::new(src);
        for cmd in ["check", "build", "fix"] {
            let text = case.cult(&[cmd, "main.cult"], 1);
            assert!(
                text.starts_with(&format!("error[{code}]")) && text.contains(help),
                "{text}"
            );
            if code == "E0058" {
                assert!(text.contains("stable host ABI"));
            }
            assert_eq!(case.source(), src);
            assert!(!case.0.join("main.wasm").exists());
        }
    }
}

#[test]
fn console_relics_and_captured_unit_closures_only_run_when_invoked() {
    let case = Case::new("require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; func show(n:int32)->unit effects(console){whisper(n);}
        func other(n:int32)->unit effects(console){whisper(-n);}
        func pass(f:func(int32)->unit effects(console))->func(int32)->unit effects(console) effects(){f}
        const output:func(int32)->unit effects(console)=pass(if true{show}else{other});
        const send:closure(int32)func()->unit effects(console)={
            const x:int32=int32(12);
            closure(x:int32)func()->unit effects(console){invoke(output,x);}
        };
        func add(a:int32,b:int32)->int32 effects(){a+b}
        expose func start()->unit effects(console){
            invoke(send);
            invoke(output,add(int32(10),int32(20)));
        }");
    case.cult(&["build", "main.cult"], 0);
    let bytes = fs::read(case.0.join("main.wasm")).unwrap();
    assert_eq!(case.execute(&["whisper_int32"]), "12\n30\n");
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(bytes, fs::read(case.0.join("main.wasm")).unwrap());
}

#[test]
fn effect_diagnostics_prevent_cli_edits() {
    for (src, code) in [
        ("expose func start()->unit{}", "E0051"),
        ("expose func start()->unit effects(net){}", "E0052"),
        (
            "expose func start()->unit effects(console,console){}",
            "E0053",
        ),
        (
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(){whisper(true);}",
            "E0054",
        ),
        (
            "func f()->bool effects(console){true}
          require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){const x:bool=invoke(f);whisper(f());}",
            "E0001",
        ),
    ] {
        let case = Case::new(src);
        let text = case.cult(&["fix", "main.cult"], 1);
        assert!(text.starts_with(&format!("error[{code}]")), "{text}");
        assert_eq!(case.source(), src);
    }
}

#[test]
fn examples_are_compact_deterministic_and_executable() {
    for (source, size, imports, expected) in [
        (
            include_str!("../examples/hello.cult"),
            94,
            &["whisper_int32"][..],
            "12\n",
        ),
        (
            include_str!("../examples/effects.cult"),
            161,
            &["whisper_int32"],
            "42\n",
        ),
        (
            include_str!("../examples/typed.cult"),
            160,
            &["whisper_int64", "whisper_bool"],
            "-9223372036854775808\ntrue\n",
        ),
        (
            include_str!("../examples/answer.cult"),
            88,
            &["whisper_int32"],
            "42\n",
        ),
        (
            include_str!("../examples/add.cult"),
            97,
            &["whisper_int32"],
            "30\n",
        ),
        (
            include_str!("../examples/calculate.cult"),
            106,
            &["whisper_int32"],
            "40\n",
        ),
        (
            include_str!("../examples/offset.cult"),
            106,
            &["whisper_int32"],
            "40\n",
        ),
        (
            include_str!("../examples/relics.cult"),
            177,
            &["whisper_int32"],
            "5\n",
        ),
        (
            include_str!("../examples/closures.cult"),
            147,
            &["whisper_int32"],
            "42\n",
        ),
        (
            "func small() -> int32 effects() { int32(21) }
             func ready() -> bool effects() { small() > int32(0) }
             func wide() -> int64 effects() { int64(9007199254740993) }
             func compute() -> int64 effects() {
                 if ready() { if false { -wide() } else { wide() + int64(2) } } else { int64(0) }
             }
             require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
             require func whisper_bool(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
             require func whisper64(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
             expose func start() -> unit effects(console) {
                 const n: int32 = small() + small();
                 whisper(n);
                 const result: int64 = compute();
                 whisper_bool(ready());
                 whisper64(result);
                 whisper(-small());
             }",
            239,
            &["whisper_int32", "whisper_bool", "whisper_int64"],
            "42\ntrue\n9007199254740995\n-21\n",
        ),
    ] {
        let case = Case::new(source);
        case.cult(&["check", "main.cult"], 0);
        assert!(!case.0.join("main.wasm").exists());
        case.cult(&["build", "main.cult"], 0);
        case.cult(&["build", "main.cult", "-o", "again.wasm"], 0);
        let module = fs::read(case.0.join("main.wasm")).unwrap();
        assert_eq!(module.len(), size);
        assert_eq!(module, fs::read(case.0.join("again.wasm")).unwrap());
        assert_eq!(case.execute(imports), expected);
    }
}

#[test]
fn closure_instances_escape_pass_through_if_and_compose_in_node() {
    let case = Case::new(
        "func add(x:int32)->closure(int32)func(int32)->int32 effects() effects(){
             closure(x:int32)func(n:int32)->int32 effects(){x+n}
         }
         func pick(a:closure(int32)func(int32)->int32 effects(),b:closure(int32)func(int32)->int32 effects(),flag:bool)
             ->closure(int32)func(int32)->int32 effects() effects(){if flag{a}else{b}}
         require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; func show(f:closure(int32)func(int32)->int32 effects(),n:int32)->unit effects(console){whisper(invoke(f,n));}
         expose func start()->unit effects(console){
             const a:closure(int32)func(int32)->int32 effects()=add(int32(10));
             const b:closure(int32)func(int32)->int32 effects()=invoke(add,int32(20));
             const y:int32=int32(5);
             const sub:closure(int32)func(int32)->int32 effects()=closure(y:int32)func(n:int32)->int32 effects(){n-y};
             show(invoke(pick,a,b,false),invoke(a,int32(2)));
             show(pick(a,b,true),invoke(b,int32(3)));
             whisper(invoke(if false{a}else{sub},invoke(b,invoke(a,int32(12)))));
             whisper(invoke(a,int32(0)));
         }",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_int32"]), "32\n33\n37\n10\n");
}

#[test]
fn mixed_closure_globals_and_function_captures_fold_and_execute_identically() {
    let case = Case::new(
        "const offset:int64=int64(9);
         func inc(x:int64)->int64 effects(){x+int64(1)}
         func twice(f:func(int64)->int64 effects(),x:int64)->int64 effects(){invoke(f,invoke(f,x))}
         func mix(f:func(int64)->int64 effects(), flag:bool, n:int32, big:int64)
             ->closure(int64,int32,bool,func(int64)->int64 effects())func(int32)->int64 effects() effects(){
             closure(big:int64,n:int32,flag:bool,f:func(int64)->int64 effects())func(k:int32)->int64 effects(){
                 const v:int64=twice(f,big)+offset;
                 if (k==n)==flag{v}else{-v}
             }
         }
         const g:closure(int64,int32,bool,func(int64)->int64 effects())func(int32)->int64 effects()=
             mix(inc,false,int32(5),int64(9007199254740993));
         func use_it(c:closure(int64,int32,bool,func(int64)->int64 effects())func(int32)->int64 effects(),
                     k:int32,bias:int64)->int64 effects(){
             const copy:closure(int64,int32,bool,func(int64)->int64 effects())func(int32)->int64 effects()=
                 if k==int32(5){c}else{g};
             invoke(copy,k)+bias
         }
         const folded:int64=invoke(use_it,g,int32(5),int64(2));
         require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){
             whisper(folded);
             whisper(invoke(use_it,g,int32(5),int64(2)));
             whisper(use_it(g,int32(9),int64(0)));
             whisper(use_it(mix(inc,true,int32(5),int64(30)),int32(5),int64(1)));
         }",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(&["whisper_int64"]),
        "-9007199254741002\n-9007199254741002\n9007199254741004\n42\n"
    );
}

#[test]
fn lifted_nested_bodies_and_global_blocks_keep_function_indices_and_scopes() {
    let case = Case::new(
        "func plus(n:int32)->int32 effects(){n+int32(1)}
         const get:closure(int32)func()->int32 effects()={
             const v:int32=int32(30);
             closure(v:int32)func()->int32 effects(){v}
         };
         func factory(x:int32,f:func(int32)->int32 effects())
             ->closure(func(int32)->int32 effects(),int32)func(int32)->closure(int32,func(int32)->int32 effects(),int32)func()->int32 effects() effects() effects(){
             closure(f:func(int32)->int32 effects(),x:int32)func(y:int32)->closure(int32,func(int32)->int32 effects(),int32)func()->int32 effects() effects(){
                 {const x:int32=x+invoke(get);
                  closure(y:int32,f:func(int32)->int32 effects(),x:int32)func()->int32 effects(){invoke(f,x+y)}}
             }
         }
         const inner:closure(int32,func(int32)->int32 effects(),int32)func()->int32 effects()=
             invoke(factory(int32(7),plus),int32(4));
         const answer:int32=invoke(inner);
         func later()->int32 effects(){invoke(invoke(invoke(factory,int32(2),plus),int32(3)))}
         require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){
             whisper(answer);whisper(invoke(inner));whisper(later());
             const func:int32=int32(6);
             whisper(invoke(closure(func:int32)func(c:closure(int32)func()->int32 effects(),n:int32)->int32 effects(){
                 invoke(c)+func+n
             },get,int32(1)));
         }",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_int32"]), "42\n42\n36\n37\n");
}

#[test]
fn closure_blocks_results_hidden_parameters_and_slots_cross_127() {
    let mut src = String::from(
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){\n",
    );
    let mut expected = String::new();
    let mut names = vec![];
    let mut captures = vec![];
    for i in 1..=132 {
        names.push(format!("x{i}"));
        captures.push(format!("x{i}:int32"));
        let list = captures.join(",");
        let sum = names.join("+");
        let flag = i % 2 == 0;
        src.push_str(&format!(
            "const x{i}:int32=int32({i});
            whisper(invoke(if {flag}{{
                closure({list})func()->int32 effects(){{{sum}}}
            }}else{{
                closure({list})func()->int32 effects(){{-({sum})}}
            }}));\n"
        ));
        let n = i * (i + 1) / 2;
        expected.push_str(&format!("{}\n", if flag { n } else { -n }));
    }
    src.push('}');
    let case = Case::new(&src);
    case.cult(&["build", "main.cult"], 0);
    let bytes = fs::read(case.0.join("main.wasm")).unwrap();
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(bytes, fs::read(case.0.join("main.wasm")).unwrap());
    assert_eq!(case.execute(&["whisper_int32"]), expected);
}

#[test]
fn invalid_closures_preserve_source_and_existing_output() {
    let prefix = "const unused:bool=true;
        func take(c:closure(bool)func()->bool effects())->bool effects(){invoke(c)}
        const global:closure(bool)func()->bool effects()={const b:bool=false;closure(b:bool)func()->bool effects(){b}};
        require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){
            const x:int32=int32(1); const b:bool=true;
            const f:closure(int32)func()->bool effects()=closure(x:int32)func()->bool effects(){x==int32(1)};";
    for (tail, code, part) in [
        ("whisper(global());", "E0024", "invoke(target"),
        ("whisper(f());", "E0024", "invoke(target"),
        ("whisper(f);", "E0032", "whisper"),
        ("whisper(f==f);", "E0046", "operators"),
        ("whisper(invoke(f,true));", "E0031", "expected 0"),
        ("invoke(f);", "E0042", "discard"),
        (
            "whisper(take(f));",
            "E0032",
            "closure(int32) func() -> bool effects()",
        ),
        (
            "whisper(invoke(if b{f}else{global}));",
            "E0018",
            "closure(bool) func() -> bool effects()",
        ),
        (
            "const a:func()->bool effects()=global;",
            "E0014",
            "closure(bool)",
        ),
        (
            "const a:closure(int32)func()->bool effects()=closure(x:int32)func()->bool effects(){b};",
            "E0048",
            "explicit capture",
        ),
        (
            "const a:closure(int32)func()->bool effects()=closure(x:int32)func()->bool effects(){true};",
            "E0050",
            "unused capture",
        ),
        (
            "whisper(invoke(closure(x:bool)func()->bool effects(){x}));",
            "E0049",
            "outer binding",
        ),
        (
            "whisper(invoke(closure(f:closure(int32)func()->bool effects())func()->bool effects(){invoke(f)}));",
            "E0047",
            "cannot capture a closure",
        ),
        (
            "whisper(invoke(closure(f:func()->bool effects())func()->bool effects(){invoke(f)}));",
            "E0047",
            "cannot capture a closure",
        ),
        (
            "whisper(invoke(closure(&b:bool)func()->bool effects(){b}));",
            "E0002",
            "&",
        ),
        (
            "whisper(invoke(closure(x:int32)func()->bool effects(){whisper(x);}));",
            "E0040",
            "value expression",
        ),
    ] {
        let src = format!("{prefix}{tail}}}");
        let case = Case::new(&src);
        let output = case.0.join("main.wasm");
        fs::write(&output, "previous").unwrap();
        for command in ["check", "build", "fix"] {
            let text = case.cult(&[command, "main.cult"], 1);
            assert!(
                text.contains(&format!("error[{code}]")) && text.contains(part),
                "{text}"
            );
            assert_eq!(case.source(), src);
            assert_eq!(fs::read(&output).unwrap(), b"previous");
        }
    }
}

#[test]
fn callable_parameters_results_globals_and_nested_targets_execute_in_node() {
    let case = Case::new(
        "func add(a:int64,b:int64)->int64 effects(){a+b}
         func sub(a:int64,b:int64)->int64 effects(){a-b}
         func choose(flag:bool)->func(int64,int64)->int64 effects() effects(){if flag{add}else{sub}}
         func relay(f:func(bool)->func(int64,int64)->int64 effects() effects())->func(bool)->func(int64,int64)->int64 effects() effects() effects(){f}
         func yes()->bool effects(){true}
         const selected:func(int64,int64)->int64 effects()=invoke(invoke(relay,choose),false);
         const folded:int64=invoke(selected,int64(50),int64(8));
         require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
         require func whisper_bool(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
         func show(f:func(int64,int64)->int64 effects(),flag:bool)->unit effects(console){
             const wide:int64=folded;
             const local:func(int64,int64)->int64 effects()=invoke(invoke(relay,choose),flag);
             whisper(invoke({const f:func(int64,int64)->int64 effects()=f;f},
                            invoke(local,wide,int64(2)),invoke(add,int64(3),int64(4))));
             whisper(invoke(if flag{selected}else{add},int64(2),int64(3)));
         }
         expose func start()->unit effects(console){
             show(selected,invoke(yes));
             show(choose(true),false);
             whisper_bool(invoke(yes));
             whisper(invoke(selected,int64(1),folded));
         }",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(&["whisper_int64", "whisper_bool"]),
        "37\n-1\n47\n5\ntrue\n-41\n"
    );
}

#[test]
fn compile_time_invocation_can_be_the_only_use_of_a_helper() {
    let case = Case::new(
        "func yes()->bool effects(){true}
         func run(f:func()->bool effects())->bool effects(){invoke(f)}
         const ok:bool=run(yes);
         require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(ok);}",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_bool"]), "true\n");
}

#[test]
fn global_indirect_calls_count_toward_both_evaluation_limits() {
    for (depth, twice) in [(65, false), (25, true)] {
        let mut source = String::from("func f1()->int32 effects(){int32(1)}\n");
        for i in 2..=depth {
            let prev = i - 1;
            let extra = if twice {
                format!("+invoke(f{prev})")
            } else {
                String::new()
            };
            source.push_str(&format!(
                "func f{i}()->int32 effects(){{invoke(f{prev}){extra}}}\n"
            ));
        }
        source.push_str(&format!(
            "const result:int32=invoke(f{depth});\nrequire func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){{whisper(result);}}"
        ));
        let case = Case::new(&source);
        for cmd in ["check", "build", "fix"] {
            let text = case.cult(&[cmd, "main.cult"], 1);
            assert!(text.starts_with("error[E0044]"), "{text}");
            assert_eq!(case.source(), source);
            assert!(!case.0.join("main.wasm").exists());
        }
    }
}

#[test]
fn multibyte_table_slots_function_type_and_scratch_indices_are_deterministic() {
    let mut functions = String::new();
    let mut start = String::from(
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){\n",
    );
    let mut expected = String::new();
    let mut params = Vec::new();
    let mut args = Vec::new();
    let mut terms = Vec::new();
    for i in 1..=132 {
        params.push(format!("p{i}:int32"));
        args.push(format!("int32({i})"));
        terms.push(format!("p{i}"));
        functions.push_str(&format!(
            "func f{i}({})->int32 effects(){{{}}}\n",
            params.join(","),
            terms.join("+")
        ));
        start.push_str(&format!("whisper(invoke(f{i},{}));\n", args.join(",")));
        expected.push_str(&format!("{}\n", i * (i + 1) / 2));
    }
    let case = Case::new(&format!("{functions}{start}}}"));
    case.cult(&["build", "main.cult"], 0);
    let bytes = fs::read(case.0.join("main.wasm")).unwrap();
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(bytes, fs::read(case.0.join("main.wasm")).unwrap());
    assert_eq!(case.execute(&["whisper_int32"]), expected);
}

#[test]
fn invalid_callable_uses_block_build_and_fix_even_with_dead_declarations() {
    let prefix = "const unused:bool=true;
                  func b(x:bool)->bool effects(){x}
                  func n(x:int32)->int32 effects(){x}
                  func get()->func(bool)->bool effects() effects(){b}
                  require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func show()->unit effects(console){whisper(true);}
                  const f:func(bool)->bool effects()=b;\n";
    for (body, code, message) in [
        ("whisper(f(true));", "E0024", "invoke(target"),
        (
            "const g:func(bool)->bool effects()=b;g(true);",
            "E0024",
            "invoke(target",
        ),
        ("whisper(get()(true));", "E0024", "invoke(target"),
        ("whisper((b)(true));", "E0024", "invoke(target"),
        ("whisper(invoke());", "E0045", "needs a target"),
        ("whisper(invoke(int32(1)));", "E0045", "found `int32`"),
        ("whisper(invoke(f));", "E0031", "expected 1, found 0"),
        (
            "whisper(invoke(f,true,true));",
            "E0031",
            "expected 1, found 2",
        ),
        (
            "whisper(invoke(n,false));",
            "E0032",
            "expects `int32`, found `bool`",
        ),
        (
            "whisper(invoke(b,n));",
            "E0032",
            "found `func(int32) -> int32 effects()`",
        ),
        (
            "whisper(invoke(if false{n}else{b},true));",
            "E0018",
            "func(bool) -> bool effects()",
        ),
        (
            "const x:func(bool)->int32 effects()=b;",
            "E0014",
            "func(bool) -> bool effects()",
        ),
        (
            "const x:func(bool)->bool effects()=int32(1);",
            "E0014",
            "initializer has type `int32`",
        ),
        (
            "const x:func()->unit effects()=show;",
            "E0014",
            "func() -> unit effects(console)",
        ),
        (
            "const x:func()->bool effects()=show;",
            "E0014",
            "func() -> unit effects(console)",
        ),
        ("whisper(invoke(start));", "E0025", "entry function `start`"),
        ("whisper(f);", "E0032", "argument 1"),
        ("whisper(b==f);", "E0046", "operators"),
        ("invoke(f,true);", "E0042", "discard"),
        ("const x=get();", "E0009", "annotation"),
    ] {
        let source = format!("{prefix}expose func start()->unit effects(console){{{body}}}");
        let case = Case::new(&source);
        let path = case.0.join("main.wasm");
        fs::write(&path, b"old").unwrap();
        for cmd in ["check", "build", "fix"] {
            let text = case.cult(&[cmd, "main.cult"], 1);
            assert!(
                text.starts_with(&format!("error[{code}]:")) && text.contains(message),
                "{text}"
            );
            assert_eq!(case.source(), source);
            assert_eq!(fs::read(&path).unwrap(), b"old");
        }
    }
}

#[test]
fn fix_follows_live_callable_results_arguments_and_branches() {
    let live = "func yes()->bool effects(){true}\nfunc no()->bool effects(){false}\n\
                func choose(b:bool)->func()->bool effects() effects(){if b{yes}else{no}}\n\
                require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func show(f:func()->bool effects())->unit effects(console){whisper(invoke(f));}\n";
    let dead = "func old()->bool effects(){false}\nconst gone:func()->bool effects()=old;\n";
    let case = Case::new(&format!(
        "{live}{dead}expose func start()->unit effects(console){{const x:func()->bool effects()=gone;show(choose(true));}}"
    ));
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(
            case.source(),
            format!("{live}expose func start()->unit effects(console){{show(choose(true));}}")
        );
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_bool"]), "true\n");
}

#[test]
fn global_evaluation_and_interleaved_unit_calls_are_deterministic() {
    let case = Case::new(
        "const offset:int32=int32(10);
         func add(a:int32,b:int32)->int32 effects(){a+b+offset}
         const result:int32=add(int32(10),int32(20));
         const min:int32=int32(2147483647)+int32(1);
         const max:int64=int64(-9223372036854775808)-int64(1);
         const wrapped:int64=max+int64(1);
         const flag:bool=if min<int32(0) {wrapped<max} else {false};
         require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
         require func whisper64(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
         require func whisper_bool(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
         func show(x:int32)->unit effects(console){
             whisper(x);
             const offset:int32=offset+int32(1);
             whisper(add(offset,x));
         }
         func output(v:int64)->unit effects(console){
             whisper64(v);
             const n:int32={const result:int32=result+int32(1);result};
             show(n);
             whisper_bool(flag);
         }
         expose func start()->unit effects(console){
             whisper_bool(flag!=true);
             output(if flag{wrapped}else{max});
             const x:int32=add(int32(10),int32(20));
             whisper(x);
             show(min);
             whisper64(max);
         }",
    );
    case.cult(&["build", "main.cult"], 0);
    let bytes = fs::read(case.0.join("main.wasm")).unwrap();
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(fs::read(case.0.join("main.wasm")).unwrap(), bytes);
    assert_eq!(
        case.execute(&["whisper_int32", "whisper_int64", "whisper_bool"]),
        "false\n-9223372036854775808\n41\n62\ntrue\n40\n-2147483648\n-2147483627\n9223372036854775807\n"
    );
}

#[test]
fn legacy_output_has_an_exact_migration_diagnostic() {
    let source = "const x:bool=true;\r\n\twhisper(x);\r\n";
    let case = Case::new(source);
    let expected = concat!(
        "error[E0038]: executable statement at top level\n",
        " --> main.cult:2:2\n",
        "  |\n",
        "2 | \twhisper(x);\n",
        "  | \t^^^^^^^\n",
        "  = help: move this statement into `expose func start() -> unit effects(console) { ... }`\n"
    );
    for cmd in ["check", "build", "fix"] {
        assert_eq!(case.cult(&[cmd, "main.cult"], 1), expected);
        assert_eq!(case.source(), source);
        assert!(!case.0.join("main.wasm").exists());
    }
}

#[test]
fn entry_and_purity_errors_preserve_source_and_output() {
    for (source, code, token) in [
        ("", "E0034", ""),
        ("const x:bool=true;", "E0034", ""),
        (
            "expose func start(n:int32)->unit effects(console){whisper(n);}",
            "E0035",
            "start",
        ),
        (
            "expose func start()->bool effects(){true}",
            "E0035",
            "start",
        ),
        (
            "expose func start()->unit effects(console){} expose func start()->unit effects(console){}",
            "E0036",
            "start",
        ),
        (
            "expose func start()->unit effects(console){start();}",
            "E0037",
            "start",
        ),
        (
            "expose func start()->unit effects(console){} func f()->unit effects(console){start();}",
            "E0037",
            "start",
        ),
        (
            "func f()->unit effects(console){} f(); expose func start()->unit effects(console){}",
            "E0038",
            "f();",
        ),
        (
            "expose func start()->unit effects(console){} whisper(false);",
            "E0038",
            "whisper",
        ),
        (
            "func f(x:unit)->unit effects(console){} expose func start()->unit effects(console){}",
            "E0039",
            "unit)",
        ),
        (
            "expose func start()->unit effects(console){const x:unit=true;}",
            "E0039",
            "unit=",
        ),
        (
            "func f()->unit effects(console){} require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(f());}",
            "E0040",
            "f(",
        ),
        (
            "expose func start()->unit effects(console){true}",
            "E0041",
            "true",
        ),
        (
            "func f()->bool effects(){true} expose func start()->unit effects(console){f();}",
            "E0042",
            "f(",
        ),
        (
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func f()->unit effects(console){whisper(true);} const x:bool=if false{f()}else{true}; expose func start()->unit effects(console){whisper(x);}",
            "E0043",
            "f(",
        ),
        (
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; const x:bool=whisper(false); expose func start()->unit effects(console){}",
            "E0043",
            "whisper",
        ),
        (
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; func unused()->unit effects(console){whisper(true);} expose func start()->unit effects(console){whisper(false);}",
            "E0021",
            "unused",
        ),
    ] {
        let case = Case::new(source);
        let path = case.0.join("main.wasm");
        fs::write(&path, b"old").unwrap();
        let column = if token.is_empty() {
            1
        } else {
            source.rfind(token).unwrap() + 1
        };
        for cmd in ["check", "build", "fix"] {
            let text = case.cult(&[cmd, "main.cult"], 1);
            assert!(text.starts_with(&format!("error[{code}]:")), "{text}");
            assert!(
                text.contains(&format!(" --> main.cult:1:{column}\n")),
                "{text}"
            );
            assert_eq!(case.source(), source);
            assert_eq!(fs::read(&path).unwrap(), b"old");
        }
    }
}

#[test]
fn global_call_depth_is_checked_before_build_or_fix() {
    let mut declarations = String::from("func f1()->bool effects(){true}\n");
    for i in 2..=65 {
        declarations.push_str(&format!("func f{i}()->bool effects(){{f{}()}}\n", i - 1));
    }
    let source = format!(
        "{declarations}const ok:bool=f65();\nrequire func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{whisper(ok);}}"
    );
    let case = Case::new(&source);
    for cmd in ["check", "build", "fix"] {
        assert_eq!(
            case.cult(&[cmd, "main.cult"], 1),
            concat!(
                "error[E0044]: global evaluation limit exceeded\n",
                " --> main.cult:66:15\n",
                "   |\n",
                "66 | const ok:bool=f65();\n",
                "   |               ^^^^^\n",
                "   = help: simplify the initializer or move the computation into `start`\n",
            )
        );
        assert_eq!(case.source(), source);
        assert!(!case.0.join("main.wasm").exists());
    }
    // A 64-deep initializer is valid; the runtime can still call f65.
    let valid = format!(
        "{declarations}const ok:bool=f64();\nrequire func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{whisper(ok==f65());}}"
    );
    fs::write(case.0.join("main.cult"), valid).unwrap();
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_bool"]), "true\n");
}

#[test]
fn fix_keeps_unit_statements_and_live_arguments_byte_for_byte() {
    let source = concat!(
        "const step:int32=int32(1);\r\n",
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; func show(x:int32)->unit effects(console){\r\n",
        "\twhisper(x); const old:int32={const inner:int32=step;inner};\twhisper(x+step);\r\n",
        "}\r\n",
        "expose func start()->unit effects(console){show(step);const gone:bool=true;show(step+step);}\r\n",
    );
    let case = Case::new(source);
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(
            case.source(),
            concat!(
                "const step:int32=int32(1);\r\n",
                "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; func show(x:int32)->unit effects(console){\r\n",
                "\twhisper(x); \twhisper(x+step);\r\n",
                "}\r\n",
                "expose func start()->unit effects(console){show(step);show(step+step);}\r\n",
            )
        );
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_int32"]), "1\n2\n2\n3\n");
}

#[test]
fn mixed_function_locals_and_nested_shadows_execute_in_lexical_scope() {
    let case = Case::new(
        "const value:int32=int32(7);
         func bump(x:int32)->int32 effects(){x+int32(1)}
         func choose(x:int64,flag:bool,n:int32,y:int64)->int64 effects(){
             const value:int64=x-y;
             const count:int32=bump({const n:int32=n+int32(1); n});
             const ok:bool=if flag {count>n} else {false};
             if {const flag:bool=ok; flag} {
                 const x:int64=x+value;
                 {const x:int64=x+int64(2); x} - x + value
             } else {
                 const x:int64=y-x;
                 x-value
             }
         }
         require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
         require func whisper64(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
         require func whisper_bool(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
         expose func start()->unit effects(console){
         const result:int32={const value:int32=bump(value); value+int32(10)};
         whisper(result+value);
         whisper64(choose(int64(9007199254740993),true,value,int64(2)));
         whisper64(choose(int64(15),false,result,int64(5)));
         whisper_bool({const bump:int32=bump(value); bump==int32(8)});
         whisper(bump(value));}",
    );
    case.cult(&["check", "main.cult"], 0);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(&["whisper_int32", "whisper_int64", "whisper_bool"]),
        "25\n9007199254740993\n-20\ntrue\n8\n"
    );
}

#[test]
fn function_local_indices_cross_127_after_parameters() {
    let mut source = String::from(
        "func many(w:int64,n:int32)->int64 effects(){const wide:int64=w; const n0:int32=n;",
    );
    for i in 1..=130 {
        source.push_str(&format!("const n{i}:int32=n{}+int32(1);", i - 1));
    }
    source.push_str("if n130==int32(135){wide}else{-wide}} require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){whisper(many(int64(9),int32(5)));}");
    let case = Case::new(&source);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_int64"]), "9\n");
}

#[test]
fn old_fn_declarations_are_rejected_with_func_help() {
    let case = Case::new(
        "fn answer() -> int32 effects() { int32(42) }\nexpose func start()->unit effects(console){whisper(answer());}",
    );
    let expected = concat!(
        "error[E0003]: expected `const`, `func`, `expose func` or `require func`\n",
        " --> main.cult:1:1\n",
        "  |\n",
        "1 | fn answer() -> int32 effects() { int32(42) }\n",
        "  | ^^\n",
        "  = help: end constants and requirements with `;` and function bodies with `}`\n"
    );
    assert_eq!(case.cult(&["check", "main.cult"], 1), expected);
    assert_eq!(case.cult(&["build", "main.cult"], 1), expected);
    assert!(!case.0.join("main.wasm").exists());
}

#[test]
fn contextual_fn_preserves_previous_constant_programs() {
    let case = Case::new(
        "const x: bool = true; require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(x);}",
    );
    case.cult(&["build", "main.cult"], 0);
    let original = fs::read(case.0.join("main.wasm")).unwrap();
    for name in ["fn", "func"] {
        fs::write(
            case.0.join("main.cult"),
            format!(
                "const {name}: bool = true; require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{whisper({name});}}"
            ),
        )
        .unwrap();
        case.cult(&["build", "main.cult"], 0);
        assert_eq!(fs::read(case.0.join("main.wasm")).unwrap(), original);
        assert_eq!(case.execute(&["whisper_bool"]), "true\n");
    }
}

#[test]
fn mixed_arguments_preserve_order_types_and_caller_bindings() {
    let case = Case::new(
        "func sub(a:int32,b:int32)->int32 effects() { a-b }
         func same(a:bool,b:bool)->bool effects() { a==b }
         func pick(x:int64,flag:bool,y:int64,n:int32)->int64 effects() {
             if same(flag,n<int32(0)) { x-y } else { y-x }
         }
         func zero()->int32 effects() { int32(0) }
         func wrap(x:int64,n:int32)->int64 effects() {
             pick(x, sub(n,zero())>=int32(0), -int64(2), n)
         }
         require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
         require func whisper64(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
         require func whisper_bool(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
         expose func start()->unit effects(console){
         const x:int64=int64(9007199254740993);
         const flag:bool=same(true,sub(int32(8),int32(5))==int32(3));
         const n:int32=sub(if flag {int32(10)} else {zero()}, -int32(3)+int32(1));
         whisper(n);
         whisper64(pick(x,flag,int64(3),-n));
         whisper64(wrap(if same(flag,false) {int64(0)} else {x}, n));
         whisper_bool(same(flag,sub(n,n)==zero()));}",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(&["whisper_int32", "whisper_int64", "whisper_bool"]),
        "12\n9007199254740990\n-9007199254740995\ntrue\n"
    );
}

#[test]
fn large_argument_lists_and_distinct_signatures_execute_deterministically() {
    let mut source = String::new();
    let mut start = String::from(
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){\n",
    );
    let mut expected = String::new();
    let mut params = Vec::new();
    let mut args = Vec::new();
    let mut names = Vec::new();
    for n in 1..=258 {
        params.push(format!("p{n}:int32"));
        args.push(format!("int32({n})"));
        names.push(format!("p{n}"));
        source.push_str(&format!(
            "func f{n}({})->int32 effects(){{{}}}\n",
            params.join(","),
            names.join("+"),
        ));
        start.push_str(&format!("whisper(f{n}({}));\n", args.join(",")));
        expected.push_str(&format!("{}\n", n * (n + 1) / 2));
    }
    source.push_str(&start);
    source.push('}');
    let case = Case::new(&source);
    case.cult(&["build", "main.cult"], 0);
    let module = fs::read(case.0.join("main.wasm")).unwrap();
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(fs::read(case.0.join("main.wasm")).unwrap(), module);
    assert_eq!(case.execute(&["whisper_int32"]), expected);
}

#[test]
fn multibyte_function_counts_and_call_indices() {
    let mut source = String::from("func f0() -> int64 effects() { int64(0) }\n");
    for i in 1..=130 {
        source.push_str(&format!(
            "func f{i}() -> int64 effects() {{ f{}() + int64(1) }}\n",
            i - 1
        ));
    }
    source.push_str("require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(f130() == int64(130));}");
    let case = Case::new(&source);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_bool"]), "true\n");
}

#[test]
fn arithmetic_groups_wraps_and_preserves_output_order() {
    let case = Case::new(
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){
         whisper(int32(10)-int32(3)-int32(2));
         whisper(int32(10)-(int32(3)-int32(2)));
         whisper(int32(2147483647)+int32(1));
         whisper(int32(-2147483648)-int32(1));
         whisper(-(int32(-2147483648)));
         whisper(int32(2)--int32(3));
         whisper(-(int32(1)+int32(2)));}",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(&["whisper_int32"]),
        "5\n9\n-2147483648\n2147483647\n-2147483648\n5\n-3\n"
    );
}

#[test]
fn int64_limits_wrap_and_print_exactly_as_decimal() {
    let case = Case::new(
        "const min: int64 = int64(-9223372036854775808);
         const max: int64 = int64(9223372036854775807);
         require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){whisper(min);
         whisper(max);
         whisper(max + int64(1));
         whisper(min - int64(1));
         whisper(-min);
         whisper(-(int64(9007199254740992) + int64(1)));
         whisper(int64(9007199254740993) - int64(9007199254740992));}",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(&["whisper_int64"]),
        concat!(
            "-9223372036854775808\n9223372036854775807\n",
            "-9223372036854775808\n9223372036854775807\n",
            "-9223372036854775808\n-9007199254740993\n1\n"
        )
    );
}

#[test]
fn signed_comparisons_and_boolean_equality_produce_canonical_bools() {
    let mut source = String::from(
        "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){",
    );
    let mut expected = String::new();
    for ty in ["int32", "int64"] {
        for (op, outcomes) in [
            ("==", [false, true, false]),
            ("!=", [true, false, true]),
            ("<", [true, false, false]),
            ("<=", [true, true, false]),
            (">", [false, false, true]),
            (">=", [false, true, true]),
        ] {
            for (lhs, outcome) in [-1, 0, 1].into_iter().zip(outcomes) {
                source.push_str(&format!("whisper({ty}({lhs}) {op} {ty}(0));\n"));
                expected.push_str(&format!("{outcome}\n"));
            }
        }
    }
    source.push_str(
        "whisper(false == false);
         whisper(true != true);
         whisper(false != true);
         whisper(false == true);
         whisper((int32(3)+int32(1) < int32(5)-int32(1)) == false);
         whisper(int64(9223372036854775807) > int64(-9223372036854775808));}",
    );
    expected.push_str("true\nfalse\ntrue\nfalse\ntrue\ntrue\n");
    let case = Case::new(&source);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_bool"]), expected);
}

#[test]
fn nested_if_expressions_select_both_arms_and_all_result_types() {
    let case = Case::new(
        "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
         require func whisper32(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
         require func whisper64(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
         expose func start()->unit effects(console){const n: int64 = int64(-3);
         const flag: bool = if n >= int64(0) { false } else { true };
         const small: int32 = if flag { int32(10) } else { int32(20) };
         const wide: int64 = if false { int64(0) } else { if flag { n } else { -n } };
         whisper(flag);
         whisper32(small + if false { int32(6) } else { int32(2) });
         whisper64(wide);
         whisper(if if true { false } else { true } { true } else { false });
         whisper64(if true { -wide } else { n });}",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(&["whisper_bool", "whisper_int32", "whisper_int64"]),
        "true\n12\n-3\nfalse\n3\n"
    );
}

#[test]
fn only_output_types_require_imports_and_signatures_are_shared() {
    for (source, imports, size, expected) in [
        (
            "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(int32(1));}",
            &["whisper_int32"][..],
            78,
            "1\n",
        ),
        (
            "require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){whisper(int64(1));}",
            &["whisper_int64"],
            78,
            "1\n",
        ),
        (
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){whisper(false);}",
            &["whisper_bool"],
            77,
            "false\n",
        ),
        (
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
             require func whisper32(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
             expose func start()->unit effects(console){whisper(true);whisper32(int32(0));}",
            &["whisper_bool", "whisper_int32"],
            113,
            "true\n0\n",
        ),
        (
            "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
             require func whisper64(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
             expose func start()->unit effects(console){whisper(int32(0));whisper64(int64(1));}",
            &["whisper_int32", "whisper_int64"],
            118,
            "0\n1\n",
        ),
        (
            "require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
             require func whisper_bool(n:bool)->unit effects(console) from cult_console_v1.whisper_bool;
             require func whisper32(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
             expose func start()->unit effects(console){whisper(int64(1));whisper_bool(true);whisper32(int32(0));}",
            &["whisper_int64", "whisper_bool", "whisper_int32"],
            153,
            "1\ntrue\n0\n",
        ),
    ] {
        let case = Case::new(source);
        case.cult(&["build", "main.cult"], 0);
        assert_eq!(
            fs::metadata(case.0.join("main.wasm")).unwrap().len(),
            size,
            "{source}"
        );
        assert_eq!(case.execute(imports), expected);
    }
}

#[test]
fn multibyte_section_lengths_and_local_indices() {
    let mut source = String::from(
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
         require func whisper64(n:int64)->unit effects(console) from cult_console_v1.whisper_int64;
         expose func start()->unit effects(console){const wide:int64=int64(130);\nconst x0:int32=int32(0);\n",
    );
    for i in 1..=130 {
        source.push_str(&format!("const x{i}:int32 = x{} + int32(1);\n", i - 1));
    }
    source.push_str("whisper(-x130); whisper64(wide);}");
    let case = Case::new(&source);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(&["whisper_int32", "whisper_int64"]),
        "-130\n130\n"
    );
}

#[test]
fn unused_prevents_build_and_preserves_existing_output() {
    let case = Case::new(
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(int32(1));}\r\n    const limit: int32 = int32(10);\r\n",
    );
    let expected = concat!(
        "error[E0001]: unused constant `limit`\n",
        " --> main.cult:2:11\n",
        "  |\n",
        "2 |     const limit: int32 = int32(10);\n",
        "  |           ^^^^^\n",
        "  = help: use the value or remove the declaration with `cult fix`\n"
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
    let case = Case::new(
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){\nwhisper(int32(-2147483649));\n}",
    );
    assert_eq!(
        case.cult(&["check", "main.cult"], 1),
        concat!(
            "error[E0007]: integer literal outside the int32 range\n",
            " --> main.cult:2:15\n",
            "  |\n",
            "2 | whisper(int32(-2147483649));\n",
            "  |               ^^^^^^^^^^^\n",
            "  = help: use a value from -2147483648 to 2147483647\n"
        )
    );
}

#[test]
fn a_type_error_in_an_unselected_arm_blocks_fix_and_highlights_that_arm() {
    let source = "const unused: int64 = if true { int64(0) } else {\r\n    int32(2) + int32(3)\r\n};\r\nexpose func start()->unit effects(console){}";
    let case = Case::new(source);
    assert_eq!(
        case.cult(&["fix", "main.cult"], 1),
        concat!(
            "error[E0018]: `if` branch has type `int64` but `else` branch has type `int32`\n",
            " --> main.cult:2:5\n",
            "  |\n",
            "2 |     int32(2) + int32(3)\n",
            "  |     ^^^^^^^^^^^^^^^^^^^\n",
            "  = help: make both branches produce the same type and integer width\n",
        )
    );
    assert_eq!(case.source(), source);
}

#[test]
fn nested_initializers_respect_the_expression_depth_limit() {
    let nested = |depth| {
        format!(
            "expose func value()->bool effects(){{{}\ntrue\n{}}}\n\
             expose func start()->unit effects(){{}}",
            "{const x:bool=".repeat(depth),
            ";x}".repeat(depth),
        )
    };
    let case = Case::new(&nested(64));
    case.cult(&["build", "main.cult"], 0);
    let wasm = case.0.join("main.wasm");
    let previous = fs::read(&wasm).unwrap();

    let source = nested(65);
    fs::write(case.0.join("main.cult"), &source).unwrap();
    for command in ["check", "fix", "build"] {
        assert_eq!(
            case.cult(&[command, "main.cult"], 1),
            concat!(
                "error[E0008]: expression nested too deeply\n",
                " --> main.cult:2:1\n",
                "  |\n",
                "2 | true\n",
                "  | ^^^^\n",
                "  = help: split the expression into smaller declarations\n",
            )
        );
        assert_eq!(case.source(), source);
        assert_eq!(fs::read(&wasm).unwrap(), previous);
    }
}

#[test]
fn invalid_programs_are_never_fixed_or_built() {
    let nested = format!("whisper({}true{});", "(".repeat(65), ")".repeat(65));
    let blocks = format!("whisper({}true{});", "{".repeat(10_000), "}".repeat(10_000));
    let calls = format!(
        "whisper({}true{});",
        "f(".repeat(10_000),
        ")".repeat(10_000)
    );
    for (bad, code, column) in [
        ("whisper(int32(1) * int32(2));", "E0002", 18),
        ("whisper(true)", "E0003", 14),
        ("const y:bool=whisper(true);", "E0043", 14),
        ("whisper(y); const y:bool=false;", "E0004", 9),
        ("const x:bool=true;", "E0005", 7),
        ("whisper(int32(0xff));", "E0006", 15),
        ("whisper(int32(-2147483649));", "E0007", 15),
        ("whisper(int64(9223372036854775808));", "E0007", 15),
        (nested.as_str(), "E0008", 73),
        (blocks.as_str(), "E0008", 73),
        (calls.as_str(), "E0008", 137),
        ("const y = int64(1);", "E0009", 9),
        ("const y: i64 = int64(1);", "E0010", 10),
        ("whisper(int128(1));", "E0010", 9),
        ("whisper(42);", "E0011", 9),
        ("const y:int32 = 42;", "E0011", 17),
        ("whisper(int64(x));", "E0012", 15),
        ("whisper(true == true == true);", "E0013", 22),
        ("const y:int32 = int64(1);", "E0014", 17),
        ("whisper(int64(1) + int32(1));", "E0015", 20),
        ("whisper(true - false);", "E0016", 9),
        ("whisper(if int32(1) { x } else { x });", "E0017", 12),
        ("whisper(if true { x } else { false });", "E0018", 30),
        ("whisper(if true { x });", "E0019", 22),
        ("whisper(bool(1));", "E0020", 9),
        ("func f()->bool effects(){true};", "E0003", 31),
        ("func f()->bool effects(){true;}", "E0003", 30),
        ("func f()->bool effects(){const y:bool=true;}", "E0003", 44),
        (
            "func f()->bool effects(){const y:bool=true; y=false}",
            "E0003",
            46,
        ),
        ("whisper({const y:bool=true; y;});", "E0003", 30),
        ("func f()->bool effects(){const y:bool=y; y}", "E0004", 39),
        (
            "func f()->bool effects(){const y:bool=z; const z:bool=true; y}",
            "E0004",
            39,
        ),
        (
            "whisper(if true{const y:bool=true; y}else{y});",
            "E0004",
            43,
        ),
        ("whisper({const y:bool=true; y}==y);", "E0004", 33),
        (
            "func f(p:bool)->bool effects(){const p:bool=true; p}",
            "E0005",
            38,
        ),
        (
            "func f()->bool effects(){const y:bool=true; const y:bool=false; y}",
            "E0005",
            51,
        ),
        ("func f()->bool effects(){const y=true; y}", "E0009", 33),
        (
            "func f()->bool effects(){const y:bool=int32(1); y}",
            "E0014",
            39,
        ),
        ("func f()->bool effects(){const y:bool=x; y}", "E0014", 39),
        ("func f()->bool effects(){whisper(true);}", "E0040", 39),
        (
            "func f()->bool effects(){func g()->bool effects(){true}}",
            "E0003",
            31,
        ),
        ("expose const f:bool=true;", "E0057", 8),
        ("func f()->bool effects(){f()}", "E0004", 26),
        (
            "func f()->bool effects(){g()} func g()->bool effects(){true}",
            "E0004",
            26,
        ),
        (
            "expose func start()->unit effects(console){whisper(f());} func f()->bool effects(){true}",
            "E0004",
            52,
        ),
        ("func x()->bool effects(){true}", "E0005", 6),
        ("func f()->int16{int32(1)}", "E0010", 11),
        ("func f()->int32 effects(){1}", "E0011", 27),
        (
            "func f()->bool effects(){if true {true} else {int32(0)}}",
            "E0018",
            47,
        ),
        ("func f(){true}", "E0022", 9),
        ("func f()->bool effects(){int32(1)}", "E0023", 26),
        ("whisper(x());", "E0024", 9),
        (
            "func f()->bool effects(){true} expose func start()->unit effects(console){whisper(f);}",
            "E0032",
            83,
        ),
        ("func f()->int32 effects(){y} const y:int32=x;", "E0004", 27),
        ("func f(n:bool,)->bool effects(){n}", "E0003", 14),
        (
            "func f(n:bool)->bool effects(){n} expose func start()->unit effects(console){whisper(f(true,));}",
            "E0003",
            92,
        ),
        ("func f(n:bool)->bool effects(){n=false}", "E0003", 33),
        (
            "func f(n:bool)->bool effects(){n} expose func start()->unit effects(console){whisper(n);}",
            "E0004",
            86,
        ),
        (
            "func f(n:bool)->bool effects(){n} func g()->bool effects(){n}",
            "E0004",
            60,
        ),
        (
            "func f(n:bool)->bool effects(){if true{true}else{f(n)}}",
            "E0004",
            50,
        ),
        (
            "func f(n:bool)->bool effects(){g(n)} func g(n:bool)->bool effects(){n}",
            "E0004",
            32,
        ),
        ("func f(n:i64)->int32 effects(){n}", "E0010", 10),
        ("whisper(i64(1));", "E0010", 9),
        (
            "func f(n:int32)->int32 effects(){n} expose func start()->unit effects(console){whisper(f(1));}",
            "E0011",
            90,
        ),
        (
            "func f(n:int32)->int32 effects(){n} expose func start()->unit effects(console){whisper(f(-2));}",
            "E0011",
            90,
        ),
        (
            "func f(n:int32)->int32 effects(){n} expose func start()->unit effects(console){whisper(f(int32(x)));}",
            "E0012",
            96,
        ),
        (
            "func f()->bool effects(){true} func g(f:bool)->bool effects(){f()}",
            "E0024",
            63,
        ),
        (
            "func f(n:bool)->bool effects(){n} func g()->bool effects(){f(x)}",
            "E0032",
            62,
        ),
        ("func f(n)->int32 effects(){n}", "E0029", 9),
        ("func f(n:int32,n:bool)->bool effects(){n}", "E0030", 16),
        (
            "func f()->int32 effects(){int32(1)} expose func start()->unit effects(console){whisper(f(x));}",
            "E0031",
            88,
        ),
        (
            "func f(n:int32)->int32 effects(){n} expose func start()->unit effects(console){whisper(f());}",
            "E0031",
            88,
        ),
        (
            "func f(n:bool)->bool effects(){n} expose func start()->unit effects(console){whisper(f(true,false));}",
            "E0031",
            86,
        ),
        (
            "func f(a:bool)->bool effects(){a} func g()->bool effects(){if false{f()}else{true}}",
            "E0031",
            69,
        ),
        (
            "func f(n:bool)->bool effects(){n} expose func start()->unit effects(console){whisper(f(x));}",
            "E0032",
            88,
        ),
        (
            "func f(n:int32)->int32 effects(){n} expose func start()->unit effects(console){whisper(f(true));}",
            "E0032",
            90,
        ),
        (
            "func f(n:int32)->int32 effects(){n} expose func start()->unit effects(console){whisper(f(int64(1)));}",
            "E0032",
            90,
        ),
        (
            "func f(x:bool)->bool effects(){x} func g()->bool effects(){if true{true}else{f(int32(1))}}",
            "E0032",
            80,
        ),
    ] {
        let source = if bad.starts_with("whisper") {
            format!(
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; const x:int32=int32(1); expose func start()->unit effects(console){{\n{bad}}}"
            )
        } else if bad.contains("expose func start") {
            format!(
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; const x:int32=int32(1);\n{bad}"
            )
        } else {
            format!(
                "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; const x:int32=int32(1);\n{bad}\nexpose func start()->unit effects(console){{}}"
            )
        };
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
fn parameters_used_only_by_dead_locals_prevent_even_overlapping_edits() {
    for call in ["", "whisper(f(true));"] {
        let source = format!(
            "const old:bool=true;\nfunc f(p:bool)->bool effects(){{const x:bool={{const y:bool=p; y}}; false}}\nrequire func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; expose func start()->unit effects(console){{{call}}}"
        );
        let case = Case::new(&source);
        let errors = case.cult(&["check", "main.cult"], 1);
        assert!(errors.contains("error[E0033]: unused parameter `p`"));
        assert_eq!(errors.matches("unused local constant").count(), 2);
        assert_eq!(case.cult(&["fix", "main.cult"], 1), errors);
        assert_eq!(case.source(), source);
    }
}

#[test]
fn fix_handles_dead_nested_calls_and_keeps_shared_local_and_global_dependencies() {
    let source = concat!(
        "func id(x:int32)->int32 effects(){x}\n",
        "func dead(x:int32)->int32 effects(){const unused:int32=x; id(x)}\n",
        "func pick(n:int32)->int32 effects(){\n",
        "  const shared:int32=id(n);\n",
        "  const old:int32=dead({const inner:int32=shared; inner});\n",
        "  if false {const n:int32=shared; n} else {const gone:int32=old;shared}\n",
        "}\n",
        "const value:int32=int32(7);\n",
        "const extra:int32=int32(8);\n",
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(pick(value)+{const a:int32=dead(extra);const b:int32=a;id(value)});}",
    );
    let case = Case::new(source);
    let errors = case.cult(&["check", "main.cult"], 1);
    assert_eq!(
        errors
            .lines()
            .filter(|s| s.starts_with("error["))
            .collect::<Vec<_>>(),
        [
            "error[E0021]: unused function `dead`",
            "error[E0001]: unused local constant `unused`",
            "error[E0001]: unused local constant `old`",
            "error[E0001]: unused local constant `inner`",
            "error[E0001]: unused local constant `gone`",
            "error[E0001]: unused constant `extra`",
            "error[E0001]: unused local constant `a`",
            "error[E0001]: unused local constant `b`",
        ]
    );
    assert_eq!(case.cult(&["build", "main.cult"], 1), errors);
    assert!(!case.0.join("main.wasm").exists());
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(
            case.source(),
            concat!(
                "func id(x:int32)->int32 effects(){x}\n",
                "func pick(n:int32)->int32 effects(){\n",
                "  const shared:int32=id(n);\n",
                "  if false {const n:int32=shared; n} else {shared}\n",
                "}\n",
                "const value:int32=int32(7);\n",
                "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(pick(value)+{id(value)});}",
            )
        );
    }
    case.cult(&["check", "main.cult"], 0);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_int32"]), "14\n");
}

#[test]
fn unused_parameters_block_all_edits_even_in_dead_functions() {
    for call in ["", "whisper(f(true, false));"] {
        let source = format!(
            "require func whisper(n:bool)->unit effects(console) from cult_console_v1.whisper_bool; const dead:bool=true;\nfunc f(x:bool,_y:bool)->bool effects(){{x}}\nexpose func start()->unit effects(console){{{call}}}"
        );
        let case = Case::new(&source);
        let output = case.0.join("main.wasm");
        fs::write(&output, b"original").unwrap();
        let errors = case.cult(&["check", "main.cult"], 1);
        assert!(errors.contains("error[E0001]"));
        assert_eq!(errors.contains("error[E0021]"), call.is_empty());
        assert!(errors.ends_with(concat!(
            "error[E0033]: unused parameter `_y`\n",
            " --> main.cult:2:15\n",
            "  |\n",
            "2 | func f(x:bool,_y:bool)->bool effects(){x}\n",
            "  |               ^^\n",
            "  = help: use the parameter in the body or update the declaration and all calls manually\n",
        )), "{errors}");
        assert_eq!(case.cult(&["build", "main.cult"], 1), errors);
        assert_eq!(case.cult(&["fix", "main.cult"], 1), errors);
        assert_eq!(case.source(), source);
        assert_eq!(fs::read(output).unwrap(), b"original");
    }
}

#[test]
fn fix_preserves_live_argument_reads_and_nested_calls_in_both_branches() {
    let live = "func id(n:int32)->int32 effects(){n}\nfunc a()->int32 effects(){int32(3)}\n\
                func b()->int32 effects(){int32(5)}\nfunc choose(flag:bool)->int32 effects(){id(if flag{a()}else{b()})}\n\
                const flag:bool=false;\nconst fallback:int32=int32(9);\n";
    let dead = "func old()->int32 effects(){int32(1)}\nfunc g(x:int32)->int32 effects(){id(old()+x)}\n\
                const extra:int32=id(a());\nconst unused:int32=g(id(extra));\n";
    let output = "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(id(if true{choose(flag)}else{fallback}));}";
    let case = Case::new(&format!("{live}{dead}{output}"));
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(case.source(), format!("{live}{output}"));
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_int32"]), "5\n");
}

#[test]
fn fix_removes_only_dead_chains_and_is_idempotent() {
    let case = Case::new(concat!(
        "const a:int32 = int32(3);\r\n",
        "  const b:int32 = a +\r\n  int32(2147483647);\r\n",
        "const c:int32 = b - int32(1);\r\n",
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(a);const d:int32 = int32(0);whisper(a + int32(1));}\r\n",
    ));
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(
            case.source(),
            "const a:int32 = int32(3);\r\nrequire func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(a);whisper(a + int32(1));}\r\n"
        );
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_int32"]), "3\n4\n");
}

#[test]
fn fix_keeps_transitive_condition_and_branch_dependencies() {
    let live = "const n:int32=int32(1);\nconst choice:bool=n==int32(1);\n\
                const left:int64=int64(3);\nconst right:int64=int64(4);\n\
                const result:int64=if choice { left } else { right };\n";
    let dead = "const other:int64=int64(5);\n\
                const unused:int64=if choice {\nother\n} else { right };\n";
    let case = Case::new(&format!(
        "{live}{dead}require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){{whisper(result);}}"
    ));
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(
            case.source(),
            format!(
                "{live}require func whisper(n:int64)->unit effects(console) from cult_console_v1.whisper_int64; expose func start()->unit effects(console){{whisper(result);}}"
            )
        );
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_int64"]), "3\n");
}

#[test]
fn fix_removes_dead_calls_and_constants_together_and_keeps_shared_dependencies() {
    let live = "func flag()->bool effects(){false}\r\nfunc a()->int32 effects(){int32(1)}\r\nfunc b()->int32 effects(){int32(2)}\r\n\
                func choose()->int32 effects(){if flag() {a()} else {b()}}\r\nconst n:int32=choose();\r\n";
    let dead = "func leaf()->int32 effects(){int32(3)}\r\n  func unused()->int32 effects(){\r\n    leaf()+a()\r\n  }\r\n\
                const x:int32=unused();\r\nconst y:int32=n+x;\r\n";
    let case = Case::new(&format!(
        "{live}{dead}require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){{whisper(n);}}"
    ));
    let errors = case.cult(&["build", "main.cult"], 1);
    assert!(!case.0.join("main.wasm").exists());
    assert_eq!(
        errors
            .lines()
            .filter(|s| s.starts_with("error["))
            .collect::<Vec<_>>(),
        [
            "error[E0021]: unused function `leaf`",
            "error[E0021]: unused function `unused`",
            "error[E0001]: unused constant `x`",
            "error[E0001]: unused constant `y`",
        ]
    );
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(
            case.source(),
            format!(
                "{live}require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){{whisper(n);}}"
            )
        );
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_int32"]), "2\n");
}

#[test]
fn fix_can_leave_an_empty_start() {
    let case = Case::new(
        "const a:bool=true;\nconst b:bool=a;\nexpose func start()->unit effects(console){}",
    );
    case.cult(&["fix", "main.cult"], 0);
    assert_eq!(
        case.source(),
        "expose func start()->unit effects(console){}"
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(fs::metadata(case.0.join("main.wasm")).unwrap().len(), 35);
    assert_eq!(case.execute(&[]), "");
}

#[test]
fn cli_refuses_bad_arguments_and_source_overwrite() {
    let case = Case::new(
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(int32(42));}",
    );
    assert!(
        case.cult(&["build", "main.cult", "-o"], 2)
            .contains("usage:")
    );
    case.cult(&["build", "main.cult", "-o", "./main.cult"], 1);
    assert_eq!(
        case.source(),
        "require func whisper(n:int32)->unit effects(console) from cult_console_v1.whisper_int32; expose func start()->unit effects(console){whisper(int32(42));}"
    );
    fs::create_dir(case.0.join("main.wasm")).unwrap();
    case.cult(&["build", "main.cult"], 1);
    assert_eq!(fs::read_dir(&case.0).unwrap().count(), 2);
}

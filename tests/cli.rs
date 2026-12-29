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
        String::from_utf8(result.stdout).unwrap()
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn examples_are_compact_deterministic_and_executable() {
    for (source, size, imports, expected) in [
        (
            include_str!("../examples/hello.cult"),
            75,
            &["whisper"][..],
            "12\n",
        ),
        (
            include_str!("../examples/typed.cult"),
            135,
            &["whisper_int64", "whisper_bool"],
            "-9223372036854775808\ntrue\n",
        ),
        (
            include_str!("../examples/answer.cult"),
            69,
            &["whisper"],
            "42\n",
        ),
        (
            include_str!("../examples/add.cult"),
            78,
            &["whisper"],
            "30\n",
        ),
        (
            include_str!("../examples/calculate.cult"),
            87,
            &["whisper"],
            "40\n",
        ),
        (
            include_str!("../examples/offset.cult"),
            87,
            &["whisper"],
            "40\n",
        ),
        (
            include_str!("../examples/relics.cult"),
            158,
            &["whisper"],
            "5\n",
        ),
        (
            include_str!("../examples/closures.cult"),
            128,
            &["whisper"],
            "42\n",
        ),
        (
            "func small() -> int32 { int32(21) }
             func ready() -> bool { small() > int32(0) }
             func wide() -> int64 { int64(9007199254740993) }
             func compute() -> int64 {
                 if ready() { if false { -wide() } else { wide() + int64(2) } } else { int64(0) }
             }
             func main() -> unit {
                 const n: int32 = small() + small();
                 whisper(n);
                 const result: int64 = compute();
                 whisper(ready());
                 whisper(result);
                 whisper(-small());
             }",
            196,
            &["whisper", "whisper_bool", "whisper_int64"],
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
        "func add(x:int32)->closure(int32)func(int32)->int32{
             closure(x:int32)func(n:int32)->int32{x+n}
         }
         func pick(a:closure(int32)func(int32)->int32,b:closure(int32)func(int32)->int32,flag:bool)
             ->closure(int32)func(int32)->int32{if flag{a}else{b}}
         func show(f:closure(int32)func(int32)->int32,n:int32)->unit{whisper(invoke(f,n));}
         func main()->unit{
             const a:closure(int32)func(int32)->int32=add(int32(10));
             const b:closure(int32)func(int32)->int32=invoke(add,int32(20));
             const y:int32=int32(5);
             const sub:closure(int32)func(int32)->int32=closure(y:int32)func(n:int32)->int32{n-y};
             show(invoke(pick,a,b,false),invoke(a,int32(2)));
             show(pick(a,b,true),invoke(b,int32(3)));
             whisper(invoke(if false{a}else{sub},invoke(b,invoke(a,int32(12)))));
             whisper(invoke(a,int32(0)));
         }",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper"]), "32\n33\n37\n10\n");
}

#[test]
fn mixed_closure_globals_and_function_captures_fold_and_execute_identically() {
    let case = Case::new(
        "const offset:int64=int64(9);
         func inc(x:int64)->int64{x+int64(1)}
         func twice(f:func(int64)->int64,x:int64)->int64{invoke(f,invoke(f,x))}
         func mix(f:func(int64)->int64, flag:bool, n:int32, big:int64)
             ->closure(int64,int32,bool,func(int64)->int64)func(int32)->int64{
             closure(big:int64,n:int32,flag:bool,f:func(int64)->int64)func(k:int32)->int64{
                 const v:int64=twice(f,big)+offset;
                 if (k==n)==flag{v}else{-v}
             }
         }
         const g:closure(int64,int32,bool,func(int64)->int64)func(int32)->int64=
             mix(inc,false,int32(5),int64(9007199254740993));
         func use_it(c:closure(int64,int32,bool,func(int64)->int64)func(int32)->int64,
                     k:int32,bias:int64)->int64{
             const copy:closure(int64,int32,bool,func(int64)->int64)func(int32)->int64=
                 if k==int32(5){c}else{g};
             invoke(copy,k)+bias
         }
         const folded:int64=invoke(use_it,g,int32(5),int64(2));
         func main()->unit{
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
        "func plus(n:int32)->int32{n+int32(1)}
         const get:closure(int32)func()->int32={
             const v:int32=int32(30);
             closure(v:int32)func()->int32{v}
         };
         func factory(x:int32,f:func(int32)->int32)
             ->closure(func(int32)->int32,int32)func(int32)->closure(int32,func(int32)->int32,int32)func()->int32{
             closure(f:func(int32)->int32,x:int32)func(y:int32)->closure(int32,func(int32)->int32,int32)func()->int32{
                 {const x:int32=x+invoke(get);
                  closure(y:int32,f:func(int32)->int32,x:int32)func()->int32{invoke(f,x+y)}}
             }
         }
         const inner:closure(int32,func(int32)->int32,int32)func()->int32=
             invoke(factory(int32(7),plus),int32(4));
         const answer:int32=invoke(inner);
         func later()->int32{invoke(invoke(invoke(factory,int32(2),plus),int32(3)))}
         func main()->unit{
             whisper(answer);whisper(invoke(inner));whisper(later());
             const func:int32=int32(6);
             whisper(invoke(closure(func:int32)func(c:closure(int32)func()->int32,n:int32)->int32{
                 invoke(c)+func+n
             },get,int32(1)));
         }",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper"]), "42\n42\n36\n37\n");
}

#[test]
fn closure_blocks_results_hidden_parameters_and_slots_cross_127() {
    let mut src = String::from("func main()->unit{\n");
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
                closure({list})func()->int32{{{sum}}}
            }}else{{
                closure({list})func()->int32{{-({sum})}}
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
    assert_eq!(case.execute(&["whisper"]), expected);
}

#[test]
fn invalid_closures_preserve_source_and_existing_output() {
    let prefix = "const unused:bool=true;
        func take(c:closure(bool)func()->bool)->bool{invoke(c)}
        const global:closure(bool)func()->bool={const b:bool=false;closure(b:bool)func()->bool{b}};
        func main()->unit{
            const x:int32=int32(1); const b:bool=true;
            const f:closure(int32)func()->bool=closure(x:int32)func()->bool{x==int32(1)};";
    for (tail, code, part) in [
        ("whisper(global());", "E0024", "invoke(target"),
        ("whisper(f());", "E0024", "invoke(target"),
        ("whisper(f);", "E0025", "whisper"),
        ("whisper(f==f);", "E0046", "operators"),
        ("whisper(invoke(f,true));", "E0031", "expected 0"),
        ("invoke(f);", "E0042", "discard"),
        (
            "whisper(take(f));",
            "E0032",
            "closure(int32) func() -> bool",
        ),
        (
            "whisper(invoke(if b{f}else{global}));",
            "E0018",
            "closure(bool) func() -> bool",
        ),
        ("const a:func()->bool=global;", "E0014", "closure(bool)"),
        (
            "const a:closure(int32)func()->bool=closure(x:int32)func()->bool{b};",
            "E0048",
            "explicit capture",
        ),
        (
            "const a:closure(int32)func()->bool=closure(x:int32)func()->bool{true};",
            "E0050",
            "unused capture",
        ),
        (
            "whisper(invoke(closure(x:bool)func()->bool{x}));",
            "E0049",
            "outer binding",
        ),
        (
            "whisper(invoke(closure(f:closure(int32)func()->bool)func()->bool{invoke(f)}));",
            "E0047",
            "cannot capture a closure",
        ),
        (
            "whisper(invoke(closure(f:func()->bool)func()->bool{invoke(f)}));",
            "E0047",
            "cannot capture a closure",
        ),
        (
            "whisper(invoke(closure(&b:bool)func()->bool{b}));",
            "E0002",
            "&",
        ),
        (
            "whisper(invoke(closure(x:int32)func()->bool{whisper(x);}));",
            "E0040",
            "pure expression",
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
        "func add(a:int64,b:int64)->int64{a+b}
         func sub(a:int64,b:int64)->int64{a-b}
         func choose(flag:bool)->func(int64,int64)->int64{if flag{add}else{sub}}
         func relay(f:func(bool)->func(int64,int64)->int64)->func(bool)->func(int64,int64)->int64{f}
         func yes()->bool{true}
         const selected:func(int64,int64)->int64=invoke(invoke(relay,choose),false);
         const folded:int64=invoke(selected,int64(50),int64(8));
         func show(f:func(int64,int64)->int64,flag:bool)->unit{
             const wide:int64=folded;
             const local:func(int64,int64)->int64=invoke(invoke(relay,choose),flag);
             whisper(invoke({const f:func(int64,int64)->int64=f;f},
                            invoke(local,wide,int64(2)),invoke(add,int64(3),int64(4))));
             whisper(invoke(if flag{selected}else{add},int64(2),int64(3)));
         }
         func main()->unit{
             show(selected,invoke(yes));
             show(choose(true),false);
             whisper(invoke(yes));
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
        "func yes()->bool{true}
         func run(f:func()->bool)->bool{invoke(f)}
         const ok:bool=run(yes);
         func main()->unit{whisper(ok);}",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_bool"]), "true\n");
}

#[test]
fn global_indirect_calls_count_toward_both_evaluation_limits() {
    for (depth, twice) in [(65, false), (25, true)] {
        let mut source = String::from("func f1()->int32{int32(1)}\n");
        for i in 2..=depth {
            let prev = i - 1;
            let extra = if twice {
                format!("+invoke(f{prev})")
            } else {
                String::new()
            };
            source.push_str(&format!("func f{i}()->int32{{invoke(f{prev}){extra}}}\n"));
        }
        source.push_str(&format!(
            "const result:int32=invoke(f{depth});\nfunc main()->unit{{whisper(result);}}"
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
    let mut main = String::from("func main()->unit{\n");
    let mut expected = String::new();
    let mut params = Vec::new();
    let mut args = Vec::new();
    let mut terms = Vec::new();
    for i in 1..=132 {
        params.push(format!("p{i}:int32"));
        args.push(format!("int32({i})"));
        terms.push(format!("p{i}"));
        functions.push_str(&format!(
            "func f{i}({})->int32{{{}}}\n",
            params.join(","),
            terms.join("+")
        ));
        main.push_str(&format!("whisper(invoke(f{i},{}));\n", args.join(",")));
        expected.push_str(&format!("{}\n", i * (i + 1) / 2));
    }
    let case = Case::new(&format!("{functions}{main}}}"));
    case.cult(&["build", "main.cult"], 0);
    let bytes = fs::read(case.0.join("main.wasm")).unwrap();
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(bytes, fs::read(case.0.join("main.wasm")).unwrap());
    assert_eq!(case.execute(&["whisper"]), expected);
}

#[test]
fn invalid_callable_uses_block_build_and_fix_even_with_dead_declarations() {
    let prefix = "const unused:bool=true;
                  func b(x:bool)->bool{x}
                  func n(x:int32)->int32{x}
                  func get()->func(bool)->bool{b}
                  func show()->unit{whisper(true);}
                  const f:func(bool)->bool=b;\n";
    for (body, code, message) in [
        ("whisper(f(true));", "E0024", "invoke(target"),
        (
            "const g:func(bool)->bool=b;g(true);",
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
            "found `func(int32) -> int32`",
        ),
        (
            "whisper(invoke(if false{n}else{b},true));",
            "E0018",
            "func(bool) -> bool",
        ),
        (
            "const x:func(bool)->int32=b;",
            "E0014",
            "func(bool) -> bool",
        ),
        (
            "const x:func(bool)->bool=int32(1);",
            "E0014",
            "initializer has type `int32`",
        ),
        (
            "const x:func()->unit=show;",
            "E0025",
            "cannot return `unit`",
        ),
        (
            "const x:func()->bool=show;",
            "E0025",
            "unit function `show`",
        ),
        ("whisper(invoke(main));", "E0025", "entry function `main`"),
        ("whisper(f);", "E0025", "cannot output"),
        ("whisper(b==f);", "E0046", "operators"),
        ("invoke(f,true);", "E0042", "discard"),
        ("const x=get();", "E0009", "annotation"),
    ] {
        let source = format!("{prefix}func main()->unit{{{body}}}");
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
    let live = "func yes()->bool{true}\nfunc no()->bool{false}\n\
                func choose(b:bool)->func()->bool{if b{yes}else{no}}\n\
                func show(f:func()->bool)->unit{whisper(invoke(f));}\n";
    let dead = "func old()->bool{false}\nconst gone:func()->bool=old;\n";
    let case = Case::new(&format!(
        "{live}{dead}func main()->unit{{const x:func()->bool=gone;show(choose(true));}}"
    ));
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(
            case.source(),
            format!("{live}func main()->unit{{show(choose(true));}}")
        );
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_bool"]), "true\n");
}

#[test]
fn global_evaluation_and_interleaved_unit_calls_are_deterministic() {
    let case = Case::new(
        "const offset:int32=int32(10);
         func add(a:int32,b:int32)->int32{a+b+offset}
         const result:int32=add(int32(10),int32(20));
         const min:int32=int32(2147483647)+int32(1);
         const max:int64=int64(-9223372036854775808)-int64(1);
         const wrapped:int64=max+int64(1);
         const flag:bool=if min<int32(0) {wrapped<max} else {false};
         func show(x:int32)->unit{
             whisper(x);
             const offset:int32=offset+int32(1);
             whisper(add(offset,x));
         }
         func output(v:int64)->unit{
             whisper(v);
             const n:int32={const result:int32=result+int32(1);result};
             show(n);
             whisper(flag);
         }
         func main()->unit{
             whisper(flag!=true);
             output(if flag{wrapped}else{max});
             const x:int32=add(int32(10),int32(20));
             whisper(x);
             show(min);
             whisper(max);
         }",
    );
    case.cult(&["build", "main.cult"], 0);
    let bytes = fs::read(case.0.join("main.wasm")).unwrap();
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(fs::read(case.0.join("main.wasm")).unwrap(), bytes);
    assert_eq!(
        case.execute(&["whisper", "whisper_int64", "whisper_bool"]),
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
        "  = help: move this statement into `func main() -> unit { ... }`\n"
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
        ("func main(n:int32)->unit{whisper(n);}", "E0035", "main"),
        ("func main()->bool{true}", "E0035", "main"),
        ("func main()->unit{} func main()->unit{}", "E0036", "main"),
        ("func main()->unit{main();}", "E0037", "main"),
        (
            "func main()->unit{} func f()->unit{main();}",
            "E0037",
            "main",
        ),
        ("func f()->unit{} f(); func main()->unit{}", "E0038", "f();"),
        ("func main()->unit{} whisper(false);", "E0038", "whisper"),
        (
            "func f(x:unit)->unit{} func main()->unit{}",
            "E0039",
            "unit)",
        ),
        ("func main()->unit{const x:unit=true;}", "E0039", "unit="),
        (
            "func f()->unit{} func main()->unit{whisper(f());}",
            "E0040",
            "f(",
        ),
        ("func main()->unit{true}", "E0041", "true"),
        (
            "func f()->bool{true} func main()->unit{f();}",
            "E0042",
            "f(",
        ),
        (
            "func f()->unit{whisper(true);} const x:bool=if false{f()}else{true}; func main()->unit{whisper(x);}",
            "E0043",
            "f(",
        ),
        (
            "const x:bool={whisper(false);true}; func main()->unit{}",
            "E0043",
            "whisper",
        ),
        (
            "func unused()->unit{whisper(true);} func main()->unit{}",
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
    let mut declarations = String::from("func f1()->bool{true}\n");
    for i in 2..=65 {
        declarations.push_str(&format!("func f{i}()->bool{{f{}()}}\n", i - 1));
    }
    let source = format!("{declarations}const ok:bool=f65();\nfunc main()->unit{{whisper(ok);}}");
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
                "   = help: simplify the initializer or move the computation into `main`\n",
            )
        );
        assert_eq!(case.source(), source);
        assert!(!case.0.join("main.wasm").exists());
    }
    // A 64-deep initializer is valid; the runtime can still call f65.
    let valid =
        format!("{declarations}const ok:bool=f64();\nfunc main()->unit{{whisper(ok==f65());}}");
    fs::write(case.0.join("main.cult"), valid).unwrap();
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_bool"]), "true\n");
}

#[test]
fn fix_keeps_unit_statements_and_live_arguments_byte_for_byte() {
    let source = concat!(
        "const step:int32=int32(1);\r\n",
        "func show(x:int32)->unit{\r\n",
        "\twhisper(x); const old:int32={const inner:int32=step;inner};\twhisper(x+step);\r\n",
        "}\r\n",
        "func main()->unit{show(step);const gone:bool=true;show(step+step);}\r\n",
    );
    let case = Case::new(source);
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(
            case.source(),
            concat!(
                "const step:int32=int32(1);\r\n",
                "func show(x:int32)->unit{\r\n",
                "\twhisper(x); \twhisper(x+step);\r\n",
                "}\r\n",
                "func main()->unit{show(step);show(step+step);}\r\n",
            )
        );
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper"]), "1\n2\n2\n3\n");
}

#[test]
fn mixed_function_locals_and_nested_shadows_execute_in_lexical_scope() {
    let case = Case::new(
        "const value:int32=int32(7);
         func bump(x:int32)->int32{x+int32(1)}
         func choose(x:int64,flag:bool,n:int32,y:int64)->int64{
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
         func main()->unit{
         const result:int32={const value:int32=bump(value); value+int32(10)};
         whisper(result+value);
         whisper(choose(int64(9007199254740993),true,value,int64(2)));
         whisper(choose(int64(15),false,result,int64(5)));
         whisper({const bump:int32=bump(value); bump==int32(8)});
         whisper(bump(value));}",
    );
    case.cult(&["check", "main.cult"], 0);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(&["whisper", "whisper_int64", "whisper_bool"]),
        "25\n9007199254740993\n-20\ntrue\n8\n"
    );
}

#[test]
fn function_local_indices_cross_127_after_parameters() {
    let mut source =
        String::from("func many(w:int64,n:int32)->int64{const wide:int64=w; const n0:int32=n;");
    for i in 1..=130 {
        source.push_str(&format!("const n{i}:int32=n{}+int32(1);", i - 1));
    }
    source.push_str("if n130==int32(135){wide}else{-wide}} func main()->unit{whisper(many(int64(9),int32(5)));}");
    let case = Case::new(&source);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_int64"]), "9\n");
}

#[test]
fn old_fn_declarations_are_rejected_with_func_help() {
    let case =
        Case::new("fn answer() -> int32 { int32(42) }\nfunc main()->unit{whisper(answer());}");
    let expected = concat!(
        "error[E0003]: expected `const` or `func`\n",
        " --> main.cult:1:1\n",
        "  |\n",
        "1 | fn answer() -> int32 { int32(42) }\n",
        "  | ^^\n",
        "  = help: end `const` with `;` and `func` declarations with `}`\n"
    );
    assert_eq!(case.cult(&["check", "main.cult"], 1), expected);
    assert_eq!(case.cult(&["build", "main.cult"], 1), expected);
    assert!(!case.0.join("main.wasm").exists());
}

#[test]
fn contextual_fn_preserves_previous_constant_programs() {
    let case = Case::new("const x: bool = true; func main()->unit{whisper(x);}");
    case.cult(&["build", "main.cult"], 0);
    let original = fs::read(case.0.join("main.wasm")).unwrap();
    for name in ["fn", "func"] {
        fs::write(
            case.0.join("main.cult"),
            format!("const {name}: bool = true; func main()->unit{{whisper({name});}}"),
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
        "func sub(a:int32,b:int32)->int32 { a-b }
         func same(a:bool,b:bool)->bool { a==b }
         func pick(x:int64,flag:bool,y:int64,n:int32)->int64 {
             if same(flag,n<int32(0)) { x-y } else { y-x }
         }
         func zero()->int32 { int32(0) }
         func wrap(x:int64,n:int32)->int64 {
             pick(x, sub(n,zero())>=int32(0), -int64(2), n)
         }
         func main()->unit{
         const x:int64=int64(9007199254740993);
         const flag:bool=same(true,sub(int32(8),int32(5))==int32(3));
         const n:int32=sub(if flag {int32(10)} else {zero()}, -int32(3)+int32(1));
         whisper(n);
         whisper(pick(x,flag,int64(3),-n));
         whisper(wrap(if same(flag,false) {int64(0)} else {x}, n));
         whisper(same(flag,sub(n,n)==zero()));}",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(&["whisper", "whisper_int64", "whisper_bool"]),
        "12\n9007199254740990\n-9007199254740995\ntrue\n"
    );
}

#[test]
fn large_argument_lists_and_distinct_signatures_execute_deterministically() {
    let mut source = String::new();
    let mut main = String::from("func main()->unit{\n");
    let mut expected = String::new();
    let mut params = Vec::new();
    let mut args = Vec::new();
    let mut names = Vec::new();
    for n in 1..=258 {
        params.push(format!("p{n}:int32"));
        args.push(format!("int32({n})"));
        names.push(format!("p{n}"));
        source.push_str(&format!(
            "func f{n}({})->int32{{{}}}\n",
            params.join(","),
            names.join("+"),
        ));
        main.push_str(&format!("whisper(f{n}({}));\n", args.join(",")));
        expected.push_str(&format!("{}\n", n * (n + 1) / 2));
    }
    source.push_str(&main);
    source.push('}');
    let case = Case::new(&source);
    case.cult(&["build", "main.cult"], 0);
    let module = fs::read(case.0.join("main.wasm")).unwrap();
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(fs::read(case.0.join("main.wasm")).unwrap(), module);
    assert_eq!(case.execute(&["whisper"]), expected);
}

#[test]
fn multibyte_function_counts_and_call_indices() {
    let mut source = String::from("func f0() -> int64 { int64(0) }\n");
    for i in 1..=130 {
        source.push_str(&format!(
            "func f{i}() -> int64 {{ f{}() + int64(1) }}\n",
            i - 1
        ));
    }
    source.push_str("func main()->unit{whisper(f130() == int64(130));}");
    let case = Case::new(&source);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_bool"]), "true\n");
}

#[test]
fn arithmetic_groups_wraps_and_preserves_output_order() {
    let case = Case::new(
        "func main()->unit{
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
        case.execute(&["whisper"]),
        "5\n9\n-2147483648\n2147483647\n-2147483648\n5\n-3\n"
    );
}

#[test]
fn int64_limits_wrap_and_print_exactly_as_decimal() {
    let case = Case::new(
        "const min: int64 = int64(-9223372036854775808);
         const max: int64 = int64(9223372036854775807);
         func main()->unit{whisper(min);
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
    let mut source = String::from("func main()->unit{");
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
        "func main()->unit{const n: int64 = int64(-3);
         const flag: bool = if n >= int64(0) { false } else { true };
         const small: int32 = if flag { int32(10) } else { int32(20) };
         const wide: int64 = if false { int64(0) } else { if flag { n } else { -n } };
         whisper(flag);
         whisper(small + if false { int32(6) } else { int32(2) });
         whisper(wide);
         whisper(if if true { false } else { true } { true } else { false });
         whisper(if true { -wide } else { n });}",
    );
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(
        case.execute(&["whisper_bool", "whisper", "whisper_int64"]),
        "true\n12\n-3\nfalse\n3\n"
    );
}

#[test]
fn only_output_types_require_imports_and_signatures_are_shared() {
    for (source, imports, size, expected) in [
        ("whisper(int32(1));", &["whisper"][..], 59, "1\n"),
        ("whisper(int64(1));", &["whisper_int64"], 65, "1\n"),
        ("whisper(false);", &["whisper_bool"], 64, "false\n"),
        (
            "whisper(true);whisper(int32(0));",
            &["whisper_bool", "whisper"],
            82,
            "true\n0\n",
        ),
        (
            "whisper(int32(0));whisper(int64(1));",
            &["whisper", "whisper_int64"],
            87,
            "0\n1\n",
        ),
        (
            "whisper(int64(1));whisper(true);whisper(int32(0));",
            &["whisper_int64", "whisper_bool", "whisper"],
            110,
            "1\ntrue\n0\n",
        ),
    ] {
        let case = Case::new(&format!("func main()->unit{{{source}}}"));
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
    let mut source =
        String::from("func main()->unit{const wide:int64=int64(130);\nconst x0:int32=int32(0);\n");
    for i in 1..=130 {
        source.push_str(&format!("const x{i}:int32 = x{} + int32(1);\n", i - 1));
    }
    source.push_str("whisper(-x130); whisper(wide);}");
    let case = Case::new(&source);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper", "whisper_int64"]), "-130\n130\n");
}

#[test]
fn unused_prevents_build_and_preserves_existing_output() {
    let case = Case::new(
        "func main()->unit{whisper(int32(1));}\r\n    const limit: int32 = int32(10);\r\n",
    );
    let expected = concat!(
        "error[E0001]: unused constant `limit`\n",
        " --> main.cult:2:11\n",
        "  |\n",
        "2 |     const limit: int32 = int32(10);\n",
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
    let case = Case::new("func main()->unit{\nwhisper(int32(-2147483649));\n}");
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
    let source = "const unused: int64 = if true { int64(0) } else {\r\n    int32(2) + int32(3)\r\n};\r\nfunc main()->unit{}";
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
        (nested.as_str(), "E0008", 74),
        (blocks.as_str(), "E0008", 74),
        (calls.as_str(), "E0008", 139),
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
        ("func f()->bool{true};", "E0003", 21),
        ("func f()->bool{true;}", "E0003", 20),
        ("func f()->bool{const y:bool=true;}", "E0003", 34),
        ("func f()->bool{const y:bool=true; y=false}", "E0003", 36),
        ("whisper({const y:bool=true; y;});", "E0003", 30),
        ("func f()->bool{const y:bool=y; y}", "E0004", 29),
        (
            "func f()->bool{const y:bool=z; const z:bool=true; y}",
            "E0004",
            29,
        ),
        (
            "whisper(if true{const y:bool=true; y}else{y});",
            "E0004",
            43,
        ),
        ("whisper({const y:bool=true; y}==y);", "E0004", 33),
        ("func f(p:bool)->bool{const p:bool=true; p}", "E0005", 28),
        (
            "func f()->bool{const y:bool=true; const y:bool=false; y}",
            "E0005",
            41,
        ),
        ("func f()->bool{const y=true; y}", "E0009", 23),
        ("func f()->bool{const y:bool=int32(1); y}", "E0014", 29),
        ("func f()->bool{const y:bool=x; y}", "E0014", 29),
        ("func f()->bool{whisper(true);}", "E0040", 16),
        ("func f()->bool{func g()->bool{true}}", "E0003", 21),
        ("export func f()->bool{true}", "E0003", 1),
        ("func f()->bool{f()}", "E0004", 16),
        ("func f()->bool{g()} func g()->bool{true}", "E0004", 16),
        (
            "func main()->unit{whisper(f());} func f()->bool{true}",
            "E0004",
            27,
        ),
        ("func x()->bool{true}", "E0005", 6),
        ("func f()->int16{int32(1)}", "E0010", 11),
        ("func f()->int32{1}", "E0011", 17),
        (
            "func f()->bool{if true {true} else {int32(0)}}",
            "E0018",
            37,
        ),
        ("func f(){true}", "E0022", 9),
        ("func f()->bool{int32(1)}", "E0023", 16),
        ("whisper(x());", "E0024", 9),
        (
            "func f()->bool{true} func main()->unit{whisper(f);}",
            "E0025",
            48,
        ),
        ("func f()->int32{y} const y:int32=x;", "E0004", 17),
        ("func f(n:bool,)->bool{n}", "E0003", 14),
        (
            "func f(n:bool)->bool{n} func main()->unit{whisper(f(true,));}",
            "E0003",
            57,
        ),
        ("func f(n:bool)->bool{n=false}", "E0003", 23),
        (
            "func f(n:bool)->bool{n} func main()->unit{whisper(n);}",
            "E0004",
            51,
        ),
        ("func f(n:bool)->bool{n} func g()->bool{n}", "E0004", 40),
        ("func f(n:bool)->bool{if true{true}else{f(n)}}", "E0004", 40),
        (
            "func f(n:bool)->bool{g(n)} func g(n:bool)->bool{n}",
            "E0004",
            22,
        ),
        ("func f(n:i64)->int32{n}", "E0010", 10),
        ("whisper(i64(1));", "E0010", 9),
        (
            "func f(n:int32)->int32{n} func main()->unit{whisper(f(1));}",
            "E0011",
            55,
        ),
        (
            "func f(n:int32)->int32{n} func main()->unit{whisper(f(-2));}",
            "E0011",
            55,
        ),
        (
            "func f(n:int32)->int32{n} func main()->unit{whisper(f(int32(x)));}",
            "E0012",
            61,
        ),
        (
            "func f()->bool{true} func g(f:bool)->bool{f()}",
            "E0024",
            43,
        ),
        ("func f(n:bool)->bool{n} func g()->bool{f(x)}", "E0032", 42),
        ("func f(n)->int32{n}", "E0029", 9),
        ("func f(n:int32,n:bool)->bool{n}", "E0030", 16),
        (
            "func f()->int32{int32(1)} func main()->unit{whisper(f(x));}",
            "E0031",
            53,
        ),
        (
            "func f(n:int32)->int32{n} func main()->unit{whisper(f());}",
            "E0031",
            53,
        ),
        (
            "func f(n:bool)->bool{n} func main()->unit{whisper(f(true,false));}",
            "E0031",
            51,
        ),
        (
            "func f(a:bool)->bool{a} func g()->bool{if false{f()}else{true}}",
            "E0031",
            49,
        ),
        (
            "func f(n:bool)->bool{n} func main()->unit{whisper(f(x));}",
            "E0032",
            53,
        ),
        (
            "func f(n:int32)->int32{n} func main()->unit{whisper(f(true));}",
            "E0032",
            55,
        ),
        (
            "func f(n:int32)->int32{n} func main()->unit{whisper(f(int64(1)));}",
            "E0032",
            55,
        ),
        (
            "func f(x:bool)->bool{x} func g()->bool{if true{true}else{f(int32(1))}}",
            "E0032",
            60,
        ),
    ] {
        let source = if bad.starts_with("whisper") {
            format!("const x:int32=int32(1); func main()->unit{{\n{bad}}}")
        } else if bad.contains("func main") {
            format!("const x:int32=int32(1);\n{bad}")
        } else {
            format!("const x:int32=int32(1);\n{bad}\nfunc main()->unit{{}}")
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
            "const old:bool=true;\nfunc f(p:bool)->bool{{const x:bool={{const y:bool=p; y}}; false}}\nfunc main()->unit{{{call}}}"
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
        "func id(x:int32)->int32{x}\n",
        "func dead(x:int32)->int32{const unused:int32=x; id(x)}\n",
        "func pick(n:int32)->int32{\n",
        "  const shared:int32=id(n);\n",
        "  const old:int32=dead({const inner:int32=shared; inner});\n",
        "  if false {const n:int32=shared; n} else {const gone:int32=old;shared}\n",
        "}\n",
        "const value:int32=int32(7);\n",
        "const extra:int32=int32(8);\n",
        "func main()->unit{whisper(pick(value)+{const a:int32=dead(extra);const b:int32=a;id(value)});}",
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
                "func id(x:int32)->int32{x}\n",
                "func pick(n:int32)->int32{\n",
                "  const shared:int32=id(n);\n",
                "  if false {const n:int32=shared; n} else {shared}\n",
                "}\n",
                "const value:int32=int32(7);\n",
                "func main()->unit{whisper(pick(value)+{id(value)});}",
            )
        );
    }
    case.cult(&["check", "main.cult"], 0);
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper"]), "14\n");
}

#[test]
fn unused_parameters_block_all_edits_even_in_dead_functions() {
    for call in ["", "whisper(f(true, false));"] {
        let source = format!(
            "const dead:bool=true;\nfunc f(x:bool,_y:bool)->bool{{x}}\nfunc main()->unit{{{call}}}"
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
            "2 | func f(x:bool,_y:bool)->bool{x}\n",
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
    let live = "func id(n:int32)->int32{n}\nfunc a()->int32{int32(3)}\n\
                func b()->int32{int32(5)}\nfunc choose(flag:bool)->int32{id(if flag{a()}else{b()})}\n\
                const flag:bool=false;\nconst fallback:int32=int32(9);\n";
    let dead = "func old()->int32{int32(1)}\nfunc g(x:int32)->int32{id(old()+x)}\n\
                const extra:int32=id(a());\nconst unused:int32=g(id(extra));\n";
    let output = "func main()->unit{whisper(id(if true{choose(flag)}else{fallback}));}";
    let case = Case::new(&format!("{live}{dead}{output}"));
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(case.source(), format!("{live}{output}"));
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper"]), "5\n");
}

#[test]
fn fix_removes_only_dead_chains_and_is_idempotent() {
    let case = Case::new(concat!(
        "const a:int32 = int32(3);\r\n",
        "  const b:int32 = a +\r\n  int32(2147483647);\r\n",
        "const c:int32 = b - int32(1);\r\n",
        "func main()->unit{whisper(a);const d:int32 = int32(0);whisper(a + int32(1));}\r\n",
    ));
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(
            case.source(),
            "const a:int32 = int32(3);\r\nfunc main()->unit{whisper(a);whisper(a + int32(1));}\r\n"
        );
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper"]), "3\n4\n");
}

#[test]
fn fix_keeps_transitive_condition_and_branch_dependencies() {
    let live = "const n:int32=int32(1);\nconst choice:bool=n==int32(1);\n\
                const left:int64=int64(3);\nconst right:int64=int64(4);\n\
                const result:int64=if choice { left } else { right };\n";
    let dead = "const other:int64=int64(5);\n\
                const unused:int64=if choice {\nother\n} else { right };\n";
    let case = Case::new(&format!(
        "{live}{dead}func main()->unit{{whisper(result);}}"
    ));
    for _ in 0..2 {
        case.cult(&["fix", "main.cult"], 0);
        assert_eq!(
            case.source(),
            format!("{live}func main()->unit{{whisper(result);}}")
        );
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper_int64"]), "3\n");
}

#[test]
fn fix_removes_dead_calls_and_constants_together_and_keeps_shared_dependencies() {
    let live = "func flag()->bool{false}\r\nfunc a()->int32{int32(1)}\r\nfunc b()->int32{int32(2)}\r\n\
                func choose()->int32{if flag() {a()} else {b()}}\r\nconst n:int32=choose();\r\n";
    let dead = "func leaf()->int32{int32(3)}\r\n  func unused()->int32{\r\n    leaf()+a()\r\n  }\r\n\
                const x:int32=unused();\r\nconst y:int32=n+x;\r\n";
    let case = Case::new(&format!("{live}{dead}func main()->unit{{whisper(n);}}"));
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
            format!("{live}func main()->unit{{whisper(n);}}")
        );
    }
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(case.execute(&["whisper"]), "2\n");
}

#[test]
fn fix_can_leave_an_empty_main() {
    let case = Case::new("const a:bool=true;\nconst b:bool=a;\nfunc main()->unit{}");
    case.cult(&["fix", "main.cult"], 0);
    assert_eq!(case.source(), "func main()->unit{}");
    case.cult(&["build", "main.cult"], 0);
    assert_eq!(fs::metadata(case.0.join("main.wasm")).unwrap().len(), 34);
    assert_eq!(case.execute(&[]), "");
}

#[test]
fn cli_refuses_bad_arguments_and_source_overwrite() {
    let case = Case::new("func main()->unit{whisper(int32(42));}");
    assert!(
        case.cult(&["build", "main.cult", "-o"], 2)
            .contains("usage:")
    );
    case.cult(&["build", "main.cult", "-o", "./main.cult"], 1);
    assert_eq!(case.source(), "func main()->unit{whisper(int32(42));}");
    fs::create_dir(case.0.join("main.wasm")).unwrap();
    case.cult(&["build", "main.cult"], 1);
    assert_eq!(fs::read_dir(&case.0).unwrap().count(), 2);
}

//! Inspect emitted bytes in wire order and exercise them independently of the CLI adapter.
use super::{Case, WASMI, assert_output};
use std::fmt::Write;
use std::fs;
use std::process::Command;
use wasmi::{Caller, Engine, Linker, Module, Store};
use wasmparser::{ExternalKind, Parser, Payload, TypeRef};

fn check_interface(bytes: &[u8], imports: &[&str], exports: &[&str]) {
    let mut fields = Vec::new();
    let mut names = Vec::new();
    for payload in Parser::new(0).parse_all(bytes) {
        match payload.unwrap() {
            Payload::ImportSection(section) => {
                for import in section {
                    let import = import.unwrap();
                    assert_eq!(import.module, "cult_console_v1");
                    assert!(matches!(import.ty, TypeRef::Func(_)));
                    fields.push(import.name);
                }
            }
            Payload::ExportSection(section) => {
                for export in section {
                    let export = export.unwrap();
                    assert_eq!(export.kind, ExternalKind::Func);
                    names.push(export.name);
                }
            }
            Payload::Version { .. }
            | Payload::TypeSection(_)
            | Payload::FunctionSection(_)
            | Payload::TableSection(_)
            | Payload::ElementSection(_)
            | Payload::CodeSectionStart { .. }
            | Payload::CodeSectionEntry(_)
            | Payload::End(_) => {}
            other => panic!("unexpected Wasm section: {other:?}"),
        }
    }
    assert_eq!(fields, imports);
    assert_eq!(names, exports);
}

pub(crate) fn execute(case: &Case, imports: &[&str], exports: &[&str]) -> String {
    let path = case.0.join("main.wasm");
    let bytes = fs::read(&path).unwrap();
    check_interface(&bytes, imports, exports);
    let engine = Engine::default();
    let module = Module::new(&engine, &bytes).unwrap();
    let mut linker = Linker::new(&engine);
    type Console<'a> = Caller<'a, String>;
    let console = "cult_console_v1";
    linker
        .func_wrap(console, "whisper_int32", |mut c: Console, n: i32| {
            writeln!(c.data_mut(), "{n}").unwrap();
        })
        .unwrap();
    linker
        .func_wrap(console, "whisper_int64", |mut c: Console, n: i64| {
            writeln!(c.data_mut(), "{n}").unwrap();
        })
        .unwrap();
    linker
        .func_wrap(console, "whisper_bool", |mut c: Console, n: i32| {
            assert!(matches!(n, 0 | 1));
            writeln!(c.data_mut(), "{}", n == 1).unwrap();
        })
        .unwrap();
    let mut store = Store::new(&engine, String::new());
    let instance = linker.instantiate_and_start(&mut store, &module).unwrap();
    assert!(store.data().is_empty());
    let start = instance.get_typed_func::<(), ()>(&store, "start").unwrap();
    let click = if exports.contains(&"on_click") {
        assert!(instance.get_export(&store, "increment").is_none());
        let next = instance.get_typed_func::<i32, i32>(&store, "next").unwrap();
        let choose = instance
            .get_typed_func::<(i32, i64), i64>(&store, "Choose")
            .unwrap();
        let main = instance.get_typed_func::<i32, i32>(&store, "main").unwrap();
        let click = instance
            .get_typed_func::<(), ()>(&store, "on_click")
            .unwrap();
        assert_eq!(next.call(&mut store, 41).unwrap(), 42);
        let wide = 9_007_199_254_740_993;
        assert_eq!(choose.call(&mut store, (1, wide)).unwrap(), wide);
        assert_eq!(choose.call(&mut store, (0, 7)).unwrap(), -7);
        assert_eq!(main.call(&mut store, 42).unwrap(), 1);
        assert_eq!(main.call(&mut store, 0).unwrap(), 0);
        click.call(&mut store, ()).unwrap();
        assert_eq!(std::mem::take(store.data_mut()), "3\n");
        Some(click)
    } else {
        None
    };
    start.call(&mut store, ()).unwrap();
    let first = std::mem::take(store.data_mut());
    start.call(&mut store, ()).unwrap();
    assert_eq!(store.data(), &first);
    if let Some(click) = click {
        store.data_mut().clear();
        click.call(&mut store, ()).unwrap();
        assert_eq!(store.data(), "3\n");
    }
    assert_output(
        Command::new(WASMI).env("PATH", "").arg(path),
        first.as_bytes(),
    );
    first
}

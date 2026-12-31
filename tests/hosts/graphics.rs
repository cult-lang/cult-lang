use super::{Case, WASMI, failure};
use std::fs;
use std::path::Path;
use std::process::Command;

const APP: &str = "
require func log(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
require func clear(color:int32)->unit effects(graphics) from cult_graphics_v1.clear;
require func width()->int32 effects(graphics) from cult_graphics_v1.get_width;
const saved:func()->int32 effects(graphics) = width;
require func height()->int32 effects(graphics) from cult_graphics_v1.get_height;
require func rect(x:int32,y:int32,w:int32,h:int32,c:int32)->unit effects(graphics) from cult_graphics_v1.fill_rect;
require func again()->int32 effects(graphics) from cult_graphics_v1.get_width;
expose func start()->unit effects(console, graphics) {
    log(int32(7));
    clear(int32(-1985229329));
    invoke(rect, int32(-12), int32(19), invoke(saved), height(), int32(287454020));
    const read:func()->int32 effects(graphics) = again;
    invoke(closure(read:func()->int32 effects(graphics)) func()->unit effects(graphics,console) {
        log(invoke(read) + height());
    });
}
";
const TRACE: &[u8] =
    b"7\nclear 89abcdef\nwidth\nheight\nrect -12 19 640 480 11223344\nwidth\nheight\n1120\n";
const UNAVAILABLE: &str = "graphics capability unavailable: cult_graphics_v1.";

#[test]
fn supplied_surface_records_ordered_calls_and_return_values() {
    let case = Case::new(APP);
    case.cult(&["check", "main.cult"], 0);
    case.cult(&["build", "main.cult"], 0);
    let wasm = fs::read(case.0.join("main.wasm")).unwrap();
    let (result, events) = mock::run(&wasm, 640, 480);
    result.unwrap();
    assert_eq!(events, TRACE);
}

#[test]
fn negative_surface_results_trap_before_use() {
    let case = Case::new(APP);
    case.cult(&["build", "main.cult"], 0);
    let wasm = fs::read(case.0.join("main.wasm")).unwrap();
    for (width, height, expected) in [
        (-1, 480, "7\nclear 89abcdef\nwidth\n"),
        (640, -1, "7\nclear 89abcdef\nwidth\nheight\n"),
    ] {
        let (result, events) = mock::run(&wasm, width, height);
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("nonnegative int32")
        );
        assert_eq!(events, expected.as_bytes());
    }
}

#[test]
fn graphics_arguments_and_results_are_checked_before_launch() {
    let req = "require func w()->int32 effects(graphics) from cult_graphics_v1.get_width;
               require func paint(color:int32)->unit effects(graphics) from cult_graphics_v1.clear;";
    for (body, code) in [
        ("clear(int32(0));", "E0004"),
        ("paint(w(int32(1)));", "E0031"),
        ("paint(true);", "E0032"),
        ("invoke(paint,int64(1));", "E0032"),
        ("const n:int32=paint(w());", "E0040"),
        ("w();", "E0042"),
    ] {
        let case = Case::new(&format!(
            "{req}expose func start()->unit effects(graphics){{{body}}}"
        ));
        let err = case.cult(&["run", "main.cult"], 1);
        assert!(err.starts_with(&format!("error[{code}]")), "{body}: {err}");
    }
}

#[test]
fn negative_extent_is_rejected_before_calling_the_surface() {
    for (w, h) in [(-1, 0), (0, -1)] {
        let case = Case::new(&format!(
            "require func rect(x:int32,y:int32,w:int32,h:int32,c:int32)->unit effects(graphics) from cult_graphics_v1.fill_rect;
             expose func start()->unit effects(graphics){{
                 rect(int32(-2),int32(-3),int32({w}),int32({h}),int32(0));
             }}",
        ));
        case.cult(&["build", "main.cult"], 0);
        let path = case.0.join("main.wasm");
        failure(
            Command::new(WASMI).arg(&path),
            &format!("{UNAVAILABLE}fill_rect"),
        );
        let (result, events) = mock::run(&fs::read(path).unwrap(), 640, 480);
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("nonnegative int32")
        );
        assert!(events.is_empty());
    }
}

#[test]
fn console_launchers_reject_the_whole_module_before_start() {
    let case = Case::new(APP);
    case.cult(&["build", "main.cult"], 0);
    let path = case.0.join("main.wasm");
    let wasm = fs::read(&path).unwrap();
    let err = case.cult(&["run", "main.cult"], 1);
    assert!(err.contains(UNAVAILABLE), "{err}");
    failure(Command::new(WASMI).arg(&path), UNAVAILABLE);
    case.cult(&["bundle", "main.cult"], 0);
    let dir = case.0.join("main.bundle");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    assert_eq!(fs::read(dir.join("app.wasm")).unwrap(), wasm);
    let mut launcher = Command::new(dir.join(Path::new(WASMI).file_name().unwrap()));
    failure(&mut launcher, UNAVAILABLE);
}

#[test]
fn even_an_uncalled_export_requires_a_surface_and_exact_imports() {
    // Only an indirect call references the query, so changing its import type
    // still gives valid external Wasm. start itself needs only the console.
    let case = Case::new(
        "
        require func log(n:int32)->unit effects(console) from cult_console_v1.whisper_int32;
        require func w()->int32 effects(graphics) from cult_graphics_v1.get_width;
        expose func start()->unit effects(console){log(int32(7));}
        expose func size()->int32 effects(graphics){invoke(w)}",
    );
    case.cult(&["build", "main.cult"], 0);
    let path = case.0.join("main.wasm");
    let wasm = fs::read(&path).unwrap();
    let field = b"get_width\0\x01";
    let pos = wasm.windows(field.len()).position(|s| s == field).unwrap();
    failure(
        Command::new(WASMI).arg(&path),
        &format!("{UNAVAILABLE}get_width"),
    );
    for replacement in [
        b"get_width\0\x02", // () -> ()
        b"get_width\0\x00", // (i32) -> ()
        b"fill_rect\0\x01", // () -> i32
        b"bad_field\0\x01",
    ] {
        let mut malformed = wasm.clone();
        malformed[pos..pos + field.len()].copy_from_slice(replacement);
        fs::write(&path, &malformed).unwrap();
        wasmi::Module::new(&wasmi::Engine::default(), &malformed).unwrap();
        failure(
            Command::new(WASMI).arg(&path),
            "invalid import cult_graphics_v1.",
        );
        let (result, events) = mock::run(&malformed, 640, 480);
        assert!(result.is_err());
        assert!(events.is_empty());
    }
}

#[test]
fn graphics_usage_and_fix_preserve_effectful_initializers() {
    let req = "require func w()->int32 effects(graphics) from cult_graphics_v1.get_width;";
    let alias = req.replace("func w", "func alias");
    let live = format!(
        "{req}\nexpose func graphics()->int32 effects(graphics){{w()}}
        expose func start()->unit effects(){{}}"
    );
    let case = Case::new(&format!("{alias}\n{live}"));
    assert!(
        case.cult(&["check", "main.cult"], 1)
            .contains("unused requirement `alias`")
    );
    case.cult(&["fix", "main.cult"], 0);
    assert_eq!(case.source(), live);
    let unused =
        format!("{req}expose func start()->unit effects(graphics){{const n:int32=invoke(w);}}");
    fs::write(case.0.join("main.cult"), &unused).unwrap();
    assert!(
        case.cult(&["fix", "main.cult"], 1)
            .contains("initializer may have effects")
    );
    assert_eq!(case.source(), unused);
}

#[path = "../../src/wasmi_adapter.rs"]
mod wasmi_adapter;

mod mock {
    use super::wasmi_adapter::{self, Graphics};
    use std::cell::RefCell;
    use std::io::{self, Write};

    // Both capabilities append to a single ordered trace.
    struct Trace {
        events: RefCell<Vec<u8>>,
        width: i32,
        height: i32,
    }

    impl Write for &Trace {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.events.borrow_mut().write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Graphics for &Trace {
        fn clear(&mut self, color: i32) {
            writeln!(self, "clear {color:08x}").unwrap();
        }
        fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: i32) {
            writeln!(self, "rect {x} {y} {w} {h} {color:08x}").unwrap();
        }
        fn get_width(&mut self) -> i32 {
            writeln!(self, "width").unwrap();
            self.width
        }
        fn get_height(&mut self) -> i32 {
            writeln!(self, "height").unwrap();
            self.height
        }
    }

    pub fn run(
        bytes: &[u8],
        width: i32,
        height: i32,
    ) -> (Result<(), Box<dyn std::error::Error>>, Vec<u8>) {
        let trace = Trace {
            events: RefCell::default(),
            width,
            height,
        };
        let result = wasmi_adapter::run(bytes, &mut &trace, Some(&mut &trace));
        (result, trace.events.into_inner())
    }
}

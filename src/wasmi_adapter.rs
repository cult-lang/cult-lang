//! Wasmi bindings shared by the standalone launcher and embedding tests.
use std::error::Error;
use std::io::Write;
use wasmi::ValType::{I32, I64};
use wasmi::{Caller, Config, Engine, ExternType, Linker, Module, Store};

const CONSOLE: &str = "cult_console_v1";
const GRAPHICS: &str = "cult_graphics_v1";

pub trait Graphics {
    fn clear(&mut self, color: i32);
    fn fill_rect(&mut self, x: i32, y: i32, width: i32, height: i32, color: i32);
    fn get_width(&mut self) -> i32;
    fn get_height(&mut self) -> i32;
}

struct Host<'a> {
    console: &'a mut dyn Write,
    graphics: Option<&'a mut dyn Graphics>,
}

impl Host<'_> {
    fn output(&mut self, value: impl std::fmt::Display) -> Result<(), wasmi::Error> {
        writeln!(self.console, "{value}").map_err(|e| wasmi::Error::new(e.to_string()))
    }

    fn graphics(&mut self) -> &mut dyn Graphics {
        self.graphics
            .as_deref_mut()
            .expect("checked before linking")
    }
}

fn dimension(n: i32) -> Result<i32, wasmi::Error> {
    if n < 0 {
        return Err(wasmi::Error::new(
            "expected nonnegative int32 graphics dimension",
        ));
    }
    Ok(n)
}

// Without a surface there are no graphics definitions for the linker to
// type-check. Distinguish an invalid ABI from a valid but unavailable import.
fn check_console_only(module: &Module) -> Result<(), Box<dyn Error>> {
    let mut required = None;
    for import in module.imports().filter(|i| i.module() == GRAPHICS) {
        let field = import.name();
        let valid = match import.ty() {
            ExternType::Func(ty) => matches!(
                (field, ty.params(), ty.results()),
                ("clear", [I32], [])
                    | ("fill_rect", [I32, I32, I32, I32, I32], [])
                    | ("get_width" | "get_height", [], [I32])
            ),
            _ => false,
        };
        if !valid {
            return Err(format!("invalid import {GRAPHICS}.{field}").into());
        }
        required.get_or_insert(field);
    }
    if let Some(field) = required {
        return Err(format!("graphics capability unavailable: {GRAPHICS}.{field}").into());
    }
    Ok(())
}

pub fn run<'a>(
    bytes: &[u8],
    console: &'a mut dyn Write,
    graphics: Option<&'a mut dyn Graphics>,
) -> Result<(), Box<dyn Error>> {
    // Reject automatic startup during validation, before instantiation.
    let engine = Engine::new(Config::default().allow_start_fn(false));
    let module = Module::new(&engine, bytes)?;
    // Even callbacks the CLI never invokes must have a public Cult signature.
    for export in module.exports() {
        let ExternType::Func(ty) = export.ty() else {
            return Err(format!("expected function export: {}", export.name()).into());
        };
        if ty.results().len() > 1
            || !ty
                .params()
                .iter()
                .chain(ty.results())
                .all(|t| matches!(t, I32 | I64))
        {
            return Err(format!("invalid export signature: {}", export.name()).into());
        }
    }
    let mut linker = Linker::new(&engine);
    type Call<'a, 'b> = Caller<'a, Host<'b>>;
    linker.func_wrap(CONSOLE, "whisper_int32", |mut c: Call, n: i32| {
        c.data_mut().output(n)
    })?;
    linker.func_wrap(CONSOLE, "whisper_int64", |mut c: Call, n: i64| {
        c.data_mut().output(n)
    })?;
    linker.func_wrap(CONSOLE, "whisper_bool", |mut c: Call, n: i32| match n {
        0 | 1 => c.data_mut().output(n == 1),
        _ => Err(wasmi::Error::new("expected bool encoded as 0 or 1")),
    })?;
    if graphics.is_some() {
        linker.func_wrap(GRAPHICS, "clear", |mut c: Call, color: i32| {
            c.data_mut().graphics().clear(color)
        })?;
        linker.func_wrap(GRAPHICS, "fill_rect", |mut c: Call, x, y, w, h, color| {
            c.data_mut()
                .graphics()
                .fill_rect(x, y, dimension(w)?, dimension(h)?, color);
            Ok::<_, wasmi::Error>(())
        })?;
        linker.func_wrap(GRAPHICS, "get_width", |mut c: Call| {
            dimension(c.data_mut().graphics().get_width())
        })?;
        linker.func_wrap(GRAPHICS, "get_height", |mut c: Call| {
            dimension(c.data_mut().graphics().get_height())
        })?;
    } else {
        check_console_only(&module)?;
    }
    let mut store = Store::new(&engine, Host { console, graphics });
    let instance = linker.instantiate_and_start(&mut store, &module)?;
    let start = instance
        .get_typed_func::<(), ()>(&store, "start")
        .map_err(|e| format!("expected exported start: () -> (): {e}"))?;
    start.call(&mut store, ())?;
    Ok(())
}

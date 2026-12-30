//! Standalone Cult Host Interface v1 adapter. No compiler or WASI linkage.
use std::env;
use std::error::Error;
use std::fs;
use std::io::{self, Read, Write};
use std::process::ExitCode;
use wasmi::{Config, Engine, Linker, Module, Store};

const CONSOLE: &str = "cult_console_v1";

fn output<T: std::fmt::Display>(value: T) -> Result<(), wasmi::Error> {
    writeln!(io::stdout().lock(), "{value}").map_err(|e| wasmi::Error::new(e.to_string()))
}

fn run(bytes: &[u8]) -> Result<(), Box<dyn Error>> {
    // Reject automatic startup during validation, before instantiation.
    let engine = Engine::new(Config::default().allow_start_fn(false));
    let module = Module::new(&engine, bytes)?;
    let mut store = Store::new(&engine, ());
    let mut linker = Linker::new(&engine);
    linker.func_wrap(CONSOLE, "whisper_int32", output::<i32>)?;
    linker.func_wrap(CONSOLE, "whisper_int64", output::<i64>)?;
    linker.func_wrap(CONSOLE, "whisper_bool", |n: i32| match n {
        0 | 1 => output(n == 1),
        _ => Err(wasmi::Error::new("expected bool encoded as 0 or 1")),
    })?;
    let instance = linker.instantiate_and_start(&mut store, &module)?;
    let start = instance
        .get_typed_func::<(), ()>(&store, "start")
        .map_err(|e| format!("expected exported start: () -> (): {e}"))?;
    start.call(&mut store, ())?;
    Ok(())
}

fn load() -> Result<Vec<u8>, Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = match (args.next(), args.next()) {
        (None, _) => env::current_exe()?.with_file_name("app.wasm"),
        (Some(arg), None) if arg == "-" => {
            let mut bytes = Vec::new();
            io::stdin().read_to_end(&mut bytes)?;
            return Ok(bytes);
        }
        (Some(path), None) => path.into(),
        _ => return Err("usage: cult-host-wasmi [file.wasm | -]".into()),
    };
    fs::read(&path).map_err(|e| format!("{}: {e}", path.display()).into())
}

fn main() -> ExitCode {
    match load().and_then(|bytes| run(&bytes)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Cult Wasmi host: {e}");
            ExitCode::FAILURE
        }
    }
}

//! Standalone Cult Host Interface v1 adapter. No compiler or WASI linkage.
use std::env;
use std::error::Error;
use std::fs;
use std::io::{self, Read};
use std::process::ExitCode;

#[path = "../wasmi_adapter.rs"]
mod adapter;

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
    match load().and_then(|bytes| adapter::run(&bytes, &mut io::stdout().lock(), None)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Cult Wasmi host: {e}");
            ExitCode::FAILURE
        }
    }
}

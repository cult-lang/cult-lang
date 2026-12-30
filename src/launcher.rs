//! Host selection and packaging operate only on the finished Wasm bytes.
use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const NODE: &str = include_str!("../examples/run.mjs");

pub enum Host {
    Node,
    Wasmi,
}

fn companion() -> io::Result<PathBuf> {
    let path = env::current_exe()?
        .with_file_name("cult-host-wasmi")
        .with_extension(env::consts::EXE_EXTENSION);
    if !path.is_file() {
        return Err(io::Error::other(format!(
            "missing Wasmi adapter {}; build or install `cult-host-wasmi` alongside `cult`",
            path.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.metadata()?.permissions().mode() & 0o111 == 0 {
            return Err(io::Error::other(format!(
                "Wasmi adapter is not executable: {}",
                path.display()
            )));
        }
    }
    Ok(path)
}

impl Host {
    pub fn run(self, bytes: &[u8]) -> io::Result<()> {
        let (mut command, name) = match self {
            Self::Node => {
                let mut command = Command::new("node");
                command.args(["--input-type=module", "--eval", NODE]);
                (command, "Node.js (`node`)")
            }
            Self::Wasmi => {
                let mut command = Command::new(companion()?);
                command.arg("-");
                (command, "Wasmi (`cult-host-wasmi`)")
            }
        };
        let mut child = command
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| io::Error::other(format!("could not start {name}: {e}")))?;
        let write = child.stdin.take().unwrap().write_all(bytes);
        let status = child.wait()?;
        if !status.success() {
            return Err(io::Error::other(format!("{name} host failed ({status})")));
        }
        write
    }

    pub fn bundle(self, dir: &Path, bytes: &[u8]) -> io::Result<()> {
        let (launcher, native) = match self {
            Self::Node => (dir.join("host.mjs"), None),
            Self::Wasmi => {
                let path = companion()?;
                (dir.join(path.file_name().unwrap()), Some(File::open(path)?))
            }
        };
        fs::create_dir(dir).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                io::Error::other("bundle destination already exists; choose a new directory")
            } else {
                e
            }
        })?;
        let wasm = dir.join("app.wasm");
        let mut created = Vec::new();
        let result = (|| {
            let mut app = File::create_new(&wasm)?;
            created.push(&wasm);
            app.write_all(bytes)?;
            let mut host = File::create_new(&launcher)?;
            created.push(&launcher);
            if let Some(mut source) = native {
                io::copy(&mut source, &mut host)?;
                host.set_permissions(source.metadata()?.permissions())?;
            } else {
                host.write_all(NODE.as_bytes())?;
            }
            Ok(())
        })();
        if result.is_err() {
            for file in created {
                let _ = fs::remove_file(file);
            }
            let _ = fs::remove_dir(dir);
        }
        result
    }
}

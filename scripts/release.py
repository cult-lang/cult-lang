"""Build native archives and derive the tap formula from the verified set."""

import argparse
import gzip
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile

import notices

TAP = "cult-lang/homebrew-cult"
DIST = Path("target/dist")
MAC_ARM = "aarch64-apple-darwin"
MAC_INTEL = "x86_64-apple-darwin"
LINUX_ARM = "aarch64-unknown-linux-gnu"
LINUX_INTEL = "x86_64-unknown-linux-gnu"
WINDOWS = "x86_64-pc-windows-msvc"
TARGETS = (MAC_ARM, MAC_INTEL, LINUX_ARM, LINUX_INTEL, WINDOWS)


def version_key(version):
    if not re.fullmatch(r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}", version):
        raise ValueError(f"expected a stable MAJOR.MINOR.PATCH version: {version}")
    return tuple(map(int, version.split(".")))


def cargo_version(tag=None):
    version = tomllib.loads(Path("Cargo.toml").read_text("utf-8"))["package"]["version"]
    version_key(version)
    if tag is not None and tag != f"v{version}":
        raise ValueError(f"expected tag v{version}, got {tag}")
    return version


def filename(version, target):
    extension = "zip" if target == WINDOWS else "tar.gz"
    return f"cult-{version}-{target}.{extension}"


def binaries(target):
    suffix = ".exe" if target == WINDOWS else ""
    return ["cult" + suffix, "cult-host-wasmi" + suffix]


def members(target):
    # Explicit allowlist; never archive the build directory itself.
    cult, host = binaries(target)
    return {cult: 0o755, host: 0o755, notices.NAME: 0o644}


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def archive(path, target, build):
    if target == WINDOWS:
        with zipfile.ZipFile(path, "w") as out:
            for name in members(target):
                out.writestr(zipfile.ZipInfo(name), (build / name).read_bytes(), zipfile.ZIP_DEFLATED)
    else:
        with gzip.GzipFile(path, "wb", mtime=0) as gz, tarfile.open(fileobj=gz, mode="w") as out:
            for name, mode in members(target).items():
                info = tarfile.TarInfo(name)
                info.size = (build / name).stat().st_size
                info.mode = mode
                with (build / name).open("rb") as file:
                    out.addfile(info, file)


def verify_archive(path, target, extract_to=None):
    expected = members(target)
    if target == WINDOWS:
        with zipfile.ZipFile(path) as package:
            if package.namelist() != list(expected) or package.testzip():
                raise ValueError(f"invalid ZIP: {path}")
            notices.validate(package.read(notices.NAME))
            if extract_to:
                package.extractall(extract_to)
    else:
        with tarfile.open(path, "r:gz") as package:
            if package.getnames() != list(expected) or any(
                not f.isfile() or f.mode != expected[f.name] for f in package
            ):
                raise ValueError(f"invalid tarball: {path}")
            notices.validate(package.extractfile(notices.NAME).read())
            if extract_to:
                package.extractall(extract_to, filter="data")


def smoke(directory, target, version):
    cult, host = [directory / name for name in binaries(target)]
    source = Path("examples/hello.cult").resolve()

    def check(*args, expected=""):
        result = subprocess.run(args, cwd=directory, stdout=subprocess.PIPE, text=True, check=True)
        if result.stdout != expected:
            raise ValueError(f"{args}: expected {expected!r}, got {result.stdout!r}")

    check(cult, "version", expected=f"v{version}\n")
    check(cult, "--version", expected=f"cult {version}\n")
    check(cult, "check", source)
    check(cult, "build", source, "-o", "hello.wasm")
    check(host, "hello.wasm", expected="12\n")
    check(cult, "run", source, "--host", "wasmi", expected="12\n")
    check(cult, "run", source, expected="12\n")  # default Node launcher


def package(target, version):
    if f"host: {target}" not in subprocess.check_output(["rustc", "-vV"], text=True).splitlines():
        raise ValueError(f"expected a native {target} toolchain")
    DIST.mkdir(parents=True, exist_ok=True)
    path = DIST / filename(version, target)
    build = Path("target/release")
    (build / notices.NAME).write_bytes(notices.collect())
    archive(path, target, build)
    with tempfile.TemporaryDirectory(prefix="cult smoke ") as tmp:
        verify_archive(path, target, Path(tmp))
        smoke(Path(tmp), target, version)
    (DIST / f"{path.name}.sha256").write_bytes(f"{sha256(path)}  {path.name}\n".encode())


def formula(version, hashes):
    def resource(cpu, target):
        name = filename(version, target)
        # Homebrew no longer builds new Intel macOS bottles for Node's dependencies.
        node = "" if target == MAC_INTEL else '\n      depends_on "node"'
        return f'''    on_{cpu} do
      url "https://github.com/{TAP}/releases/download/v{version}/{name}"
      sha256 "{hashes[name]}"{node}
    end'''

    return f'''class Cult < Formula
  desc "Compile Cult programs to WebAssembly"
  homepage "https://github.com/{TAP}"
  version "{version}"

  on_macos do
{resource("arm", MAC_ARM)}
{resource("intel", MAC_INTEL)}
  end

  on_linux do
{resource("arm", LINUX_ARM)}
{resource("intel", LINUX_INTEL)}
  end

  def install
    bin.install "cult", "cult-host-wasmi"
    pkgshare.install "{notices.NAME}"
  end

  def caveats
    return unless OS.mac? && Hardware::CPU.intel?

    <<~EOS
      On Intel Macs, the default "cult run" host needs Node.js on your PATH.
      Install the official Node.js 24 macOS x64 binary separately: https://nodejs.org/en/download
      To run without Node.js, use "cult run file.cult --host wasmi".
    EOS
  end

  test do
    assert_path_exists pkgshare/"{notices.NAME}"
    (testpath/"hello.cult").write <<~CULT
      require func say(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;
      expose func start() -> unit effects(console) {{ say(int32(42)); }}
    CULT
    assert_equal "v#{{version}}", shell_output("#{{bin}}/cult version").strip
    assert_equal "cult #{{version}}", shell_output("#{{bin}}/cult --version").strip
    system bin/"cult", "check", "hello.cult"
    system bin/"cult", "build", "hello.cult"
    assert_equal "42", shell_output("#{{bin}}/cult-host-wasmi hello.wasm").strip
    assert_equal "42", shell_output("#{{bin}}/cult run hello.cult --host wasmi").strip
    unless OS.mac? && Hardware::CPU.intel?
      assert_equal "42", shell_output("#{{bin}}/cult run hello.cult").strip
    end
  end
end
'''


def verify(dist, version):
    hashes = {}
    for target in TARGETS:
        name = filename(version, target)
        path = dist / name
        digest = sha256(path)
        if (dist / f"{name}.sha256").read_bytes() != f"{digest}  {name}\n".encode():
            raise ValueError(f"checksum mismatch: {name}")
        verify_archive(path, target)
        hashes[name] = digest
    sums = "".join(f"{digest}  {name}\n" for name, digest in sorted(hashes.items()))
    return hashes, sums.encode(), formula(version, hashes).encode()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("package").add_argument("target", choices=TARGETS)
    commands.add_parser("prepare")
    args = parser.parse_args()
    tag = os.environ["GITHUB_REF_NAME"] if os.getenv("GITHUB_REF_TYPE") == "tag" else None
    if os.getenv("GITHUB_ACTIONS") and (os.getenv("GITHUB_EVENT_NAME") != "push" or tag is None):
        raise ValueError("release packaging requires a tag push")
    version = cargo_version(tag)
    if args.command == "package":
        package(args.target, version)
    else:
        _, sums, ruby = verify(DIST, version)
        (DIST / "SHA256SUMS").write_bytes(sums)
        (DIST / "cult.rb").write_bytes(ruby)

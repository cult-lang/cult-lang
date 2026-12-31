"""Collect the native default build's dependency notices, without copying source."""

import hashlib
import html
import json
from pathlib import Path
import subprocess

NAME = "THIRD-PARTY-NOTICES.html"
# Covers the sorted active crate versions and license declarations, supplemental
# notices and installed crate license texts. Update only after reviewing changes.
CRATES_SHA256 = "890fee735c45ce491bbf38093c3de9fa703c5c15063bd7c66fb78196c2e46850"
RUST_LICENSES = ("MIT", "Apache-2.0", "LLVM-exception", "BSD-2-Clause", "Unicode-3.0")
CRATE_FILES = (
    ("bitflags", "LICENSE-APACHE"), ("bitflags", "LICENSE-MIT"),
    ("libm", "LICENSE.txt"), ("spin", "LICENSE"),
)


def crate_notices():
    # Metadata also lists inactive optional dependencies. Use tree for the
    # normal edges of the actual build and metadata for the installed paths.
    tree = subprocess.check_output([
        "cargo", "tree", "--locked", "--edges", "normal", "--prefix", "none",
        "--no-dedupe", "--format", "{p} | {l}",
    ], encoding="utf-8").splitlines()
    active = set(tree[1:])  # exclude the root package
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version=1",
    ]))
    roots = {
        p["name"]: Path(p["manifest_path"]).parent for p in metadata["packages"]
        if p["source"] == "registry+https://github.com/rust-lang/crates.io-index"
        and f'{p["name"]} v{p["version"]} | {p["license"]}' in active
    }
    if len(roots) != len(active):
        raise ValueError("review ambiguous or non-registry dependencies")
    parts = [
        "\n".join(sorted(active)),
        Path(__file__).with_name("supplemental-notices.txt").read_text("utf-8"),
    ]
    for crate, filename in CRATE_FILES:
        if crate not in roots:
            raise ValueError(f"review missing dependency: {crate}")
        parts.append(f"{crate} {filename}\n\n" + (roots[crate] / filename).read_text("utf-8"))
    return "\n\n".join(parts)


def collect():
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], encoding="utf-8").strip()
    doc = Path(sysroot) / "share/doc/rust"
    rust = (doc / "COPYRIGHT-library.html").read_text("utf-8")
    # Keep Rust's library-specific report intact, including its dependencies.
    sections = [f"<h1>Cult third-party notices</h1><pre>{html.escape(crate_notices())}</pre>"]
    for name in RUST_LICENSES:
        text = (doc / "licenses" / f"{name}.txt").read_text("utf-8")
        sections.append(f"<h2>Rust: {name}</h2><pre>{html.escape(text)}</pre>")
    data = rust.replace("<body>", "<body>\n" + "\n".join(sections), 1).encode()
    validate(data)
    return data


def validate(data):
    # Also runs in the sparse publish checkout, without Cargo or the crate cache.
    text = data.decode("utf-8")
    _, _, body = text.partition("<h1>Cult third-party notices</h1><pre>")
    crates, _, rust = body.partition("</pre>")
    digest = hashlib.sha256(html.unescape(crates).encode()).hexdigest()
    if digest != CRATES_SHA256:
        raise ValueError(f"review changed or missing crate notices (SHA-256: {digest})")
    for name in RUST_LICENSES:
        section, _, rust = rust.partition("</pre>")
        heading, _, license_text = section.partition("<pre>")
        if heading.strip() != f"<h2>Rust: {name}</h2>" or not license_text.strip():
            raise ValueError(f"missing Rust license in notices: {name}")
    if ("Copyright notices for The Rust Standard Library" not in rust
            or "Out-of-tree dependencies" not in rust or not rust.rstrip().endswith("</html>")):
        raise ValueError("missing or incomplete Rust library notices")

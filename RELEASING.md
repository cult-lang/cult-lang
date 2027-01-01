# Releasing Cult

**v0.1.0 is published** in the [public tap](https://github.com/cult-lang/homebrew-cult/releases/tag/v0.1.0).
The Wasmi-only CLI and dependency-free formula are for the next version.
Leave the existing tag, archives and checksums intact.

Keep `cult-lang/cult-lang` private. [CI](.github/workflows/ci.yml) runs on pull
requests targeting `master` and pushes to `master` and `doov/candidate-*`.
It runs Rust formatting, Clippy, Rust tests, Python release tests and a debug
binary build on Linux x64.

Doov requires GitHub Actions to be enabled and permission to push its
`doov/candidate-*` branches so candidate pushes trigger CI. Both Doov
`prerequisites` and `candidate` lists must retain only the existing Linux
check. In the Cult repository's Doov configuration:

```yaml
prerequisites: &cult_checks
  - {name: 'build (ubuntu-24.04, x86_64-unknown-linux-gnu)', app: 15368}
candidate: *cult_checks
```

Only a newly pushed stable `vMAJOR.MINOR.PATCH` tag runs the
[release workflow](.github/workflows/release.yml), including native checks and
packaging on all five targets. The tag
alone sets the release version. For example, `v0.1.1` releases `0.1.1` even
when `Cargo.toml` and `Cargo.lock` still say `0.1.0`. The Cargo version is
only a development fallback when no stable tag is reachable.

Native builds fetch full history and tags and select the pushed tag even if
other tags point to the same commit. The build, packaging, preparation and
publication steps check that the pushed tag points to `HEAD`. In each
extracted archive and Homebrew installation, `cult version` must print the
exact tag and `cult --version` must print `cult MAJOR.MINOR.PATCH`. Only the
private repository's `publish` job can publish, through the protected
`tap-release` environment.

## Release configuration

1. Keep `cult-lang/homebrew-cult` public. Use `main` for the formula
   and binary releases. Never fork, mirror or copy the compiler repository.
   GitHub's automatic source archives will contain only the tap's own files.
2. In **private** `cult-lang/cult-lang`, restrict creation of `v*` tags to
   release maintainers and block their update/deletion with a tag ruleset.
   Under **Settings → Environments**, review `tap-release`. Select deployment
   branches and tags, add **only** a tag rule `v*`, and require a reviewer
   where the plan supports it. Review the tagged workflow and scripts before
   authorizing a release.
3. In GitHub **Settings → Developer settings → Personal access tokens →
   Fine-grained tokens**, generate an expiring token for resource owner
   `cult-lang`. Select **Only select repositories → homebrew-cult** and grant
   **Contents: Read and write** (Metadata read is automatic). The owner must
   be able to create releases/tags and update `Formula/cult.rb` directly on
   the tap's `main`. Obtain organization approval if required. Store it only
   as the **environment secret** `CULT_TAP_TOKEN` in `tap-release` in the
   private repository. Rotate before expiry. Build and test jobs need no
   tap credentials.

## Publish a version

1. Complete the [distribution review](#distribution-review) before tagging.
   Merge the reviewed change and wait for green CI. No Cargo version bump
   or lockfile edit is required for a release.
2. From that exact reviewed commit in the private checkout, create and push
   **one new annotated tag** named `vMAJOR.MINOR.PATCH` to the private repository.
3. Approve the environment deployment if prompted. Only a new stable tag push
   can publish. CI rebuilds, tests and packages all five targets,
   verifies the per-archive SHA-256 files and generates `SHA256SUMS` and
   `cult.rb`. Four native Homebrew jobs require an empty direct dependency list,
   seed the download cache with the corresponding archive and install and
   test that exact formula in a local tap. Each job has a 20-minute timeout
   and checks the linked `cult` and `cult-host-wasmi`. With an empty `PATH`,
   `brew test cult` exercises both version formats, check, build, direct
   execution, default run, explicit `--host wasmi` and a runnable bundle.
   CI also runs and bundles through Homebrew's symlink with an empty `PATH`.
4. The publisher rechecks the tested distribution, stages the five archives
   and `SHA256SUMS` in a draft on the public tap, checks GitHub's asset digests,
   publishes the release, then writes `Formula/cult.rb` on `main`. Verify
   [installation](README.md#try-it) on a clean machine and update the
   release notes. Existing users can run `brew update` and
   `brew upgrade cult`.

**Recovery:** Use **Re-run failed jobs** on the same tag run to reuse the
tested artifacts. Matching draft uploads are reused; if publication succeeded
but the formula update failed, the same run can finish that update. Conflicting
digests, incomplete public releases, unexpected assets and downgrades fail
closed. Inspect a broken draft before manually removing it or a failed upload.
For changed bytes after publication, issue a higher version. Never move a tag
or replace a published asset. Serialize releases and finish one before tagging
the next.

## Distribution review

Review the actual binaries, redistribution rights and generated notices on
each target before release. Resolve any gaps before tagging, including any
additional terms for platform runtimes, embedded code or changed dependencies.
The collector records upstream texts and declarations; it does not select
license alternatives or establish permission to distribute.

`scripts/notices.py` uses locked Cargo metadata and the default build's
normal dependency tree. It reads the installed `bitflags`, `libm` and `spin`
licenses. The four Wasmi 2.0.6 crates and `wasmparser` 0.228.0 omit standalone
license files. `scripts/supplemental-notices.txt` supplies notices from their
recorded upstream revisions and file headers, plus `libm` header notices.
The shared Apache 2.0 text comes from `bitflags`. Packaging also includes the
build toolchain's `share/doc/rust/COPYRIGHT-library.html` and license texts for
its in-tree components. The Rust report may cover more than the linked code.

When dependencies change, check `cargo tree --locked --edges normal`, the
installed crate files and upstream licenses/NOTICE at the revisions in
`.cargo_vcs_info.json`. Update the inputs and review the collected crate texts:

```sh
PYTHONPATH=scripts python3 -c 'import notices; print(notices.crate_notices())'
```

Only then update `CRATES_SHA256` to the digest reported by packaging. Review Rust's
report and referenced licenses again on toolchain changes. Never package
source files or substitute a generic license for missing notices.

## Binary archives

Download the matching archive and `SHA256SUMS` from
<https://github.com/cult-lang/homebrew-cult/releases>. Each archive contains
only `cult` and `cult-host-wasmi` (`.exe` on Windows) and
`THIRD-PARTY-NOTICES.html`. Keep the notices with the binaries and put their
directory on `PATH` or invoke the binaries by path. The companion embeds
Wasmi. Use `--host wasmi` with `run` and `bundle` on v0.1.0; it is optional
in the current source. Installation requires no Rust toolchain or Python.

| Platform | Filename after `cult-<version>-` |
| --- | --- |
| macOS Apple Silicon | `aarch64-apple-darwin.tar.gz` |
| macOS Intel | `x86_64-apple-darwin.tar.gz` |
| Linux ARM64 | `aarch64-unknown-linux-gnu.tar.gz` |
| Linux x86_64 | `x86_64-unknown-linux-gnu.tar.gz` |
| Windows x86_64 | `x86_64-pc-windows-msvc.zip` |

Linux builds target glibc on Ubuntu 24.04. Compare `shasum -a 256 <archive>`
on macOS, `sha256sum <archive>` on Linux or `Get-FileHash <archive> -Algorithm
SHA256` in PowerShell with the matching entry before extracting. These builds
have no developer signing or notarization step.

## Local checks

With stable Rust, Git and Python 3.12+ for release tooling, from the source root:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --release --bins --target-dir target
python3 -m unittest discover -s scripts -v
```

The Python tests use a disposable Git repository, temporary archives and a
simulated GitHub API. Local `package` and `prepare` require exactly one stable
tag on `HEAD`. To smoke test a release locally, build in that clean checkout
with Rust's library copyright report and licenses installed, then run:

```sh
python3 scripts/release.py package "$(rustc -vV | sed -n 's/^host: //p')"
```

Packaging checks the extracted binaries with an empty `PATH`, runs
`examples/hello.cult`, compares the built and bundled Wasm byte for byte
and executes the bundle. To regenerate
the formula locally, unpack all five `archive-*` artifacts from the same tag
run into `target/dist/` and run `python3 scripts/release.py prepare`.

# Cult

Cult compiles one source file directly to WebAssembly. Each program declares
exactly one explicitly exposed, parameterless `start` returning `unit`. The host calls that export to run the
program. Instantiation runs no code. Here [offset.cult](examples/offset.cult)
prints `40`:

```cult
require func whisper(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;

const offset: int32 = int32(10);

func add(a: int32, b: int32) -> int32 effects() {
    a + b + offset
}

expose func start() -> unit effects(console) {
    const result: int32 = add(int32(10), int32(20));
    whisper(result);
}
```

### Migrating to the Cult Host Interface v1

`whisper` is now an ordinary identifier. Add a `require func` before the
first use of each host function. Pick a local name for each type, as in
[typed.cult](examples/typed.cult). The compiler checks the exact input, result
and effects against the [shared contract](SPEC.md#webassembly-host-abi).
An unused requirement is an error. Existing hosts must replace `env.whisper`,
`env.whisper_int64` and `env.whisper_bool` with the versioned fields below
and in the first example. Rebuild old Wasm files.

For older programs, replace `func main` with `expose func start` and update the host
to call `instance.exports.start()`. `main` is now an ordinary name. Move any
top-level statements into `start`. Cult code cannot call, reference or shadow
`start`. A `unit` function returns no value
and can interleave typed local constants and direct or indirect
`unit` calls. End each statement with `;`. An empty body is valid.

### Host exports

```cult
require func whisper(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;

expose func start() -> unit effects(console) { whisper(int32(42)); }
expose func on_click() -> unit effects(console) { whisper(int32(3)); }
```

Use `expose func` to create a Wasm export under the function's exact name.
Plain functions stay private. `import` and `export` are reserved for future Cult source modules.
The host calls `instance.exports.on_click()` separately for each click.
Other than `start`, exported functions can also be called or used as typed
relics in Cult, with the same effect checks as private helpers. Parameters
and results can be `int32`, `int64` or `bool`; `unit` is also a valid result.
See [exports.cult](examples/exports.cult) and the [host ABI](SPEC.md#webassembly-host-abi).

### Effects

Write `effects()` for a pure function, `effects(console)` for output,
`effects(graphics)` for surface access or `effects(console, graphics)` for both.
Either order denotes the same set. Duplicate and unknown names are errors.
Every function, closure literal and callable type needs its own annotation
after the result, including nested signatures. Older unannotated source is rejected.
Direct calls and `invoke` require the caller to declare every effect in the
callee's signature. The compiler checks
unused bodies and both branches of `if`. Declaring an unused effect is valid.

```cult
require func show_number(n: int64) -> unit effects(console) from cult_console_v1.whisper_int64;
require func show_flag(b: bool) -> unit effects(console) from cult_console_v1.whisper_bool;

func show(n: int64) -> unit effects(console) {
    show_number(n);
    const ready: bool = n >= int64(10);
    show_flag(ready);
}
expose func start() -> unit effects(console) {
    const output: func(int64) -> unit effects(console) = show;
    invoke(output, int64(12));
}
```

[Functions](examples/add.cult) require an explicit type for each parameter
and the result. `unit` is a return type only. Value functions return `int32`,
`int64`, `bool` or a function relic. Use their results in expressions; discarding one is an error.
Arguments evaluate left to right and must match the parameter
count, order and types exactly. Use `()` for [zero arguments](examples/answer.cult).
Trailing commas are invalid.

### Graphics imports

The [surface ABI](SPEC.md#webassembly-host-abi) provides four functions.
Require the ones you use explicitly with exactly `effects(graphics)`. Reading the
host's current dimensions is effectful, so it cannot run in a global initializer.

```cult
require func clear(color: int32) -> unit effects(graphics) from cult_graphics_v1.clear;
require func fill_rect(x: int32, y: int32, width: int32, height: int32, color: int32) -> unit effects(graphics) from cult_graphics_v1.fill_rect;
require func get_width() -> int32 effects(graphics) from cult_graphics_v1.get_width;
require func get_height() -> int32 effects(graphics) from cult_graphics_v1.get_height;
require func log(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;

expose func start() -> unit effects(console, graphics) {
    clear(int32(255));
    const width: int32 = get_width();
    log(width);
    fill_rect(int32(0), int32(0), width, get_height(), int32(-16776961));
}
```

`clear` covers the surface in opaque black here. The rectangle starts at
the top left and uses opaque red. Colors are packed `0xRRGGBBAA` bits
written as signed decimal `int32` values. Positions are signed pixels;
width and height must be nonnegative.

`cult build` produces portable Wasm for a host that supplies the callbacks.
The [adapter tests](tests/hosts/graphics.rs) exercise both engines with recording
callbacks. The shipped launchers have no renderer.

### Function relics

Use a helper's name as a value. The [relics example](examples/relics.cult)
selects a function at runtime, returns it, and passes it to `apply`:

```cult
require func whisper(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;

func add(a: int32, b: int32) -> int32 effects() { a + b }
func subtract(a: int32, b: int32) -> int32 effects() { a - b }

func choose(condition: bool) -> func(int32, int32) -> int32 effects() effects() {
    if condition { add } else { subtract }
}

func apply(operation: func(int32, int32) -> int32 effects(), a: int32, b: int32) -> int32 effects() {
    invoke(operation, a, b)
}

expose func start() -> unit effects(console) {
    const operation: func(int32, int32) -> int32 effects() = choose(true);
    whisper(apply(operation, int32(2), int32(3)));
}
```

`add(a, b)` calls the named function directly. A callable constant or
parameter requires `invoke(operation, a, b)`. The target can be any
function-valued expression, including `choose(false)`. Cult evaluates it
once before the arguments. Use `invoke(target)` for zero arguments.
`invoke` is now reserved.

[Signatures](SPEC.md#function-relics) match exactly, including nested
parameter and result types such as `func(func(bool) -> bool effects()) -> bool effects()`.
Effect sets must match exactly, even for a pure helper passed to a function
expecting a console helper. In `choose` above, the first `effects()` belongs
to the returned function and the second to `choose`. `start` cannot be used
as a value. A required function can be used as a relic just like a helper.

### Closures

The [closures example](examples/closures.cult) returns a callable that keeps
its own copy of `base` after `make_adder` returns:

```cult
require func whisper(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;

func make_adder(base: int32) -> closure(int32) func(int32) -> int32 effects() effects() {
    closure(base: int32) func(n: int32) -> int32 effects() { base + n }
}

expose func start() -> unit effects(console) {
    const add10: closure(int32) func(int32) -> int32 effects() = make_adder(int32(10));
    whisper(invoke(add10, int32(32)));
}
```

`closure` is reserved. List the capture types in the annotation and each
`name: type` in the expression. The order is part of the type, including
when passing a closure or choosing one with `if`. Use `invoke` to supply
the ordinary arguments. Each closure body has its own effect declaration.
The [effects example](examples/effects.cult) uses a pure factory to create a
`unit` closure that invokes a captured console helper.

[Captures](SPEC.md#closures) are explicit copies of 1–256 visible locals,
parameters or enclosing captures. Scalars and plain `func` values are
supported. A nested closure can copy one of these from its enclosing closure.
Capturing a whole closure or capturing by reference is unsupported. Use
earlier globals and named functions directly. For zero captures, use a
named function and a plain `func` type.

### Globals and blocks

Functions can read earlier global constants. The compiler evaluates globals
at compile time and emits their values as literals. Initializers can use
blocks, conditionals, function relics, closures, direct pure calls and `invoke`.
[Evaluation limits](SPEC.md#compiler-limits-and-diagnostics) bound the work.
Globals can store and pass effectful relics. Every direct or indirect call
in a global initializer must produce a value and declare `effects()`.

[Value function bodies](examples/calculate.cult), `if` arms and nested `{ ... }` expressions are
[blocks](SPEC.md#blocks-and-lexical-scope). Each needs a result and allows
only typed, immutable `const` declarations before it. Parameters share the
function body's scope. A child block can shadow an outer name. The new binding
is visible after its declaration until that block ends. For example, this
prints `6` and then `5`:

```cult
require func whisper(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;

const x: int32 = int32(5);
expose func start() -> unit effects(console) {
    whisper({ const x: int32 = x + int32(1); x });
    whisper(x);
}
```

Cult has no inferred types. The old prototype's
`const n = 12;` and `whisper(12);` are errors. Write `const n: int32 = int32(12);`
and `whisper(int32(12));`. Neither `const n = int32(12);` nor
`const n: int32 = 12;` supplies both required types.

See the [Cult language specification](SPEC.md) for the grammar, type rules,
evaluation order and WebAssembly host interface.

## Try it

### Homebrew (prepared, awaiting first publication)

After the [first release](RELEASING.md), install on macOS or Linux
(x86_64 or ARM64). Current Homebrew requires trust for third-party formulae:

```sh
brew tap cult-lang/cult
brew trust --formula cult-lang/cult/cult
brew install cult
cult version
brew test cult
```

Alternatively, `brew install cult-lang/cult/cult` trusts just this formula.
Homebrew installs `cult` and `cult-host-wasmi` together on all four platforms.
On Linux and Apple Silicon, it also installs Node.js for the default `cult run` host.

**Intel Macs:** `cult check`, `cult build` and `cult run file.cult --host wasmi`
work without Node.js. For the default `cult run file.cult`, install the
[official Node.js 24 macOS x64 binary](https://nodejs.org/en/download)
separately and check that `node --version` works in your shell.

Third-party notices are installed at
`$(brew --prefix cult)/share/cult/THIRD-PARTY-NOTICES.html`.
For direct downloads, including Windows
x86_64, see [binary archives and verification](RELEASING.md#binary-archives).
Until publication, use the source build below.

Pull requests targeting `master` and pushes to `master` build and test Cult.
Only pushing a new stable `vMAJOR.MINOR.PATCH` tag that matches `Cargo.toml`
starts [packaging, Homebrew testing and publication](RELEASING.md).

### Build from source

Use stable Rust (edition 2024, Rust 1.88 or newer). The default Cargo build
produces `cult` and `cult-host-wasmi` together. Node.js is required for
the default host and integration tests. The native adapter embeds the
[Wasmi](https://crates.io/crates/wasmi) interpreter and runs without Node.

```sh
cargo build --release --locked
target/release/cult check examples/hello.cult
target/release/cult run examples/hello.cult
target/release/cult run examples/hello.cult --host wasmi
target/release/cult build examples/hello.cult
node examples/run.mjs examples/hello.wasm
target/release/cult-host-wasmi examples/hello.wasm
```

To install both executables on your Cargo path, run `cargo install --path . --locked`.
For just the compiler and embedded Node launcher, use
`cargo build --release --locked --no-default-features` or add
`--no-default-features` to the install command. This compiles no external
crates. Cargo may still need registry metadata to resolve optional dependencies.
Use `cargo fetch --locked` once to prepare for offline builds.

### Running and bundling

`cult run` checks the source and pipes the same bytes as `cult build` directly
to the chosen host. Node uses the installed `node` on `PATH` and an embedded
script. Wasmi uses only the companion beside the running `cult` executable.
Build both binaries first: `cargo run` selects `cult` alone. Neither host is
downloaded, installed or built by `run` or `bundle`.

```sh
cult bundle examples/hello.cult --host node -o "hello node"
node "hello node/host.mjs" "hello node/app.wasm"
cult bundle examples/hello.cult --host wasmi -o "hello native"
"./hello native/cult-host-wasmi" "hello native/app.wasm"
```

Both commands create a **new** directory (default `examples/hello.bundle`).
The parent must exist. Each launcher also accepts no argument to load its
sibling `app.wasm`, or `-` for stdin. You can move the pair together or reuse
the launcher with another Cult module. The native executable is specific to
its build platform (`cult-host-wasmi.exe` on Windows); `app.wasm` is portable.
Both CLI hosts expose only console output. `cult bundle` still packages a
module that imports graphics. `cult run` and the bundled launchers report
`graphics capability unavailable` before `start` or any output. Use trusted Cult
programs: the launchers do not enforce CPU or memory limits.

### Example outputs

[hello.cult](examples/hello.cult) prints `12` (**94 bytes** of Wasm).
`answer.cult` prints `42` (**88 bytes**).
`add.cult` prints `30` (**97 bytes**).
`calculate.cult` and `offset.cult` each print `40` (**106 bytes** each).
`relics.cult` prints `5` (**177 bytes**). Change `choose(true)` to
`choose(false)` to print `-1`.
`closures.cult` prints `42` (**147 bytes**).
`effects.cult` prints `42` (**161 bytes**).
`exports.cult` prints `42` (**158 bytes**). The runner calls only `start`;
each separate host call to `on_click` prints `3`.
`typed.cult` prints the following (**160 bytes**). Adding one to the largest
`int64` wraps to the smallest `int64`.

```text
-9223372036854775808
true
```

### Commands

| Command | Effect |
| --- | --- |
| `cult help` | Show commands, options, defaults and examples. |
| `cult version` | Print the version embedded at build time, for example `v0.1.0`. |
| `cult --version` | Print the same version in the legacy format, for example `cult 0.1.0`. |
| `cult check <file>` | Check the source without writing any files. |
| `cult build <file> [-o path]` | Check and emit a binary. The default path replaces the source extension with `.wasm`. |
| `cult run <file> [--host node\|wasmi]` | Run in memory; defaults to Node. |
| `cult bundle <file> [--host node\|wasmi] [-o dir]` | Write `app.wasm` and one launcher; defaults to Node. |
| `cult fix <file>` | Remove eligible unused declarations in place and recheck before saving. |

The build uses `git describe` with the nearest reachable stable `vMAJOR.MINOR.PATCH`
tag (annotated or lightweight). Five commits after `v0.1.0`, for example,
`cult version` prints `v0.1.0-5-gabc1234`. With no reachable tag it prints
`v<Cargo version>-dev-g<commit>`. Changes to tracked files append `-dirty`.
Without Git or repository metadata, including in a source archive, the version
is `v<Cargo version>-dev`. Running Cult never requires Git.

Success exits with `0`, compiler, host or file errors with `1`, and incorrect command
syntax with `2`. A failed build leaves any previous output intact. The CLI writes
to a temporary file beside the destination and renames it on success.

## Diagnostics and fixes

For `expose func start() -> unit effects() {}` followed by an unused declaration, the compiler reports:

```text
error[E0001]: unused constant `limit`
 --> main.cult:2:11
  |
2 |     const limit: int32 = int32(10);
  |           ^^^^^
  = help: use the value or remove the declaration with `cult fix`
```

Locations are one-based, with columns counted in Unicode characters. Source
spans are half-open UTF-8 byte ranges. The stable diagnostic codes are:

| Code | Error |
| --- | --- |
| E0001 | Unused top-level or local constant |
| E0002 | Invalid character |
| E0003 | Unexpected token or end of file |
| E0004 | Undefined name, including use before declaration or self-reference |
| E0005 | Duplicate binding in the same scope, including a local redeclaring a parameter |
| E0006 | Malformed decimal literal, e.g. `12x` |
| E0007 | Literal outside the signed range of its explicit width |
| E0008 | Excessive expression or function type nesting, capture count or function layout |
| E0009 | Missing constant type annotation |
| E0010 | Missing or unsupported type name or integer width |
| E0011 | Bare integer without a width |
| E0012 | Expected one signed decimal literal inside `int32(...)` or `int64(...)` |
| E0013 | Chained comparison |
| E0014 | Initializer differs from declared type |
| E0015 | Mismatched operand types |
| E0016 | Boolean used for arithmetic or ordering |
| E0017 | Non-boolean `if` condition |
| E0018 | Mismatched branch types |
| E0019 | Missing `else` |
| E0020 | `bool` used as a literal constructor |
| E0021 | Unused function |
| E0022 | Missing `->` return annotation |
| E0023 | Body differs from declared return type |
| E0024 | Direct call on a constant, parameter or computed value |
| E0025 | `start` used as a function relic |
| E0026 | Retired: functions can read earlier global constants |
| E0027, E0028 | Retired: parameters and arguments were previously unsupported |
| E0029 | Missing `: type` annotation on a parameter |
| E0030 | Duplicate parameter name |
| E0031 | Wrong number of arguments |
| E0032 | Argument differs from its parameter type |
| E0033 | Unused parameter, including `_` or `_`-prefixed names |
| E0034 | Missing `start` |
| E0035 | Wrong `start` signature |
| E0036 | Multiple `start` functions |
| E0037 | Direct call to `start` |
| E0038 | Top-level executable statement |
| E0039 | `unit` used outside a return annotation |
| E0040 | Statement or unit call in a value expression |
| E0041 | Invalid statement or trailing value in a unit body |
| E0042 | Discarded call result |
| E0043 | Impure global initializer |
| E0044 | Global evaluation limit exceeded |
| E0045 | Missing or noncallable `invoke` target |
| E0046 | Function relic used as an operator operand |
| E0047 | Empty, duplicate or unsupported capture, or missing outer binding |
| E0048 | Outer binding requires an explicit capture |
| E0049 | Capture type differs from the outer binding |
| E0050 | Unused capture |
| E0051 | Missing effect declaration |
| E0052 | Unknown effect |
| E0053 | Duplicate effect |
| E0054 | Operation requires an undeclared effect |
| E0055 | `start` lacks `expose` |
| E0056 | Binding uses the reserved name `start` |
| E0057 | `expose` without `func` |
| E0058 | Callable parameter or result on a host export |
| E0059 | `import` and `export` are reserved for future Cult modules |
| E0060 | Unknown host module, version or field |
| E0061 | Required signature or effects differ from the contract |
| E0062 | Unused requirement |

`cult fix` removes unused requirements, pure value functions and constants with pure initializers (E0062, E0021 and E0001),
including chains of unused locals. It preserves every export and its dependencies,
including referenced functions, arguments and both branches of an `if`.
An unused unit or effectful helper blocks edits. So does an unused initializer
that might call an effectful function, even in an unselected branch. Locals and parameters
must contribute to the function result or a statement even in unused functions. A parameter
read only by a dead local is unused and blocks all edits. Update the body
or change the signature and calls manually. Each closure's own captures,
parameters and locals are checked even when the closure is unused. An
unused capture blocks edits; `cult fix` never rewrites a capture list.
[Other errors also block edits](SPEC.md#compiler-limits-and-diagnostics).

## Compiler and host

| Rust module | Responsibility |
| --- | --- |
| [source](src/source.rs), [diagnostic](src/diagnostic.rs) | Source spans, typed Rust errors, codes, snippets and suggestions. |
| [lexer](src/lexer.rs) | Recognize tokens and record their positions. |
| [parser](src/parser.rs) | Build the statement and expression tree and check signed literal bounds. |
| [types](src/types.rs) | Define types, literals, function signatures and operator rules. |
| [host](src/host.rs) | Define the versioned Cult signatures and effects independently of either adapter. |
| [analysis](src/analysis.rs) | Resolve names, check types, effects and usage, and produce typed stack operations. |
| [eval](src/eval.rs) | Evaluate global initializers with bounded work and call depth. |
| [codegen](src/codegen.rs) | Encode the Wasm binary sections and instructions directly in Rust. |
| [fix](src/fix.rs) | Apply safe declaration deletions using their original spans. |
| [main](src/main.rs) | Parse CLI arguments, run the stages and handle file I/O. |
| [launcher](src/launcher.rs) | Launch or bundle the selected adapter with compiled Wasm. |

Effects are checked statically and erased from Wasm signatures.
The encoder emits `call` for direct calls and typed `call_indirect` for
`invoke`. Plain function relics are `i32` indices into a private `funcref`
table. Closures carry that index followed by inline capture values. Their
private functions take the captures first. Returning or selecting a closure
uses Wasm multi-value results. No linear memory, heap, GC or linked runtime
is needed. The encoder preserves parameter
order and groups each function's remaining locals by Wasm type. It uses
native arithmetic and signed ordering, and emits `if` blocks with a result type. The
[Node adapter](examples/run.mjs) and [Wasmi adapter](src/wasmi_adapter.rs)
implement the [host ABI](SPEC.md#webassembly-host-abi) and call `start`.
An embedding host can pass synchronous `cult_graphics_v1` methods as the
third argument to Node's `runCult` or supply a `Graphics` implementation
to the Wasmi adapter's `run`.
Node prints `int32` as a signed `Number`, `int64` as a full decimal `BigInt`
via `toString()`, and `bool` as `false` or `true`.

### Local startup sample

Linux x86-64, AMD EPYC 9V74, Rust 1.101.0 release build, Node 24.24.0,
Wasmi 2.0.6. Both launchers read the same 94-byte `hello.wasm` and print
`12` to redirected stdout (`/dev/null`). After three warmups each, a local
driver alternated 30 fresh processes per adapter, timing from before `fork`
through `wait4` with a monotonic clock and recording each child's peak RSS.

| Launcher | File size | Median wall time (range) | Median peak RSS |
| --- | ---: | ---: | ---: |
| `node host.mjs hello.wasm` | 3,833 B script + installed Node (129,068,136 B executable here) | 100.10 ms (85.81–252.34) | 38,728 KiB |
| `cult-host-wasmi hello.wasm` | 2,823,568 B executable | 2.14 ms (1.46–8.53) | 2,380 KiB |

These warm-cache measurements include process startup, loading, validation,
execution and exit. They exclude the compiler and shared library file sizes.
This tiny program says little about sustained execution speed or other machines.

## Tests

```sh
cargo fmt --check
cargo clippy --locked --offline --all-targets -- -D warnings
cargo test --locked --offline
cargo build --locked --offline
```

Run `cargo test --bin cult` for Rust-only unit tests alongside each module:
source positions and diagnostic codes, tokens and syntax, name resolution and
usage, checked operations, exact Wasm bytes and LEB128 boundaries, safe edits,
CLI routing and truncated inputs.

Run `cargo test --test cli` for [end-to-end tests](tests/cli.rs) of diagnostics,
file preservation, fixes, deterministic output and module size. The
[test adapter](tests/host.mjs) uses Node's standard WebAssembly engine to validate
modules, inspect imports and exports, verify silent instantiation and compare two calls to `start`.
The [adapter tests](tests/hosts/mod.rs) cover real execution, portable bytes,
relocation, failures and incompatible modules. Only integration tests require Node.

## Later

[BRAINSTORM.md](BRAINSTORM.md) records the explicit type rule and the roadmap.
Function relics, explicit by-value closures, host exports and typed v1
console and graphics requirements are implemented. Source modules, general imports
and mutation remain future work. Typed errors today are
compiler diagnostics. For future Cult
programs, a `Result`-like sum type
with explicit propagation could carry typed failures without repeated Go-style
`if err != nil` checks. Error values and propagation syntax remain unimplemented.

the end

# Cult

Cult compiles one source file directly to WebAssembly. Each program declares
exactly one explicitly exposed, parameterless `start` returning `unit`. The host calls that export to run the
program. Instantiation runs no code. Here [offset.cult](examples/offset.cult)
prints `40`:

```cult
const offset: int32 = int32(10);

func add(a: int32, b: int32) -> int32 effects() {
    a + b + offset
}

expose func start() -> unit effects(console) {
    const result: int32 = add(int32(10), int32(20));
    whisper(result);
}
```

**Migrating:** Replace `func main` with `expose func start` and update the host
to call `instance.exports.start()`. `main` is now an ordinary name. Move any
top-level statements into `start`. Cult code cannot call, reference or shadow
`start`. A `unit` function returns no value
and can interleave typed local constants, `whisper` and direct or indirect
`unit` calls. End each statement with `;`. An empty body is valid.

### Host exports

```cult
expose func start() -> unit effects(console) { whisper(int32(42)); }
expose func on_click() -> unit effects(console) { whisper(int32(3)); }
```

Use `expose func` to create a Wasm export under the function's exact name.
Plain functions stay private. `export` is reserved for future Cult source modules.
The host calls `instance.exports.on_click()` separately for each click.
Other than `start`, exported functions can also be called or used as typed
relics in Cult, with the same effect checks as private helpers. Parameters
and results can be `int32`, `int64` or `bool`; `unit` is also a valid result.
See [exports.cult](examples/exports.cult) and the [host ABI](SPEC.md#webassembly-host-abi).

### Effects

Write `effects()` for a pure function or `effects(console)` to allow output.
Every function, closure literal and callable type needs its own annotation
after the result, including nested signatures. Older unannotated source is rejected.
`console` is the only effect. `whisper` requires it, as does calling any
function that declares it, directly or with `invoke`. The compiler checks
unused bodies and both branches of `if`. Declaring an unused effect is valid.

```cult
func show(n: int64) -> unit effects(console) {
    whisper(n);
    const ready: bool = n >= int64(10);
    whisper(ready);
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

### Function relics

Use a helper's name as a value. The [relics example](examples/relics.cult)
selects a function at runtime, returns it, and passes it to `apply`:

```cult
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
as a value. `whisper` takes only scalars.

### Closures

The [closures example](examples/closures.cult) returns a callable that keeps
its own copy of `base` after `make_adder` returns:

```cult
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

Use stable Rust (edition 2024, Rust 1.88 or newer) and Node.js for the host
example and integration tests. The compiler has no crate dependencies.

```sh
cargo build --offline
target/debug/cult check examples/hello.cult
target/debug/cult build examples/hello.cult
node examples/run.mjs examples/hello.wasm
target/debug/cult build examples/typed.cult
node examples/run.mjs examples/typed.wasm
target/debug/cult build examples/answer.cult
node examples/run.mjs examples/answer.wasm
target/debug/cult build examples/add.cult
node examples/run.mjs examples/add.wasm
target/debug/cult build examples/calculate.cult
node examples/run.mjs examples/calculate.wasm
target/debug/cult build examples/offset.cult
node examples/run.mjs examples/offset.wasm
target/debug/cult build examples/relics.cult
node examples/run.mjs examples/relics.wasm
target/debug/cult build examples/closures.cult
node examples/run.mjs examples/closures.wasm
target/debug/cult build examples/effects.cult
node examples/run.mjs examples/effects.wasm
target/debug/cult build examples/exports.cult
node examples/run.mjs examples/exports.wasm
```

[hello.cult](examples/hello.cult) prints `12` (**76 bytes** of Wasm).
`answer.cult` prints `42` (**70 bytes**).
`add.cult` prints `30` (**79 bytes**).
`calculate.cult` and `offset.cult` each print `40` (**88 bytes** each).
`relics.cult` prints `5` (**159 bytes**). Change `choose(true)` to
`choose(false)` to print `-1`.
`closures.cult` prints `42` (**129 bytes**).
`effects.cult` prints `42` (**143 bytes**).
`exports.cult` prints `42` (**140 bytes**). The runner calls only `start`;
each separate host call to `on_click` prints `3`.
`typed.cult` prints the following (**136 bytes**). Adding one to the largest
`int64` wraps to the smallest `int64`.

```text
-9223372036854775808
true
```

The nine migrated examples differ from their previous Wasm only in the entry
export name and its length fields. Each module grew by one byte.

| Command | Effect |
| --- | --- |
| `cult check <file>` | Check the source without writing any files. |
| `cult build <file> [-o path]` | Check and emit a binary. The default path replaces the source extension with `.wasm`. |
| `cult fix <file>` | Remove eligible unused declarations in place and recheck before saving. |

Success exits with `0`, compiler or file errors with `1`, and incorrect command
syntax with `2`. A failed build leaves any previous output intact. The CLI writes
to a temporary file beside the destination and renames it on success.

## Diagnostics and fixes

For `expose func start() -> unit effects(console) { whisper(int32(1)); }` followed by an unused declaration, the compiler reports:

```text
error[E0001]: unused constant `limit`
 --> main.cult:2:11
  |
2 |     const limit: int32 = int32(10);
  |           ^^^^^
  = help: use the value in `whisper` or remove the declaration with `cult fix`
```

Locations are one-based, with columns counted in Unicode characters. Source
spans are half-open UTF-8 byte ranges. The stable diagnostic codes are:

| Code | Error |
| --- | --- |
| E0001 | Unused top-level or local constant |
| E0002 | Invalid character |
| E0003 | Unexpected token or end of file |
| E0004 | Undefined name, including use before declaration or self-reference |
| E0005 | Duplicate constant or function name in the same scope, including a local redeclaring a parameter |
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
| E0025 | `start` used as a function relic, or a function relic sent to `whisper` |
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
| E0059 | `export` is reserved for future Cult modules |

`cult fix` removes unused pure value functions and constants with pure initializers (E0021 and E0001),
including chains of unused locals. It preserves every export and its dependencies,
including referenced functions, arguments and both branches of an `if`.
An unused unit or console helper blocks edits. So does an unused initializer
that might call a console function, even in an unselected branch. Locals and parameters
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
| [analysis](src/analysis.rs) | Resolve names, check types, effects and usage, and produce typed stack operations. |
| [eval](src/eval.rs) | Evaluate global initializers with bounded work and call depth. |
| [codegen](src/codegen.rs) | Encode the Wasm binary sections and instructions directly in Rust. |
| [fix](src/fix.rs) | Apply safe declaration deletions using their original spans. |
| [main](src/main.rs) | Parse CLI arguments, run the stages and handle file I/O. |

Effects are checked statically and erased from Wasm signatures.
The encoder emits `call` for direct calls and typed `call_indirect` for
`invoke`. Plain function relics are `i32` indices into a private `funcref`
table. Closures carry that index followed by inline capture values. Their
private functions take the captures first. Returning or selecting a closure
uses Wasm multi-value results. No linear memory, heap, GC or linked runtime
is needed. The encoder preserves parameter
order and groups each function's remaining locals by Wasm type. It uses
native arithmetic and signed ordering, and emits `if` blocks with a result type. The
[Node adapter](examples/run.mjs)
implements the [host ABI](SPEC.md#webassembly-host-abi) and calls `start`.
It prints `int32` as a signed `Number`, `int64` as a full decimal `BigInt`
via `toString()`, and `bool` as `false` or `true`.

## Tests

```sh
cargo fmt --check
cargo clippy --offline --all-targets -- -D warnings
cargo test --offline
cargo build --offline
```

Run `cargo test --bin cult` for Rust-only unit tests alongside each module:
source positions and diagnostic codes, tokens and syntax, name resolution and
usage, checked operations, exact Wasm bytes and LEB128 boundaries, safe edits,
CLI routing and truncated inputs.

Run `cargo test --test cli` for [end-to-end tests](tests/cli.rs) of diagnostics,
file preservation, fixes, deterministic output and module size. The
[test adapter](tests/host.mjs) uses Node's standard WebAssembly engine to validate
modules, inspect imports and exports, verify silent instantiation and compare two calls to `start`.
`cargo test` runs both suites. Only the integration tests require Node.

## Later

[BRAINSTORM.md](BRAINSTORM.md) records the explicit type rule and the roadmap.
Function relics, explicit by-value closures and typed console effects are implemented.
Explicit host exports are implemented. Source modules, general imports
and mutation remain future work. Typed errors today are
compiler diagnostics. For future Cult
programs, a `Result`-like sum type
with explicit propagation could carry typed failures without repeated Go-style
`if err != nil` checks. Error values and propagation syntax remain unimplemented.

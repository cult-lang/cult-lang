# Cult

Cult compiles one source file directly to WebAssembly. Every constant has a
declared type, and every integer literal specifies its width. This
[example](examples/typed.cult) uses all three types:

```cult
const n: int32 = int32(12);
const large: int64 = int64(9223372036854775807);
const ready: bool = n >= int32(10);
const answer: int64 = if ready { large + int64(1) } else { int64(0) };
whisper(answer);
whisper(ready);
```

**Breaking change:** Cult has no inferred types. The old prototype's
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
```

[hello.cult](examples/hello.cult) prints `12` (**75 bytes** of Wasm).
`typed.cult` prints the following (**135 bytes**). Adding one to the largest
`int64` wraps to the smallest `int64`.

```text
-9223372036854775808
true
```

| Command | Effect |
| --- | --- |
| `cult check <file>` | Check the source without writing any files. |
| `cult build <file> [-o path]` | Check and emit a binary. The default path replaces the source extension with `.wasm`. |
| `cult fix <file>` | Remove unused declarations in place and recheck before saving. |

Success exits with `0`, compiler or file errors with `1`, and incorrect command
syntax with `2`. A failed build leaves any previous output intact. The CLI writes
to a temporary file beside the destination and renames it on success.

## Diagnostics and fixes

For `whisper(int32(1));` followed by an unused declaration, the compiler reports:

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
| E0001 | Unused constant |
| E0002 | Invalid character |
| E0003 | Unexpected token or end of file |
| E0004 | Undefined name, including use before declaration or self-reference |
| E0005 | Duplicate constant |
| E0006 | Malformed decimal literal, e.g. `12x` |
| E0007 | Literal outside the signed range of its explicit width |
| E0008 | Excessive expression nesting |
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

`cult fix` applies only to E0001. See the [unused constant rule](SPEC.md#statements-and-name-scope)
for how the compiler determines which declarations to keep.

## Compiler and host

| Rust module | Responsibility |
| --- | --- |
| [source](src/source.rs), [diagnostic](src/diagnostic.rs) | Source spans, typed Rust errors, codes, snippets and suggestions. |
| [lexer](src/lexer.rs) | Recognize tokens and record their positions. |
| [parser](src/parser.rs) | Build the statement and expression tree and check signed literal bounds. |
| [types](src/types.rs) | Define the three types, literal values and operator signatures. |
| [analysis](src/analysis.rs) | Resolve names, check types and usage, and produce typed stack operations. |
| [codegen](src/codegen.rs) | Encode the Wasm binary sections and instructions directly in Rust. |
| [fix](src/fix.rs) | Apply safe declaration deletions using their original spans. |
| [main](src/main.rs) | Parse CLI arguments, run the stages and handle file I/O. |

The encoder groups locals by Wasm type, uses native arithmetic and signed
ordering, and emits `if` blocks with a result type. The [Node adapter](examples/run.mjs)
implements the [host ABI](SPEC.md#webassembly-host-abi) and calls `main`.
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
modules, inspect imports and exports, call `main` and capture output.
`cargo test` runs both suites. Only the integration tests require Node.

## Later

[BRAINSTORM.md](BRAINSTORM.md) records the explicit type rule and possible
future milestones. Functions, loops and pointers are outside this version. Typed errors today
are compiler diagnostics. For future Cult programs, a `Result`-like sum type
with explicit propagation could carry typed failures without repeated Go-style
`if err != nil` checks. Error values and propagation syntax remain unimplemented.

# Cult

Cult compiles one flat source file to WebAssembly. The entire language in this
first version fits in [this example](examples/hello.cult) plus grouping and
unary minus:

```cult
const a = 10;
const b = a + 5;
whisper(b - 3);
```

## Try it

Use stable Rust (edition 2024, Rust 1.88 or newer) and Node.js for the host
example and integration tests. The compiler has no crate dependencies.

```sh
cargo build
target/debug/cult check examples/hello.cult
target/debug/cult build examples/hello.cult
node examples/run.mjs examples/hello.wasm
```

This prints `12`. The example module is **75 bytes**.

| Command | Effect |
| --- | --- |
| `cult check <file>` | Check the source without writing any files. |
| `cult build <file> [-o path]` | Check and emit a binary. The default path replaces the source extension with `.wasm`. |
| `cult fix <file>` | Remove unused declarations in place and recheck before saving. |

Success exits with `0`, compiler or file errors with `1`, and incorrect command
syntax with `2`. A failed build leaves any previous output intact. The CLI writes
to a temporary file beside the destination and renames it on success.

## Language

```text
file       = statement*
statement  = "const" name "=" expression ";" | "whisper" "(" expression ")" ";"
expression = operand (("+" | "-") operand)*
operand    = digits | name | "(" expression ")" | "-" operand
name       = [A-Za-z_][A-Za-z_0-9]*
digits     = [0-9]+
```

- Names are case-sensitive. `const` and `whisper` are reserved. ASCII whitespace
  separates tokens; semicolons are required. There are no comments.
- A constant is immutable and visible only after its declaration. Names must be
  unique. Every constant must contribute to a `whisper`, directly or through
  other constants. `whisper` is a statement; calls run in source order.
- All values are signed **i32**. Decimal literals must fit `-2147483648` through
  `2147483647`. Unary minus directly before a digit token supplies its sign, so
  `-2147483648` is valid and `-(2147483648)` contains an invalid positive literal.
- Binary `+` and `-` have equal precedence and associate left: `10-3-2` gives
  `5`. Unary minus binds more tightly. Arithmetic wraps modulo 2³², including
  negation: `2147483647 + 1` gives `-2147483648`, and negating `-2147483648`
  gives `-2147483648` again. The parser limits recursive nesting to 64 levels.

**Portability:** Wasm defines `i32` and `i64` as exactly 32 and 64 bits on
every architecture. The engine implements those semantics even when a processor
needs several instructions. Cult starts with `i32`; every value also fits
exactly in a JavaScript `Number`. The JavaScript Wasm API uses `BigInt` for `i64`.

## Diagnostics and fixes

For `whisper(1);` followed by an unused declaration, the compiler reports:

```text
error[E0001]: unused constant `limit`
 --> main.cult:2:11
  |
2 |     const limit = 10;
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
| E0007 | Literal outside the signed i32 range |
| E0008 | Excessive expression nesting |

`cult fix` applies only to E0001. All current initializers are pure and cannot
trap. Starting from each `whisper`, the compiler follows dependencies backwards.
It removes entire unused chains in one pass, preserves shared dependencies and
leaves every `whisper` in place. Running it again makes no edits. Any other
error blocks fixing, including attempts to put `whisper` in an initializer.

## Compiler and host

| Rust module | Responsibility |
| --- | --- |
| [source](src/source.rs), [diagnostic](src/diagnostic.rs) | Source spans, typed Rust errors, codes, snippets and suggestions. |
| [lexer](src/lexer.rs) | Recognize tokens and record their positions. |
| [parser](src/parser.rs) | Build the statement and expression tree and check signed literal bounds. |
| [analysis](src/analysis.rs) | Resolve names to local indices, check usage and produce checked i32 stack operations. |
| [codegen](src/codegen.rs) | Encode the Wasm binary sections and instructions directly in Rust. |
| [fix](src/fix.rs) | Apply safe declaration deletions using their original spans. |
| [main](src/main.rs) | Parse CLI arguments, run the stages and handle file I/O. |

Every module imports `env.whisper: (i32) -> ()` and exports `main: () -> ()`.
The host supplies the import and calls `main` after instantiation. See the
[Node example](examples/run.mjs). The guest uses one `i32` local per constant,
`i32.add` and `i32.sub`. It has no linear memory, heap, GC or linked runtime.

## Tests

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build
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

[BRAINSTORM.md](BRAINSTORM.md) describes possible future milestones. Functions,
additional types and control flow are outside this version. Typed errors today
are compiler diagnostics. For future Cult programs, a `Result`-like sum type
with explicit propagation could carry typed failures without repeated Go-style
`if err != nil` checks. Error values and propagation syntax remain unimplemented.

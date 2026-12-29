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

## Language

```text
file        = statement*
statement   = "const" name ":" type "=" expression ";"
            | "whisper" "(" expression ")" ";"
type        = "int32" | "int64" | "bool"
expression  = sum (comparison sum)?
comparison  = "==" | "!=" | "<" | "<=" | ">" | ">="
sum         = operand (("+" | "-") operand)*
operand     = integer | "true" | "false" | name | "(" expression ")" | "-" operand
            | "if" expression "{" expression "}" "else" "{" expression "}"
integer     = ("int32" | "int64") "(" "-"? digits ")"
name        = [A-Za-z_][A-Za-z_0-9]*
digits      = [0-9]+
```

- Names are case-sensitive. `const`, `whisper`, `int32`, `int64`, `bool`, `true`,
  `false`, `if` and `else` are reserved. ASCII whitespace separates tokens;
  semicolons end statements. There are no comments.
- A constant is immutable and visible only after its declaration. Names must be
  unique. Every constant must contribute to a `whisper`, directly or through
  other constants. `whisper` is a statement; calls run in source order.
- Type names have no aliases. Initializers must match their declared types
  exactly. There are no casts or implicit conversions, even between integer widths.

| Type | Literal examples | Range |
| --- | --- | --- |
| `int32` | `int32(0)`, `int32(-7)` | −2147483648 through 2147483647 |
| `int64` | `int64(123)`, `int64(-9223372036854775808)` | −9223372036854775808 through 9223372036854775807 |
| `bool` | `true`, `false` | Exactly these two values |

`int32(...)` and `int64(...)` enclose one decimal literal with an optional
minus sign. `int64(n)`, `int32(1 + 2)` and `int64(int32(1))` are errors.
The sign inside the parentheses counts toward the literal's value:
`int32(-2147483648)` is valid; `-int32(2147483648)` exceeds the literal range.

### Expressions

From tightest to loosest:

1. Grouping and unary `-`. Negation requires an integer.
2. Binary `+` and `-` take two integers of the same width and keep that width.
   They associate left: `int32(10) - int32(3) - int32(2)` gives `5`. Arithmetic,
   including negation, wraps modulo 2³² or 2⁶⁴.
3. Comparisons produce `bool`. `==` and `!=` require matching types, including
   `bool`. `<`, `<=`, `>` and `>=` compare signed integers of the same width.
   Chaining comparisons is an error. Use grouping to compare results, for
   example `(a < b) == (c >= d)`.

An `if` expression can appear anywhere an operand can. The condition must
be `bool`. Both branches are mandatory, each contains one expression without
a semicolon, and their types must match. Both are checked; only the selected
branch runs. Recursive nesting is limited to 64 levels.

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

`cult fix` applies only to E0001. All current initializers are pure and cannot
trap. Starting from each `whisper`, the compiler follows dependencies backwards
through conditions and both branches, even when the condition is a literal.
It removes entire unused chains in one pass, preserves shared dependencies and
leaves every `whisper` in place. Running it again makes no edits. Any other
error blocks fixing, including attempts to put `whisper` in an initializer.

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

Every module exports `main: () -> ()`. The host supplies only the output
functions used by the program and calls `main` after instantiation. Imports
appear once each in first-use order. An empty program needs no imports.

| Cult output | Wasm import | [Node adapter](examples/run.mjs) |
| --- | --- | --- |
| `int32` | `env.whisper: (i32) -> ()` | Prints the signed `Number` |
| `int64` | `env.whisper_int64: (i64) -> ()` | Prints the full decimal `BigInt` via `toString()` |
| `bool` | `env.whisper_bool: (i32) -> ()` | Prints `false` for `0`, `true` for `1` |

Wasm `i32` and `i64` have the same widths on every architecture. The encoder
groups locals by Wasm type, uses native arithmetic and signed ordering, and
emits `if` blocks with a result type. `bool` stays distinct in Cult and uses
canonical `i32` zero or one in Wasm. The guest has no linear memory, heap,
GC or linked runtime.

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

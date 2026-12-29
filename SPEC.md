# Cult language specification · 0.1.0

This initial draft describes the language implemented by Cult 0.1.0. The last
two sections describe the current compiler and WebAssembly host interface.
See [BRAINSTORM.md](BRAINSTORM.md) for proposals, including aggregate types,
typed pointers and function parameters. Those features are outside this version.

An **expression** evaluates to a **relic** (a typed value). A `const` binds a
name to a relic, and `whisper` sends one to the host. For example, this valid
program sends the `int32` value −2147483648 followed by the `bool` value `true`:

```cult
const limit: int32 = int32(2147483647);
const next: int32 = limit + int32(1);
const wrapped: bool = next < limit;
whisper(if wrapped { next } else { limit });
whisper(wrapped);
```

## Source and grammar

A program is one UTF-8 file. An empty file is valid. Space, horizontal tab,
line feed, carriage return and form feed are ignored between tokens. Newlines
have no special meaning. Only `const` and `whisper` end in `;`. There are
no comments.

The lexer reads each maximal run of ASCII letters, digits and underscores as
one word. A word starting with a digit must consist entirely of digits.
Names are case-sensitive. The exact words `const`, `whisper`, `if`, `else`,
`int32`, `int64`, `bool`, `true` and `false` are reserved. `relic` and `fn`
are ordinary names. `func` introduces a function at the start of a statement and
is an ordinary name elsewhere. The punctuation and operators below are
exhaustive. The arrow `->` and two-character comparisons are single tokens
with no intervening whitespace. A lone `!` is invalid.

In the grammar, quotes mark tokens, `|` separates alternatives, `?` means
optional, `*` means zero or more and `+` means one or more. Brackets denote
ASCII character classes. `name` excludes the reserved words.

```text
file        = statement*
statement   = "const" name ":" type "=" expression ";"
            | "func" name "(" ")" "->" type "{" expression "}"
            | "whisper" "(" expression ")" ";"
type        = "int32" | "int64" | "bool"
expression  = sum (comparison sum)?
comparison  = "==" | "!=" | "<" | "<=" | ">" | ">="
sum         = operand (("+" | "-") operand)*
operand     = integer | "true" | "false" | name | name "(" ")"
            | "(" expression ")" | "-" operand
            | "if" expression "{" expression "}" "else" "{" expression "}"
integer     = ("int32" | "int64") "(" "-"? digits ")"
name        = [A-Za-z_][A-Za-z_0-9]*
digits      = [0-9]+
```

## Types and literals

Cult never infers a declaration's type or an integer literal's width. Both
must be explicit, even in a typed initializer or function body. There are
no type aliases, casts or implicit conversions.

| Type | Literal examples | Values |
| --- | --- | --- |
| `int32` | `int32(0)`, `int32(-7)` | −2147483648 through 2147483647 |
| `int64` | `int64(123)`, `int64(-9223372036854775808)` | −9223372036854775808 through 9223372036854775807 |
| `bool` | `true`, `false` | Exactly these two values |

`true` and `false` are the only boolean literals. `bool` is a type name
and cannot be used as a constructor.

The parentheses of an integer literal contain only an optional minus sign
and one sequence of decimal digits. Leading zeros are allowed. The signed
literal must fit its width before any arithmetic takes place. For example,
`int32(-2147483648)` is valid. In `-int32(2147483648)` the positive literal
is already out of range before unary negation.

## Statements and name scope

Constants and functions share a single file scope. Every declaration must
have a unique name. A name becomes visible only after its entire declaration.
Self-reference, forward references, recursion and reassignment are errors.
Top-level statements execute in source order.

- `const` evaluates its initializer once and binds the resulting relic to
  an immutable name. Its type must exactly match the annotation.
- `func` declares a parameterless function. A declaration does not execute
  its body. The body must be one expression whose type exactly matches the
  explicit return type after `->`. Neither the expression nor the declaration
  takes a semicolon. All bodies are type-checked, including unused ones.
  A body may call earlier functions but cannot read top-level constants,
  declare local bindings, perform output or mutate state.
- `whisper` evaluates one expression of any supported type and sends its
  result to the host once. It is a statement and cannot occur in an expression.

**Unused constants and functions are errors.** Start with every constant
read and every function called by `whisper` expressions. Include the reads
and calls in each such constant's initializer or function's body, and repeat
until no more names are added. Count the condition and both branches of
every `if`, even with a literal condition. Every declaration must be in this
set, including names beginning with `_`.

For example, this program is invalid. Both `a` and `b` are unused because
the reference to `a` occurs only in the initializer of unused `b`:

```cult
const a: bool = true;
const b: bool = a;
whisper(false);
```

## Expressions

Expressions are pure. A bare name evaluates to the relic bound to a constant.
A call must name an earlier function followed by empty
parentheses. Each call evaluates the body and produces its result with the
declared return type. Calls are operands in constant initializers, `whisper`
expressions and function bodies. Functions cannot be used as values.

```cult
func answer() -> int32 { int32(42) }
whisper(answer());
```

Parentheses group expressions. Binary operands evaluate left to right.
Operator precedence, from tightest to loosest:

1. Unary `-` negates an integer and preserves its width.
2. Binary `+` and `-` add and subtract integers of the same width, preserving
   that width. They associate left: `int32(10) - int32(3) - int32(2)` gives 5.
3. Comparisons produce `bool`. `==` and `!=` test equality and inequality
   for operands of the same type, including `bool`. `<`, `<=`, `>` and `>=`
   compare signed integers of the same width. Comparisons cannot chain.
   Grouping allows a comparison result as an operand, as in `(true != false) == true`.

Arithmetic, including negation, wraps modulo 2³² or 2⁶⁴, interpreted in the
signed range of the result type. Negating the minimum integer returns that
same integer.

An `if` expression can appear anywhere an operand can. Its condition must
have type `bool`. Both branches are required. Each contains exactly one
expression without a semicolon. Both are checked and must have the same type,
which is the type of the `if`. At runtime, evaluate the condition first, then
evaluate and return only the selected branch: the first for `true`, the
`else` branch for `false`.

More invalid programs, each checked separately:

| Source | Reason |
| --- | --- |
| `const n = int32(1); whisper(n);` | Missing declaration type (E0009) |
| `const n: int32 = 1; whisper(n);` | Missing literal width (E0011) |
| `whisper(int64(int32(1)));` | An expression inside an integer literal (E0012) |
| `whisper(int32(1) + int64(2));` | Different operand widths (E0015) |
| `whisper(if true { int64(1) } else { false });` | Different branch types (E0018) |

## Compiler limits and diagnostics

The 0.1.0 parser allows 64 levels of recursive expression nesting (E0008).
Grouping, unary negation and entering an `if` condition or branch each add
one level. A flat chain of additions or subtractions adds none.

The compiler tokenizes the file, parses it, then checks names and types.
It stops at the first error in these stages. On success it reports all
unused constants (E0001) and functions (E0021) in declaration order. Source
diagnostics go to standard error with a stable [error code](README.md#diagnostics-and-fixes),
one-based line and character column, highlighted source and help.

- `cult check <file>` checks without writing files.
- `cult build <file> [-o path]` checks before emitting Wasm. By default it
  replaces the input extension with `.wasm`. It refuses to overwrite the
  source. Failure preserves prior output.
- `cult fix <file>` handles only E0001 and E0021. It removes unused chains
  in one pass, preserves shared dependencies and all `whisper` statements, and
  rechecks before saving in place. Other errors block edits. Running it
  again leaves the file unchanged.

See the [CLI guide](README.md#try-it) for usage examples and exit codes.

## WebAssembly host ABI

The only export is `main: () -> ()`. Instantiation produces no output.
The host calls `main` to execute the file. Each output type used by `whisper`
requires one import, ordered by first use. An empty program has no imports.

| Cult type | Wasm representation | Host import |
| --- | --- | --- |
| `int32` | `i32` | `env.whisper: (i32) -> ()` |
| `int64` | `i64` | `env.whisper_int64: (i64) -> ()` |
| `bool` | `i32`: `0` for `false`, `1` for `true` | `env.whisper_bool: (i32) -> ()` |

Relics use these representations directly. Constants use Wasm locals in
`main`. Each source function is private, takes no parameters and returns
one Wasm value of the indicated representation. Calls use direct `call`
instructions. Even a source function named `main` is private. The
module needs no linear memory, heap, garbage collector or linked runtime.
The host controls output formatting; see the [Node example](examples/run.mjs).

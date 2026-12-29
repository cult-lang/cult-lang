# Cult language specification · 0.1.0

This initial draft describes the language implemented by Cult 0.1.0. The last
two sections describe the current compiler and WebAssembly host interface.
See [BRAINSTORM.md](BRAINSTORM.md) for proposals, including aggregate types,
typed pointers and function relics. Those features are outside this version.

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
statement   = constant
            | "func" name "(" parameters? ")" "->" type block
            | "whisper" "(" expression ")" ";"
constant    = "const" name ":" type "=" expression ";"
block       = "{" constant* expression "}"
parameters  = parameter ("," parameter)*
parameter   = name ":" type
arguments   = expression ("," expression)*
type        = "int32" | "int64" | "bool"
expression  = sum (comparison sum)?
comparison  = "==" | "!=" | "<" | "<=" | ">" | ">="
sum         = operand (("+" | "-") operand)*
operand     = integer | "true" | "false" | name | name "(" arguments? ")"
            | "(" expression ")" | "-" operand
            | block | "if" expression block "else" block
integer     = ("int32" | "int64") "(" "-"? digits ")"
name        = [A-Za-z_][A-Za-z_0-9]*
digits      = [0-9]+
```

## Types and literals

Cult never infers a declaration's type or an integer literal's width. Both
must be explicit, even in a typed initializer, function body or argument.
There are no type aliases, casts or implicit conversions.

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

Top-level constants and functions share a single file scope. Each name in
that scope must be unique and is visible only after the entire declaration.
Self-reference, forward references, recursion and reassignment are errors.
Top-level statements execute in source order.

- `const` evaluates its initializer once and binds the resulting relic to
  an immutable name. Its type must exactly match the annotation.
- `func` declares a function with zero or more named, explicitly typed
  parameters. A declaration does not execute its body. The body is a block
  whose result type must exactly match the explicit return type after `->`.
  No semicolon follows the closing brace. All bodies are type-checked,
  including unused ones. Functions can call earlier functions but cannot
  read top-level constants, even in a nested block or a call argument.
- `whisper` evaluates one expression of any supported type and sends its
  result to the host once. It is a statement and cannot occur in an expression.

### Blocks and lexical scope

Function bodies, both arms of an `if` and explicit block operands share the
same grammar. A block evaluates zero or more typed `const` declarations in
order, then exactly one **final expression**. Each declaration ends in `;`.
The final expression is mandatory and has no semicolon. Its value and type
are the block's value and type. No other statements are allowed in a block.

Every block introduces a lexical scope. Each immutable parameter belongs to
the outermost block of its function. Names must be unique within a scope:
a local cannot redeclare a parameter in that block. A local becomes visible
after its declaration and goes out of scope at the closing brace. Each
branch has a separate scope.

Resolve reads and call targets from the innermost scope outward. A child
scope may shadow an enclosing binding, including a parameter or earlier
top-level declaration. A shadowing initializer can still refer to the outer
binding, subject to the rule against reading top-level constants in functions.
Calling a constant or parameter is an error even when it hides a function.

```cult
func adjust(x: int32) -> int32 {
    const delta: int32 = { const x: int32 = x + int32(1); x };
    delta - x
}
whisper(adjust(int32(5)));
```

This prints `1`. The inner initializer reads parameter `x`, the block returns
the new `x` (6), and the subtraction reads the parameter again.

### Strict usage

**Unused constants, functions and parameters are errors.** Start at the
expressions passed to `whisper`. Follow each constant read to its initializer
and each call to the function result, repeating transitively. Count all
arguments, conditions and both arms of each reached `if`, even with a
literal condition. For a block, start at its final expression. Follow a
local initializer only when its binding is reached. Reads and calls in dead
declarations alone never count. There is no exemption for `_` or `_` prefixes.

Additionally, check each function's parameters and locals relative to its
own result, even if the function is unused. This check cannot make another
function live. A parameter read only by an unused local is itself unused.

For example, this program is invalid. Both `a` and `b` are unused because
the reference to `a` occurs only in the initializer of unused `b`:

```cult
const a: bool = true;
const b: bool = a;
whisper(false);
```

## Expressions

Expressions are pure. A bare name reads a constant or parameter. A call
must name an earlier function. Functions cannot be used as values.
Function declarations and calls require parentheses, including `()` for zero
parameters or arguments. Separate items with commas. Trailing commas are
invalid.

Each call must supply exactly one expression per parameter in declaration
order. Each expression must have the exact Cult type of its parameter.
Check every call, including calls in unused bodies and unselected branches.
Evaluate the arguments once each, left to right, in the caller's scope.
Bind their values to the corresponding parameters for this call, then
evaluate the body and return its result. Calls are operands anywhere an
expression is allowed, including inside other arguments.

```cult
func add(a: int32, b: int32) -> int32 { a + b }
func answer() -> int32 { add(int32(40), int32(2)) }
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
have type `bool`. Both branch blocks are required. Their declarations and
results are checked, and the blocks must have the same result type,
which is the type of the `if`. At runtime, evaluate the condition first, then
evaluate and return only the selected branch: the first for `true`, the
`else` branch for `false`.

More invalid programs, each checked separately:

| Source | Reason |
| --- | --- |
| `whisper({ const x: bool = true; });` | Missing final expression (E0003) |
| `whisper(if true { const x: bool = true; x } else { x });` | Out-of-scope read (E0004) |
| `func f(x: bool) -> bool { const x: bool = true; x }` | Duplicate in the parameter scope (E0005) |
| `const n = int32(1); whisper(n);` | Missing declaration type (E0009) |
| `const n: int32 = 1; whisper(n);` | Missing literal width (E0011) |
| `whisper(int64(int32(1)));` | An expression inside an integer literal (E0012) |
| `whisper(int32(1) + int64(2));` | Different operand widths (E0015) |
| `whisper(if true { int64(1) } else { false });` | Different branch types (E0018) |
| `func f(x) -> bool { x }` | Missing parameter annotation (E0029) |
| `func f(x: bool, x: bool) -> bool { x }` | Duplicate parameter (E0030) |
| `func f(x: bool) -> bool { x } whisper(f());` | Wrong argument count (E0031) |
| `func f(x: bool) -> bool { x } whisper(f(int32(1)));` | Wrong argument type (E0032) |
| `func f(_x: bool) -> bool { true } whisper(f(false));` | Unused parameter (E0033) |

## Compiler limits and diagnostics

The 0.1.0 parser allows 64 levels of recursive expression nesting (E0008).
Grouping, unary negation, entering a call argument, an explicit block operand
or an `if` condition or branch each add one level. A function body starts at
depth zero. All initializers and the final expression in a block share its
depth. Sibling arguments have the same depth. A flat chain of additions or
subtractions adds none.

The compiler tokenizes the file, parses it, then checks names and types.
It stops at the first error in these stages. On success it reports all
unused constants (E0001), functions (E0021) and parameters (E0033) in
declaration order. Source diagnostics go to standard error with a stable
[error code](README.md#diagnostics-and-fixes),
one-based line and character column, highlighted source and help.

- `cult check <file>` checks without writing files.
- `cult build <file> [-o path]` checks before emitting Wasm. By default it
  replaces the input extension with `.wasm`. It refuses to overwrite the
  source. Failure preserves prior output.
- `cult fix <file>` handles only E0001 and E0021. It removes unused chains
  in one pass, including local constants. Deleting an enclosing declaration
  also removes all declarations inside it. The compiler preserves shared
  dependencies and all `whisper` statements and rechecks before saving in
  place. Other errors, including any unused parameter, block all edits.
  It never changes signatures or adds or removes arguments. Running it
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

Relics use these representations directly. Constants use Wasm locals in the
enclosing function, or in `main` for top-level code. Each source function is
private and returns one Wasm value. Parameters occupy the first local indices
in declaration order, starting at zero. Remaining locals are grouped by Wasm
type (`i32`, then `i64`) with distinct slots for shadowed bindings.
Functions with identical ordered Wasm parameter and result types share a
type entry. This does not change the distinction
between `bool` and `int32` in Cult. Calls use direct `call`
instructions. Even a source function named `main` is private. The
module needs no linear memory, heap, garbage collector or linked runtime.
The host controls output formatting; see the [Node example](examples/run.mjs).

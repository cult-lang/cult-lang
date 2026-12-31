# Cult language specification · 0.1.0

This initial draft describes the language implemented by Cult 0.1.0. The last
two sections describe the current compiler and WebAssembly host interface.
See [BRAINSTORM.md](BRAINSTORM.md) for proposals, including aggregate types
and typed pointers. Those features are outside this version.

An **expression** evaluates to a **relic** (a typed value). A `const` binds a
name to a relic. A `require func` binds a typed host function. This
program sends the `int32` value −2147483648 followed by the `bool` value `true`:

```cult
require func whisper(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;
require func flag(b: bool) -> unit effects(console) from cult_console_v1.whisper_bool;

const limit: int32 = int32(2147483647);
const next: int32 = limit + int32(1);
const wrapped: bool = next < limit;
expose func start() -> unit effects(console) {
    whisper(if wrapped { next } else { limit });
    flag(wrapped);
}
```

## Source and grammar

A program is one UTF-8 file with exactly one `expose func start() -> unit`
declaration. The effects annotation is mandatory, even for an empty entry:
`expose func start() -> unit effects() {}`. Space, horizontal tab,
line feed, carriage return and form feed are ignored between tokens. Newlines
have no special meaning. Constants and call statements end in `;`. There are
no comments.

The lexer reads each maximal run of ASCII letters, digits and underscores as
one word. A word starting with a digit must consist entirely of digits.
Names are case-sensitive. The exact words `const`, `expose`, `require`, `import`, `export`, `invoke`, `closure`, `if`, `else`,
`int32`, `int64`, `bool`, `unit`, `true` and `false` are reserved. `whisper`, `relic` and `fn`
are ordinary names. `func` introduces a function at the start of a file-scope declaration
or a function type in an annotation, and follows the capture list in a closure.
Elsewhere it is an ordinary name. `from`, `effects`, `console` and `graphics` are contextual names.
The punctuation and operators below are
exhaustive. The arrow `->` and two-character comparisons are single tokens
with no intervening whitespace. A lone `!` is invalid.

In the grammar, quotes mark tokens, `|` separates alternatives, `?` means
optional, `*` means zero or more and `+` means one or more. Brackets denote
ASCII character classes. `name` excludes the reserved words.

```text
file        = declaration+
declaration = constant
            | "expose"? "func" name "(" parameters? ")" "->" definition
            | "require" "func" name "(" parameters? ")" "->" (type | "unit") effects "from" name "." name ";"
definition  = type effects block | "unit" effects body
effects     = "effects" "(" (effect ("," effect)*)? ")"
effect      = "console" | "graphics"
body        = "{" statement* "}"
statement   = constant
            | name "(" arguments? ")" ";"
            | "invoke" "(" expression ("," expression)* ")" ";"
constant    = "const" name ":" type "=" expression ";"
block       = "{" constant* expression "}"
parameters  = parameter ("," parameter)*
parameter   = name ":" type
arguments   = expression ("," expression)*
type        = component | "closure" "(" component ("," component)* ")" function
component   = "int32" | "int64" | "bool" | function
function    = "func" "(" types? ")" "->" (type | "unit") effects
capture     = name ":" component
types       = type ("," type)*
expression  = sum (comparison sum)?
comparison  = "==" | "!=" | "<" | "<=" | ">" | ">="
sum         = operand (("+" | "-") operand)*
operand     = integer | "true" | "false" | name | name "(" arguments? ")"
            | "invoke" "(" expression ("," expression)* ")"
            | "closure" "(" capture ("," capture)* ")" "func" "(" parameters? ")" "->" definition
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
| `func(T1, ..., Tn) -> R effects()` | A pure function name, e.g. `add` | Noncapturing functions of that signature |
| `closure(C1, ..., Cm) func(T1, ..., Tn) -> R effects()` | See [Closures](#closures) | Pure callable with an ordered inline environment |

`true` and `false` are the only boolean literals. `bool` is a type name
and cannot be used as a constructor.

`unit` declares that a function or closure has no result. It has no literal
and cannot be a constant type, parameter type or expression value.

### Effects

Every declaration of a function, closure literal and callable type ends its
signature with `effects()` (pure), `effects(console)`, `effects(graphics)` or
`effects(console, graphics)`. The order of names is immaterial:
`effects(graphics, console)` denotes the same set. Annotations are mandatory
on `start`, requirements and every nested signature. Missing annotations (E0051), unknown effects
(E0052) and duplicate effects (E0053) are errors. Nothing is inferred.

The declared set is an upper bound. At each
direct call the enclosing body must declare every effect of the callee;
`invoke` applies the same check to the target's static signature (E0054).
This propagates requirements through any chain of calls. Declaring an unused
effect is valid and still constrains callers. Check all bodies, initializers,
arguments and both branches, regardless of reachability. Each closure body
uses its own declaration, independent of where the closure is created.

All effects must match exactly in structural type comparisons, including
nested parameters, results and captures. There is no widening or narrowing.
For example, `func() -> func() -> unit effects(console) effects()` is a pure
factory returning a console helper. Constructing, copying or passing that
helper is pure. A global initializer may store it, but all calls evaluated
in a global initializer must return values and declare `effects()` (E0043).
This restriction also applies in unselected branches.

### Function relics

The type `func(int32, int32) -> int32 effects()` describes a pure function accepting
two `int32` values and returning one `int32`. Write only types inside the
parentheses of a function type. The ordered parameter types and the result
must match **exactly**, recursively. Parameter names play no role. Parameters
and results can themselves be function types. For example, `func() -> func(bool) -> int64 effects() effects()`
takes no arguments and returns a function that takes one `bool`.

An earlier helper's bare name denotes the function itself. Reading it
does not execute its body. Bind, pass, return or select these values using the
same rules as other relics. A `unit` helper can be a relic; call it with
`invoke(target, args...);` as a statement. `start` cannot be referenced or
called by Cult code. There are no recursive types.
Operators, including equality, require scalar operands.

The parentheses of an integer literal contain only an optional minus sign
and one sequence of decimal digits. Leading zeros are allowed. The signed
literal must fit its width before any arithmetic takes place. For example,
`int32(-2147483648)` is valid. In `-int32(2147483648)` the positive literal
is already out of range before unary negation.

### Closures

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

This prints `42`. Creating a closure copies each listed binding by value in
written order. The body runs when invoked. Each evaluation produces an
independent value that can outlive the creating call. Use `invoke` with only
the ordinary arguments. Closures can be constants, parameters, results and
`if` values. Their types must agree on every capture type in order, every
parameter type in order, the result type and effects. Names, captured values and body
identity play no part in type equality. A plain `func` has no environment.

- List at least one capture. Each name must resolve to the nearest visible
  local constant, parameter or capture of the enclosing body, with exactly
  the declared type. Only scalars and plain `func` values can be captured.
  A captured function may itself take or return closures. Capturing an
  entire closure or taking a reference is unsupported.
- Captures, ordinary parameters and outermost body locals share a scope.
  Names must be unique there. Child blocks may shadow them. An outer local
  or parameter cannot be read across a closure boundary without an explicit
  capture, even if it shadows a global. A nested closure must capture such a
  value through each intervening closure.
- Earlier file-scope constants and helper functions are available directly
  and cannot be listed as captures. A local binding of a plain function
  value can be captured and called with `invoke`.

## Statements and name scope

Top-level constants, functions and requirements share a single file scope. Each name in
that scope must be unique and is visible only after the entire declaration.
Self-reference, forward references, recursion and reassignment are errors.
Only declarations may appear at file scope. Move top-level calls
into `expose func start() -> unit effects(console) { ... }`. The host alone can
call `start`. It takes no parameters and returns no value. There is no
implicit entry point or initialization code.

`start` is reserved for the entry function, which must be explicitly exposed.
No requirement, constant, local, parameter or closure capture can use that name, even
before the entry declaration. To migrate, change `func main` to `expose func start`
and update the host call. `main` now follows ordinary name and usage rules.

`expose func` makes a file-scope function callable by the Wasm host. Plain
`func` declarations are private. `import` and `export` are reserved for
future Cult source modules. Both are errors today (E0059).

`require func` declares a local name for an exact [Cult Host Interface v1](#webassembly-host-abi)
module and field. Parameter names document the signature and must be distinct;
there is no body in which to use them. The ordered parameter types, result
and effects must match the contract exactly (E0061). Unknown modules,
versions and fields are errors (E0060). No implicit bindings or overloads
exist. A call to undeclared `whisper` is an ordinary undefined call (E0004).

Any number of distinct names may bind the same host function. Each name is
checked independently for usage. Required functions follow the same direct
call, shadowing and function relic rules as earlier helpers. They are
available inside closures by name. A requirement itself executes nothing.

Except for `start`, exposed functions follow the
same declaration order, direct call, relic, effect and compile-time evaluation
rules as private functions. Only the public signature is subject to the
[host ABI](#webassembly-host-abi) restrictions.

`const` evaluates its initializer once per declaration execution and binds
an immutable value of the exact annotated type. The compiler evaluates
each **global** constant once, in source order, using the checked pure
operations. Global initializers support the full expression grammar,
including earlier globals, function references, pure direct calls, pure `invoke`,
local blocks, closures and `if`. A callable global stores the selected function's
identity and any captured components in the compiler. A scalar produced by
`invoke` is folded like any other scalar.
Both arms are checked; only the selected arm is evaluated. The same signed
wrapping rules apply at compile time and runtime. Functions may read earlier
globals directly. No capture or runtime storage is needed.

`func` declares zero or more named, explicitly typed parameters and an explicit
return type. No semicolon follows the closing brace. Every body is checked,
including unused ones.

- A value-returning function or closure has a block with a final expression
  of the declared type. A value-producing call cannot stand alone as a statement.
- A `unit` body executes zero or more statements in order. It can interleave
  typed local `const` declarations and direct or indirect
  `unit` calls. A call completes before the next statement.
  There is no trailing result expression.
- A unit call cannot appear in an expression,
  including any initializer, argument or `if` arm.

### Blocks and lexical scope

Value-returning bodies, both arms of an `if` and explicit block operands share the
same grammar. A block evaluates zero or more typed `const` declarations in
order, then exactly one **final expression**. Each declaration ends in `;`.
The final expression is mandatory and has no semicolon. Its value and type
are the block's value and type. No other statements are allowed in a block.

Every block and unit body introduces a lexical scope. Each immutable parameter belongs to
the outermost block of its function. Names must be unique within a scope:
a local cannot redeclare a parameter in that block. A local becomes visible
after its declaration and goes out of scope at the closing brace. Each
branch has a separate scope.

Resolve reads and call targets from the innermost scope outward. A child
scope may shadow an enclosing binding, including a parameter or earlier
top-level declaration. A shadowing initializer can still refer to the outer
binding, including a global constant.
Directly calling a constant or parameter is an error even when it hides a function.
Use `invoke` if that binding has a function type.

```cult
require func whisper(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;

func adjust(x: int32) -> int32 effects() {
    const delta: int32 = { const x: int32 = x + int32(1); x };
    delta - x
}
expose func start() -> unit effects(console) { whisper(adjust(int32(5))); }
```

This prints `1`. The inner initializer reads parameter `x`, the block returns
the new `x` (6), and the subtraction reads the parameter again.

### Strict usage

**Unused requirements, constants, functions, parameters and captures are errors.** Begin at
every exported function, including `start`, even without any Cult references.
In each reached unit function follow every unit call, including its
arguments. Follow each constant read to its initializer
and each call **or function reference** to the function body, repeating
transitively. Follow the target and arguments of `invoke`. A reference counts
when stored in a live binding, passed or returned. Count all
arguments, conditions and both arms of each reached `if`, even with a
literal condition. For a block, start at its final expression. Follow a
local initializer only when its binding is reached. Reads and calls in dead
declarations alone never count. There is no exemption for `_` or `_` prefixes.

A reached closure expression uses its listed outer bindings and the dependencies
of its body result or statements. Additionally, check each function's and closure's parameters,
captures and locals relative to its own result or call statements, even if
unused. This independent check cannot make an enclosing binding, a global
or another function live. A parameter or capture read only by an unused
local is itself unused.

For example, this program is invalid. Both `a` and `b` are unused because
the reference to `a` occurs only in the initializer of unused `b`:

```cult
const a: bool = true;
const b: bool = a;
expose func start() -> unit effects() {}
```

## Expressions

A bare name reads a constant, parameter, capture, helper or required function.
A direct expression call `f(args)` must name an earlier value-returning function.
Function declarations and calls require parentheses, including `()` for zero
parameters or arguments. Separate items with commas. Trailing commas are
invalid.

Each call must supply exactly one expression per parameter in declaration
order. Each expression must have the exact Cult type of its parameter.
Check every call, including calls in unused bodies and unselected branches.
For a function relic, use `invoke(target, args...)`. The target can be any
expression with a function type, including a name, block, `if`, direct call
or another `invoke`. For zero arguments use `invoke(target)`. Evaluate the
target once, then the arguments once each, left to right, in the caller's scope.
Direct calls use the same argument order. Arity and argument positions exclude the target.
Bind their values to the corresponding parameters for this call, then
evaluate the body. Value-producing calls can appear in expressions, including
inside other arguments, subject to the enclosing effect bound.

```cult
require func whisper(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;

func add(a: int32, b: int32) -> int32 effects() { a + b }
func subtract(a: int32, b: int32) -> int32 effects() { a - b }
func choose(condition: bool) -> func(int32, int32) -> int32 effects() effects() {
    if condition { add } else { subtract }
}
const operation: func(int32, int32) -> int32 effects() = choose(true);
const answer: int32 = invoke(operation, int32(40), int32(2));
expose func start() -> unit effects(console) {
    whisper(answer);
    whisper(invoke(choose(false), int32(40), int32(2)));
}
```

Parentheses group expressions. Binary operands evaluate left to right.
Operator precedence, from tightest to loosest:

1. Unary `-` negates an integer and preserves its width.
2. Binary `+` and `-` add and subtract integers of the same width, preserving
   that width. They associate left: `int32(10) - int32(3) - int32(2)` gives 5.
3. Comparisons produce `bool`. `==` and `!=` test equality and inequality
   for operands of the same scalar type, including `bool`. `<`, `<=`, `>` and `>=`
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

Invalid examples, each checked separately. Where `whisper` is called below,
prepend `require func whisper(n: bool) -> unit effects(console) from cult_console_v1.whisper_bool;`.
The first table shows statements
inside `expose func start() -> unit effects(console) { ... }`.

| Source | Reason |
| --- | --- |
| `whisper({ const x: bool = true; });` | Missing final expression (E0003) |
| `whisper(if true { const x: bool = true; x } else { x });` | Out-of-scope read (E0004) |
| `const n = int32(1); whisper(n);` | Missing declaration type (E0009) |
| `const n: int32 = 1; whisper(n);` | Missing literal width (E0011) |
| `whisper(int64(int32(1)));` | An expression inside an integer literal (E0012) |
| `whisper(int32(1) + int64(2));` | Different operand widths (E0015) |
| `whisper(if true { int64(1) } else { false });` | Different branch types (E0018) |
| `const x: unit = true;` | Invalid constant type (E0039) |
| `true` | Trailing scalar value in a unit body (E0041) |
| `start();` | Only the host can call `start` (E0037) |
| `whisper(invoke(false));` | Target has type `bool` (E0045) |
| `const f: func() -> unit effects(console) = start;` | Entry function used as a relic (E0025) |
| `whisper(invoke(start));` | Entry function used as a relic (E0025) |

The second table shows file-scope declarations. Where omitted, append
`expose func start() -> unit effects(console) {}`.

| Source | Reason |
| --- | --- |
| `func f(x: bool) -> bool effects() { const x: bool = true; x }` | Duplicate in the parameter scope (E0005) |
| `func f(x) -> bool effects() { x }` | Missing parameter annotation (E0029) |
| `func f(x: bool, x: bool) -> bool effects() { x }` | Duplicate parameter (E0030) |
| `func f(x: bool) -> bool effects() { x } expose func start() -> unit effects(console) { whisper(f()); }` | Wrong argument count (E0031) |
| `func f(x: bool) -> bool effects() { x } expose func start() -> unit effects(console) { whisper(f(int32(1))); }` | Wrong argument type (E0032) |
| `func f(_x: bool) -> bool effects() { true } expose func start() -> unit effects(console) { whisper(f(false)); }` | Unused parameter (E0033) |
| `expose func start() -> int32 effects() { int32(1) }` | Wrong entry signature (E0035) |
| `func start() -> unit effects() {}` | Entry must be explicitly exposed (E0055) |
| `const start: bool = true;` | Reserved entry name (E0056) |
| `expose const n: bool = true;` | Only functions can be exposed (E0057) |
| `expose func apply(f: func() -> bool effects()) -> bool effects() { invoke(f) }` | Callable parameter has no stable host ABI (E0058) |
| `export func start() -> unit effects() {}` | `export` reserved for future Cult modules (E0059) |
| `require func log(n: int32) -> unit effects(console) from cult_console_v2.whisper_int32;` | Unknown interface version (E0060) |
| `require func log(n: bool) -> unit effects(console) from cult_console_v1.whisper_int32;` | Wrong source type despite identical Wasm width (E0061) |
| `require func log(n: bool) -> unit effects() from cult_console_v1.whisper_bool;` | Missing required effect (E0061) |
| `require func log(n: bool) -> unit effects(console) from cult_console_v1.whisper_bool;` | Unused binding (E0062) |
| `func log() -> unit effects(console) {} const flag: bool = log();` | Unit call in a global initializer (E0043) |
| `func b() -> bool effects() { true } const f: func() -> bool effects() = b; const x: bool = f();` | Direct call on a relic (E0024) |
| `func b() -> bool effects() { true } const f: func() -> int32 effects() = b;` | Different result types (E0014) |

## Compiler limits and diagnostics

The 0.1.0 parser allows 64 levels of recursive expression nesting (E0008).
Grouping, unary negation, entering a call argument or `invoke` target, an
explicit block operand, a closure body or an `if` condition or branch each add one level.
A named function body starts at
depth zero. All initializers and the final expression in a block share its
depth. Sibling arguments have the same depth. A flat chain of additions or
subtractions adds none. Each type annotation independently permits up to 64
nested callable types along any path through captures, parameters or results
(E0008). A `closure(...) func(...) -> R effects()` type counts as one level.
Closures allow 1–256 captures. Signatures allow up to 1,000 parameter
components including captures. Each Wasm function allows 50,000 total local
slots including parameters and temporaries after flattening (E0008).

Global evaluation permits 64 simultaneous pure calls, direct and indirect
combined, excluding the initializer itself. A file shares a budget of 1,000,000 checked operations
and local slots. Each initializer and each entered call charges its full
operation count (including skipped branch instructions) plus its local slot
count, including any temporary used to save an `invoke` target. Reads and
stores count once per component, and returning a closure to a caller costs
one additional unit per captured component copied back. Calls in
skipped arms incur no callee cost. Exceeding either bound rejects the
initializer with E0044. These limits do not apply to runtime calls.

The compiler tokenizes the file, parses it, then checks names and types.
It stops at the first error in these stages. On success it reports all
unused constants (E0001), functions (E0021), parameters (E0033), captures (E0050) and requirements (E0062) in
declaration order. Source diagnostics go to standard error with a stable
[error code](README.md#diagnostics-and-fixes),
one-based line and character column, highlighted source and help.

- `cult check <file>` checks without writing files.
- `cult build <file> [-o path]` checks before emitting Wasm. By default it
  replaces the input extension with `.wasm`. It refuses to overwrite the
  source. Failure preserves prior output.
- `cult run <file> [--host wasmi]` pipes the same Wasm to `cult-host-wasmi`
  beside the compiler.
- `cult bundle <file> [--host wasmi] [-o dir]` creates a new directory
  with those bytes in `app.wasm` and a copy of the native companion.
  Both commands accept only `wasmi` as an explicit host. Omitting the option
  has the same effect. Neither command searches `PATH` for the companion.
- `cult fix <file>` handles unused requirements (E0062), unused constants with pure initializers (E0001)
  and unused pure value functions (E0021). An unused initializer containing
  a direct or indirect call with a nonempty effect set blocks all edits, even in an
  unselected arm. Creating a closure does not execute its body.
  The command removes unused chains in one pass, including local
  constants. Deleting an enclosing declaration
  also removes all declarations inside it. The compiler preserves shared
  dependencies and reachable statements and rechecks before
  saving in place. Unused unit or effectful helpers (also E0021), unused parameters, unused captures and
  all other errors block edits.
   It never rewrites signatures, capture lists or arguments. Running it
  again leaves the file unchanged.

See the [CLI guide](README.md#try-it) for usage examples and exit codes.

## WebAssembly host ABI

**Cult Host Interface v1** defines the portable contract for the
[Wasmi adapter](src/wasmi_adapter.rs), the separately maintained browser
extension and other embedding hosts. The version is part of the
module name. The compiler emits a single function import for each distinct
target in first declaration order, regardless of local alias or call order.
An effect annotation alone adds no import. Only the following imports are
permitted. Legacy `env` imports are unsupported.

All `cult_console_v1` functions have Cult result `unit` and exactly `effects(console)`.

| Module | Field | Cult input | Wasm signature |
| --- | --- | --- | --- |
| `cult_console_v1` | `whisper_int32` | `int32` | `(i32) -> ()` |
| `cult_console_v1` | `whisper_int64` | `int64` | `(i64) -> ()` |
| `cult_console_v1` | `whisper_bool` | `bool` | `(i32) -> ()` |

Each call writes one line to standard output, in call order: signed decimal
without a suffix or loss of precision, or lowercase `false` (0) / `true` (1),
followed by LF. No input, filesystem, network or WASI imports are provided.

All `cult_graphics_v1` functions require exactly `effects(graphics)`, including
the two queries. Each parameter and each dimension result has type `int32`.

| Field | Ordered parameters | Cult result | Wasm signature |
| --- | --- | --- | --- |
| `clear` | `color` | `unit` | `(i32) -> ()` |
| `fill_rect` | `x, y, width, height, color` | `unit` | `(i32, i32, i32, i32, i32) -> ()` |
| `get_width` | none | `int32` | `() -> i32` |
| `get_height` | none | `int32` | `() -> i32` |

The host owns one surface and supplies its current pixel dimensions on each
query. The origin is the top-left pixel. Signed integer `x` and `y` increase
rightward and downward. Rectangle and surface dimensions must be nonnegative;
the bindings reject invalid dimensions at the host boundary. `clear` covers
the entire surface. `fill_rect` fills the rectangle at `(x, y)` with the
color passed to that call. There is no persistent fill style.

Color is the raw 32-bit pattern `0xRRGGBBAA`, red in the high byte and alpha
in the low byte. Use ordinary signed decimal `int32` literals: for example,
opaque red (`0xFF0000FF`) is `int32(-16776961)`. There is no color primitive
or hexadecimal literal syntax.

An embedding host must explicitly supply graphics callbacks. `cult check`,
`build` and `bundle` accept these imports. The CLI companion supplies only
console output, including when bundled. It rejects a graphics import before
`start`, even if only a different export uses it. It supplies no default
surface or dimensions.

The export section lists exactly the `expose func` declarations in source order,
each under its exact name. There is no Wasm start section. Instantiation runs
no Cult code. Hosts must reject automatic startup, incompatible imports
and a missing or mistyped entry before running guest code. By convention
the host calls `start: () -> ()` explicitly and can invoke other
exports such as `on_click` independently. The CLI host calls only `start`,
once. Each call executes the body afresh.
Cult does not implement WASI or emit a WASI `_start` entry.

Exported parameters and results use the scalar representations above; `unit`
means no result. Hosts must supply `0` or `1` for `bool`. JavaScript uses
`BigInt` for `int64` and `Number` for `int32` and `bool`. Callable parameters
and results are rejected: table indices are private to a module instance and
the closure environment layout is an internal compiler detail. Neither has
a stable host ABI. Exported bodies can use both representations internally.

### Internal representation

Imports precede `start` and then all other defined functions in Wasm function
index space. A function relic is an `i32` slot in a private `funcref` table.
A closure carries the slot followed by ordered `i32`/`i64` capture components.
Global reads become literal
instructions. Local constants use Wasm locals in the enclosing function.
Value functions return all components of one source value; `unit` functions
return none. Closure returns use Wasm multi-value signatures. A closure-valued
`if` uses a signed type index for a no-parameter block with those same results.
Each closure body becomes a private function taking its captured components
first, then the flattened ordinary parameters.
Unexported helpers stay private. Parameters occupy the first local indices
in declaration order, starting at zero. Remaining locals are grouped by Wasm
type (`i32`, then `i64`) with distinct slots for shadowed bindings.
Functions with identical ordered Wasm parameter and result types share a
type entry. Effects are erased after static checking. An annotation alone
adds no import, runtime check or storage. Cult checks `bool`, `int32` and each structural function type
before lowering them to `i32`.

Direct calls use `call`. A module with emitted function references or
`invoke` instructions declares one private table. Each distinct referenced
function (including an imported function) gets one dense slot in first-reference order across helper bodies
and then `start`. An active element segment initializes those slots when
present. References confined to folded initializers need no slot.
`invoke` uses `call_indirect` with the lowered signature and table zero.
For a closure or a nonempty argument list the compiler saves the target
components in distinct typed locals, loads any hidden capture arguments,
evaluates the ordinary arguments and reloads the table index above them.
There are no wrappers or argument arrays.

The module needs no linear memory, heap, garbage collector or linked runtime.

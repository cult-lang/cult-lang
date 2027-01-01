# Cult: a small language for WebAssembly

The type rule and language foundation below are agreed design decisions. See the [language specification](SPEC.md) for what Cult implements today and the [README](README.md) for how to run the compiler. The [language roadmap](#language-roadmap) comes first. The [browser roadmap](#browser-roadmap) starts after Cult can compile and test the complete demo. Language milestones 1 through 7, noncapturing function relics and explicit by-value closures are implemented.

## Agreed goals

- Compile directly to small, efficient WebAssembly modules. Stay close to Wasm’s execution and memory model.
- Support typed pointers without garbage collection.
- Favor functional programming and composition while allowing explicit mutation.
- Start small. Treat strict checks, useful errors, actionable suggestions, and tests as core features from day one.
- Leave room for a custom Wasm host later.

## Relics

A **relic** is Cult’s term for a **typed value**. This covers primitive, aggregate, sum, pointer and callable values. Cult currently implements primitive values, plain function relics and closures. The term adds no runtime object wrapper or extra metadata. It introduces no keyword or syntax; `relic` remains an ordinary identifier.

An **expression** is source code that evaluates to a relic. For example, `int32(10) + int32(2)` is an expression. Its result is a relic of type `int32` with value 12.

## Firm rule: NO INFERRED TYPES

Every declaration must state its type. Every integer literal must state its own width, even in an annotated initializer, an operator, an `if` branch or a host call. Never supply a default integer width or choose one from context.

```cult
require func whisper(n: int64) -> unit effects(console) from cult_console_v1.whisper_int64;

const n: int64 = int64(10);
const ready: bool = n >= int64(5);
expose func start() -> unit effects(console) { whisper(if ready { n } else { int64(0) }); }
```

The scalar types are `int32`, `int64` and `bool`. The return annotation `unit` means no result. No aliases, implicit conversions, widening or narrowing. Integer literal syntax accepts only signed decimal digits. `true` and `false` explicitly denote `bool`. Wasm provides native `i32` and `i64`; `bool` uses `i32` zero or one while remaining a distinct Cult type.

Operators have fixed signatures. Arithmetic and signed ordering require integers of the same width. Equality compares two scalars of the same type, including booleans. Comparisons produce `bool`. An `if` requires a `bool` condition, an `else`, and two expressions of exactly the same type. Check every initializer against its declared type.

## Agreed language foundation

Build a statically typed, expression-oriented systems language. Start with value types, immutable bindings by default, and explicit mutation. Every relic has an explicit type. Represent primitives directly in Wasm. No implicit heap allocation or mandatory runtime.

- **Product types** group relics. Keep structs (named fields), arrays (indexed elements of one type) and tuples (positional fields with individually declared types) distinct.
- **Sum types** hold one of a declared set of alternatives. Add `match` to handle the alternatives in a later stage.
- **Typed pointers** identify the type of relic at an address. On Wasm32, represent pointers as 32-bit offsets into linear memory. Make address-taking, loads and stores explicit.
- **First-class function relics** have explicit parameter and result types. Escaping closures carry their environments by value, so their captures remain valid after the creating call returns.

Keep state in structs and behavior in functions. Favor composition of small, pure functions over classes and inheritance. Future module boundaries could make fields private to a module while keeping the full representation visible to the compiler. The syntax for field privacy is open.

Build lists and trees from these types and explicit memory operations. For example, a tree node can be a struct whose children are typed pointers, with a sum type to express an absent child. No special compiler or runtime support is required for these collections.

Wasm isolates the guest from the host, but a guest can still use freed memory inside its own linear memory. Decide how allocation, deallocation and lifetimes work before adding general heap use.

### Direct calls and explicit `invoke` (implemented)

Call a named function directly. Use `invoke` explicitly to call a function relic. Here a runtime condition selects which function to bind to `operation`:

```cult
require func whisper(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;

func add(a: int32, b: int32) -> int32 effects() { a + b }
func subtract(a: int32, b: int32) -> int32 effects() { a - b }
func calculate(condition: bool) -> int32 effects() {
    const operation: func(int32, int32) -> int32 effects() = if condition { add } else { subtract };
    invoke(operation, int32(2), int32(3))
}
expose func start() -> unit effects(console) { whisper(calculate(false)); }
```

The compiler checks exact structural signatures, including nested callable parameters, returns and effects. Any helper except `start` may be a relic. Invoke `unit` helpers as statements. Global constants can hold functions and evaluate pure value calls under the usual call depth and work limits.

A direct call compiles to a Wasm `call`. `invoke` evaluates the target first, then each argument, and emits a typed `call_indirect`. Each referenced function occupies one slot in a private `funcref` table. A plain function value uses a single `i32` index without boxing, generic argument arrays or wrappers.

### Explicit captures (implemented)

`closure(int32) func(int32) -> int32 effects()` describes a pure callable with one `int32` capture. [Closures](SPEC.md#closures) copy 1–256 explicitly named scalars or plain function relics into an inline environment after the table index. A lifted private function takes those components before its ordinary parameters. Parameters, locals and multi-value results preserve component order. Branches must agree on the complete source type. Globals can hold closures and evaluate `invoke` at compile time.

Nested closures may explicitly copy a scalar or plain function from the enclosing closure. Whole-closure captures and by-reference captures remain unsupported. File-scope constants and earlier functions are directly accessible.

## Compiler and host

The compiler and standalone Wasmi host use Rust. Wasmi is the only CLI host. The compiler emits portable Wasm for any host implementing [Cult Host Interface v1](SPEC.md#webassembly-host-abi), including the browser extension maintained in a separate repository.

1. **Lexer:** turn source into tokens with source spans.
2. **Parser:** build an abstract syntax tree (AST), preserving spans for diagnostics.
3. **Semantic analysis:** resolve names, check types, and enforce rules for usage, mutation, and control flow.
4. **Code generation:** encode checked stack operations directly as binary Wasm. Consider [wasm-encoder](https://docs.rs/wasm-encoder/latest/wasm_encoder/) and optimization passes if future features warrant them.
5. **Validation:** inspect sections, imports and exports in binary order. Execute modules in Wasmi with test bindings and compare the results with the standalone host.

The host supplies capabilities through imports and calls exported functions. A custom host can [embed Wasmtime](https://docs.wasmtime.dev/lang.html); writing an execution engine is a separate, optional project.

### Host lifecycle and Oxide compatibility (proposed, unimplemented)

In a separate migration, rename the application entry-point convention from `start` to `start_app`. The existing `start` lifecycle remains implemented until then. Reserve `start_app` as an application entry-point convention, with an explicit `expose func start_app() -> unit effects(...)` declaration. Browser, CLI and server hosts require it when loading a module as an application. Libraries and plain portable Wasm modules may omit it: an exposed `add` alone should compile. The host calls `start_app` explicitly once per application instance; it does not use an automatic Wasm start section.

`on_frame(dt_ms: int32) -> unit` and `on_timer(callback_id: int32) -> unit` are optional ordinary exports. The lifecycle introduces no compiler keywords, and explicit effect declarations and checks still apply. The host validates export signatures and owns scheduling. It calls `on_frame` only if it supports frame events and the callback is exported, and delivers timer events to `on_timer` only for scheduled timers and when the callback is exported. Both callback arguments cross the Wasm boundary as scalar `i32` values, with no result, to align with Oxide.

The Chromium extension can use `requestAnimationFrame` and browser timers internally; a future native Chromium integration could use native scheduling. Evaluate an adapter for [Oxide](https://github.com/niklabh/oxide), which uses the same `start_app`, `on_frame` and `on_timer` names and renders with GPUI rather than Skia. Keep scheduling and graphics integration in host adapters so the language and compiler stay host-independent.

Acceptance checks:

- Compile and call an `add`-only portable module. Verify that application hosts reject a missing or malformed `start_app`, and that generated modules have no Wasm start section.
- Verify one explicit startup call per instance, signature rejection for malformed callbacks, and successful startup without callbacks. Check that frames are dispatched only on supported hosts and timers only for scheduled events.
- Smoke-test the Oxide adapter with the scalar callback ABI and a GPUI rendering call through the adapter.

## Language roadmap

Build the language in small, independently testable PRs. The goal is to compile an entire `index.wasm` that sets a colored background, creates a button and requests a native browser alert when the user clicks it. Test the module against a mock host before integrating the demo with a browser.

For every milestone, update the specification, add unit tests for each affected compiler stage and exercise the change end to end. Include invalid inputs, source diagnostics and source preservation. Validate and execute generated Wasm, compare repeated builds byte for byte and track size on small examples.

1. **Parameterless functions (implemented).** Require an explicit return type and one pure expression. Call earlier functions directly. See the [scope rules](SPEC.md#statements-and-name-scope) and [answer.cult](examples/answer.cult), which prints `42` in 88 bytes of Wasm.
2. **Typed parameters (implemented).** Require each parameter's type. Check argument count, order and exact types at every call. See [add.cult](examples/add.cult), which prints `30` in 97 bytes of Wasm.
3. **Local constants and lexical scope (implemented).** Scalar function bodies, `if` arms and nested [blocks](SPEC.md#blocks-and-lexical-scope) accept typed immutable constants and require a final expression. Check shadowing, exact types and transitive usage. See [calculate.cult](examples/calculate.cult), which prints `40` in 106 bytes of Wasm.
4. **Explicit `start`, no-result functions and statement sequences (implemented).** Require one host-called `start` returning `unit`. Unit bodies interleave local constants and unit calls. Evaluate immutable scalar globals at compile time with bounded pure calls. See [offset.cult](examples/offset.cult), which prints `40` in 106 bytes of Wasm.
   - **Noncapturing function relics (implemented).** [relics.cult](examples/relics.cult) returns and passes a function selected by a condition. It prints `5` in 177 bytes of Wasm.
   - **Explicit-capture closures (implemented).** [closures.cult](examples/closures.cult) returns an adder with a copied `int32` and prints `42` in 147 bytes of Wasm.
5. **Typed effects (implemented).** Require explicit effect declarations and reject undeclared effects through chains of calls. See [effects.cult](examples/effects.cult), which prints `42` in 161 bytes of Wasm.
6. **Explicit Wasm exports (implemented).** Every program must explicitly expose its entry, for example `expose func start() -> unit effects() {}`. Browser, server and CLI hosts instantiate the module and call `start` explicitly. There is no automatic Wasm start section. Hosts can call other exposed functions such as `on_click` independently. Each export is a usage root. Only scalar values cross this boundary; `unit` means no result. See [exports.cult](examples/exports.cult).
   - **Source modules (future).** Reserve `import` and `export` for Cult modules. Only `expose` grants host access. Plain functions stay private. WASI support is also deferred.
7. **Explicit typed host imports (implemented).** Bind each host function with `require func`. Check the versioned target, exact signature, effects and usage. `whisper` is an ordinary local name. [Run or bundle](README.md#running-and-bundling) with the native Wasmi companion, or build a portable `.wasm` for another host.
   - **First surface ABI (implemented).** `cult_graphics_v1` supports `clear`, `fill_rect`, `get_width` and `get_height` through explicit [host bindings](SPEC.md#webassembly-host-abi). Tests supply recording callbacks; the CLI host remains console-only. Rendering belongs to the embedding host. A nominal UI library `Color` type is future work.
8. **Linear memory and typed pointers.** Start with read-only static data in Wasm linear memory. Specify its layout, pointer types and bounds before adding general allocation.
9. **UTF-8 string literals.** Represent a literal by a pointer and byte length. Test empty strings and multibyte characters across the host boundary.
10. **Minimal browser bindings.** Declare just the operations to set a background color, create a button and show an alert. Test each binding against a mock host.
11. **Complete Cult demo.** Compile the whole page to `index.wasm`. Have a deterministic mock host call `start`, check the color and button label, then simulate a click by calling `on_click`. Assert that no alert occurs at startup and exactly one `Hello!` alert occurs per click.

### Typed effect declarations (implemented)

Every function, closure literal and callable type declares an [effect set](SPEC.md#effects).

```cult
require func whisper(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;

func add(a: int32, b: int32) -> int32 effects() { a + b }
expose func start() -> unit effects(console) { whisper(add(int32(10), int32(20))); }
```

`effects()` means pure. A function may declare `console`, `graphics` or both. The caller must cover the callee's declared effects, including for `invoke` and in either branch of an `if`. Each closure uses its own declaration. An unused effect is allowed. Constructing a console relic is pure; invoking it requires `console`. These checks leave Wasm signatures unchanged.

An effect describes what a computation may do. A declaration alone grants no host permission: the host still decides which capabilities to supply.

Purity does not guarantee totality. A pure computation may fail to terminate or exhaust resources such as the Wasm call stack. Optimizations must preserve behavior. Never erase an effectful call or initializer merely because its result is unused.

### Broader language and host ideas

1. **Core language:** build on `int32`, `int64`, `bool`, locals, arithmetic, conditionals, imports and exports. Explore 32- and 64-bit floats, functions and basic loops. Include strict checks, diagnostics, and tests.
2. **Data and memory:** add structs, typed pointers, explicit memory operations, then manual allocation and deallocation once lifetime rules are clear.
3. **Functional features:** build on function relics and closures with composition helpers, sum types and pattern matching.
4. **Host integration:** build a custom host when concrete capability needs emerge.

### Future function milestone acceptance criteria

This separate example sketches future syntax for multiplication:

```text
func square(x: int32) -> int32 effects() { x * x }
expose func answer() -> int32 effects() { square(int32(7)) }
expose func start() -> unit effects() {}
```

- Compile this example to a tiny, standalone `.wasm` file with no imports or linked runtime. Record its byte size as a regression baseline.
- Validate the binary and call its exported `answer` in a browser or Wasmtime. It must return `49`.
- Produce byte-identical output on repeated builds with the same inputs and settings.
- Exercise the remaining first-stage features in focused tests, including a call to a host import. Reject invalid programs with source-located errors.

## Strict checks and diagnostics

Treat unused constants, functions, variables, and imports, unreachable code, and implicit type coercions as errors. Require explicit mutation and pointer operations.

Give each diagnostic a stable code, a highlighted source span with line and column, a reason, and a suggested fix when possible. For example:

```text
error[E0001]: unused constant `limit`
 --> main.cult:2:11
  |
2 |     const limit: int32 = int32(10);
  |           ^^^^^
  = help: use the value or remove the declaration
```

`cult check` reports errors and `cult build` emits Wasm. A future `cult test` could run tests.

Report possible side effects in unused initializers so users can review them before removing a declaration.

## Tests from day one

- Unit-test tokenization, source spans, and parsing.
- Check valid and invalid programs against the semantic rules. Snapshot diagnostics, including highlights and suggestions.
- Validate and execute generated Wasm, checking results as well as binary validity.
- Test that diagnostics warn about possible side effects in unused initializers and leave source files unchanged.
- Compare repeated builds byte for byte and track module sizes on small examples.

## Open design questions

- Should `_` or an underscore prefix mark intentionally unused bindings?
- Who owns allocated memory, who frees it, and which lifetime errors can the compiler detect?
- How should composition read in source, and should closures eventually capture other closures by value?

## Browser roadmap

Start this work only after language milestone 11 passes. The goal is a Wasm-first Chromium fork: navigate directly to `https://example.org/index.wasm`, see a clickable button on a colored background and get a genuine browser-native alert on click. Standard browsers do not natively open raw Wasm modules as interactive documents.

Specify and test each step independently:

1. **Version the minimal ABI.** Specify the signatures of imports `set_background`, `create_button` and `alert` and exports `start` and `on_click`. Define the color encoding, UTF-8 memory ranges and callback contract.
2. **Build a standalone reference fixture.** Write a minimal WebAssembly text (WAT) module and run it in headless host tests without depending on JavaScript source. Derive the fixture from Cult output or compare the two modules' interfaces and observable calls.
3. **Establish the Chromium baseline.** Fork Chromium, pin an upstream revision and build `content_shell`. Verify ordinary web navigation and rendering before changing document handling.
4. **Gate Wasm navigation behind a feature flag.** Handle only top-level HTTPS responses served as `application/wasm`. Honor attachment downloads and origin rules. Never sniff arbitrary binaries for Wasm.
5. **Instantiate in the sandboxed renderer.** Use native integration with Chromium's existing V8 Wasm engine, without JavaScript source. Validate the module, imports and exported signatures against the versioned ABI. Instantiate silently, then explicitly call `start` once for the page.
6. **Render through Blink.** Map native host calls to the page background and a real button. Check guest memory ranges before reading labels or other data.
7. **Dispatch clicks and show a native alert.** Route a user click to the typed `on_click` export. Handle `alert` through Chromium's native dialog machinery in the browser process. Preserve user activation, the document's origin and the renderer sandbox across the process boundary.
8. **Test the full Chromium build.** Serve the demo over HTTPS and verify the color, button and native alert end to end. No HTML or JavaScript may be served or executed for the Wasm page. Test malformed modules, invalid imports, traps, resource limits and compatibility with normal navigation, including with the flag off.

### Future UI library color type

This design is unimplemented and the syntax is tentative. The UI library should define `Color` as a distinct nominal typed relic, with no new compiler primitive. Pack unpremultiplied RGBA into 32 bits, 8 bits per channel. Require explicit construction, validate each channel against `0..255` and disallow implicit numeric conversions and arithmetic on colors.

The initial low-level drawing ABI can specify a 32-bit `0xRRGGBBAA` value. The host would translate it to native Skia ARGB without parsing CSS strings. The minimal canvas drawing proof of concept can keep using raw `int32` until the language supports the library type.

### Optional standalone host experiment

A separate Rust host could embed Wasmtime and use a native UI toolkit without HTML or JavaScript. This experiment is optional and independent of the Chromium fork. It can explore isolation and host capabilities without taking on full web compatibility.

1. Download the module over HTTPS, check the media type and validate the Wasm binary. Check each import against the allowed host API version, name and type before instantiation.
2. Instantiate the module in Wasmtime in an isolated sandbox for the site. Expose a typed, versioned host API for rendering text and buttons. Deliver user input events, starting with button clicks, to typed guest callbacks.
3. Enforce resource limits and execution timeouts during initialization and event handling. Validate guest memory ranges before every host read or write. Grant no unrestricted filesystem access or ambient native privileges.

Add guest networking and storage later, behind explicit permissions scoped to the site’s origin. The host’s ability to fetch the initial module grants the guest no network access.

### Additional standalone demo: a clickable counter

- Serve the entire site as a single `index.wasm` file. Navigate to its HTTPS URL and verify that the counter starts at zero and increments once per click.
- Try a module that requests an unapproved import. Verify that the host rejects it before any guest code runs.
- Test a site that traps and one that loops forever. Verify that the host isolates the trap, interrupts the loop within the execution limit and keeps the browser and other sites responsive.

## Future direction: iteration, nested structs and JSON

- **Iteration:** Use the same `for` syntax and iteration mechanism for arrays and objects. Explicitly name and type each loop binding. Arrays, objects and tuples remain distinct types. Their internal representations are undecided.
- **Nested structs:** Allow structs to contain other structs, with explicitly typed fields and dot access such as `order.customer.address.city`.
- **JSON:** Make parsed objects as easy to traverse with dots as in JavaScript. Explore an explicitly declared dynamic JSON value or decoding into a declared struct type. Both options must preserve the no-inference rule and forbid implicit coercions. Handle missing fields, `null` and type mismatches explicitly and separately. Future typed errors could report parsing and decoding failures.

## Future direction: lightweight concurrent tasks

Explore cheap-to-spawn tasks inspired by Go goroutines. An eventual host or runtime scheduler could run many tasks cooperatively on one OS thread. True parallelism could follow where Wasm shared memory and atomics or other host support are available.

Decide semantics before syntax. Tie task lifetimes and cancellation to an enclosing scope. Pass messages or explicitly synchronize access to shared data. Ownership rules must keep pointers valid for as long as tasks use them, without relying on garbage collection.

## Future direction: architecture-driven development

Inspired by the Bindr concept, `cult draw` would launch a visual editor for diagramming service boundaries and connections, typed input and output contracts, databases and their schemas, and queues and their message contracts. This is future tooling, outside the v0.1 language and runtime.

The editor would save the architecture as a machine-readable source of truth. As you edit the diagram, each change would create implementation tasks for an AI agent to work on as you go.

Generate deterministic contract and integration tests directly from the architecture, independently of the agent’s implementation. For example, an order service could specify these expectations:

- **Contract:** An order with quantity `0` returns a validation error.
- **Integration:** Given an empty database and queue, placing one valid order creates exactly one order row and publishes exactly one `OrderCreated` message with the same order ID.

Run the tests whenever the architecture or implementation changes. Use failures to guide the agent’s next edits. Keep inputs and expected outcomes explicit and runs reproducible. Passing tests provide evidence for the specified cases, not formal proof of correctness.

## Future design review: host imports and the CLI

These proposals are unimplemented. Current behavior and release versions remain unchanged. The syntax, command names and user experience are open for review.

### Declare a host import once

Today the source repeats the host contract:

```cult
require func whisper(n: int32) -> unit effects(console) from cult_console_v1.whisper_int32;
```

Could the source instead name just the local binding and the registered import?

```cult
require whisper from cult_console_v1.whisper_int32;
```

The compiler would look up the exact module and field in a versioned ABI registry and bind `whisper` to the registered `(int32) -> unit` signature and `console` effect. Static type and effect checks would remain strict. Reject unknown imports, any mismatch with the exact registered contract and unused imports. Ordinary declarations would still require explicit annotations; this lookup introduces no general inference.

`cult_console_v1` is the current Wasm import module namespace for version 1 of the console capability. `whisper_int32` is the typed field within that module. Should source code use those names directly, or could a shorter spelling such as `console.v1.whisper_int32` map to the same Wasm names? Review source ergonomics separately from ABI naming. Keep the version explicit and preserve compatibility with existing modules and hosts.

### Review the CLI around portable Wasm

- **`check`:** Keep it as is.
- **`fix` (removed):** The compiler reports precise diagnostics and suggests manual changes. It no longer rewrites source files.
- **`build`:** Consider renaming it to `compile`. Emit portable Wasm by default.
- **`run`:** Accept a compiled Wasm file only. Require explicit host selection, for example `cult run source.wasm --host=wasmi`. Have `cult run` invoke the adapter so users need to call `cult-host-wasmi` directly only if a concrete use case requires it. The adapter could remain internal or ship as a native executable. Preserve the host interface and generated glue.
- **`bundle`:** Consider replacing this command with `--with-glue` on `build` or `compile`. Make a target-specific distribution with generated glue an explicit opt-in.

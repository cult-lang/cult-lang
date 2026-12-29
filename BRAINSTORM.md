# Cult: a small language for WebAssembly

The type rule and language foundation below are agreed design decisions. See the [language specification](SPEC.md) for what Cult implements today and the [README](README.md) for how to run the compiler. The roadmap, browser and other future work describe proposals.

## Agreed goals

- Compile directly to small, efficient WebAssembly modules. Stay close to Wasm’s execution and memory model.
- Support typed pointers without garbage collection.
- Favor functional programming and composition while allowing explicit mutation.
- Start small. Treat strict checks, useful errors, safe automatic fixes, and tests as core features from day one.
- Leave room for a custom Wasm host later.

## Relics

A **relic** is Cult’s term for a **typed value**. This covers primitive, aggregate, sum, pointer and callable values. Only primitive relics exist in the current language. The term adds no runtime object wrapper or extra metadata. It introduces no keyword or syntax; `relic` remains an ordinary identifier.

An **expression** is source code that evaluates to a relic. For example, `int32(10) + int32(2)` is an expression. Its result is a relic of type `int32` with value 12.

## Firm rule: NO INFERRED TYPES

Every declaration must state its type. Every integer literal must state its own width, even in an annotated initializer, an operator, an `if` branch or a `whisper`. Never supply a default integer width or choose one from context.

```cult
const n: int64 = int64(10);
const ready: bool = n >= int64(5);
whisper(if ready { n } else { int64(0) });
```

The exact source types are `int32`, `int64` and `bool`. No aliases, implicit conversions, widening or narrowing. Integer literal syntax accepts only signed decimal digits. `true` and `false` explicitly denote `bool`. Wasm provides native `i32` and `i64`; `bool` uses `i32` zero or one while remaining a distinct Cult type.

Operators have fixed signatures. Arithmetic and signed ordering require integers of the same width. Equality compares two relics of the same type, including booleans. Comparisons produce `bool`. An `if` requires a `bool` condition, an `else`, and two expressions of exactly the same type. Check every initializer against its declared type.

## Agreed language foundation

Build a statically typed, expression-oriented systems language. Start with value types, immutable bindings by default, and explicit mutation. Every relic has an explicit type. Represent primitives directly in Wasm. No implicit heap allocation or mandatory runtime.

- **Product types** group relics. Keep structs (named fields), arrays (indexed elements of one type) and tuples (positional fields with individually declared types) distinct.
- **Sum types** hold one of a declared set of alternatives. Add `match` to handle the alternatives in a later stage.
- **Typed pointers** identify the type of relic at an address. On Wasm32, represent pointers as 32-bit offsets into linear memory. Make address-taking, loads and stores explicit.
- **First-class function values** have explicit parameter and result types. Emit a direct call when the target is known. Otherwise, call through a typed indirect reference. For closures, make captures, storage, allocation costs and lifetimes explicit. Escaping closures need a plan for keeping their environments alive without a GC.

Keep state in structs and behavior in functions. Favor composition of small, pure functions over classes and inheritance. Future module boundaries could make fields private to a module while keeping the full representation visible to the compiler. The syntax for field privacy is open.

Build lists and trees from these types and explicit memory operations. For example, a tree node can be a struct whose children are typed pointers, with a sum type to express an absent child. No special compiler or runtime support is required for these collections.

Wasm isolates the guest from the host, but a guest can still use freed memory inside its own linear memory. Decide how allocation, deallocation and lifetimes work before adding general heap use.

## Compiler and host

Prefer **Rust** for both the compiler and eventual host. It offers memory safety and mature Wasm libraries. C++ is also viable. The size of the guest module depends on the code and data emitted and any runtime linked into it, not the compiler’s implementation language.

1. **Lexer:** turn source into tokens with source spans.
2. **Parser:** build an abstract syntax tree (AST), preserving spans for diagnostics.
3. **Semantic analysis:** resolve names, check types, and enforce rules for usage, mutation, and control flow.
4. **Code generation:** encode checked stack operations directly as binary Wasm. Consider [wasm-encoder](https://docs.rs/wasm-encoder/latest/wasm_encoder/) and optimization passes if future features warrant them.
5. **Validation:** use Node's WebAssembly engine in tests. Consider [wasmparser](https://docs.rs/wasmparser/latest/wasmparser/) for compiler-side validation later.

Other targets could include browsers or Wasmtime. The host supplies capabilities through imports and calls exported functions. A custom host can [embed Wasmtime](https://docs.wasmtime.dev/lang.html); writing an execution engine is a separate, optional project.

## Proposed roadmap

1. **Core language:** build on `int32`, `int64`, `bool`, locals, arithmetic, conditionals, imports and exports. Explore 32- and 64-bit floats, functions and basic loops. Include strict checks, diagnostics, safe fixes, and tests.
2. **Data and memory:** add structs, typed pointers, explicit memory operations, then manual allocation and deallocation once lifetime rules are clear.
3. **Functional features:** add function values and composition helpers, sum types and pattern matching, then closures.
4. **Host integration:** build a custom host when concrete capability needs emerge.

### First steps for functions

1. Define and call parameterless functions with explicit return types.
2. Add explicitly typed parameters and check arguments at each call.
3. Add function-local scope for bindings.

Leave first-class function values, closures and other larger features for later stages.

### Future function milestone acceptance criteria

This example sketches proposed syntax for a future milestone:

```text
fn square(x: int32) -> int32 { x * x }
export fn main() -> int32 { square(int32(7)) }
```

- Compile this example to a tiny, standalone `.wasm` file with no imports or linked runtime. Record its byte size as a regression baseline.
- Validate the binary and call its exported `main` in a browser or Wasmtime. It must return `49`.
- Produce byte-identical output on repeated builds with the same inputs and settings.
- Exercise the remaining first-stage features in focused tests, including a call to a host import. Reject invalid programs with source-located errors.

## Strict checks and fixes

Treat unused constants, variables, and imports, unreachable code, and implicit type coercions as errors. Require explicit mutation and pointer operations.

Give each diagnostic a stable code, a highlighted source span with line and column, a reason, and a suggested fix when possible. For example:

```text
error[E0001]: unused constant `limit`
 --> main.cult:2:11
  |
2 |     const limit: int32 = int32(10);
  |           ^^^^^
  = help: use the value in `whisper` or remove the declaration with `cult fix`
```

`cult check` reports errors, `cult fix` applies safe edits on request, and `cult build` emits Wasm. A future `cult test` could run tests.

Automatic fixes must be deterministic, behavior-preserving, and idempotent: running `cult fix` twice should make no further edits. Removing the literal declaration above is safe. If an initializer might have side effects, leave it intact and suggest a manual fix.

## Tests from day one

- Unit-test tokenization, source spans, and parsing.
- Check valid and invalid programs against the semantic rules. Snapshot diagnostics, including highlights and suggestions.
- Validate and execute generated Wasm, checking results as well as binary validity.
- Test fix safety with side-effecting initializers and verify that a second pass changes nothing.
- Compare repeated builds byte for byte and track module sizes on small examples.

## Open design questions

- Should exports count as used even without internal references? Should `_` or an underscore prefix mark intentionally unused bindings?
- Who owns allocated memory, who frees it, and which lifetime errors can the compiler detect?
- How should composition read in source, and which closure environments may outlive their enclosing function?

## Long-term vision: a Wasm-first browser

This is future work, outside the current compiler and function milestones. A user could navigate directly to `https://example.org/index.wasm`, served as `application/wasm`, and interact with the site. Standard browsers do not natively open raw Wasm modules as interactive documents.

### Native proof of concept

Start with Rust, Wasmtime and a native UI toolkit. Neither the site nor the native host should require HTML or JavaScript. Defer a Chromium fork. A future Chromium-based browser could reuse existing rendering technologies, but full web compatibility is outside this proposal.

1. Download the module over HTTPS, check the media type and validate the Wasm binary. Check each import against the allowed host API version, name and type before instantiation.
2. Instantiate the module in Wasmtime in an isolated sandbox for the site. Expose a typed, versioned host API for rendering text and buttons. Deliver user input events, starting with button clicks, to typed guest callbacks.
3. Enforce resource limits and execution timeouts during initialization and event handling. Validate guest memory ranges before every host read or write. Grant no unrestricted filesystem access or ambient native privileges.

Add guest networking and storage later, behind explicit permissions scoped to the site’s origin. The host’s ability to fetch the initial module grants the guest no network access.

### First acceptance demo: a clickable counter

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

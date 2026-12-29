# Cult: a small language for WebAssembly

Brainstorming notes. The syntax, tooling, and milestones below are proposals. Nothing here implies an implementation or a final specification.

## Agreed goals

- Compile directly to small, efficient WebAssembly modules. Stay close to Wasm’s execution and memory model.
- Support typed pointers without garbage collection.
- Favor functional programming and composition while allowing explicit mutation.
- Start small. Treat strict checks, useful errors, safe automatic fixes, and tests as core features from day one.
- Leave room for a custom Wasm host later.

## Recommended language design

Build a statically typed, expression-oriented systems language. Start with value types, immutable bindings by default, and explicit mutation. Favor composing small, pure functions. Avoid classes, implicit heap allocation, and a mandatory runtime.

On Wasm32, represent pointers as 32-bit offsets into linear memory. Make address-taking, loads, and stores explicit. Wasm isolates the guest from the host, but a guest can still use freed memory inside its own linear memory. Decide how allocation, deallocation, and lifetimes work before adding general heap use.

Add functions as values, sum types, and `match` in later stages. For closures, make the storage, allocation cost, and lifetime of captured values explicit. Escaping closures need a plan for keeping their environments alive without a GC.

## Compiler and host

Prefer **Rust** for both the compiler and eventual host. It offers memory safety and mature Wasm libraries. C++ is also viable. The size of the guest module depends on the code and data emitted and any runtime linked into it, not the compiler’s implementation language.

1. **Lexer:** turn source into tokens with source spans.
2. **Parser:** build an abstract syntax tree (AST), preserving spans for diagnostics.
3. **Semantic analysis:** resolve names, check types, and enforce rules for usage, mutation, and control flow.
4. **Code generation:** lower the typed AST directly to binary Wasm with [wasm-encoder](https://docs.rs/wasm-encoder/latest/wasm_encoder/). Skip LLVM initially. Introduce a separate intermediate representation and optimization passes only when needed.
5. **Validation:** check the emitted module with [wasmparser](https://docs.rs/wasmparser/latest/wasmparser/) before running it.

Run modules in a browser or Wasmtime first. The host supplies capabilities through imports and calls exported functions. A custom host can [embed Wasmtime](https://docs.wasmtime.dev/lang.html); writing an execution engine is a separate, optional project.

## Proposed roadmap

1. **First working compiler:** `i32`, `i64`, `f32`, `f64`, `bool`, functions, locals, arithmetic, conditionals, basic loops, imports, and exports. Include strict checks, diagnostics, safe fixes, and tests.
2. **Data and memory:** add structs, typed pointers, explicit memory operations, then manual allocation and deallocation once lifetime rules are clear.
3. **Functional features:** add function values and composition helpers, sum types and pattern matching, then closures.
4. **Host integration:** build a custom host when concrete capability needs emerge.

### First milestone acceptance criteria

```cult
fn square(x: i32) -> i32 { x * x }
export fn main() -> i32 { square(7) }
```

- Compile this example to a tiny, standalone `.wasm` file with no imports or linked runtime. Record its byte size as a regression baseline.
- Validate the binary and call its exported `main` in a browser or Wasmtime. It must return `49`.
- Produce byte-identical output on repeated builds with the same inputs and settings.
- Exercise the remaining first-stage features in focused tests, including a call to a host import. Reject invalid programs with source-located errors.

### Proposed next compiler milestone: `int32` and `bool`

The current compiler uses Wasm `i32` implicitly. The next step could expose `int32` and `bool` (possibly `boolean`) in Cult source. This proposal is unimplemented and open to revision.

Support explicit type annotations and infer types from integer literals and `true` or `false`. Keep `bool` distinct from `int32` even though Wasm stores booleans as `i32` values `0` and `1`. Reject mixed-type operations and implicit coercions. Start with equality between values of the same type and ordering comparisons between integers, both returning `bool`. Consider `int64` later.

## Strict checks and fixes

Treat unused constants, variables, and imports, unreachable code, and implicit type coercions as errors. Require explicit mutation and pointer operations.

Give each diagnostic a stable code, a highlighted source span with line and column, a reason, and a suggested fix when possible. For example:

```text
error[E0001]: unused constant `limit`
 --> main.cult:2:11
  |
2 |     const limit = 10;
  |           ^^^^^
  = reason: `limit` is declared but never read
  = fix: remove the declaration `const limit = 10;`
```

Proposed CLI: `cult check` reports errors, `cult fix` applies safe edits on request, `cult build` emits Wasm, and `cult test` runs tests.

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

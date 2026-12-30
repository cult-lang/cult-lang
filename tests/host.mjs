import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const bytes = await readFile(process.argv[2]);
assert(WebAssembly.validate(bytes));
// Only types, imports, functions, a private table, exports, elements and code.
// In particular, no memory, globals, start function or data segments.
for (let pos = 8; pos < bytes.length;) {
  const section = bytes[pos++];
  assert([1, 2, 3, 4, 7, 9, 10].includes(section), `unexpected section ${section}`);
  let length = 0;
  let shift = 0;
  do {
    length += (bytes[pos] & 127) * 2 ** shift;
    shift += 7;
  } while (bytes[pos++] & 128);
  pos += length;
}
const module = await WebAssembly.compile(bytes);
const callbacks = process.argv[3] === "--callbacks";
assert.deepEqual(
  WebAssembly.Module.imports(module),
  process.argv.slice(callbacks ? 4 : 3).map((name) => ({ module: "cult_console_v1", name, kind: "function" })),
);
const names = callbacks ? ["start", "next", "on_click", "Choose", "main"] : ["start"];
assert.deepEqual(WebAssembly.Module.exports(module), names.map(name => ({ name, kind: "function" })));

const output = [];
const instance = await WebAssembly.instantiate(module, {
  cult_console_v1: {
    whisper_int32(value) {
      assert.equal(typeof value, "number");
      output.push(value);
    },
    whisper_int64(value) {
      assert.equal(typeof value, "bigint");
      output.push(value.toString());
    },
    whisper_bool(value) {
      assert(value === 0 || value === 1);
      output.push(value === 1);
    },
  },
});
assert.equal(output.length, 0);
if (callbacks) {
  assert.equal(Object.hasOwn(instance.exports, "increment"), false);
  const { next, on_click, Choose, main } = instance.exports;
  assert.deepEqual([next.length, on_click.length, Choose.length, main.length], [1, 0, 2, 1]);
  assert.equal(next(41), 42);
  assert.equal(Choose(1, 9007199254740993n), 9007199254740993n);
  assert.equal(Choose(0, 7n), -7n);
  assert.equal(main(42), 1);
  assert.equal(main(0), 0);
  assert.equal(on_click(), undefined);
  assert.deepEqual(output.splice(0), [3]);
}
assert.equal(instance.exports.start.length, 0);
assert.equal(instance.exports.start(), undefined);
const first = output.splice(0);
assert.equal(instance.exports.start(), undefined);
assert.deepEqual(output, first);
if (callbacks) {
  instance.exports.on_click();
  assert.deepEqual(output.splice(1), [3]);
}
for (const value of output) console.log(value);

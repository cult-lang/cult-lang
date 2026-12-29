import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const bytes = await readFile(process.argv[2]);
assert(WebAssembly.validate(bytes));
const module = await WebAssembly.compile(bytes);
assert.deepEqual(
  WebAssembly.Module.imports(module),
  process.argv.slice(3).map((name) => ({ module: "env", name, kind: "function" })),
);
assert.deepEqual(WebAssembly.Module.exports(module), [
  { name: "main", kind: "function" },
]);

const output = [];
const instance = await WebAssembly.instantiate(module, {
  env: {
    whisper(value) {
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
assert.equal(instance.exports.main.length, 0);
assert.equal(instance.exports.main(), undefined);
const first = output.splice(0);
assert.equal(instance.exports.main(), undefined);
assert.deepEqual(output, first);
for (const value of output) console.log(value);

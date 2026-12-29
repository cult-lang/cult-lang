import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const bytes = await readFile(process.argv[2]);
assert(WebAssembly.validate(bytes));
const module = await WebAssembly.compile(bytes);
assert.deepEqual(WebAssembly.Module.imports(module), [
  { module: "env", name: "whisper", kind: "function" },
]);
assert.deepEqual(WebAssembly.Module.exports(module), [
  { name: "main", kind: "function" },
]);

const output = [];
const instance = await WebAssembly.instantiate(module, {
  env: { whisper: (value) => output.push(value) },
});
assert.equal(output.length, 0);
assert.equal(instance.exports.main.length, 0);
assert.equal(instance.exports.main(), undefined);
for (const value of output) console.log(value);

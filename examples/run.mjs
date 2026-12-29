import { readFile } from "node:fs/promises";

const bytes = await readFile(process.argv[2]);
const { instance } = await WebAssembly.instantiate(bytes, {
  env: { whisper: (value) => console.log(value) },
});
instance.exports.main();

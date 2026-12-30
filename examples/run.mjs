import { readFile } from "node:fs/promises";

const bytes = await readFile(process.argv[2]);
const { instance } = await WebAssembly.instantiate(bytes, {
  env: {
    whisper: (value) => console.log(value),
    whisper_int64: (value) => console.log(value.toString()),
    whisper_bool: (value) => console.log(value === 1),
  },
});
instance.exports.start();

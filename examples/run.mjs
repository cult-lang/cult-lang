import { readFileSync } from "node:fs";

// JavaScript accepts arbitrary signatures for imported callbacks. Inspect the
// interface of an engine-validated Cult module before instantiation. Only
// function types with single-byte i32/i64 components occur in Cult output.
function checkInterface(bytes) {
  let pos = 8;
  function uint() {
    let value = 0;
    for (let shift = 0; shift < 35; shift += 7) {
      const byte = bytes[pos++];
      value += (byte & 127) * 2 ** shift;
      if (!(byte & 128)) return value;
    }
    throw new Error("invalid Wasm index");
  }
  function vector() {
    const length = uint();
    const data = bytes.subarray(pos, pos + length);
    pos += length;
    return data;
  }
  const decoder = new TextDecoder("utf-8", { ignoreBOM: true });
  const name = () => decoder.decode(vector());
  const types = [];
  const functions = [];
  let start;
  while (pos < bytes.length) {
    const section = bytes[pos++];
    const size = uint();
    const end = pos + size;
    if (section === 8) throw new Error("automatic Wasm start is forbidden");
    if ([1, 2, 3, 7].includes(section)) {
      for (let count = uint(); count > 0; count--) {
        if (section === 1) {
          if (bytes[pos++] !== 0x60) throw new Error("expected function type");
          const params = vector();
          const results = vector();
          if (!params.every(isScalar) || !results.every(isScalar)) {
            throw new Error("unsupported Cult value type");
          }
          types.push({ params, results });
        } else if (section === 2) {
          const module = name();
          const field = name();
          if (bytes[pos++] !== 0 || module !== "cult_console_v1") {
            throw new Error(`unsupported import ${module}.${field}`);
          }
          const type = types[uint()];
          const expected = field === "whisper_int64" ? 0x7e : 0x7f;
          if (!["whisper_int32", "whisper_int64", "whisper_bool"].includes(field) ||
              type.params.length !== 1 || type.params[0] !== expected || type.results.length) {
            throw new Error(`invalid console import ${field}`);
          }
          functions.push(type);
        } else if (section === 3) {
          functions.push(types[uint()]);
        } else {
          const field = name();
          if (bytes[pos++] !== 0) throw new Error("expected function export");
          const type = functions[uint()];
          if (field === "start") start = type;
        }
      }
      if (pos !== end) throw new Error("invalid Cult interface");
    }
    pos = end;
  }
  if (!start || start.params.length || start.results.length) {
    throw new Error("expected exported start: () -> ()");
  }
}

function isScalar(type) {
  return type === 0x7f || type === 0x7e;
}

async function runCult(bytes, writeLine) {
  const module = await WebAssembly.compile(bytes);
  checkInterface(bytes);
  const imports = {
    __proto__: null,
    cult_console_v1: {
      __proto__: null,
      whisper_int32: (n) => writeLine(n.toString()),
      whisper_int64: (n) => writeLine(n.toString()),
      whisper_bool(n) {
        if (n !== 0 && n !== 1) throw new Error("expected bool encoded as 0 or 1");
        writeLine(n === 1 ? "true" : "false");
      },
    },
  };
  const instance = await WebAssembly.instantiate(module, imports);
  instance.exports.start();
}

try {
  // `cult run` embeds this script via --eval (no script path) and pipes Wasm.
  if (process.argv.length > 3) throw new Error("usage: node host.mjs [file.wasm | -]");
  const input = process.argv.length === 1 || process.argv[2] === "-"
    ? 0
    : process.argv[2] ?? new URL("app.wasm", import.meta.url);
  await runCult(readFileSync(input), console.log);
} catch (error) {
  console.error(`Cult Node host: ${error.message}`);
  process.exitCode = 1;
}

import { readFileSync, realpathSync } from "node:fs";
import { pathToFileURL } from "node:url";

const i32 = 0x7f, i64 = 0x7e;
const signatures = {
  __proto__: null,
  cult_console_v1: {
    __proto__: null,
    whisper_int32: [[i32], []],
    whisper_int64: [[i64], []],
    whisper_bool: [[i32], []],
  },
  cult_graphics_v1: {
    __proto__: null,
    clear: [[i32], []],
    fill_rect: [[i32, i32, i32, i32, i32], []],
    get_width: [[], [i32]],
    get_height: [[], [i32]],
  },
};

function matches(actual, expected) {
  return actual.length === expected.length && actual.every((t, i) => t === expected[i]);
}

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
  let graphics;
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
          const expected = signatures[module]?.[field];
          if (bytes[pos++] !== 0 || !expected) {
            throw new Error(`unsupported import ${module}.${field}`);
          }
          const type = types[uint()];
          if (!matches(type.params, expected[0]) || !matches(type.results, expected[1])) {
            throw new Error(`invalid import signature ${module}.${field}`);
          }
          if (module === "cult_graphics_v1") {
            graphics ??= new Set();
            graphics.add(field);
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
  return graphics;
}

function isScalar(type) {
  return type === i32 || type === i64;
}

function dimension(value) {
  if (!Number.isInteger(value) || value < 0 || value > 0x7fffffff) {
    throw new Error("expected nonnegative int32 graphics dimension");
  }
  return value;
}

// Check every requested callback before instantiation. In particular, never
// let Wasm coerce a missing dimension result to zero.
function bindGraphics(fields, graphics) {
  const bindings = Object.create(null);
  for (const field of fields) {
    const callback = graphics?.[field];
    if (typeof callback !== "function") {
      throw new Error(`graphics capability unavailable: cult_graphics_v1.${field}`);
    }
    const call = callback.bind(graphics);
    if (field === "fill_rect") {
      bindings[field] = (x, y, w, h, color) => call(x, y, dimension(w), dimension(h), color);
    } else if (field === "clear") {
      bindings[field] = call;
    } else {
      bindings[field] = () => dimension(call());
    }
  }
  return bindings;
}

// An embedding host can supply synchronous methods named by cult_graphics_v1.
export async function runCult(bytes, writeLine, graphics) {
  const module = await WebAssembly.compile(bytes);
  const fields = checkInterface(bytes);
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
  if (fields) imports.cult_graphics_v1 = bindGraphics(fields, graphics);
  const instance = await WebAssembly.instantiate(module, imports);
  instance.exports.start();
}

async function main() {
  // `cult run` embeds this script via --eval (no script path) and pipes Wasm.
  if (process.argv.length > 3) throw new Error("usage: node host.mjs [file.wasm | -]");
  const input = process.argv.length === 1 || process.argv[2] === "-"
    ? 0
    : process.argv[2] ?? new URL("app.wasm", import.meta.url);
  await runCult(readFileSync(input), console.log);
}

// Older Node versions lack import.meta.main.
if (import.meta.main ?? (process.argv.length === 1 ||
    import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href)) {
  try {
    await main();
  } catch (error) {
    console.error(`Cult Node host: ${error.message}`);
    process.exitCode = 1;
  }
}

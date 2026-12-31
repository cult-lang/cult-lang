import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runCult } from "../examples/run.mjs";

const bytes = readFileSync(process.argv[2]);
assert(WebAssembly.validate(bytes));
const events = [];
const log = line => events.push(line);
const rgba = color => (color >>> 0).toString(16).padStart(8, "0");
const surface = {
  clear(color) { log(`clear ${rgba(color)}`); },
  fill_rect(x, y, w, h, color) { log(`rect ${x} ${y} ${w} ${h} ${rgba(color)}`); },
  get_width() { log("width"); return 640; },
  get_height() { log("height"); return 480; },
};

if (process.argv[3] === "--invalid") {
  await assert.rejects(runCult(bytes, log, surface), /import/);
  assert.deepEqual(events, []);
} else if (process.argv[3] === "--negative") {
  await assert.rejects(runCult(bytes, log, surface), /nonnegative int32/);
  assert.deepEqual(events, []);
} else {
  await assert.rejects(runCult(bytes, log, { ...surface, fill_rect: undefined }),
    /graphics capability unavailable: cult_graphics_v1.fill_rect/);
  assert.deepEqual(events, []);
  await runCult(bytes, log, surface);
  for (const line of events) console.log(line);
  for (const value of [undefined, -1, 1.5, 0x80000000]) {
    await assert.rejects(runCult(bytes, log, { ...surface, get_width: () => value }),
      /nonnegative int32/);
  }
}

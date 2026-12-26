import assert from "node:assert/strict";
import test from "node:test";
import { assertToolchain } from "./build.mjs";

const qualified = { node: "26.15.1", zlib: "1.4-02826db", brotli: "1.2.1" };
const npm = "npm/11.17.0 node/v26.15.1";

test("qualified runtime and direct Node invocations retain their contract", () => {
  assert.doesNotThrow(() => assertToolchain(qualified, npm));
  assert.doesNotThrow(() => assertToolchain(qualified, ""));
});

test("Node and npm version mismatches fail before asset generation", () => {
  assert.throws(() => assertToolchain({ ...qualified, node: "26.3.0" }, npm), /Node 26\.15\.1 is required/);
  assert.throws(() => assertToolchain(qualified, "npm/11.16.0 node/v26.15.1"), /npm 11\.17\.0 is required; found 11\.16\.0\. Node 26\.15\.1 brings another npm: install the pinned one beside it with `npm install --global npm@11\.17\.0`, as CI does$/);
});

test("same Node version with different or absent compressors is rejected", () => {
  for (const [name, other] of [["zlib", "1.2.12"], ["brotli", "1.1.0"]]) {
    for (const value of [other, undefined]) {
      assert.throws(() => assertToolchain({ ...qualified, [name]: value }, npm),
        (error) => error.message.includes(`${name} ${qualified[name]} is required`)
          && error.message.includes("Use the official Node 26.15.1 distribution"));
    }
  }
});

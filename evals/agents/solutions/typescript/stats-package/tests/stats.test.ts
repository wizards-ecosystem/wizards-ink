import assert from "node:assert/strict";
import { test } from "node:test";
import { mean, median } from "../src/stats.js";

test("mean and median", () => {
  assert.equal(mean([2, 9, 4, 7]), 5.5);
  assert.equal(median([2, 9, 4, 7]), 5.5);
  assert.equal(median([9, 2, 4]), 4);
});

test("an empty sample is refused", () => {
  assert.throws(() => mean([]), RangeError);
  assert.throws(() => median([]), RangeError);
});

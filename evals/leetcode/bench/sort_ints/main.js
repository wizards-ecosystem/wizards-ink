// WZAUDIT: bench sort_ints twin (Node). Same LCG, Array.prototype.sort with a numeric comparator,
// same checksum line as main.wzi.
"use strict";

function nextState(state) {
  return (state * 48271) % 2147483647;
}

function main() {
  const n = 1_000_000;
  const modulus = 1_000_000_007;
  const values = new Array(n).fill(0);
  let state = 12345;
  for (let i = 0; i < n; i++) {
    state = nextState(state);
    values[i] = state;
  }
  values.sort((a, b) => a - b);
  let checksum = 0;
  for (const v of values) {
    checksum = (checksum * 31 + v) % modulus;
  }
  const last = n - 1;
  console.log(`sort_ints n=${n} first=${values[0]} last=${values[last]} checksum=${checksum}`);
}

main();

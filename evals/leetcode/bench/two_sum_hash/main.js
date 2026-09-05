// WZAUDIT: bench two_sum_hash twin (Node). Same LCG, same Map pass, same checksum line as main.wzi.
"use strict";

function nextState(state) {
  return (state * 48271) % 2147483647;
}

function main() {
  const n = 1_000_000;
  const modulus = 1_000_000_007;
  const target = 1_999_999;
  const values = new Array(n).fill(0);
  let state = 12345;
  for (let i = 0; i < n; i++) {
    state = nextState(state);
    values[i] = state % 2_000_000;
  }
  const seen = new Map();
  let matches = 0;
  let checksum = 0;
  for (let i = 0; i < n; i++) {
    const value = values[i];
    const found = seen.get(target - value);
    const j = found === undefined ? -1 : found;
    if (j >= 0) {
      matches += 1;
      checksum = (checksum * 31 + j) % modulus;
      checksum = (checksum * 31 + i) % modulus;
    }
    seen.set(value, i);
  }
  checksum = (checksum * 31 + matches) % modulus;
  console.log(`two_sum_hash n=${n} matches=${matches} checksum=${checksum}`);
}

main();

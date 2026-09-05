// WZAUDIT: bench string_build twin (Node). Same LCG pieces, join, split, Number parse, same
// checksum line as main.wzi.
"use strict";

function nextState(state) {
  return (state * 48271) % 2147483647;
}

function main() {
  const n = 1_000_000;
  const modulus = 1_000_000_007;
  const parts = [];
  let state = 12345;
  for (let k = 0; k < n; k++) {
    state = nextState(state);
    const v = state % 1_000_000;
    parts.push(`${v}`);
  }
  const joined = parts.join(",");
  const pieces = joined.split(",");
  let checksum = 0;
  for (const p of pieces) {
    checksum = (checksum * 31 + Number(p)) % modulus;
  }
  console.log(`string_build len=${joined.length} pieces=${pieces.length} checksum=${checksum}`);
}

main();

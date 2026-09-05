// WZAUDIT: bench backtracking_permutations twin (Node). Same backtracking over 1..=9, each leaf
// pushes a slice copy of the current array, same checksum line as main.wzi.
"use strict";

function permute(current, used, results, n) {
  if (current.length === n) {
    results.push(current.slice());
    return;
  }
  for (let i = 0; i < n; i++) {
    if (used[i]) continue;
    used[i] = true;
    current.push(i + 1);
    permute(current, used, results, n);
    current.pop();
    used[i] = false;
  }
}

function main() {
  const n = 9;
  const modulus = 1_000_000_007;
  const current = [];
  const used = new Array(n).fill(false);
  const results = [];
  permute(current, used, results, n);
  let checksum = 0;
  for (const p of results) {
    for (const x of p) {
      checksum = (checksum * 31 + x) % modulus;
    }
  }
  console.log(`backtracking_permutations count=${results.length} checksum=${checksum}`);
}

main();

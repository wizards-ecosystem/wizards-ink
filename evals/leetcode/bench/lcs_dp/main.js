// WZAUDIT: bench lcs_dp twin (Node). Same LCG strings, full 2-D table, same checksum line as main.wzi.
"use strict";

function nextState(state) {
  return (state * 48271) % 2147483647;
}

function main() {
  const m = 3000;
  const n = 3000;
  const modulus = 1_000_000_007;
  let state = 12345;
  let pieces = [];
  for (let k = 0; k < m; k++) {
    state = nextState(state);
    pieces.push(String.fromCharCode(97 + (state % 4)));
  }
  const a = pieces.join("");
  pieces = [];
  for (let k = 0; k < n; k++) {
    state = nextState(state);
    pieces.push(String.fromCharCode(97 + (state % 4)));
  }
  const b = pieces.join("");
  const ac = Array.from(a, (c) => c.charCodeAt(0));
  const bc = Array.from(b, (c) => c.charCodeAt(0));
  const dp = [];
  for (let i = 0; i <= m; i++) {
    dp.push(new Array(n + 1).fill(0));
  }
  for (let i = 1; i <= m; i++) {
    for (let j = 1; j <= n; j++) {
      if (ac[i - 1] === bc[j - 1]) {
        dp[i][j] = dp[i - 1][j - 1] + 1;
      } else {
        dp[i][j] = Math.max(dp[i - 1][j], dp[i][j - 1]);
      }
    }
  }
  let checksum = 0;
  for (let i = 0; i <= m; i++) {
    checksum = (checksum * 31 + dp[i][n]) % modulus;
  }
  console.log(`lcs_dp lcs=${dp[m][n]} checksum=${checksum}`);
}

main();

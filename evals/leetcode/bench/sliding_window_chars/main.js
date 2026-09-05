// WZAUDIT: bench sliding_window_chars twin (Node). Same LCG text, Map of last positions keyed by
// one-character strings, same checksum line as main.wzi.
"use strict";

function nextState(state) {
  return (state * 48271) % 2147483647;
}

function main() {
  const n = 1_000_000;
  const modulus = 1_000_000_007;
  const pieces = [];
  let state = 12345;
  for (let k = 0; k < n; k++) {
    state = nextState(state);
    pieces.push(String.fromCharCode(97 + (state % 26)));
  }
  const text = pieces.join("");
  const chars = Array.from(text);
  const last = new Map();
  let start = 0;
  let best = 0;
  let checksum = 0;
  for (let i = 0; i < chars.length; i++) {
    const c = chars[i];
    const found = last.get(c);
    const j = found === undefined ? -1 : found;
    if (j >= start) start = j + 1;
    last.set(c, i);
    const width = i - start + 1;
    if (width > best) best = width;
    checksum = (checksum * 31 + width) % modulus;
  }
  console.log(`sliding_window_chars len=${chars.length} best=${best} checksum=${checksum}`);
}

main();

// WZAUDIT: bench fib_recursive twin (Node). Naive fib(32), same line as main.wzi.
"use strict";

function fib(n) {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}

function main() {
  const value = fib(32);
  const modulus = 1_000_000_007;
  console.log(`fib_recursive fib32=${value} checksum=${value % modulus}`);
}

main();

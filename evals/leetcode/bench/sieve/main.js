// WZAUDIT: bench sieve twin (Node). Same sieve to 10_000_000 over a plain Array of booleans,
// same checksum line as main.wzi.
"use strict";

function main() {
  const limit = 10_000_000;
  const modulus = 1_000_000_007;
  const composite = new Array(limit + 1).fill(false);
  let count = 0;
  let checksum = 0;
  for (let i = 2; i <= limit; i++) {
    if (!composite[i]) {
      count += 1;
      checksum = (checksum * 31 + i) % modulus;
      if (i * i <= limit) {
        for (let j = i * i; j <= limit; j += i) {
          composite[j] = true;
        }
      }
    }
  }
  console.log(`sieve count=${count} checksum=${checksum}`);
}

main();

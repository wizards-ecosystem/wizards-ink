import { readFileSync } from "node:fs";

const counts = new Map<string, number>();
for (const word of readFileSync(0, "utf8").toLowerCase().split(/\s+/)) {
  if (word !== "") counts.set(word, (counts.get(word) ?? 0) + 1);
}
const ranked = [...counts].sort(([a, m], [b, n]) => n - m || (a < b ? -1 : 1));
for (const [word, count] of ranked) {
  console.log(`${word} ${count}`);
}

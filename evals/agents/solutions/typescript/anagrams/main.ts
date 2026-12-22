import { readFileSync } from "node:fs";

const words = readFileSync(0, "utf8").split("\n").filter((word) => word !== "");
const groups = Map.groupBy(words, (word) => [...word.toLowerCase()].sort().join(""));
const found = [...groups.values()].filter((group) => group.length > 1);
found.sort((a, b) => b.length - a.length || (a[0]! < b[0]! ? -1 : 1));
for (const group of found) {
  console.log(group.join(" "));
}

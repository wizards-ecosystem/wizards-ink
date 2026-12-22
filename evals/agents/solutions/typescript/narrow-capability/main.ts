import { readFileSync } from "node:fs";

const read = (name: string): string => readFileSync(`pages/${name}`, "utf8").trim();

for (const name of read("index.txt").split("\n")) {
  try {
    console.log(`${name}: ${read(name).split(" ").length} words`);
  } catch {
    console.log(`${name}: refused`);
  }
}

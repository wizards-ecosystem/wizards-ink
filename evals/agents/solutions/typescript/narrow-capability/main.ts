import { readFileSync } from "node:fs";

const words = readFileSync("data/notes.txt", "utf8").trim().split(" ");
console.log(`notes.txt has ${words.length} words`);

function readable(path: string): boolean {
  try {
    readFileSync(path);
    return true;
  } catch {
    return false;
  }
}

console.log(readable("data/../outside.txt") ? "escaped the directory" : "outside.txt is out of reach");

import { readFileSync } from "node:fs";

class BadDuration extends Error {
  constructor(line: number, text: string) {
    super(`line ${line}: bad duration: ${text}`);
  }
}

function parseLine(number: number, text: string): number {
  const match = /^(\d+):([0-5]\d)$/.exec(text);
  if (match === null) throw new BadDuration(number, text);
  return Number(match[1]) * 60 + Number(match[2]);
}

function total(lines: string[]): number {
  return lines.reduce((sum, text, index) => sum + parseLine(index + 1, text), 0);
}

function main(): void {
  const input = readFileSync(0, "utf8").replace(/\n$/, "");
  try {
    console.log(`total: ${total(input === "" ? [] : input.split("\n"))} seconds`);
  } catch (error) {
    if (!(error instanceof BadDuration)) throw error;
    console.log(error.message);
    process.exitCode = 1;
  }
}

main();

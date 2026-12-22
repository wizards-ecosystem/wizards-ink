import { readFileSync } from "node:fs";

class NotANumber extends Error {
  constructor(line: number, text: string) {
    super(`line ${line}: not a number: ${text}`);
  }
}

function parseLine(number: number, text: string): number {
  if (!/^[+-]?\d+$/.test(text.trim())) throw new NotANumber(number, text);
  return Number(text);
}

function sumLines(lines: string[]): number {
  return lines.reduce((total, text, index) => total + parseLine(index + 1, text), 0);
}

function main(): void {
  const input = readFileSync(0, "utf8").replace(/\n$/, "");
  try {
    console.log(`sum: ${sumLines(input === "" ? [] : input.split("\n"))}`);
  } catch (error) {
    if (!(error instanceof NotANumber)) throw error;
    console.log(error.message);
    process.exitCode = 1;
  }
}

main();

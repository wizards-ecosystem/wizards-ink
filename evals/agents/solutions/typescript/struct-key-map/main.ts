import { readFileSync } from "node:fs";

type Birthday = { month: number; day: number };

const key = ({ month, day }: Birthday): string => `${month}-${day}`;

function parse(line: string): { name: string; birthday: Birthday } {
  const [, name, month, day] = /^(\S+) (\d+)-(\d+)$/.exec(line) ?? [];
  if (name === undefined) throw new Error(`not a birthday: ${line}`);
  return { name, birthday: { month: Number(month), day: Number(day) } };
}

const people = new Map<string, string[]>();
for (const line of readFileSync(0, "utf8").trim().split("\n")) {
  const { name, birthday } = parse(line);
  const names = people.get(key(birthday)) ?? [];
  people.set(key(birthday), [...names, name]);
}
for (const [birthday, names] of people) {
  console.log(`${birthday}: ${names.join(", ")}`);
}

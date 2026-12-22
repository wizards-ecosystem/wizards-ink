import { readFileSync } from "node:fs";

type Position = { x: number; y: number };

const key = ({ x, y }: Position): string => `${x},${y}`;

function step({ x, y }: Position, move: string): Position {
  switch (move) {
    case "U":
      return { x, y: y + 1 };
    case "D":
      return { x, y: y - 1 };
    case "L":
      return { x: x - 1, y };
    case "R":
      return { x: x + 1, y };
    default:
      throw new Error(`unknown move ${move}`);
  }
}

let at: Position = { x: 0, y: 0 };
const visits = new Map([[key(at), 1]]);
for (const move of readFileSync(0, "utf8").trim()) {
  at = step(at, move);
  visits.set(key(at), (visits.get(key(at)) ?? 0) + 1);
}
for (const [position, count] of visits) {
  console.log(`${position}: ${count}`);
}

import { CountQueuingStrategy, TransformStream, type ReadableStream, type WritableStreamDefaultWriter } from "node:stream/web";

type Group = { gate: string; size: number };

async function admit(gate: string, sizes: number[], out: WritableStreamDefaultWriter<Group>): Promise<void> {
  for (const size of sizes) {
    await out.write({ gate, size });
  }
}

async function count(arrivals: ReadableStream<Group>): Promise<Map<string, number[]>> {
  const groups = new Map<string, number[]>();
  for await (const { gate, size } of arrivals) {
    groups.set(gate, [...(groups.get(gate) ?? []), size]);
  }
  return groups;
}

const { readable, writable } = new TransformStream<Group, Group>(undefined, new CountQueuingStrategy({ highWaterMark: 2 }));
const counter = count(readable);
const out = writable.getWriter();
await Promise.all([admit("north", [3, 5, 2], out), admit("south", [4, 1, 6, 7], out)]);
await out.close();
const groups = await counter;
const describe = (gate: string): string => {
  const sizes = groups.get(gate) ?? [];
  return `${gate} ${sizes.reduce((sum, size) => sum + size, 0)} in ${sizes.length} groups`;
};
console.log(`${describe("north")}, ${describe("south")}`);

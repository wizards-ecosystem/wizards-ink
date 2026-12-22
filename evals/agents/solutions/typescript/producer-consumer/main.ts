import { CountQueuingStrategy, TransformStream, type ReadableStream, type WritableStream } from "node:stream/web";

async function produce(out: WritableStream<number>, last: number): Promise<void> {
  const writer = out.getWriter();
  for (let n = 1; n <= last; n++) {
    await writer.ready;
    void writer.write(n);
  }
  await writer.close();
}

async function consume(input: ReadableStream<number>): Promise<number> {
  let total = 0;
  for await (const n of input) total += n;
  return total;
}

async function sumTo(last: number): Promise<number> {
  const numbers = new TransformStream<number, number>(undefined, new CountQueuingStrategy({ highWaterMark: 4 }));
  const [total] = await Promise.all([consume(numbers.readable), produce(numbers.writable, last)]);
  return total;
}

console.log(`sum of first 10: ${await sumTo(10)}`);

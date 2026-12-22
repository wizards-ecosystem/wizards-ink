import { CountQueuingStrategy, ReadableStream, TransformStream } from "node:stream/web";

function* naturals(): Generator<number> {
  for (let n = 1; ; n++) yield n;
}

async function sumFirst(count: number): Promise<number> {
  const numbers = new TransformStream<number, number>(undefined, new CountQueuingStrategy({ highWaterMark: 4 }));
  const stop = new AbortController();
  const producer = ReadableStream.from(naturals()).pipeTo(numbers.writable, { signal: stop.signal });
  const reader = numbers.readable.getReader();
  let total = 0;
  for (let i = 0; i < count; i++) {
    total += (await reader.read()).value ?? 0;
  }
  stop.abort();
  await producer.catch((error: unknown) => {
    if (error !== stop.signal.reason) throw error;
  });
  return total;
}

console.log(`sum of first 10: ${await sumFirst(10)}`);

import { CountQueuingStrategy, ReadableStream, TransformStream } from "node:stream/web";

function* readForever(): Generator<number> {
  try {
    for (let reading = 12; ; reading += 3) yield reading;
  } finally {
    console.log("probe released");
  }
}

async function firstAbove(limit: number): Promise<number> {
  const readings = new TransformStream<number, number>(undefined, new CountQueuingStrategy({ highWaterMark: 2 }));
  const stop = new AbortController();
  const probe = ReadableStream.from(readForever()).pipeTo(readings.writable, { signal: stop.signal });
  const reader = readings.readable.getReader();
  let reading = 0;
  while (reading <= limit) {
    reading = (await reader.read()).value ?? 0;
  }
  stop.abort();
  await probe.catch((error: unknown) => {
    if (error !== stop.signal.reason) throw error;
  });
  return reading;
}

console.log(`first above 40: ${await firstAbove(40)}`);

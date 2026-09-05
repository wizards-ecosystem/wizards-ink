# WZAUDIT: Python reference for probes/conc_pipeline_running_max.wzi. asyncio queues with
# Queue.shutdown() (3.13+) as the close signal and TaskGroup as the scope. A capacity of 0
# means unbounded here, so the rendezvous case has no Python spelling.
import asyncio
import time


def build(n):
    xs, seed = [], 5
    for _ in range(n):
        seed = (seed * 1103515245 + 12345) % 2147483648
        xs.append(seed % 1000000 - 500000)
    return xs


async def produce(xs, out):
    for x in xs:
        await out.put(x)
    out.shutdown()


async def running_max_stage(inp, out):
    best = None
    try:
        while True:
            x = await inp.get()
            best = x if best is None else max(best, x)
            await out.put(best)
    except asyncio.QueueShutDown:
        out.shutdown()


def seq_running_max(xs):
    out, best = [], None
    for x in xs:
        best = x if best is None else max(best, x)
        out.append(best)
    return out


async def par_running_max(xs, capacity):
    raw = asyncio.Queue(capacity)
    maxes = asyncio.Queue(capacity)
    out = []
    async with asyncio.TaskGroup() as tg:
        tg.create_task(produce(xs, raw))
        tg.create_task(running_max_stage(raw, maxes))
        try:
            while True:
                out.append(await maxes.get())
        except asyncio.QueueShutDown:
            pass
    return out


if __name__ == "__main__":
    xs = build(200_000)
    t0 = time.perf_counter()
    a = seq_running_max(xs)
    t1 = time.perf_counter()
    b = asyncio.run(par_running_max(xs, 64))
    t2 = time.perf_counter()
    print(f"bench pipeline_running_max seq_ms={int((t1 - t0) * 1000)} conc_ms={int((t2 - t1) * 1000)} same={str(a == b).lower()} n=200000 capacity=64")

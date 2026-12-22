import asyncio


async def produce(out: asyncio.Queue[int], last: int) -> None:
    for n in range(1, last + 1):
        await out.put(n)
    out.shutdown()


async def consume(numbers: asyncio.Queue[int]) -> int:
    total = 0
    while True:
        try:
            total += await numbers.get()
        except asyncio.QueueShutDown:
            return total


async def sum_to(last: int) -> int:
    numbers: asyncio.Queue[int] = asyncio.Queue(maxsize=4)
    async with asyncio.TaskGroup() as tasks:
        tasks.create_task(produce(numbers, last))
        consumer = tasks.create_task(consume(numbers))
    return consumer.result()


print(f"sum of first 10: {asyncio.run(sum_to(10))}")

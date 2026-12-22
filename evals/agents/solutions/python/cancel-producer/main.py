import asyncio
from contextlib import suppress
from itertools import count


async def naturals(out: asyncio.Queue[int]) -> None:
    for n in count(1):
        await out.put(n)


async def sum_first(wanted: int) -> int:
    numbers: asyncio.Queue[int] = asyncio.Queue(maxsize=4)
    producer = asyncio.create_task(naturals(numbers))
    total = 0
    for _ in range(wanted):
        total += await numbers.get()
    producer.cancel()
    with suppress(asyncio.CancelledError):
        await producer
    return total


print(f"sum of first 10: {asyncio.run(sum_first(10))}")

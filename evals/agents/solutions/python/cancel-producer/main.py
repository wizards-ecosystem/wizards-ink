import asyncio
from contextlib import suppress
from itertools import count


async def read_forever(out: asyncio.Queue[int]) -> None:
    try:
        for reading in count(12, 3):
            await out.put(reading)
    finally:
        print("probe released")


async def first_above(limit: int) -> int:
    readings: asyncio.Queue[int] = asyncio.Queue(maxsize=2)
    probe = asyncio.create_task(read_forever(readings))
    while (reading := await readings.get()) <= limit:
        pass
    probe.cancel()
    with suppress(asyncio.CancelledError):
        await probe
    return reading


print(f"first above 40: {asyncio.run(first_above(40))}")

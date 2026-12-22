import asyncio
from collections import defaultdict

type Arrivals = asyncio.Queue[tuple[str, int]]


async def admit(gate: str, sizes: list[int], arrivals: Arrivals) -> None:
    for size in sizes:
        await arrivals.put((gate, size))


async def count(arrivals: Arrivals) -> dict[str, list[int]]:
    groups: defaultdict[str, list[int]] = defaultdict(list)
    while True:
        try:
            gate, size = await arrivals.get()
        except asyncio.QueueShutDown:
            return groups
        groups[gate].append(size)


async def main() -> None:
    arrivals: Arrivals = asyncio.Queue(maxsize=2)
    async with asyncio.TaskGroup() as tasks:
        counter = tasks.create_task(count(arrivals))
        async with asyncio.TaskGroup() as gates:
            gates.create_task(admit("north", [3, 5, 2], arrivals))
            gates.create_task(admit("south", [4, 1, 6, 7], arrivals))
        arrivals.shutdown()
    groups = counter.result()
    print(", ".join(f"{gate} {sum(groups[gate])} in {len(groups[gate])} groups" for gate in ("north", "south")))


asyncio.run(main())

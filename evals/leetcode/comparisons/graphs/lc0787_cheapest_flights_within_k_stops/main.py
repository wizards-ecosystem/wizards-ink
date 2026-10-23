import json
import math
import sys
import tracemalloc


def find_cheapest_price(n, flights, src, dst, k):
    cost = [math.inf] * n
    cost[src] = 0
    for _ in range(k + 1):
        before = cost.copy()
        for start, end, price in flights:
            if before[start] + price < cost[end]:
                cost[end] = before[start] + price
    return -1 if cost[dst] == math.inf else cost[dst]


def main():
    assert len(sys.argv) == 2 or len(sys.argv) == 3 and sys.argv[2] == "--observe"
    observe = len(sys.argv) == 3
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for index, line in enumerate(lines):
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        k, numbers = parsed[0], parsed[1:]
        assert len(numbers) >= 4
        n, src, dst, count = numbers[:4]
        assert count >= 0 and len(numbers) == 4 + 3 * count
        flights = [numbers[i:i + 3] for i in range(4, len(numbers), 3)]
        if observe:
            find_cheapest_price(n, flights, src, dst, k)
            tracemalloc.start()
            answer = find_cheapest_price(n, flights, src, dst, k)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = find_cheapest_price(n, flights, src, dst, k)
        print(f"R {answer}")


if __name__ == "__main__":
    main()

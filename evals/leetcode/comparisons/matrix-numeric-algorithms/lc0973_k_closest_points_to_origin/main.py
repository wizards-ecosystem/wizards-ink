# WZAUDIT: original numeric/matrix solver with strict integer transport.

import json
import sys
import tracemalloc
import heapq


def k_closest(points, count):
    farthest = []
    for x, y in points:
        heapq.heappush(farthest, (-(x * x + y * y), x, y))
        if len(farthest) > count:
            heapq.heappop(farthest)
    answer = [None] * len(farthest)
    for index in range(len(answer) - 1, -1, -1):
        _, x, y = heapq.heappop(farthest)
        answer[index] = (x, y)
    return answer


def main():
    assert len(sys.argv) == 2 or len(sys.argv) == 3 and sys.argv[2] == "--observe"
    observe = len(sys.argv) == 3
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for index, line in enumerate(lines):
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert all(str(value) == token for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert len(numbers) >= 1
        count = numbers[0]
        assert count >= 0 and 2 * count == len(numbers) - 1
        pairs = list(zip(numbers[1:1 + count], numbers[1 + count:]))
        if observe:
            k_closest(pairs, parameter)
            tracemalloc.start()
            answer = k_closest(pairs, parameter)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = k_closest(pairs, parameter)
        flat = [len(answer), *[v for pair in answer for v in pair]]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

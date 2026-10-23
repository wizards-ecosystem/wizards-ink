import json
import sys
import tracemalloc


def min_cost_connect_points(points):
    n = len(points)
    joined = [False] * n
    distance = [abs(x - points[0][0]) + abs(y - points[0][1]) for x, y in points]
    joined[0] = True
    total = 0
    for _ in range(n - 1):
        following = min((i for i in range(n) if not joined[i]), key=distance.__getitem__)
        joined[following] = True
        total += distance[following]
        fx, fy = points[following]
        for i, (x, y) in enumerate(points):
            if not joined[i]:
                distance[i] = min(distance[i], abs(x - fx) + abs(y - fy))
    return total


def read_tuples(numbers, width):
    assert numbers and numbers[0] >= 0 and numbers[0] * width == len(numbers) - 1
    return [numbers[i:i + width] for i in range(1, len(numbers), width)]


def main():
    assert len(sys.argv) == 2 or len(sys.argv) == 3 and sys.argv[2] == "--observe"
    observe = len(sys.argv) == 3
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for index, line in enumerate(lines):
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert parameter == 0
        points = read_tuples(numbers, 2)
        if observe:
            min_cost_connect_points(points)
            tracemalloc.start()
            answer = min_cost_connect_points(points)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = min_cost_connect_points(points)
        print(f"R {answer}")


if __name__ == "__main__":
    main()

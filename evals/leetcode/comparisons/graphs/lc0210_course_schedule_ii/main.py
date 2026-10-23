import json
import sys
import tracemalloc


def find_order(num_courses, prerequisites):
    followers = [[] for _ in range(num_courses)]
    incoming = [0] * num_courses
    for course, before in prerequisites:
        followers[before].append(course)
        incoming[course] += 1
    order = [course for course in range(num_courses) if incoming[course] == 0]
    for course in order:
        for later in followers[course]:
            incoming[later] -= 1
            if incoming[later] == 0:
                order.append(later)
    return order if len(order) == num_courses else []


def read_edges(numbers, width):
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
        assert parameter >= 0
        edges = read_edges(numbers, 2)
        if observe:
            find_order(parameter, edges)
            tracemalloc.start()
            answer = find_order(parameter, edges)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = find_order(parameter, edges)
        print("R" + (" " + " ".join(map(str, answer)) if answer else ""))


if __name__ == "__main__":
    main()

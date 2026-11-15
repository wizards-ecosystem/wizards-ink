import sys
from collections import deque


def can_finish(edges, count):
    followers, incoming = [[] for _ in range(count)], [0] * count
    for course, prerequisite in edges:
        followers[prerequisite].append(course)
        incoming[course] += 1
    queue = deque(index for index, degree in enumerate(incoming) if degree == 0)
    completed = 0
    while queue:
        course = queue.popleft()
        completed += 1
        for follower in followers[course]:
            incoming[follower] -= 1
            if incoming[follower] == 0:
                queue.append(follower)
    return completed == count


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert len(numbers) >= 1
        edge_count, cursor = numbers[0], 1
        assert edge_count >= 0 and edge_count * 2 == len(numbers) - cursor
        edges = [tuple(numbers[i:i + 2]) for i in range(cursor, len(numbers), 2)]
        answer = can_finish(edges, parameter)
        flat = [int(answer)]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

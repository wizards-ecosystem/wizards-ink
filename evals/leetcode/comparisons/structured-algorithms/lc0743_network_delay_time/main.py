import sys
import heapq


def network_delay_time(edges, count, source):
    followers = [[] for _ in range(count)]
    for first, second, weight in edges:
        followers[first - 1].append((second - 1, weight))
    distance = [float("inf")] * count
    distance[source - 1] = 0
    queue = [(0, source - 1)]
    while queue:
        elapsed, node = heapq.heappop(queue)
        if elapsed != distance[node]:
            continue
        for following, weight in followers[node]:
            candidate = elapsed + weight
            if candidate < distance[following]:
                distance[following] = candidate
                heapq.heappush(queue, (candidate, following))
    answer = max(distance)
    return -1 if answer == float("inf") else answer


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert len(numbers) >= 2
        count, edge_count, cursor = numbers[0], numbers[1], 2
        assert edge_count >= 0 and edge_count * 3 == len(numbers) - cursor
        edges = [tuple(numbers[i:i + 3]) for i in range(cursor, len(numbers), 3)]
        answer = network_delay_time(edges, count, parameter)
        flat = [int(answer)]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

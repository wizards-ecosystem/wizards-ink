# WZAUDIT: bench dijkstra_heap twin (Python). Same LCG graph, heapq of (distance, node) tuples
# with lazy deletion, same checksum line as main.wzi.
import heapq


def next_state(state):
    return (state * 48271) % 2147483647


def main():
    n = 100_000
    m = 500_000
    modulus = 1_000_000_007
    inf = 1_000_000_000_000
    adj = [[] for _ in range(n)]
    state = 12345
    for _ in range(m):
        state = next_state(state)
        u = state % n
        state = next_state(state)
        v = state % n
        state = next_state(state)
        w = state % 1000 + 1
        adj[u].append((v, w))
        adj[v].append((u, w))
    dist = [inf] * n
    heap = []
    dist[0] = 0
    heapq.heappush(heap, (0, 0))
    while heap:
        d, u = heapq.heappop(heap)
        if d > dist[u]:
            continue
        for v, w in adj[u]:
            nd = d + w
            if nd < dist[v]:
                dist[v] = nd
                heapq.heappush(heap, (nd, v))
    reached = 0
    checksum = 0
    for d in dist:
        if d < inf:
            reached += 1
            checksum = (checksum * 31 + d) % modulus
    print(f"dijkstra_heap reached={reached} checksum={checksum}")


main()

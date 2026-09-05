# WZAUDIT: bench bfs_grid twin (Python). Same LCG walls, collections.deque BFS in the same
# neighbor order, same checksum line as main.wzi.
from collections import deque


def next_state(state):
    return (state * 48271) % 2147483647


def main():
    rows = 1500
    cols = 1500
    modulus = 1_000_000_007
    wall = [[False] * cols for _ in range(rows)]
    state = 12345
    for r in range(rows):
        for c in range(cols):
            state = next_state(state)
            wall[r][c] = state % 100 < 30
    wall[0][0] = False
    dist = [[-1] * cols for _ in range(rows)]
    queue = deque()
    dist[0][0] = 0
    queue.append((0, 0))
    reached = 0
    checksum = 0
    while queue:
        r, c = queue.popleft()
        d = dist[r][c]
        reached += 1
        checksum = (checksum * 31 + d) % modulus
        if r > 0 and not wall[r - 1][c] and dist[r - 1][c] == -1:
            dist[r - 1][c] = d + 1
            queue.append((r - 1, c))
        if r + 1 < rows and not wall[r + 1][c] and dist[r + 1][c] == -1:
            dist[r + 1][c] = d + 1
            queue.append((r + 1, c))
        if c > 0 and not wall[r][c - 1] and dist[r][c - 1] == -1:
            dist[r][c - 1] = d + 1
            queue.append((r, c - 1))
        if c + 1 < cols and not wall[r][c + 1] and dist[r][c + 1] == -1:
            dist[r][c + 1] = d + 1
            queue.append((r, c + 1))
    print(f"bfs_grid reached={reached} checksum={checksum}")


main()

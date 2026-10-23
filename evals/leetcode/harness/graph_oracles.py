"""WZAUDIT: complete independent expectations for grid, edge-list and word-graph contracts."""

import heapq
import itertools
import random

from comparison_inputs import admitted, checked_output, expectation, identities, inventory

FAMILY = "graphs"
STEPS = ((-1, 0), (1, 0), (0, -1), (0, 1))


def finished(cursor, numbers):
    if cursor != len(numbers):
        raise ValueError("trailing payload values")


def read_grid(numbers, cursor):
    if len(numbers) - cursor < 2:
        raise ValueError("missing grid dimensions")
    rows, cols = numbers[cursor], numbers[cursor + 1]
    cursor += 2
    if rows < 0 or cols < 0 or rows * cols > len(numbers) - cursor:
        raise ValueError("invalid grid dimensions")
    cells = [numbers[cursor + r * cols:cursor + (r + 1) * cols] for r in range(rows)]
    return cells, cursor + rows * cols


def one_grid(numbers):
    cells, cursor = read_grid(numbers, 0)
    finished(cursor, numbers)
    return (cells,)


def grid_wire(cells):
    return [len(cells), len(cells[0]), *[v for row in cells for v in row]]


def admit_grid(cells, high, values):
    if not 1 <= len(cells) <= high or not 1 <= len(cells[0]) <= high:
        raise ValueError("grid dimensions violate original bounds")
    if any(v not in values for row in cells for v in row):
        raise ValueError("grid cell outside the original alphabet")


def neighbours(cells, r, c):
    for dr, dc in STEPS:
        y, x = r + dr, c + dc
        if 0 <= y < len(cells) and 0 <= x < len(cells[0]):
            yield y, x


def components(cells, joined):
    """Union-find over cells; `joined(a, b)` says whether two adjacent cells share a group."""
    cols = len(cells[0])
    parent = list(range(len(cells) * cols))

    def root(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    for r, row in enumerate(cells):
        for c in range(cols):
            for y, x in ((r + 1, c), (r, c + 1)):
                if y < len(cells) and x < cols and joined(cells[r][c], cells[y][x]):
                    parent[root(r * cols + c)] = root(y * cols + x)
    return [root(i) for i in range(len(parent))]


def binary_grids(rows, cols):
    for code in range(1 << rows * cols):
        yield [[code >> (r * cols + c) & 1 for c in range(cols)] for r in range(rows)]


def checkerboard(rows, cols):
    return [[1 - (r + c) % 2 for c in range(cols)] for r in range(rows)]


def serpentine(rows, cols, land=1, water=0):
    cells = [[water] * cols for _ in range(rows)]
    for r in range(rows):
        if r % 2 == 0:
            cells[r] = [land] * cols
        else:
            cells[r][cols - 1 if r % 4 == 1 else 0] = land
    return cells


def admit_695(data, parameter):
    admit_grid(data[0], 50, (0, 1))


def expect_695(data, parameter):
    cells = data[0]
    groups = components(cells, lambda a, b: a == b == 1)
    sizes = {}
    for index, group in enumerate(groups):
        if cells[index // len(cells[0])][index % len(cells[0])] == 1:
            sizes[group] = sizes.get(group, 0) + 1
    return max(sizes.values(), default=0)


def small_695():
    for rows, cols in ((1, 1), (1, 4), (2, 2), (2, 3), (3, 3)):
        for index, cells in enumerate(binary_grids(rows, cols)):
            if rows * cols < 9 or index % 3 == 0:
                yield f"{rows}x{cols}-{index}", grid_wire(cells), 0


def maximum_695():
    yield "land", grid_wire([[1] * 50 for _ in range(50)]), 0
    yield "water", grid_wire([[0] * 50 for _ in range(50)]), 0
    yield "checkerboard", grid_wire(checkerboard(50, 50)), 0
    yield "serpentine", grid_wire(serpentine(50, 50)), 0
    yield "row", grid_wire([[1] * 50]), 0
    yield "column", grid_wire([[1] for _ in range(50)]), 0


def ternary_grids(rows, cols):
    for code in range(3 ** (rows * cols)):
        cells, rest = [], code
        for _ in range(rows):
            row = []
            for _ in range(cols):
                row.append(rest % 3)
                rest //= 3
            cells.append(row)
        yield cells


def admit_994(data, parameter):
    admit_grid(data[0], 10, (0, 1, 2))


def expect_994(data, parameter):
    """Each fresh orange rots at its distance to the nearest rotten one, measured by a
    separate single-source search from every rotten orange through nonempty cells."""
    cells = data[0]
    rows, cols = len(cells), len(cells[0])
    nearest = {}
    for r in range(rows):
        for c in range(cols):
            if cells[r][c] != 2:
                continue
            seen, layer, distance = {(r, c)}, [(r, c)], 0
            while layer:
                for point in layer:
                    nearest[point] = min(nearest.get(point, distance), distance)
                distance += 1
                following = []
                for point in layer:
                    for y, x in neighbours(cells, *point):
                        if cells[y][x] and (y, x) not in seen:
                            seen.add((y, x))
                            following.append((y, x))
                layer = following
    fresh = [(r, c) for r in range(rows) for c in range(cols) if cells[r][c] == 1]
    if any(point not in nearest for point in fresh):
        return -1
    return max((nearest[point] for point in fresh), default=0)


def small_994():
    for rows, cols in ((1, 1), (1, 2), (1, 3), (2, 2), (1, 4), (2, 3)):
        for index, cells in enumerate(ternary_grids(rows, cols)):
            if rows * cols < 6 or index % 3 == 0:
                yield f"{rows}x{cols}-{index}", grid_wire(cells), 0


def maximum_994():
    corner = [[1] * 10 for _ in range(10)]
    corner[0][0] = 2
    yield "corner", grid_wire(corner), 0
    centre = [[1] * 10 for _ in range(10)]
    centre[4][5] = 2
    yield "centre", grid_wire(centre), 0
    yield "rotten", grid_wire([[2] * 10 for _ in range(10)]), 0
    yield "unreachable", grid_wire([[1] * 10 for _ in range(10)]), 0
    yield "empty", grid_wire([[0] * 10 for _ in range(10)]), 0
    snake = serpentine(10, 10)
    snake[0][0] = 2
    yield "serpentine", grid_wire(snake), 0
    snake[5][9] = 0
    yield "cut-serpentine", grid_wire(snake), 0


def edge_list(numbers, width):
    if not numbers or numbers[0] < 0 or numbers[0] * width != len(numbers) - 1:
        raise ValueError("invalid edge framing")
    return [tuple(numbers[i:i + width]) for i in range(1, len(numbers), width)]


def pairs(numbers):
    return (edge_list(numbers, 2),)


def edge_wire(edges):
    return [len(edges), *[v for edge in edges for v in edge]]


def connected(nodes, edges):
    adjacent = {node: [] for node in nodes}
    for a, b in edges:
        adjacent[a].append(b)
        adjacent[b].append(a)
    start = next(iter(nodes))
    seen, stack = {start}, [start]
    while stack:
        for following in adjacent[stack.pop()]:
            if following not in seen:
                seen.add(following)
                stack.append(following)
    return len(seen) == len(nodes)


def admit_684(data, parameter):
    edges = data[0]
    n = len(edges)
    if not 3 <= n <= 1000 or any(not 1 <= a < b <= n for a, b in edges) or len(set(edges)) != n:
        raise ValueError("edge list violates original bounds")
    if not connected(range(1, n + 1), edges):
        raise ValueError("original graph is a connected tree plus one edge")


def expect_684(data, parameter):
    """Prune degree-one nodes until only the cycle remains; the answer is the cycle edge
    that occurs last in the input."""
    edges = data[0]
    degree, adjacent = {}, {}
    for a, b in edges:
        for u, v in ((a, b), (b, a)):
            degree[u] = degree.get(u, 0) + 1
            adjacent.setdefault(u, []).append(v)
    leaves = [node for node, d in degree.items() if d == 1]
    removed = set()
    while leaves:
        node = leaves.pop()
        removed.add(node)
        for other in adjacent[node]:
            if other not in removed:
                degree[other] -= 1
                if degree[other] == 1:
                    leaves.append(other)
    return [list(edge) for edge in edges if removed.isdisjoint(edge)][-1]


def unicyclic(n):
    candidates = [(a, b) for a in range(1, n + 1) for b in range(a + 1, n + 1)]
    for mask in range(1 << len(candidates)):
        chosen = [edge for i, edge in enumerate(candidates) if mask >> i & 1]
        if len(chosen) == n and connected(range(1, n + 1), chosen):
            yield chosen


def small_684():
    triangle = [(1, 2), (1, 3), (2, 3)]
    for order in ((0, 1, 2), (0, 2, 1), (1, 0, 2), (1, 2, 0), (2, 0, 1), (2, 1, 0)):
        yield "triangle-" + "".join(map(str, order)), edge_wire([triangle[i] for i in order]), 0
    for index, edges in enumerate(unicyclic(4)):
        for turn in range(4):
            yield f"4-{index}-turn{turn}", edge_wire(edges[turn:] + edges[:turn]), 0
    for index, edges in enumerate(unicyclic(5)):
        yield f"5-{index}", edge_wire(edges), 0
        if index % 3 == 0:
            yield f"5-{index}-reversed", edge_wire(edges[::-1]), 0


def maximum_684():
    path = [(i, i + 1) for i in range(1, 1000)]
    yield "ring-closed-last", edge_wire(path + [(1, 1000)]), 0
    yield "ring-closed-first", edge_wire([(1, 1000)] + path), 0
    yield "star", edge_wire([(1, leaf) for leaf in range(2, 1001)] + [(999, 1000)]), 0
    yield "early-triangle", edge_wire([(1, 2), (2, 3), (1, 3)] + [(i, i + 1) for i in range(3, 1000)]), 0
    generator = random.Random(684)
    tree = [(generator.randrange(1, b), b) for b in range(2, 1001)]
    extra = tree[0]
    while extra in tree:
        extra = (generator.randrange(1, 500), generator.randrange(500, 1001))
    edges = tree + [extra]
    generator.shuffle(edges)
    yield "random-tree", edge_wire(edges), 0
    ring = path + [(1, 1000)]
    generator.shuffle(ring)
    yield "shuffled-ring", edge_wire(ring), 0


def admit_210(data, parameter):
    pairs_ = data[0]
    if not 1 <= parameter <= 2000 or len(pairs_) > parameter * (parameter - 1):
        raise ValueError("course count or prerequisite count violates original bounds")
    if any(not (0 <= a < parameter and 0 <= b < parameter and a != b) for a, b in pairs_):
        raise ValueError("prerequisite pair outside the original domain")
    if len(set(pairs_)) != len(pairs_):
        raise ValueError("original prerequisite pairs are distinct")


def expect_210(data, parameter):
    """Whether an order exists, by iterative three-colour depth-first search."""
    after = [[] for _ in range(parameter)]
    for course, before in data[0]:
        after[before].append(course)
    colour = [0] * parameter
    for start in range(parameter):
        if colour[start]:
            continue
        colour[start], stack = 1, [(start, iter(after[start]))]
        while stack:
            node, rest = stack[-1]
            following = next(rest, None)
            if following is None:
                colour[node] = 2
                stack.pop()
            elif colour[following] == 1:
                return False
            elif colour[following] == 0:
                colour[following] = 1
                stack.append((following, iter(after[following])))
    return True


def check_210(data, parameter, output, acyclic):
    if not acyclic:
        if output:
            raise ValueError("a cyclic prerequisite graph has only the empty answer")
        return
    if sorted(output) != list(range(parameter)):
        raise ValueError("an order must take every course exactly once")
    position = {course: index for index, course in enumerate(output)}
    if any(position[before] > position[course] for course, before in data[0]):
        raise ValueError("order takes a course before its prerequisite")


def course_graphs(n):
    possible = [(a, b) for a in range(n) for b in range(n) if a != b]
    for mask in range(1 << len(possible)):
        yield mask, [pair for i, pair in enumerate(possible) if mask >> i & 1]


def small_210():
    for n in range(1, 5):
        for mask, chosen in course_graphs(n):
            if n < 4 or mask % 16 == 0 or mask == (1 << 12) - 1:
                yield f"{n}-{mask}", edge_wire(chosen), n


def maximum_210():
    chain = [(c, c - 1) for c in range(1, 2000)]
    yield "no-prerequisites", edge_wire([]), 2000
    yield "chain", edge_wire(chain), 2000
    yield "closed-chain", edge_wire(chain + [(0, 1999)]), 2000
    yield "far-cycle", edge_wire(chain[:1996] + [(1997, 1998), (1998, 1999), (1999, 1997)]), 2000
    yield "window", edge_wire([(c, c - back) for c in range(2000) for back in range(1, 11) if c >= back]), 2000
    generator = random.Random(210)
    rank = list(range(2000))
    generator.shuffle(rank)
    chosen = set()
    while len(chosen) < 20000:
        a, b = generator.sample(range(2000), 2)
        chosen.add((a, b) if rank[a] > rank[b] else (b, a))
    random_dag = sorted(chosen)
    generator.shuffle(random_dag)
    yield "random-dag", edge_wire(random_dag), 2000
    course, before = random_dag[-1]
    yield "random-cycle", edge_wire(random_dag + [(before, course)]), 2000
    yield "dense-dag-300", edge_wire([(c, b) for c in range(300) for b in range(c)]), 300
    yield "complete-200", edge_wire([(a, b) for a in range(200) for b in range(200) if a != b]), 200


def flights_input(numbers):
    if len(numbers) < 3:
        raise ValueError("missing flight header")
    return (*numbers[:3], edge_list(numbers[3:], 3))


def flights_wire(n, src, dst, flights):
    return [n, src, dst, *edge_wire(flights)]


def admit_787(data, parameter):
    n, src, dst, flights = data
    if not 1 <= n <= 100 or len(flights) > n * (n - 1) // 2:
        raise ValueError("city or flight count violates original bounds")
    if not (0 <= src < n and 0 <= dst < n and src != dst and 0 <= parameter < n):
        raise ValueError("source, destination or stop limit outside the original domain")
    if any(not (0 <= a < n and 0 <= b < n and a != b and 1 <= price <= 10000) for a, b, price in flights):
        raise ValueError("flight outside the original domain")
    if len({frozenset((a, b)) for a, b, _ in flights}) != len(flights):
        raise ValueError("original contract has at most one flight between two cities")


def expect_787(data, parameter):
    """Dijkstra over (city, flights taken) states, a different algorithm from the rounds."""
    n, src, dst, flights = data
    leaving = [[] for _ in range(n)]
    for a, b, price in flights:
        leaving[a].append((b, price))
    queue, settled = [(0, src, 0)], set()
    while queue:
        cost, city, used = heapq.heappop(queue)
        if city == dst:
            return cost
        if (city, used) in settled or used == parameter + 1:
            continue
        settled.add((city, used))
        for following, price in leaving[city]:
            heapq.heappush(queue, (cost + price, following, used + 1))
    return -1


def oriented_flights(n, code):
    flights = []
    for a in range(n):
        for b in range(a + 1, n):
            price = 1 + (a * 7 + b * 3) % 5
            if code % 3 == 1:
                flights.append((a, b, price))
            elif code % 3 == 2:
                flights.append((b, a, price + 2))
            code //= 3
    return flights


def small_787():
    for code in range(27):
        flights = oriented_flights(3, code)
        for src, dst in ((0, 2), (2, 0), (1, 2)):
            for k in (0, 1, 2):
                yield f"3-{code}-{src}{dst}-k{k}", flights_wire(3, src, dst, flights), k
    for code in range(0, 729, 13):
        flights = oriented_flights(4, code)
        for k in (0, 1, 2):
            yield f"4-{code}-k{k}", flights_wire(4, 0, 3, flights), k
    yield "no-flights", flights_wire(2, 0, 1, []), 0
    yield "wrong-way", flights_wire(2, 0, 1, [(1, 0, 10000)]), 1


def maximum_787():
    forward = [(a, b, 1 if b == a + 1 else 10000) for a in range(100) for b in range(a + 1, 100)]
    yield "forward-direct", flights_wire(100, 0, 99, forward), 0
    yield "forward-chain", flights_wire(100, 0, 99, forward), 99
    yield "forward-unreachable", flights_wire(100, 99, 0, forward), 99
    yield "dear-chain", flights_wire(100, 0, 99, [(a, a + 1, 10000) for a in range(99)]), 98
    generator = random.Random(787)
    mixed = [(a, b, generator.randint(1, 10000)) if generator.random() < 0.5 else (b, a, generator.randint(1, 10000))
             for a in range(100) for b in range(a + 1, 100)]
    generator.shuffle(mixed)
    yield "random-complete", flights_wire(100, 3, 77, mixed), 5


def admit_1584(data, parameter):
    points = data[0]
    if not 1 <= len(points) <= 1000 or len(set(points)) != len(points):
        raise ValueError("original contract has 1 to 1000 distinct points")
    if any(not (-10 ** 6 <= v <= 10 ** 6) for point in points for v in point):
        raise ValueError("coordinate outside the original range")


def expect_1584(data, parameter):
    """Kruskal over every sorted pair with a union-find, not the dense Prim scan."""
    points = data[0]
    parent = list(range(len(points)))

    def root(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    pairs_ = sorted((abs(a[0] - b[0]) + abs(a[1] - b[1]), i, j)
                    for i, a in enumerate(points) for j, b in enumerate(points[:i]))
    total = 0
    for cost, i, j in pairs_:
        if root(i) != root(j):
            parent[root(i)] = root(j)
            total += cost
    return total


def distinct_points(generator, count, span):
    chosen = set()
    while len(chosen) < count:
        chosen.add((generator.randint(-span, span), generator.randint(-span, span)))
    points = sorted(chosen)
    generator.shuffle(points)
    return points


def small_1584():
    generator = random.Random(1584)
    yield "one", edge_wire([(0, 0)]), 0
    yield "corners", edge_wire([(-10 ** 6, -10 ** 6), (10 ** 6, 10 ** 6), (-10 ** 6, 10 ** 6), (10 ** 6, -10 ** 6)]), 0
    for index in range(240):
        count = 1 + index % 10
        span = (1, 2, 5, 50, 10 ** 6)[index % 5]
        yield f"random-{index}", edge_wire(distinct_points(generator, min(count, (2 * span + 1) ** 2), span)), 0


def maximum_1584():
    row = [(-10 ** 6 + i * 2000, -10 ** 6 if i % 2 == 0 else 10 ** 6) for i in range(1000)]
    yield "alternating-row", edge_wire(row), 0
    generator = random.Random(15840)
    yield "wide-random", edge_wire(distinct_points(generator, 1000, 10 ** 6)), 0
    yield "lattice", edge_wire([(-10 ** 6 + 50000 * (i % 40), 10 ** 6 - 80000 * (i // 40)) for i in range(1000)]), 0


def admit_778(data, parameter):
    cells = data[0]
    n = len(cells)
    admit_grid(cells, 50, range(n * n))
    if len(cells[0]) != n or sorted(v for row in cells for v in row) != list(range(n * n)):
        raise ValueError("original grid is square and holds a permutation of 0..n*n")


def expect_778(data, parameter):
    """Raise the water one level at a time, joining each newly covered cell to its covered
    neighbours with a union-find, until the two corners share a set."""
    cells = data[0]
    n = len(cells)
    parent = list(range(n * n))

    def root(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    where = {cells[r][c]: (r, c) for r in range(n) for c in range(n)}
    for t in range(n * n):
        r, c = where[t]
        for y, x in neighbours(cells, r, c):
            if cells[y][x] <= t:
                parent[root(y * n + x)] = root(r * n + c)
        if cells[0][0] <= t and root(0) == root(n * n - 1):
            return t
    raise ValueError("unreachable corner")


def permuted_grid(generator, n):
    values = list(range(n * n))
    generator.shuffle(values)
    return [values[r * n:(r + 1) * n] for r in range(n)]


def serpentine_levels(n):
    cells, level = [[-1] * n for _ in range(n)], 0
    for r in range(n):
        if r % 2 == 0:
            columns = range(n) if r % 4 == 0 else range(n - 1, -1, -1)
        else:
            columns = [n - 1 if r % 4 == 1 else 0]
        for c in columns:
            cells[r][c], level = level, level + 1
    for r in range(n):
        for c in range(n):
            if cells[r][c] < 0:
                cells[r][c], level = level, level + 1
    return cells


def small_778():
    generator = random.Random(778)
    yield "one", grid_wire([[0]]), 0
    for index, values in enumerate(itertools.permutations(range(4))):
        yield f"2x2-{index}", grid_wire([list(values[:2]), list(values[2:])]), 0
    for n, count in ((3, 160), (4, 100), (5, 40)):
        for index in range(count):
            yield f"{n}x{n}-{index}", grid_wire(permuted_grid(generator, n)), 0


def maximum_778():
    yield "rising", grid_wire([list(range(r * 50, (r + 1) * 50)) for r in range(50)]), 0
    yield "serpentine", grid_wire(serpentine_levels(50)), 0
    yield "random", grid_wire(permuted_grid(random.Random(7780), 50)), 0
    yield "falling", grid_wire([list(range(2499 - r * 50, 2449 - r * 50, -1)) for r in range(50)]), 0


def admit_417(data, parameter):
    admit_grid(data[0], 200, range(10 ** 5 + 1))


def drains(cells, at_shore):
    """Fixpoint of `flows[r][c] = at_shore(r, c) or some lower-or-equal neighbour flows`,
    found by repeated forward and backward sweeps instead of a search."""
    rows, cols = len(cells), len(cells[0])
    flows = [[at_shore(r, c) for c in range(cols)] for r in range(rows)]
    changed = True
    while changed:
        changed = False
        for order in (range(rows * cols), range(rows * cols - 1, -1, -1)):
            for index in order:
                r, c = divmod(index, cols)
                if not flows[r][c] and any(flows[y][x] and cells[y][x] <= cells[r][c] for y, x in neighbours(cells, r, c)):
                    flows[r][c] = changed = True
    return flows


def expect_417(data, parameter):
    cells = data[0]
    rows, cols = len(cells), len(cells[0])
    pacific = drains(cells, lambda r, c: r == 0 or c == 0)
    atlantic = drains(cells, lambda r, c: r == rows - 1 or c == cols - 1)
    return {(r, c) for r in range(rows) for c in range(cols) if pacific[r][c] and atlantic[r][c]}


def check_417(data, parameter, output, want):
    if not output or output[0] != len(want) or len(output) != 1 + 2 * output[0]:
        raise ValueError("cell list framing or count differs")
    cells = [tuple(output[i:i + 2]) for i in range(1, len(output), 2)]
    if len(set(cells)) != len(cells) or set(cells) != want:
        raise ValueError("cell set differs from the cells that reach both oceans")


def small_417():
    for rows, cols in ((1, 1), (1, 3), (2, 2), (3, 1), (2, 3), (3, 3)):
        for index, cells in enumerate(ternary_grids(rows, cols)):
            if rows * cols <= 4 or index % (9 if rows * cols == 6 else 162) == 0:
                yield f"{rows}x{cols}-{index}", grid_wire(cells), 0
    yield "extremes", grid_wire([[0, 100000], [100000, 0]]), 0


def maximum_417():
    yield "flat", grid_wire([[100000] * 200 for _ in range(200)]), 0
    yield "bowl", grid_wire([[100000 - 250 * min(r, 199 - r, c, 199 - c) for c in range(200)] for r in range(200)]), 0
    yield "ramp", grid_wire([[(r + c) * 250 for c in range(200)] for r in range(200)]), 0
    generator = random.Random(417)
    yield "random", grid_wire([[generator.randint(0, 100000) for _ in range(200)] for _ in range(200)]), 0
    channel = serpentine(200, 200, land=0, water=100000)
    yield "channel", grid_wire(channel), 0
    yield "row", grid_wire([[generator.randint(0, 100000) for _ in range(200)]]), 0
    yield "column", grid_wire([[generator.randint(0, 100000)] for _ in range(200)]), 0


X, O = ord("X"), ord("O")


def admit_130(data, parameter):
    admit_grid(data[0], 200, (X, O))


def expect_130(data, parameter):
    """Union-find of "O" cells, with every edge cell also joined to one outside node."""
    cells = data[0]
    rows, cols = len(cells), len(cells[0])
    parent = list(range(rows * cols + 1))

    def root(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    outside = rows * cols
    for r in range(rows):
        for c in range(cols):
            if cells[r][c] != O:
                continue
            if r in (0, rows - 1) or c in (0, cols - 1):
                parent[root(r * cols + c)] = root(outside)
            for y, x in ((r + 1, c), (r, c + 1)):
                if y < rows and x < cols and cells[y][x] == O:
                    parent[root(y * cols + x)] = root(r * cols + c)
    flipped = [[O if cells[r][c] == O and root(r * cols + c) == root(outside) else X for c in range(cols)]
               for r in range(rows)]
    return grid_wire(flipped)


def small_130():
    for rows, cols in ((1, 1), (1, 4), (2, 2), (3, 3), (2, 5), (4, 4)):
        for index, cells in enumerate(binary_grids(rows, cols)):
            if index % {1: 1, 4: 1, 9: 3, 10: 10, 16: 800}[rows * cols] == 0:
                yield f"{rows}x{cols}-{index}", grid_wire([[O if v else X for v in row] for row in cells]), 0


def sealed(cells):
    rows, cols = len(cells), len(cells[0])
    return [[X if r in (0, rows - 1) or c in (0, cols - 1) else v for c, v in enumerate(row)] for r, row in enumerate(cells)]


def maximum_130():
    yield "open", grid_wire([[O] * 200 for _ in range(200)]), 0
    yield "walled", grid_wire(sealed([[O] * 200 for _ in range(200)])), 0
    snake = serpentine(200, 200, land=O, water=X)
    yield "serpentine", grid_wire(snake), 0
    yield "sealed-serpentine", grid_wire(sealed(snake)), 0
    inner = sealed(snake)
    inner[0][2] = O
    yield "one-gap-serpentine", grid_wire(inner), 0
    generator = random.Random(130)
    yield "random", grid_wire([[O if generator.random() < 0.6 else X for _ in range(200)] for _ in range(200)]), 0
    yield "row", grid_wire([[O, X] * 100]), 0


def read_texts(numbers, cursor, count):
    texts = []
    for _ in range(count):
        if cursor >= len(numbers):
            raise ValueError("missing string length")
        length = numbers[cursor]
        cursor += 1
        if length < 0 or length > len(numbers) - cursor:
            raise ValueError("invalid string length")
        if any(not 0 <= point <= 0x10FFFF or 0xD800 <= point <= 0xDFFF for point in numbers[cursor:cursor + length]):
            raise ValueError("invalid code point")
        texts.append("".join(map(chr, numbers[cursor:cursor + length])))
        cursor += length
    return texts, cursor


def ladder_input(numbers):
    (begin, end), cursor = read_texts(numbers, 0, 2)
    if cursor >= len(numbers) or numbers[cursor] < 0:
        raise ValueError("missing word count")
    words, cursor = read_texts(numbers, cursor + 1, numbers[cursor])
    finished(cursor, numbers)
    return begin, end, words


def text_wire(texts):
    return [v for text in texts for v in (len(text), *map(ord, text))]


def ladder_wire(begin, end, words):
    return [*text_wire([begin, end]), len(words), *text_wire(words)]


def lowercase(text):
    return all("a" <= letter <= "z" for letter in text)


def admit_127(data, parameter):
    begin, end, words = data
    if not 1 <= len(begin) <= 10 or len(end) != len(begin) or begin == end:
        raise ValueError("begin and end words violate original bounds")
    if not 1 <= len(words) <= 5000 or len(set(words)) != len(words):
        raise ValueError("original word list holds 1 to 5000 distinct words")
    if any(len(word) != len(begin) for word in words) or not all(map(lowercase, [begin, end, *words])):
        raise ValueError("words share one length of lowercase English letters")


def expect_127(data, parameter):
    """Breadth-first search that tries all 25 replacements of every letter against a set."""
    begin, end, words = data
    remaining, frontier, length = set(words), [begin], 1
    if end not in remaining:
        return 0
    remaining.discard(begin)
    while frontier:
        length += 1
        following = []
        for word in frontier:
            for i in range(len(word)):
                for letter in "abcdefghijklmnopqrstuvwxyz":
                    candidate = word[:i] + letter + word[i + 1:]
                    if candidate in remaining:
                        if candidate == end:
                            return length
                        remaining.remove(candidate)
                        following.append(candidate)
        frontier = following
    return 0


def staircase_words():
    return ["".join(chr(97 + k // 10 + (position < k % 10)) for position in range(10)) for k in range(121)]


def padding_words(count):
    return ["".join(chr(110 + i // 13 ** d % 13) for d in range(4)) + "aaaaaa" for i in range(count)]


def gray_words(count):
    words = []
    for i in range(count):
        high = i // 676
        middle = i // 26 % 26 if high % 2 == 0 else 25 - i // 26 % 26
        low = i % 26 if i // 26 % 2 == 0 else 25 - i % 26
        words.append("aaaaaaa" + "".join(chr(97 + d) for d in (high, middle, low)))
    return words


def small_127():
    two = ["aa", "ab", "ba", "bb"]
    for mask in range(1, 16):
        words = [word for i, word in enumerate(two) if mask >> i & 1]
        for begin in two:
            for end in two:
                if begin != end:
                    yield f"two-{mask}-{begin}-{end}", ladder_wire(begin, end, words), 0
    generator = random.Random(127)
    for index in range(120):
        length = 1 + index % 4
        pool = ["".join(generator.choice("abc") for _ in range(length)) for _ in range(12)]
        words = sorted(set(pool))
        begin, end = generator.choice(words), generator.choice(words)
        if begin == end:
            end = "".join("c" if letter != "c" else "a" for letter in begin)
        yield f"random-{index}", ladder_wire(begin, end, words), 0
    yield "single-letter", ladder_wire("a", "c", ["a", "b", "c"]), 0


def maximum_127():
    stairs = staircase_words()
    crowded = stairs + padding_words(5000 - 121)
    yield "staircase", ladder_wire(stairs[0], stairs[120], crowded), 0
    yield "staircase-reversed", ladder_wire(stairs[120], stairs[0], crowded[::-1]), 0
    yield "staircase-broken", ladder_wire(stairs[0], stairs[120], crowded[:60] + crowded[61:] + ["zzzzzzzzzz"]), 0
    gray = gray_words(5000)
    yield "gray", ladder_wire(gray[0], gray[4999], gray), 0
    yield "gray-unreachable-begin", ladder_wire("zzzzzzzzzz", gray[4999], gray), 0


def ticket_input(numbers):
    if not numbers or numbers[0] < 0 or len(numbers) != 1 + 6 * numbers[0]:
        raise ValueError("invalid ticket framing")
    if any(not 0 <= point <= 0x10FFFF or 0xD800 <= point <= 0xDFFF for point in numbers[1:]):
        raise ValueError("invalid code point")
    letters = "".join(map(chr, numbers[1:]))
    return ([(letters[i:i + 3], letters[i + 3:i + 6]) for i in range(0, len(letters), 6)],)


def ticket_wire(tickets):
    return [len(tickets), *[ord(letter) for ticket in tickets for name in ticket for letter in name]]


def admit_332(data, parameter):
    tickets = data[0]
    if not 1 <= len(tickets) <= 300:
        raise ValueError("original contract has 1 to 300 tickets")
    if any(not (len(name) == 3 and "A" <= min(name) and max(name) <= "Z") for ticket in tickets for name in ticket):
        raise ValueError("airport names are three uppercase English letters")
    if any(start == end for start, end in tickets):
        raise ValueError("original tickets join two different airports")
    if expect_332(data, parameter) is None:
        raise ValueError("original contract promises an itinerary from JFK using every ticket")


def expect_332(data, parameter):
    """Backtracking depth-first search that tries destinations in sorted order and keeps the
    first route that spends every ticket."""
    tickets = data[0]
    departures = {}
    for start, end in sorted(tickets):
        departures.setdefault(start, []).append(end)
    used = {start: [False] * len(ends) for start, ends in departures.items()}
    route = ["JFK"]
    choices = [0]
    while True:
        if len(route) == len(tickets) + 1:
            return [len(route), *[ord(letter) for name in route for letter in name]]
        here = route[-1]
        ends = departures.get(here, [])
        index = choices[-1]
        while index < len(ends) and (used[here][index] or index > 0 and ends[index] == ends[index - 1] and not used[here][index - 1]):
            index += 1
        if index < len(ends):
            used[here][index] = True
            choices[-1] = index + 1
            route.append(ends[index])
            choices.append(0)
            continue
        choices.pop()
        if not choices:
            return None
        route.pop()
        previous = route[-1]
        used[previous][choices[-1] - 1] = False


def random_walk_tickets(generator, count, airports):
    names = ["JFK", *sorted({"".join(generator.choice("ABCDEFGHIJKLMNOPQRSTUVWXYZ") for _ in range(3)) for _ in range(airports)} - {"JFK"})]
    tickets, here = [], "JFK"
    for _ in range(count):
        there = generator.choice([name for name in names if name != here])
        tickets.append((here, there))
        here = there
    generator.shuffle(tickets)
    return tickets


def airport_name(index):
    return "".join(chr(65 + index // 26 ** p % 26) for p in (2, 1, 0))


def small_332():
    generator = random.Random(332)
    yield "one", ticket_wire([("JFK", "AAA")]), 0
    yield "trap", ticket_wire([("JFK", "AAA"), ("JFK", "BBB"), ("BBB", "CCC"), ("CCC", "JFK")]), 0
    for index in range(300):
        count = 1 + index % 7
        yield f"walk-{index}", ticket_wire(random_walk_tickets(generator, count, 2 + index % 4)), 0


def maximum_332():
    star = [ticket for k in range(150) for ticket in (("JFK", airport_name(1149 - k)), (airport_name(1149 - k), "JFK"))]
    yield "star", ticket_wire(star), 0
    line = [(airport_name(k + 7000), airport_name(k + 7001)) for k in range(299)] + [("JFK", airport_name(7000))]
    yield "line", ticket_wire(line[::-1]), 0
    yield "repeated-loops", ticket_wire([("JFK", "AAA"), ("AAA", "ZZZ"), ("ZZZ", "JFK")] * 100), 0
    generator = random.Random(3320)
    yield "random-walk-few-airports", ticket_wire(random_walk_tickets(generator, 300, 6)), 0
    yield "random-walk-many-airports", ticket_wire(random_walk_tickets(generator, 300, 60)), 0


def scalar(value):
    return [int(value)]


PROBLEMS = {
    695: {"decode": one_grid, "admit": admit_695, "expect": expect_695, "encode": scalar,
          "small": small_695, "maximum": maximum_695, "native": ([2, 3, 1, 1, 0, 0, 1, 1], 0),
          "helpers": ("sink_island",)},
    994: {"decode": one_grid, "admit": admit_994, "expect": expect_994, "encode": scalar,
          "small": small_994, "maximum": maximum_994, "native": ([3, 3, 2, 1, 1, 1, 1, 0, 0, 1, 1], 0)},
    684: {"decode": pairs, "admit": admit_684, "expect": expect_684, "encode": list,
          "small": small_684, "maximum": maximum_684, "native": ([3, 1, 2, 1, 3, 2, 3], 0),
          "helpers": ("find_root",)},
    210: {"decode": pairs, "admit": admit_210, "expect": expect_210, "check": check_210,
          "small": small_210, "maximum": maximum_210, "native": ([4, 1, 0, 2, 0, 3, 1, 3, 2], 4),
          "uses_parameter": True},
    787: {"decode": flights_input, "admit": admit_787, "expect": expect_787, "encode": scalar,
          "small": small_787, "maximum": maximum_787,
          "native": ([3, 0, 2, 3, 0, 1, 100, 1, 2, 100, 0, 2, 500], 1), "uses_parameter": True},
    1584: {"decode": pairs, "admit": admit_1584, "expect": expect_1584, "encode": scalar,
           "small": small_1584, "maximum": maximum_1584,
           "native": ([5, 0, 0, 2, 2, 3, 10, 5, 2, 7, 0], 0), "helpers": ("manhattan",)},
    778: {"decode": one_grid, "admit": admit_778, "expect": expect_778, "encode": scalar,
          "small": small_778, "maximum": maximum_778, "native": ([2, 2, 0, 2, 1, 3], 0)},
    417: {"decode": one_grid, "admit": admit_417, "expect": expect_417, "check": check_417,
          "small": small_417, "maximum": maximum_417, "native": ([2, 2, 1, 2, 4, 3], 0),
          "helpers": ("uphill_reach",)},
    130: {"decode": one_grid, "admit": admit_130, "expect": expect_130, "encode": list,
          "small": small_130, "maximum": maximum_130, "native": ([3, 3, 88, 88, 88, 88, 79, 88, 88, 79, 79], 0)},
    127: {"decode": ladder_input, "admit": admit_127, "expect": expect_127, "encode": scalar,
          "small": small_127, "maximum": maximum_127, "helpers": ("wildcard_keys",),
          "native": ([3, 104, 105, 116, 3, 99, 111, 103, 6, 3, 104, 111, 116, 3, 100, 111, 116, 3, 100, 111, 103, 3, 108, 111, 116, 3, 108, 111, 103, 3, 99, 111, 103], 0)},
    332: {"decode": ticket_input, "admit": admit_332, "expect": expect_332, "encode": list,
          "small": small_332, "maximum": maximum_332,
          "native": ([4, 77, 85, 67, 76, 72, 82, 74, 70, 75, 77, 85, 67, 83, 70, 79, 83, 74, 67, 76, 72, 82, 83, 70, 79], 0)},
}

IDS, REQUIRED_HELPERS, REQUIRED_DECLARATIONS = identities(PROBLEMS)


def validate_input(problem, numbers, parameter, original=True):
    return admitted(PROBLEMS, problem, numbers, parameter, original)


def expected(problem, numbers, parameter, analytic=None):
    return expectation(PROBLEMS, problem, numbers, parameter, analytic)


def validate_output(problem, numbers, parameter, output, *, original=True, analytic=None):
    checked_output(PROBLEMS, problem, numbers, parameter, output, original, analytic)


def cases(document):
    return inventory(document, FAMILY, PROBLEMS)

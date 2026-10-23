"""WZAUDIT: complete independent expectations for binary-tree contracts."""

from functools import lru_cache
import random

from comparison_inputs import admitted, checked_output, expectation, identities, inventory, tree, tree_wire, vector

FAMILY = "trees"
TREE = (("struct", "Tree"),)


def one_tree(numbers):
    nodes, cursor = tree(numbers, 0)
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return (nodes,)


def flat(values):
    return list(values)


def scalar(value):
    return [value]


def flag(value):
    return [int(value)]


def wire(nodes):
    return tree_wire(nodes)


def bounded(nodes, smallest, largest, low, high):
    if not smallest <= len(nodes) <= largest or any(not low <= node[0] <= high for node in nodes):
        raise ValueError("tree violates original node or value bounds")


def order(nodes):
    """Breadth-first node indices from the root; parents always precede children."""
    seen = [0] if nodes else []
    for index in seen:
        seen.extend(child for child in nodes[index][1:] if child is not None)
    return seen


def parents(nodes):
    answer = [None] * len(nodes)
    for index, (_, left, right) in enumerate(nodes):
        for child in (left, right):
            if child is not None:
                answer[child] = index
    return answer


def inorder(nodes):
    answer, stack, cursor = [], [], 0 if nodes else None
    while stack or cursor is not None:
        while cursor is not None:
            stack.append(cursor)
            cursor = nodes[cursor][1]
        cursor = stack.pop()
        answer.append(cursor)
        cursor = nodes[cursor][2]
    return answer


def preorder(nodes):
    answer, stack = [], [0] if nodes else []
    while stack:
        index = stack.pop()
        answer.append(index)
        stack.extend(child for child in (nodes[index][2], nodes[index][1]) if child is not None)
    return answer


def strict_bst(nodes):
    values = [nodes[index][0] for index in inorder(nodes)]
    return all(a < b for a, b in zip(values, values[1:]))


@lru_cache(maxsize=None)
def shapes(size):
    """Every binary-tree shape of `size` nodes as nested (left, right) pairs."""
    if size == 0:
        return (None,)
    return tuple((left, right) for left_size in range(size)
                 for left in shapes(left_size) for right in shapes(size - 1 - left_size))


def from_shape(shape):
    nodes, stack = [], []
    if shape is not None:
        nodes.append([0, None, None])
        stack.append((shape, 0))
    while stack:
        (left, right), index = stack.pop()
        for side, child in ((1, left), (2, right)):
            if child is not None:
                nodes.append([0, None, None])
                nodes[index][side] = len(nodes) - 1
                stack.append((child, len(nodes) - 1))
    return nodes


def labeled(nodes, values, by=None):
    """A copy of `nodes` whose labels are `values`, taken in breadth-first order or by the
    given index order."""
    answer = [node.copy() for node in nodes]
    for index, value in zip(by if by is not None else order(nodes), values):
        answer[index][0] = value
    return answer


def as_bst(nodes, values):
    return labeled(nodes, sorted(values), inorder(nodes))


def chain(size, sides):
    """A path of `size` nodes; `sides(depth)` is 1 for a left child and 2 for a right one."""
    nodes = [[0, None, None] for _ in range(size)]
    for depth in range(size - 1):
        nodes[depth][sides(depth)] = depth + 1
    return nodes


def left(depth):
    return 1


def right(depth):
    return 2


def zigzag(depth):
    return 1 + depth % 2


def complete(size):
    return [[0, 2 * i + 1 if 2 * i + 1 < size else None, 2 * i + 2 if 2 * i + 2 < size else None]
            for i in range(size)]


def random_shape(size, seed):
    rng = random.Random(seed)
    nodes, free = [], []
    for index in range(size):
        nodes.append([0, None, None])
        if index:
            pick = rng.randrange(len(free))
            free[pick], free[-1] = free[-1], free[pick]
            parent, side = free.pop()
            nodes[parent][side] = index
        free.extend(((index, 1), (index, 2)))
    return nodes


def spread(size, low, high, seed):
    rng = random.Random(seed)
    return [rng.randint(low, high) for _ in range(size)]


def alternating(size, low, high):
    return [low if i % 2 == 0 else high for i in range(size)]


def small_shapes(limit):
    for size in range(limit + 1):
        for index, shape in enumerate(shapes(size)):
            yield f"{size}-{index}", from_shape(shape)


# LC226 Invert Binary Tree


def admit_226(data, parameter):
    bounded(data[0], 0, 100, -100, 100)


def expect_226(data, parameter):
    return [[value, right_child, left_child] for value, left_child, right_child in data[0]]


def small_226():
    for label, nodes in small_shapes(5):
        yield label, tree_wire(labeled(nodes, range(1, len(nodes) + 1))), 0
    for seed in range(40):
        nodes = labeled(random_shape(seed % 30 + 1, seed), spread(seed % 30 + 1, -100, 100, seed))
        yield f"random-{seed}", tree_wire(nodes), 0
    yield "endpoints", tree_wire(labeled(complete(3), [-100, 100, -100])), 0


def maximum_226():
    yield "left-chain", tree_wire(labeled(chain(100, left), alternating(100, -100, 100))), 0
    yield "right-chain", tree_wire(labeled(chain(100, right), alternating(100, 100, -100))), 0
    yield "zigzag", tree_wire(labeled(chain(100, zigzag), spread(100, -100, 100, 1))), 0
    yield "complete", tree_wire(labeled(complete(100), range(-50, 50))), 0
    yield "random", tree_wire(labeled(random_shape(100, 2), spread(100, -100, 100, 3))), 0


# LC199 Binary Tree Right Side View


def admit_199(data, parameter):
    bounded(data[0], 0, 100, -100, 100)


def expect_199(data, parameter):
    nodes, seen = data[0], []
    stack = [(0, 0)] if nodes else []
    while stack:
        index, depth = stack.pop()
        if depth == len(seen):
            seen.append(nodes[index][0])
        _, left_child, right_child = nodes[index]
        stack.extend((child, depth + 1) for child in (left_child, right_child) if child is not None)
    return seen


def small_199():
    for label, nodes in small_shapes(5):
        yield label, tree_wire(labeled(nodes, range(1, len(nodes) + 1))), 0
    for seed in range(40):
        size = seed % 40 + 1
        yield f"random-{seed}", tree_wire(labeled(random_shape(size, seed), spread(size, -100, 100, seed))), 0
    yield "endpoints", tree_wire(labeled(chain(3, zigzag), [-100, 100, -100])), 0


def maximum_199():
    yield "left-chain", tree_wire(labeled(chain(100, left), alternating(100, -100, 100))), 0
    yield "right-chain", tree_wire(labeled(chain(100, right), alternating(100, 100, -100))), 0
    yield "zigzag", tree_wire(labeled(chain(100, zigzag), spread(100, -100, 100, 4))), 0
    yield "complete", tree_wire(labeled(complete(100), range(-50, 50))), 0
    yield "random", tree_wire(labeled(random_shape(100, 5), spread(100, -100, 100, 6))), 0


# LC543 Diameter of Binary Tree


def admit_543(data, parameter):
    bounded(data[0], 1, 10000, -100, 100)


def farthest(neighbours, start):
    distance = [None] * len(neighbours)
    distance[start], queue = 0, [start]
    for index in queue:
        for other in neighbours[index]:
            if distance[other] is None:
                distance[other] = distance[index] + 1
                queue.append(other)
    far = max(range(len(neighbours)), key=distance.__getitem__)
    return far, distance[far]


def expect_543(data, parameter):
    """Two breadth-first sweeps over the undirected tree."""
    nodes = data[0]
    neighbours = [[] for _ in nodes]
    for index, (_, left_child, right_child) in enumerate(nodes):
        for child in (left_child, right_child):
            if child is not None:
                neighbours[index].append(child)
                neighbours[child].append(index)
    end, _ = farthest(neighbours, 0)
    return farthest(neighbours, end)[1]


def small_543():
    for label, nodes in small_shapes(6):
        if nodes:
            yield label, tree_wire(labeled(nodes, spread(len(nodes), -100, 100, len(label)))), 0
    for seed in range(40):
        size = seed * 7 % 60 + 1
        yield f"random-{seed}", tree_wire(labeled(random_shape(size, seed), spread(size, -100, 100, seed))), 0


def arms(first, second):
    """A root whose left child starts a left path of `first` nodes and whose right child
    starts a right path of `second` nodes."""
    nodes = [[0, 1 if first else None, first + 1 if second else None]]
    for index in range(first):
        nodes.append([0, index + 2 if index + 1 < first else None, None])
    for index in range(second):
        nodes.append([0, None, first + index + 2 if index + 1 < second else None])
    return nodes


def under_left(nodes, extra):
    """`nodes` hung as the left subtree of a new root whose right subtree is a path of
    `extra` nodes."""
    shift = [[value, None if a is None else a + 1, None if b is None else b + 1] for value, a, b in nodes]
    tail = len(shift) + 1
    path = [[0, None, tail + i + 1 if i + 1 < extra else None] for i in range(extra)]
    return [[0, 1, tail if extra else None], *shift, *path]


def maximum_543():
    size = 10000
    values = spread(size, -100, 100, 7)
    yield "left-chain", tree_wire(labeled(chain(size, left), values)), 0
    yield "right-chain", tree_wire(labeled(chain(size, right), alternating(size, -100, 100))), 0
    yield "zigzag", tree_wire(labeled(chain(size, zigzag), values)), 0
    yield "two-arms", tree_wire(labeled(arms(5000, 4999), values)), 0
    yield "off-root", tree_wire(labeled(under_left(arms(4000, 3998), 2000), values)), 0
    yield "complete", tree_wire(labeled(complete(size), values)), 0
    yield "random", tree_wire(labeled(random_shape(size, 8), values)), 0


# LC110 Balanced Binary Tree


def heights(nodes):
    answer = [0] * len(nodes)
    for index in reversed(order(nodes)):
        _, left_child, right_child = nodes[index]
        answer[index] = 1 + max(0 if c is None else answer[c] for c in (left_child, right_child))
    return answer


def admit_110(data, parameter):
    bounded(data[0], 0, 5000, -10000, 10000)


def expect_110(data, parameter):
    """Every node's two heights from one bottom-up table, with no early exit."""
    nodes = data[0]
    height = heights(nodes)
    return all(abs((0 if a is None else height[a]) - (0 if b is None else height[b])) <= 1
               for _, a, b in nodes)


def sparse(levels):
    """The sparsest height-balanced tree of `levels` levels: subtrees of levels - 1 and
    levels - 2 levels."""
    nodes = []

    def build(level):
        if level <= 0:
            return None
        index = len(nodes)
        nodes.append([0, None, None])
        nodes[index][1] = build(level - 1)
        nodes[index][2] = build(level - 2)
        return index

    build(levels)
    return nodes


def joined(first, second):
    """A new root over two trees given as node lists rooted at index 0."""
    shift = len(first) + 1
    renumber = (lambda tree, offset: [[v, None if a is None else a + offset, None if b is None else b + offset]
                                      for v, a, b in tree])
    return [[0, 1 if first else None, shift if second else None], *renumber(first, 1), *renumber(second, shift)]


def small_110():
    for label, nodes in small_shapes(6):
        yield label, tree_wire(labeled(nodes, spread(len(nodes), -10000, 10000, len(label)))), 0
    for levels in range(1, 8):
        yield f"sparse-{levels}", tree_wire(sparse(levels)), 0
        yield f"tipped-{levels}", tree_wire(joined(sparse(levels), sparse(max(levels - 2, 0)))), 0
    for size in range(7, 40):
        yield f"complete-{size}", tree_wire(labeled(complete(size), spread(size, -10000, 10000, size))), 0
    yield "endpoints", tree_wire(labeled(complete(3), [-10000, 10000, -10000])), 0


def maximum_110():
    size = 5000
    yield "chain", tree_wire(labeled(chain(size, right), alternating(size, -10000, 10000))), 0
    yield "zigzag", tree_wire(labeled(chain(size, zigzag), spread(size, -10000, 10000, 9))), 0
    yield "complete", tree_wire(labeled(complete(size), spread(size, -10000, 10000, 10))), 0
    deepest = sparse(17)
    yield "sparsest-balanced", tree_wire(labeled(deepest, spread(len(deepest), -10000, 10000, 11))), 0
    tipped = joined(sparse(16), sparse(14))
    yield "tipped-root", tree_wire(labeled(tipped, spread(len(tipped), -10000, 10000, 12))), 0
    hidden = joined(joined(sparse(15), sparse(12)), sparse(15))
    yield "hidden-imbalance", tree_wire(labeled(hidden, spread(len(hidden), -10000, 10000, 13))), 0
    yield "random", tree_wire(labeled(random_shape(size, 14), spread(size, -10000, 10000, 15))), 0


# LC572 Subtree of Another Tree


def two_trees(numbers):
    first, cursor = tree(numbers, 0)
    second, cursor = tree(numbers, cursor)
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return first, second


def admit_572(data, parameter):
    bounded(data[0], 1, 2000, -10000, 10000)
    bounded(data[1], 1, 1000, -10000, 10000)


def interned(nodes, table):
    """An exact identity for every subtree: equal identities mean equal subtrees."""
    ids = [None] * len(nodes)
    for index in reversed(order(nodes)):
        value, a, b = nodes[index]
        key = (value, None if a is None else ids[a], None if b is None else ids[b])
        ids[index] = table.setdefault(key, len(table))
    return ids


def expect_572(data, parameter):
    table = {}
    root_ids = interned(data[0], table)
    return interned(data[1], table)[0] in root_ids


def sizes(nodes):
    answer = [0] * len(nodes)
    for index in reversed(order(nodes)):
        answer[index] = 1 + sum(answer[c] for c in nodes[index][1:] if c is not None)
    return answer


def subtree_at(nodes, top):
    """The subtree of `nodes` rooted at `top`, renumbered from 0."""
    mapping, queue = {}, [top]
    for index in queue:
        mapping[index] = len(mapping)
        queue.extend(c for c in nodes[index][1:] if c is not None)
    return [[nodes[i][0], *(None if c is None else mapping[c] for c in nodes[i][1:])] for i in queue]


def small_572():
    rng = random.Random(572)
    pool = [labeled(from_shape(shape), [rng.randint(0, 1) for _ in range(size)])
            for size in range(1, 5) for shape in shapes(size)]
    for index, sub in enumerate(pool[:12]):
        for other, root in enumerate(pool[::2]):
            yield f"{index}-{other}", [*tree_wire(root), *tree_wire(sub)], 0
    for seed in range(60):
        size = seed % 25 + 1
        root = labeled(random_shape(size, seed), [rng.randint(-1, 1) for _ in range(size)])
        sub = subtree_at(root, rng.randrange(size))
        if seed % 3 == 0:
            sub[-1][0] += 1
        yield f"random-{seed}", [*tree_wire(root), *tree_wire(sub)], 0
    yield "endpoints", [*tree_wire([[-10000, 1, None], [10000, None, None]]), *tree_wire([[10000, None, None]])], 0


def maximum_572():
    def path(size, last):
        return labeled(chain(size, right), [1] * (size - 1) + [last])

    yield "path-match", [*tree_wire(path(2000, 2)), *tree_wire(path(1000, 2))], 0
    yield "path-near-miss", [*tree_wire(path(2000, 2)), *tree_wire(path(1000, 3))], 0
    yield "path-no-tail", [*tree_wire(path(2000, 1)), *tree_wire(path(1000, 2))], 0
    full = labeled(complete(2000), [i * 10 - 10000 for i in range(2000)])
    yield "complete-quarter", [*tree_wire(full), *tree_wire(subtree_at(full, 3))], 0
    changed = subtree_at(full, 3)
    changed[-1][0] = 10000
    yield "complete-changed-leaf", [*tree_wire(full), *tree_wire(changed)], 0
    zig = labeled(chain(2000, zigzag), alternating(2000, -10000, 10000))
    yield "zigzag-tail", [*tree_wire(zig), *tree_wire(subtree_at(zig, 1000))], 0
    noisy = labeled(random_shape(2000, 16), spread(2000, -10000, 10000, 17))
    count = sizes(noisy)
    top = max((i for i in range(2000) if count[i] <= 1000), key=count.__getitem__)
    yield "random-own-subtree", [*tree_wire(noisy), *tree_wire(subtree_at(noisy, top))], 0


# LC230 Kth Smallest Element in a BST


def admit_230(data, parameter):
    nodes = data[0]
    bounded(nodes, 1, 10000, 0, 10000)
    if not strict_bst(nodes):
        raise ValueError("tree is not a binary search tree")
    if not 1 <= parameter <= len(nodes):
        raise ValueError("k outside 1..=n")


def expect_230(data, parameter):
    return sorted(node[0] for node in data[0])[parameter - 1]


def small_230():
    for label, nodes in small_shapes(5):
        if nodes:
            values = spread(len(nodes), 0, 10000, len(label))
            while len(set(values)) < len(values):
                values = [v + 1 for v in values]
            bst = as_bst(nodes, values)
            for k in range(1, len(nodes) + 1):
                yield f"{label}-{k}", tree_wire(bst), k
    for seed in range(30):
        size = seed * 13 % 200 + 1
        bst = as_bst(random_shape(size, seed), random.Random(seed).sample(range(10001), size))
        yield f"random-{seed}", tree_wire(bst), seed % size + 1
    yield "endpoints", tree_wire(as_bst(complete(3), [0, 5000, 10000])), 3


def maximum_230():
    size = 10000
    values = random.Random(230).sample(range(10001), size)
    shapes_ = (("right-chain", chain(size, right)), ("left-chain", chain(size, left)),
               ("zigzag", chain(size, zigzag)), ("complete", complete(size)), ("random", random_shape(size, 18)))
    for name, nodes in shapes_:
        bst = as_bst(nodes, values)
        for k in (1, size // 2, size):
            yield f"{name}-{k}", tree_wire(bst), k


# LC235 Lowest Common Ancestor of a Binary Search Tree


def tree_and_pair(numbers):
    nodes, cursor = tree(numbers, 0)
    if cursor + 2 != len(numbers):
        raise ValueError("expected exactly p and q after the tree")
    return nodes, numbers[cursor], numbers[cursor + 1]


def admit_235(data, parameter):
    nodes, p, q = data
    bounded(nodes, 2, 100000, -10**9, 10**9)
    values = [node[0] for node in nodes]
    if len(set(values)) != len(values) or not strict_bst(nodes):
        raise ValueError("tree is not a binary search tree of unique values")
    if p == q or p not in values or q not in values:
        raise ValueError("p and q must be distinct values of the tree")


def expect_235(data, parameter):
    """The first node on q's root path that is also on p's root path."""
    nodes, p, q = data
    parent = parents(nodes)
    where = {node[0]: index for index, node in enumerate(nodes)}
    on_path, at = set(), where[p]
    while at is not None:
        on_path.add(at)
        at = parent[at]
    at = where[q]
    while at not in on_path:
        at = parent[at]
    return nodes[at][0]


def small_235():
    for label, nodes in small_shapes(4):
        if len(nodes) >= 2:
            bst = as_bst(nodes, range(len(nodes)))
            for p in range(len(nodes)):
                for q in range(len(nodes)):
                    if p != q:
                        yield f"{label}-{p}-{q}", [*tree_wire(bst), p, q], 0
    rng = random.Random(235)
    for seed in range(40):
        size = seed * 17 % 300 + 2
        values = rng.sample(range(-10**9, 10**9 + 1), size)
        bst = as_bst(random_shape(size, seed), values)
        p, q = rng.sample(values, 2)
        yield f"random-{seed}", [*tree_wire(bst), p, q], 0
    yield "endpoints", [*tree_wire(as_bst(complete(3), [-10**9, 0, 10**9])), 10**9, -10**9], 0


def maximum_235():
    size = 100000
    values = [i * 20000 - 10**9 for i in range(size)]
    right_bst = as_bst(chain(size, right), values)
    yield "right-chain-deepest", [*tree_wire(right_bst), values[-1], values[-2]], 0
    yield "right-chain-root", [*tree_wire(right_bst), values[-1], values[0]], 0
    left_bst = as_bst(chain(size, left), values)
    yield "left-chain-deepest", [*tree_wire(left_bst), values[0], values[1]], 0
    zig = as_bst(chain(size, zigzag), values)
    deepest = zig[-1][0]
    yield "zigzag-deepest", [*tree_wire(zig), deepest, zig[-2][0]], 0
    wide = random.Random(236).sample(range(-10**9, 10**9 + 1), size)
    full = as_bst(complete(size), wide)
    yield "complete-leaves", [*tree_wire(full), full[-1][0], full[size // 2][0]], 0
    noisy = as_bst(random_shape(size, 19), wide)
    yield "random", [*tree_wire(noisy), noisy[-1][0], noisy[-2][0]], 0


# LC1448 Count Good Nodes in Binary Tree


def admit_1448(data, parameter):
    bounded(data[0], 1, 100000, -10000, 10000)


def expect_1448(data, parameter):
    """Breadth first, each node carrying the largest value above it."""
    nodes = data[0]
    above, good = {0: nodes[0][0]}, 0
    for index in order(nodes):
        value, left_child, right_child = nodes[index]
        good += value >= above[index]
        for child in (left_child, right_child):
            if child is not None:
                above[child] = max(above[index], value)
    return good


def small_1448():
    for label, nodes in small_shapes(5):
        if nodes:
            for variant in range(3):
                values = spread(len(nodes), -2, 2, variant * 31 + len(label))
                yield f"{label}-{variant}", tree_wire(labeled(nodes, values)), 0
    for seed in range(30):
        size = seed * 37 % 500 + 1
        yield f"random-{seed}", tree_wire(labeled(random_shape(size, seed), spread(size, -10000, 10000, seed))), 0
    yield "endpoints", tree_wire(labeled(complete(3), [-10000, 10000, -10000])), 0


def maximum_1448():
    size = 100000
    rising = [-10000 + i // 5 for i in range(size)]
    yield "rising-chain", tree_wire(labeled(chain(size, right), rising)), 0
    yield "falling-chain", tree_wire(labeled(chain(size, left), rising[::-1])), 0
    yield "zigzag", tree_wire(labeled(chain(size, zigzag), alternating(size, 10000, -10000))), 0
    yield "complete", tree_wire(labeled(complete(size), spread(size, -10000, 10000, 20))), 0
    yield "random", tree_wire(labeled(random_shape(size, 21), spread(size, -10000, 10000, 22))), 0


# LC105 Construct Binary Tree from Preorder and Inorder Traversal


def two_vectors(numbers):
    first, cursor = vector(numbers, 0)
    second, cursor = vector(numbers, cursor)
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return first, second


def stacked(pre, ino):
    """The one-pass stack construction: a preorder value goes left of the stack top until
    the top matches the next inorder value, then right of the last node popped."""
    nodes, stack, at = [], [], 0
    for value in pre:
        nodes.append([value, None, None])
        index, parent = len(nodes) - 1, None
        while stack and at < len(ino) and nodes[stack[-1]][0] == ino[at]:
            parent = stack.pop()
            at += 1
        if parent is not None:
            nodes[parent][2] = index
        elif stack:
            nodes[stack[-1]][1] = index
        stack.append(index)
    return nodes


def traversals(nodes):
    return [nodes[i][0] for i in preorder(nodes)], [nodes[i][0] for i in inorder(nodes)]


def admit_105(data, parameter):
    pre, ino = data
    if not 1 <= len(pre) <= 3000 or len(ino) != len(pre):
        raise ValueError("traversal lengths violate original bounds")
    if any(not -3000 <= v <= 3000 for v in pre) or len(set(pre)) != len(pre) or set(ino) != set(pre):
        raise ValueError("values must be unique, within -3000..=3000 and shared by both traversals")
    if traversals(stacked(pre, ino)) != (pre, ino):
        raise ValueError("traversals do not describe one tree")


def expect_105(data, parameter):
    return stacked(*data)


def traversal_case(nodes):
    first, second = traversals(nodes)
    return [len(first), *first, len(second), *second]


def unique(size, seed):
    return random.Random(seed).sample(range(-3000, 3001), size)


def small_105():
    for label, nodes in small_shapes(6):
        if nodes:
            yield label, traversal_case(labeled(nodes, unique(len(nodes), len(label)))), 0
    for seed in range(30):
        size = seed * 29 % 400 + 1
        yield f"random-{seed}", traversal_case(labeled(random_shape(size, seed), unique(size, seed))), 0
    yield "endpoints", traversal_case(labeled(complete(3), [0, -3000, 3000])), 0


def maximum_105():
    size = 3000
    ordered = list(range(-3000, 3000, 2))
    yield "left-chain", traversal_case(labeled(chain(size, left), ordered)), 0
    yield "right-chain", traversal_case(labeled(chain(size, right), ordered[::-1])), 0
    yield "zigzag", traversal_case(labeled(chain(size, zigzag), unique(size, 23))), 0
    yield "complete", traversal_case(labeled(complete(size), unique(size, 24))), 0
    yield "random", traversal_case(labeled(random_shape(size, 25), unique(size, 26))), 0
    endpoints = [3000, -3000, *range(-2999, -2999 + size - 2)]
    yield "endpoints", traversal_case(labeled(random_shape(size, 27), endpoints)), 0


# LC124 Binary Tree Maximum Path Sum


def admit_124(data, parameter):
    bounded(data[0], 1, 30000, -1000, 1000)


def expect_124(data, parameter):
    """Bottom-up table over breadth-first order: each node's best downward gain."""
    nodes = data[0]
    gain, best = [0] * len(nodes), nodes[0][0]
    for index in reversed(order(nodes)):
        value, a, b = nodes[index]
        left_gain = max(0, gain[a]) if a is not None else 0
        right_gain = max(0, gain[b]) if b is not None else 0
        best = max(best, value + left_gain + right_gain)
        gain[index] = value + max(left_gain, right_gain)
    return best


def small_124():
    for label, nodes in small_shapes(5):
        if nodes:
            for variant in range(3):
                values = spread(len(nodes), -4, 3, variant * 17 + len(label))
                yield f"{label}-{variant}", tree_wire(labeled(nodes, values)), 0
    for seed in range(30):
        size = seed * 41 % 600 + 1
        yield f"random-{seed}", tree_wire(labeled(random_shape(size, seed), spread(size, -1000, 1000, seed))), 0
    yield "endpoints", tree_wire(labeled(complete(3), [-1000, 1000, 1000])), 0


def maximum_124():
    size = 30000
    yield "low-chain", tree_wire(labeled(chain(size, left), [-1000] * size)), 0
    yield "high-chain", tree_wire(labeled(chain(size, right), [1000] * size)), 0
    yield "zigzag", tree_wire(labeled(chain(size, zigzag), alternating(size, 1000, -1000))), 0
    bridge = labeled(arms(14999, 15000), [-1000, *[1000] * (size - 1)])
    yield "bridge", tree_wire(bridge), 0
    yield "complete", tree_wire(labeled(complete(size), [-1000 if i % 3 == 0 else 1000 for i in range(size)])), 0
    yield "random", tree_wire(labeled(random_shape(size, 28), spread(size, -1000, 1000, 29))), 0


# LC297 Serialize and Deserialize Binary Tree


def admit_297(data, parameter):
    bounded(data[0], 0, 10000, -1000, 1000)


def expect_297(data, parameter):
    """A codec round trip is the identity: the decoded tree is the input tree."""
    return data[0]


def small_297():
    for label, nodes in small_shapes(6):
        yield label, tree_wire(labeled(nodes, spread(len(nodes), -1000, 1000, len(label)))), 0
    for seed in range(40):
        size = seed * 53 % 800 + 1
        yield f"random-{seed}", tree_wire(labeled(random_shape(size, seed), spread(size, -1000, 1000, seed))), 0
    yield "endpoints", tree_wire(labeled(complete(3), [-1000, 1000, 0])), 0


def maximum_297():
    size = 10000
    yield "left-chain", tree_wire(labeled(chain(size, left), alternating(size, -1000, 1000))), 0
    yield "right-chain", tree_wire(labeled(chain(size, right), spread(size, -1000, 1000, 30))), 0
    yield "zigzag", tree_wire(labeled(chain(size, zigzag), spread(size, -1000, 1000, 31))), 0
    yield "complete", tree_wire(labeled(complete(size), alternating(size, 1000, -1000))), 0
    yield "random", tree_wire(labeled(random_shape(size, 32), spread(size, -1000, 1000, 33))), 0


PROBLEMS = {
    226: {"decode": one_tree, "admit": admit_226, "expect": expect_226, "encode": wire,
          "small": small_226, "maximum": maximum_226,
          "native": ([7, 1, 4, 1, 2, 1, 7, 1, 1, 1, 3, 1, 6, 1, 9], 0), "declarations": TREE},
    199: {"decode": one_tree, "admit": admit_199, "expect": expect_199, "encode": flat,
          "small": small_199, "maximum": maximum_199,
          "native": ([7, 1, 1, 1, 2, 1, 3, 0, 1, 5, 0, 1, 4], 0), "declarations": TREE},
    543: {"decode": one_tree, "admit": admit_543, "expect": expect_543, "encode": scalar,
          "small": small_543, "maximum": maximum_543,
          "native": ([5, 1, 1, 1, 2, 1, 3, 1, 4, 1, 5], 0), "helpers": ("height_and_diameter",),
          "declarations": TREE},
    110: {"decode": one_tree, "admit": admit_110, "expect": expect_110, "encode": flag,
          "small": small_110, "maximum": maximum_110,
          "native": ([7, 1, 3, 1, 9, 1, 20, 0, 0, 1, 15, 1, 7], 0), "helpers": ("balanced_height",),
          "declarations": TREE},
    572: {"decode": two_trees, "admit": admit_572, "expect": expect_572, "encode": flag,
          "small": small_572, "maximum": maximum_572,
          "native": ([5, 1, 3, 1, 4, 1, 5, 1, 1, 1, 2, 3, 1, 4, 1, 1, 1, 2], 0), "declarations": TREE},
    230: {"decode": one_tree, "admit": admit_230, "expect": expect_230, "encode": scalar,
          "small": small_230, "maximum": maximum_230, "uses_parameter": True,
          "native": ([5, 1, 3, 1, 1, 1, 4, 0, 1, 2], 1), "helpers": ("push_left_spine",),
          "declarations": TREE},
    235: {"decode": tree_and_pair, "admit": admit_235, "expect": expect_235, "encode": scalar,
          "small": small_235, "maximum": maximum_235,
          "native": ([11, 1, 6, 1, 2, 1, 8, 1, 0, 1, 4, 1, 7, 1, 9, 0, 0, 1, 3, 1, 5, 2, 8], 0),
          "declarations": TREE},
    1448: {"decode": one_tree, "admit": admit_1448, "expect": expect_1448, "encode": scalar,
           "small": small_1448, "maximum": maximum_1448,
           "native": ([7, 1, 3, 1, 1, 1, 4, 1, 3, 0, 1, 1, 1, 5], 0), "declarations": TREE},
    105: {"decode": two_vectors, "admit": admit_105, "expect": expect_105, "encode": wire,
          "small": small_105, "maximum": maximum_105,
          "native": ([5, 3, 9, 20, 15, 7, 5, 9, 3, 15, 20, 7], 0), "helpers": ("build_range",),
          "declarations": TREE},
    124: {"decode": one_tree, "admit": admit_124, "expect": expect_124, "encode": scalar,
          "small": small_124, "maximum": maximum_124,
          "native": ([7, 1, -10, 1, 9, 1, 20, 0, 0, 1, 15, 1, 7], 0), "helpers": ("max_gain",),
          "declarations": TREE},
    297: {"decode": one_tree, "admit": admit_297, "expect": expect_297, "encode": wire,
          "small": small_297, "maximum": maximum_297,
          "native": ([7, 1, 1, 1, 2, 1, 3, 0, 0, 1, 4, 1, 5], 0),
          "helpers": ("serialize", "write_preorder", "read_preorder"), "declarations": TREE},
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

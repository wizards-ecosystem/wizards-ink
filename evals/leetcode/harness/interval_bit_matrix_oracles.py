"""WZAUDIT: complete independent expectations for interval, bit and matrix contracts."""

from bisect import bisect_left
from itertools import product
import random

from comparison_inputs import admitted, checked_output, expectation, identities, inventory, vector

FAMILY = "intervals-bits-matrices"


def finished(data, cursor, numbers):
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return data


def single(want):
    return [want]


def scalars(count):
    def decode(numbers):
        if len(numbers) != count:
            raise ValueError(f"expected exactly {count} payload integers")
        return tuple(numbers)
    return decode


def one_vector(numbers):
    values, cursor = vector(numbers, 0)
    return finished((values,), cursor, numbers)


def text(letters):
    return [len(letters), *map(ord, letters)]


def pairs(numbers, cursor):
    if cursor >= len(numbers):
        raise ValueError("missing pair count")
    count = numbers[cursor]
    cursor += 1
    if count < 0 or 2 * count > len(numbers) - cursor:
        raise ValueError("invalid pair count")
    return [tuple(numbers[cursor + 2 * k:cursor + 2 * k + 2]) for k in range(count)], cursor + 2 * count


def flat_pairs(intervals):
    return [len(intervals), *[v for interval in intervals for v in interval]]


def one_pair_list(numbers):
    intervals, cursor = pairs(numbers, 0)
    return finished((intervals,), cursor, numbers)


def pairs_and_vector(numbers):
    intervals, cursor = pairs(numbers, 0)
    queries, cursor = vector(numbers, cursor)
    return finished((intervals, queries), cursor, numbers)


def one_matrix(numbers):
    if len(numbers) < 2:
        raise ValueError("missing matrix dimensions")
    rows, cols = numbers[:2]
    if rows <= 0 or cols <= 0 or rows * cols != len(numbers) - 2:
        raise ValueError("invalid matrix dimensions")
    return ([numbers[2 + r * cols:2 + (r + 1) * cols] for r in range(rows)],)


def flat_matrix(matrix):
    return [len(matrix), len(matrix[0]), *[v for row in matrix for v in row]]


def nested(rows):
    return [len(rows), *[v for row in rows for v in (len(row), *row)]]


def admit_7(data, parameter):
    if not -2 ** 31 <= data[0] <= 2 ** 31 - 1:
        raise ValueError("x outside the signed 32-bit range")


def expect_7(data, parameter):
    x = data[0]
    magnitude = int(str(abs(x))[::-1])
    answer = -magnitude if x < 0 else magnitude
    return answer if -2 ** 31 <= answer <= 2 ** 31 - 1 else 0


def small_7():
    for x in range(-300, 301):
        yield str(x), [x], 0
    edges = (1463847412, 1463847413, 1563847412, 2147447412, 1000000002, 1000000003, 1534236469,
             2147483641, 1147483649, 1147483648, 2147483647)
    for x in edges:
        yield f"edge-{x}", [x], 0
        yield f"edge-neg-{x}", [-x], 0


def maximum_7():
    for x in (2 ** 31 - 1, -2 ** 31, 1463847412, -1463847412, 1463847419, 2147447412, -2147447412):
        yield str(x), [x], 0


def admit_48(data, parameter):
    matrix = data[0]
    if not 1 <= len(matrix) <= 20 or len(matrix[0]) != len(matrix):
        raise ValueError("rotation needs an n x n matrix with 1 <= n <= 20")
    if any(not -1000 <= v <= 1000 for row in matrix for v in row):
        raise ValueError("cell outside -1000..1000")


def expect_48(data, parameter):
    return [list(column) for column in zip(*data[0][::-1])]


def small_48():
    for v in (-1000, 0, 1000):
        yield f"one-{v}", [1, 1, v], 0
    for cells in product(range(3), repeat=4):
        yield "two-" + "".join(map(str, cells)), [2, 2, *cells], 0
    for mask in range(1 << 9):
        yield f"three-{mask}", [3, 3, *[(mask >> i) & 1 for i in range(9)]], 0
    yield "four-distinct", [4, 4, *range(16)], 0


def maximum_48():
    yield "distinct", flat_matrix([[20 * r + c - 200 for c in range(20)] for r in range(20)]), 0
    yield "extremes", flat_matrix([[1000 if (r + c) % 2 else -1000 for c in range(20)] for r in range(20)]), 0
    yield "first-row", flat_matrix([[1000] * 20] + [[-1000] * 20 for _ in range(19)]), 0
    rng = random.Random(48)
    yield "random", flat_matrix([[rng.randrange(-1000, 1001) for _ in range(20)] for _ in range(20)]), 0


def admit_73(data, parameter):
    matrix = data[0]
    if not 1 <= len(matrix) <= 200 or not 1 <= len(matrix[0]) <= 200:
        raise ValueError("matrix dimensions outside 1..200")
    if any(not -2 ** 31 <= v <= 2 ** 31 - 1 for row in matrix for v in row):
        raise ValueError("cell outside the signed 32-bit range")


def expect_73(data, parameter):
    matrix = data[0]
    zero_rows = {r for r, row in enumerate(matrix) if 0 in row}
    zero_cols = {c for c in range(len(matrix[0])) if any(row[c] == 0 for row in matrix)}
    return [[0 if r in zero_rows or c in zero_cols else v for c, v in enumerate(row)] for r, row in enumerate(matrix)]


def small_73():
    for rows, cols in product(range(1, 4), repeat=2):
        for mask in range(1 << (rows * cols)):
            yield f"{rows}x{cols}-{mask}", [rows, cols, *[(mask >> i) & 1 for i in range(rows * cols)]], 0
    for cells in ([-2 ** 31], [2 ** 31 - 1], [0, -2 ** 31, 2 ** 31 - 1, 5]):
        yield f"signed-{len(cells)}-{cells[0]}", [1, len(cells), *cells], 0


def maximum_73():
    top, bottom = 2 ** 31 - 1, -2 ** 31
    yield "no-zero", flat_matrix([[top] * 200 for _ in range(200)]), 0
    yield "all-zero", flat_matrix([[0] * 200 for _ in range(200)]), 0
    one = [[bottom] * 200 for _ in range(200)]
    one[99][101] = 0
    yield "one-zero", flat_matrix(one), 0
    corners = [[top] * 200 for _ in range(200)]
    corners[0][199] = corners[199][0] = 0
    yield "corner-zeros", flat_matrix(corners), 0
    yield "wide", flat_matrix([[bottom, *[top] * 198, 0]]), 0
    yield "tall", flat_matrix([[top] for _ in range(199)] + [[0]]), 0
    rng = random.Random(73)
    yield "random", flat_matrix([[rng.randrange(bottom, top + 1) if rng.randrange(97) else 0 for _ in range(200)]
                                 for _ in range(200)]), 0


def admit_190(data, parameter):
    if not 0 <= data[0] <= 2 ** 32 - 1:
        raise ValueError("n outside the 32-bit unsigned patterns")


def expect_190(data, parameter):
    return int(f"{data[0]:032b}"[::-1], 2)


def small_190():
    for n in range(512):
        yield str(n), [n], 0
    for bit in range(32):
        yield f"bit-{bit}", [1 << bit], 0
        yield f"high-{bit}", [(2 ** 32 - 1) ^ ((1 << bit) - 1)], 0


def maximum_190():
    for n in (2 ** 32 - 1, 2 ** 31, 4294967293, 2147483644, 43261596, 0xAAAAAAAA, 0x0F0F0F0F):
        yield str(n), [n], 0


def admit_191(data, parameter):
    if not 1 <= data[0] <= 2 ** 31 - 1:
        raise ValueError("n outside 1..2^31 - 1")


def expect_191(data, parameter):
    return f"{data[0]:b}".count("1")


def small_191():
    for n in range(1, 513):
        yield str(n), [n], 0
    for bit in range(31):
        yield f"bit-{bit}", [1 << bit], 0
        yield f"low-{bit}", [(1 << (bit + 1)) - 1], 0


def maximum_191():
    for n in (2 ** 31 - 1, 2 ** 30, 2147483645, 0x55555555, 0x2AAAAAAA):
        yield str(n), [n], 0


def admit_215(data, parameter):
    nums = data[0]
    if not 1 <= parameter <= len(nums) <= 100000 or any(not -10000 <= v <= 10000 for v in nums):
        raise ValueError("k or values violate original bounds")


def expect_215(data, parameter):
    # Counting from the largest possible value down, not a heap or a sort.
    counts = [0] * 20001
    for value in data[0]:
        counts[value + 10000] += 1
    remaining = parameter
    for offset in range(20000, -1, -1):
        remaining -= counts[offset]
        if remaining <= 0:
            return offset - 10000
    raise ValueError("k exceeds the list")


def small_215():
    for size in range(1, 5):
        for nums in product((-1, 0, 1), repeat=size):
            for k in range(1, size + 1):
                yield f"{''.join(map(str, nums))}-{k}", [size, *nums], k
    for k in (1, 2, 3):
        yield f"bounds-{k}", [3, 10000, -10000, 0], k


def maximum_215():
    rng = random.Random(215)
    nums = [rng.randrange(-10000, 10001) for _ in range(100000)]
    nums[0], nums[1] = 10000, -10000
    for k in (1, 50000, 100000):
        yield f"random-{k}", [100000, *nums], k
    yield "ascending-middle", [100000, *[i % 20001 - 10000 for i in range(100000)]], 77777
    yield "equal", [100000, *[-10000] * 100000], 31415


def admit_371(data, parameter):
    if any(not -1000 <= v <= 1000 for v in data):
        raise ValueError("operands outside -1000..1000")


def expect_371(data, parameter):
    return data[0] + data[1]


def small_371():
    for a in range(-12, 13):
        for b in range(-12, 13):
            yield f"{a}.{b}", [a, b], 0
    for a in (-1000, -999, -513, -512, -1, 1, 511, 512, 999, 1000):
        for b in (-1000, -1, 0, 1, 1000):
            yield f"edge-{a}.{b}", [a, b], 0


def maximum_371():
    for a, b in ((1000, 1000), (-1000, -1000), (-1000, 1000), (1000, -1000), (-1, -1000), (1000, -1)):
        yield f"{a}.{b}", [a, b], 0


def admit_435(data, parameter):
    intervals = data[0]
    if not 1 <= len(intervals) <= 100000 or any(not -50000 <= s < e <= 50000 for s, e in intervals):
        raise ValueError("intervals violate original bounds")


def expect_435(data, parameter):
    # Unit-weight interval scheduling by start order and binary search, not the greedy.
    ordered = sorted(data[0])
    starts = [s for s, _ in ordered]
    best = [0] * (len(ordered) + 1)
    for i in range(len(ordered) - 1, -1, -1):
        best[i] = max(best[i + 1], 1 + best[bisect_left(starts, ordered[i][1])])
    return len(ordered) - best[0]


def small_435():
    shapes = [(s, e) for s in range(4) for e in range(s + 1, 5)]
    for size in range(1, 4):
        for chosen in product(shapes[:6] if size == 3 else shapes, repeat=size):
            yield "-".join(f"{s}.{e}" for s, e in chosen), flat_pairs(chosen), 0
    yield "value-bounds", flat_pairs([(-50000, 50000), (-50000, -49999), (49999, 50000)]), 0


def maximum_435():
    yield "identical", flat_pairs([(-50000, 50000)] * 100000), 0
    yield "disjoint-units", flat_pairs([(50000 - i - 1, 50000 - i) for i in range(100000)]), 0
    yield "chained", flat_pairs([(i - 50000, min(i - 49998, 50000)) for i in range(100000)]), 0
    rng = random.Random(435)
    spans = []
    for _ in range(100000):
        start = rng.randrange(-50000, 50000)
        spans.append((start, rng.randrange(start + 1, min(start + 2000, 50000) + 1)))
    yield "random", flat_pairs(spans), 0


def admit_678(data, parameter):
    codes = data[0]
    if not 1 <= len(codes) <= 100 or any(c not in (40, 41, 42) for c in codes):
        raise ValueError("string must be 1..100 of ( ) *")


def expect_678(data, parameter):
    # Every reachable open count after each prefix, reading each star all three ways.
    reachable = {0}
    for code in data[0]:
        steps = {40: (1,), 41: (-1,), 42: (-1, 0, 1)}[code]
        reachable = {depth + step for depth in reachable for step in steps if depth + step >= 0}
    return int(0 in reachable)


def small_678():
    for size in range(1, 6):
        for letters in product("()*", repeat=size):
            yield "".join({"(": "o", ")": "c", "*": "s"}[c] for c in letters), text(letters), 0


def maximum_678():
    for name, letters in (("open-close", "(" * 50 + ")" * 50), ("open-star", "(" * 50 + "*" * 50),
                          ("stars", "*" * 100), ("opens", "(" * 100), ("close-first", ")" + "*" * 99),
                          ("one-open-short", "(" * 51 + "*" * 49), ("one-close-short", "*" * 49 + ")" * 51),
                          ("pairs", "()" * 50), ("star-pairs", "(*" * 50), ("reversed-star-pairs", "*(" * 50)):
        yield name, text(letters), 0


def admit_763(data, parameter):
    codes = data[0]
    if not 1 <= len(codes) <= 500 or any(not 97 <= c <= 122 for c in codes):
        raise ValueError("string must be 1..500 lowercase letters")


def expect_763(data, parameter):
    # Merge each letter's first-to-last span, then read off the merged lengths.
    spans = {}
    for i, code in enumerate(data[0]):
        first, _ = spans.get(code, (i, i))
        spans[code] = (first, i)
    sizes, (low, high) = [], (0, -1)
    for first, last in sorted(spans.values()):
        if first > high:
            if high >= low:
                sizes.append(high - low + 1)
            low = first
        high = max(high, last)
    return [*sizes, high - low + 1]


def small_763():
    for size in range(1, 6):
        for letters in product("abc", repeat=size):
            yield "".join(letters), text(letters), 0
    yield "alphabet", text("abcdefghijklmnopqrstuvwxyz"), 0
    yield "nested", text("zabcbaz"), 0


def maximum_763():
    alphabet = "abcdefghijklmnopqrstuvwxyz"
    yield "cycle", text([alphabet[i % 26] for i in range(500)]), 0
    yield "blocks", text([alphabet[i * 26 // 500] for i in range(500)]), 0
    yield "same", text("z" * 500), 0
    yield "alternating", text("ab" * 250), 0
    rng = random.Random(763)
    yield "runs", text("".join(alphabet[k] * 19 for k in range(26))[:494] + "zyxwvu"), 0
    yield "random", text([rng.choice(alphabet) for _ in range(500)]), 0


def admit_1851(data, parameter):
    intervals, queries = data
    if not 1 <= len(intervals) <= 100000 or any(not 1 <= left <= right <= 10000000 for left, right in intervals):
        raise ValueError("intervals violate original bounds")
    if not 1 <= len(queries) <= 100000 or any(not 1 <= q <= 10000000 for q in queries):
        raise ValueError("queries violate original bounds")


def expect_1851(data, parameter):
    # Smallest intervals first paint the still-unanswered distinct query points they cover.
    intervals, queries = data
    points = sorted(set(queries))
    after = list(range(len(points) + 1))

    def unpainted(i):
        while after[i] != i:
            after[i] = after[after[i]]
            i = after[i]
        return i

    size_at = {}
    for left, right in sorted(intervals, key=lambda interval: interval[1] - interval[0]):
        i = unpainted(bisect_left(points, left))
        while i < len(points) and points[i] <= right:
            size_at[points[i]] = right - left + 1
            after[i] = i + 1
            i = unpainted(i + 1)
    return [size_at.get(q, -1) for q in queries]


def small_1851():
    shapes = [(left, right) for left in range(1, 5) for right in range(left, 5)]
    queries = [5, 4, 3, 2, 1, 2]
    for size in range(1, 4):
        for chosen in product(shapes[:5] if size == 3 else shapes, repeat=size):
            yield "-".join(f"{l}.{r}" for l, r in chosen), [*flat_pairs(chosen), len(queries), *queries], 0
    yield "value-bounds", [*flat_pairs([(1, 10000000), (1, 1), (10000000, 10000000)]), 3, 10000000, 1, 5000000], 0


def maximum_1851():
    nested = [(1 + i, 10000000 - i) for i in range(100000)]
    points = [10000000 - 100 * i for i in range(100000)]
    yield "nested", [*flat_pairs(nested), 100000, *points], 0
    yield "uncovered", [*flat_pairs([(10000000, 10000000)] * 100000), 100000, *[i % 7 + 1 for i in range(100000)]], 0
    yield "one-point", [*flat_pairs([(1, 10000000)] * 99999 + [(4321, 4321)]), 100000, *[4321] * 100000], 0
    rng = random.Random(1851)
    spans = []
    for _ in range(100000):
        left = rng.randrange(1, 10000001)
        spans.append((left, min(10000000, left + rng.randrange(0, 200000))))
    yield "random", [*flat_pairs(spans), 100000, *[rng.randrange(1, 10000001) for _ in range(100000)]], 0


PROBLEMS = {
    7: {"decode": scalars(1), "admit": admit_7, "expect": expect_7, "encode": single,
        "small": small_7, "maximum": maximum_7, "native": ([123], 0)},
    48: {"decode": one_matrix, "admit": admit_48, "expect": expect_48, "encode": nested,
         "small": small_48, "maximum": maximum_48, "native": ([3, 3, *range(1, 10)], 0),
         "helpers": ("transpose", "reverse_rows")},
    73: {"decode": one_matrix, "admit": admit_73, "expect": expect_73, "encode": nested,
         "small": small_73, "maximum": maximum_73,
         "native": ([3, 3, 1, 1, 1, 1, 0, 1, 1, 1, 1], 0)},
    190: {"decode": scalars(1), "admit": admit_190, "expect": expect_190, "encode": single,
          "small": small_190, "maximum": maximum_190, "native": ([43261596], 0)},
    191: {"decode": scalars(1), "admit": admit_191, "expect": expect_191, "encode": single,
          "small": small_191, "maximum": maximum_191, "native": ([11], 0)},
    215: {"decode": one_vector, "admit": admit_215, "expect": expect_215, "encode": single,
          "small": small_215, "maximum": maximum_215, "native": ([6, 3, 2, 1, 5, 6, 4], 2),
          "uses_parameter": True},
    371: {"decode": scalars(2), "admit": admit_371, "expect": expect_371, "encode": single,
          "small": small_371, "maximum": maximum_371, "native": ([1, 2], 0)},
    435: {"decode": one_pair_list, "admit": admit_435, "expect": expect_435, "encode": single,
          "small": small_435, "maximum": maximum_435, "native": ([4, 1, 2, 2, 3, 3, 4, 1, 3], 0)},
    678: {"decode": one_vector, "admit": admit_678, "expect": expect_678, "encode": single,
          "small": small_678, "maximum": maximum_678, "native": ([4, 40, 42, 41, 41], 0)},
    763: {"decode": one_vector, "admit": admit_763, "expect": expect_763, "encode": list,
          "small": small_763, "maximum": maximum_763,
          "native": ([24, *map(ord, "ababcbacadefegdehijhklij")], 0)},
    1851: {"decode": pairs_and_vector, "admit": admit_1851, "expect": expect_1851, "encode": list,
           "small": small_1851, "maximum": maximum_1851,
           "native": ([4, 1, 4, 2, 4, 3, 6, 4, 4, 4, 2, 3, 4, 5], 0)},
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

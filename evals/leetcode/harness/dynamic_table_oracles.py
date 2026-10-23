"""WZAUDIT: complete independent expectations for the dynamic-table contracts."""

from collections import Counter
from functools import cache
from itertools import combinations, product

from comparison_inputs import admitted, checked_output, expectation, identities, inventory, vector

FAMILY = "dynamic-tables"


def one_vector(numbers):
    values, cursor = vector(numbers, 0)
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return (values,)


def flat(value):
    return [int(value)]


def draws(seed, count, limit):
    state, answer = seed, []
    for _ in range(count):
        state = (state * 1103515245 + 12345) % 2147483648
        answer.append(state // 65536 % limit)
    return answer


def admit_309(data, parameter):
    prices, = data
    if not 1 <= len(prices) <= 5000 or any(not 0 <= p <= 1000 for p in prices):
        raise ValueError("prices violate original bounds")


def profit_by_search(prices, day, holding):
    if day >= len(prices):
        return 0
    wait = profit_by_search(prices, day + 1, holding)
    if holding:
        return max(wait, prices[day] + profit_by_search(prices, day + 2, False))
    return max(wait, profit_by_search(prices, day + 1, True) - prices[day])


def profit_by_suffix(prices):
    n = len(prices)
    free, owned = [0] * (n + 2), [0] * (n + 2)
    for day in range(n - 1, -1, -1):
        owned[day] = max(owned[day + 1], prices[day] + free[day + 2])
        free[day] = max(free[day + 1], owned[day + 1] - prices[day])
    return free[0]


def expect_309(data, parameter):
    prices, = data
    return profit_by_search(prices, 0, False) if len(prices) <= 12 else profit_by_suffix(prices)


def small_309():
    for size in range(1, 6):
        for code in range(3 ** size):
            prices = [code // 3 ** k % 3 for k in range(size)]
            yield f"{size}-{code}", [size, *prices], 0
    for label, prices in (("endpoints", [0, 1000, 0, 1000, 0, 1000]), ("spike", [1000, 0, 1000]),
                          ("one-max", [1000]), ("valley", [5, 0, 0, 1000, 999, 1000, 0, 1000])):
        yield label, [len(prices), *prices], 0
    for seed in range(1, 41):
        prices = draws(seed, 6 + seed % 7, 1001)
        yield f"random-{seed}", [len(prices), *prices], 0


def maximum_309():
    n = 5000
    yield "alternating", [n, *([0, 1000] * (n // 2))], 0
    yield "ramps", [n, *(i % 1001 for i in range(n))], 0
    yield "descending", [n, *(1000 - i * 1000 // (n - 1) for i in range(n))], 0
    yield "flat", [n, *([1000] * n)], 0
    yield "random", [n, *draws(309, n, 1001)], 0


def count_by_choice(coins, amount):
    if not coins:
        return int(amount == 0)
    return sum(count_by_choice(coins[1:], amount - spent) for spent in range(0, amount + 1, coins[0]))


def count_by_prefix_table(coins, amount):
    table = [[1] + [0] * amount]
    for coin in coins:
        above, row = table[-1], [0] * (amount + 1)
        for total in range(amount + 1):
            row[total] = above[total] + (row[total - coin] if total >= coin else 0)
        table.append(row)
    return table[-1][amount]


@cache
def ways_518(coins, amount):
    return count_by_choice(coins, amount) if amount <= 40 and len(coins) <= 5 else count_by_prefix_table(coins, amount)


def admit_518(data, parameter):
    coins, = data
    if not 0 <= parameter <= 5000 or not 1 <= len(coins) <= 300 or len(set(coins)) != len(coins):
        raise ValueError("amount or coin list violates original bounds")
    if any(not 1 <= c <= 5000 for c in coins):
        raise ValueError("coin violates original bounds")
    if ways_518(tuple(coins), parameter) > 2 ** 31 - 1:
        raise ValueError("answer exceeds the promised signed 32-bit range")


def expect_518(data, parameter):
    return ways_518(tuple(data[0]), parameter)


def small_518():
    pool = [1, 2, 3, 5, 7]
    for mask in range(1, 32):
        coins = [c for k, c in enumerate(pool) if mask >> k & 1]
        for amount in range(11):
            yield f"{mask}-{amount}", [len(coins), *coins], amount
    for label, coins, amount in (("unsorted", [5, 1, 2], 5), ("too-large", [5000], 4),
                                 ("exact-max-coin", [5000, 1], 40), ("zero", [4999, 5000], 0)):
        yield label, [len(coins), *coins], amount


def maximum_518():
    middle = list(range(700, 1000))
    yield "near-limit", [300, *middle], 5000
    yield "near-limit-descending", [300, *middle[::-1]], 5000
    yield "partials-past-64-bits", [300, *range(2, 601, 2)], 4999
    yield "largest-coins", [300, *range(4701, 5001)], 5000
    yield "largest-coins-zero-amount", [300, *range(4701, 5001)], 0
    yield "three-small-coins", [3, 1, 2, 5], 5000


def signed_sums(nums):
    return Counter(sum(sign * n for sign, n in zip(signs, nums)) for signs in product((1, -1), repeat=len(nums)))


def admit_494(data, parameter):
    nums, = data
    if not 1 <= len(nums) <= 20 or any(not 0 <= n <= 1000 for n in nums) or sum(nums) > 1000:
        raise ValueError("numbers violate original bounds")
    if not -1000 <= parameter <= 1000:
        raise ValueError("target violates original bounds")


def expect_494(data, parameter):
    nums, = data
    if len(nums) <= 12:
        return signed_sums(nums)[parameter]
    half = len(nums) // 2
    left, right = signed_sums(nums[:half]), signed_sums(nums[half:])
    return sum(count * right[parameter - value] for value, count in left.items())


def small_494():
    for size in range(1, 5):
        for code in range(3 ** size):
            nums = [(0, 1, 3)[code // 3 ** k % 3] for k in range(size)]
            for target in (-3, -1, 0, 1, 2):
                yield f"{size}-{code}-{target}", [size, *nums], target
    for label, nums, target in (("max-value", [1000], 1000), ("max-value-negative", [1000], -1000),
                                ("unreachable-endpoint", [999], -1000), ("parity", [2, 2], 1)):
        yield label, [len(nums), *nums], target


def maximum_494():
    yield "zeros", [20, *([0] * 20)], 0
    for target in (0, 1000, -1000, 999):
        yield f"fifties-{target}", [20, *([50] * 20)], target
    yield "heavy", [20, 1000, *([0] * 19)], -1000
    mixed = [*range(1, 20), 810]
    for target in (810, -1000, 620):
        yield f"mixed-{target}", [20, *mixed], target
    spread = draws(494, 20, 51)
    yield "random", [20, *spread], sum(spread) % 41 - 20


def two_vectors(numbers):
    first, cursor = vector(numbers, 0)
    second, cursor = vector(numbers, cursor)
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return first, second


def text(word):
    return [ord(c) for c in word]


def string_wire(*words):
    return [v for word in words for v in (len(word), *text(word))]


LETTERS = set(text("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"))


@cache
def distinct_115(s, t):
    if len(s) <= 12:
        return sum(all(s[i] == c for i, c in zip(chosen, t)) for chosen in combinations(range(len(s)), len(t)))
    following = [1] * (len(s) + 1)
    for j in range(len(t) - 1, -1, -1):
        row = [0] * (len(s) + 1)
        for i in range(len(s) - 1, -1, -1):
            row[i] = row[i + 1] + (following[i + 1] if s[i] == t[j] else 0)
        following = row
    return following[0]


def admit_115(data, parameter):
    for word in data:
        if not 1 <= len(word) <= 1000 or any(c not in LETTERS for c in word):
            raise ValueError("strings violate original bounds")
    if distinct_115(tuple(data[0]), tuple(data[1])) > 2 ** 31 - 1:
        raise ValueError("answer exceeds the promised signed 32-bit range")


def expect_115(data, parameter):
    return distinct_115(tuple(data[0]), tuple(data[1]))


def small_115():
    words = ["".join(w) for size in range(1, 4) for w in product("ab", repeat=size)]
    for s in words + ["abab", "baab", "aabb", "abba"]:
        for t in words + ["aA", "B"]:
            yield f"{s}-{t}", string_wire(s, t), 0
    for label, s, t in (("rabbit", "rabbbit", "rabbit"), ("bag", "babgbag", "bag"), ("case", "AaA", "A"),
                        ("longer-target", "ab", "abc"), ("all-letters", "AZaz" * 3, "Az")):
        yield label, string_wire(s, t), 0


def maximum_115():
    yield "near-limit", string_wire("a" * 260 + "B" * 740, "aaaB"), 0
    yield "partials-past-64-bits", string_wire("a" * 1000, "a" * 999 + "Z"), 0
    yield "choose-three", string_wire("a" * 1000, "aaa"), 0
    mixed = "".join(chr(97 + v) for v in draws(115, 1000, 26))
    yield "identical", string_wire(mixed, mixed), 0
    other = "".join(chr(65 + v) for v in draws(116, 1000, 26))
    yield "disjoint-cases", string_wire(mixed, other), 0
    pairs = "ab" * 500
    yield "alternating-pairs", string_wire(pairs, "ab"), 0


def admit_10(data, parameter):
    s, p = data
    if not 1 <= len(s) <= 20 or any(not 97 <= c <= 122 for c in s):
        raise ValueError("text violates original bounds")
    if not 1 <= len(p) <= 20 or any(not (97 <= c <= 122 or c in (46, 42)) for c in p):
        raise ValueError("pattern violates original bounds")
    if any(c == 42 and (k == 0 or p[k - 1] == 42) for k, c in enumerate(p)):
        raise ValueError("every star must follow a letter or a dot")


def expect_10(data, parameter):
    s, p = data
    tokens = []
    for c in p:
        if c == 42:
            tokens[-1] = (tokens[-1][0], True)
        else:
            tokens.append((c, False))

    def closure(states):
        pending, reached = list(states), set(states)
        while pending:
            state = pending.pop()
            if state < len(tokens) and tokens[state][1] and state + 1 not in reached:
                reached.add(state + 1)
                pending.append(state + 1)
        return reached

    states = closure({0})
    for c in s:
        moved = set()
        for state in states:
            if state < len(tokens) and tokens[state][0] in (c, 46):
                moved.add(state if tokens[state][1] else state + 1)
        states = closure(moved)
    return len(tokens) in states


def patterns_10(size):
    for symbols in product("ab.*", repeat=size):
        if all(c != "*" or k and symbols[k - 1] != "*" for k, c in enumerate(symbols)):
            yield "".join(symbols)


def small_10():
    texts = ["".join(w) for size in range(1, 4) for w in product("ab", repeat=size)]
    patterns = [p for size in range(1, 4) for p in patterns_10(size)]
    for s in texts:
        for p in patterns:
            if (len(s) + len(p)) % 2 == 0 or len(p) <= 2:
                yield f"{s}-{p}", string_wire(s, p), 0
    for label, s, p in (("cstar", "aab", "c*a*b"), ("mississippi", "mississippi", "mis*is*p*."),
                        ("trailing", "ab", ".*c"), ("nested", "aaa", "ab*a*c*a"), ("dots", "a", ".*..")):
        yield label, string_wire(s, p), 0


def maximum_10():
    a = "a" * 20
    for label, s, p in (("stars", a, "a*" * 10), ("stars-mismatch", a, "a*" * 9 + "ab"),
                        ("dot-stars", "ab" * 10, ".*" * 10), ("dot-stars-mismatch", "a" * 19 + "b", ".*" * 9 + "ac"),
                        ("dots", "z" * 20, "." * 19 + "*"), ("alphabet", "abcdefghijklmnopqrst", "a.c.e.g.i.k.m.o.q.s."),
                        ("alphabet-short", "abcdefghijklmnopqrst", "a.c.e.g.i.k.m.o.q.s"),
                        ("literal", "zyxwvutsrqponmlkjihg", "zyxwvutsrqponmlkjihg")):
        yield label, string_wire(s, p), 0


def admit_312(data, parameter):
    nums, = data
    if not 1 <= len(nums) <= 300 or any(not 0 <= n <= 100 for n in nums):
        raise ValueError("balloons violate original bounds")


def coins_by_order(balloons):
    padded = (1, *balloons, 1)
    return max((padded[i] * padded[i + 1] * padded[i + 2] + coins_by_order(balloons[:i] + balloons[i + 1:])
                for i in range(len(balloons))), default=0)


@cache
def coins_by_memo(nums):
    values = (1, *nums, 1)

    @cache
    def best(left, right):
        return max((best(left, last) + best(last, right) + values[left] * values[last] * values[right]
                    for last in range(left + 1, right)), default=0)
    return best(0, len(values) - 1)


def expect_312(data, parameter):
    nums = tuple(data[0])
    return coins_by_order(nums) if len(nums) <= 6 else coins_by_memo(nums)


def small_312():
    for size in range(1, 5):
        for code in range(4 ** size):
            nums = [(0, 1, 2, 5)[code // 4 ** k % 4] for k in range(size)]
            yield f"{size}-{code}", [size, *nums], 0
    for seed in range(1, 31):
        nums = draws(seed, 5 + seed % 2, 101)
        yield f"random-{seed}", [len(nums), *nums], 0


def maximum_312():
    endpoints = draws(312, 300, 101)
    endpoints[:2] = [0, 100]
    yield "random-endpoints", [300, *endpoints], 0
    yield "all-hundred", [300, *([100] * 300)], 0


def matrix(numbers):
    if len(numbers) < 2:
        raise ValueError("missing matrix dimensions")
    rows, cols = numbers[0], numbers[1]
    if rows < 0 or cols < 0 or rows * cols != len(numbers) - 2:
        raise ValueError("matrix dimensions disagree with payload")
    return ([numbers[2 + r * cols:2 + (r + 1) * cols] for r in range(rows)],)


def matrix_wire(grid):
    return [len(grid), len(grid[0]), *(v for row in grid for v in row)]


STEPS = ((-1, 0), (1, 0), (0, -1), (0, 1))


def path_by_search(grid, r, c):
    return 1 + max((path_by_search(grid, r + dr, c + dc) for dr, dc in STEPS
                    if 0 <= r + dr < len(grid) and 0 <= c + dc < len(grid[0]) and grid[r + dr][c + dc] > grid[r][c]),
                   default=0)


def path_by_value_order(grid):
    best = {}
    for value, r, c in sorted(((v, r, c) for r, row in enumerate(grid) for c, v in enumerate(row)), reverse=True):
        best[r, c] = 1 + max((best[r + dr, c + dc] for dr, dc in STEPS
                              if 0 <= r + dr < len(grid) and 0 <= c + dc < len(grid[0]) and grid[r + dr][c + dc] > value),
                             default=0)
    return max(best.values())


def admit_329(data, parameter):
    grid, = data
    if not 1 <= len(grid) <= 200 or not 1 <= len(grid[0]) <= 200:
        raise ValueError("matrix dimensions violate original bounds")
    if any(not 0 <= v <= 2 ** 31 - 1 for row in grid for v in row):
        raise ValueError("cell violates original bounds")


def expect_329(data, parameter):
    grid, = data
    if len(grid) * len(grid[0]) <= 9:
        return max(path_by_search(grid, r, c) for r in range(len(grid)) for c in range(len(grid[0])))
    return path_by_value_order(grid)


def snake(rows, cols, base):
    return [[base + r * cols + (c if r % 2 == 0 else cols - 1 - c) for c in range(cols)] for r in range(rows)]


def small_329():
    for rows, cols in ((2, 2), (1, 3), (3, 1)):
        for code in range(3 ** (rows * cols)):
            cells = [code // 3 ** k % 3 for k in range(rows * cols)]
            yield f"{rows}x{cols}-{code}", [rows, cols, *cells], 0
    for seed in range(1, 101):
        rows, cols = 2 + seed % 2, 3
        cells = draws(seed, rows * cols, 6)
        yield f"random-{seed}", [rows, cols, *cells], 0
    for label, grid in (("example-1", [[9, 9, 4], [6, 6, 8], [2, 1, 1]]), ("example-2", [[3, 4, 5], [3, 2, 6], [2, 2, 1]]),
                        ("single", [[1]]), ("endpoints", [[0, 2 ** 31 - 1]]), ("spiral", [[1, 2], [4, 3]])):
        yield label, matrix_wire(grid), 0


def maximum_329():
    top = 2 ** 31 - 1
    yield "snake", matrix_wire(snake(200, 200, 0)), 0
    yield "snake-high-values", matrix_wire(snake(200, 200, top - 39999)), 0
    yield "flat-max-value", [200, 200, *([top] * 40000)], 0
    yield "diagonal", matrix_wire([[r + c for c in range(200)] for r in range(200)]), 0
    high, low = draws(329, 40000, 32768), draws(330, 40000, 65536)
    yield "random-full-range", [200, 200, *((h * 65536 + l) % 2 ** 31 for h, l in zip(high, low))], 0
    yield "one-row-snake", matrix_wire(snake(1, 200, 0)), 0
    yield "one-column-snake", matrix_wire(snake(200, 1, 0)), 0


def admit_416(data, parameter):
    nums, = data
    if not 1 <= len(nums) <= 200 or any(not 1 <= n <= 100 for n in nums):
        raise ValueError("numbers violate original bounds")


def expect_416(data, parameter):
    nums, = data
    total = sum(nums)
    if len(nums) <= 14:
        return any(2 * sum(chosen) == total for size in range(len(nums) + 1) for chosen in combinations(nums, size))
    sums = 1
    for num in nums:
        sums |= sums << num
    return total % 2 == 0 and sums >> total // 2 & 1 == 1


def small_416():
    for size in range(1, 6):
        for code in range(3 ** size):
            nums = [(1, 2, 5)[code // 3 ** k % 3] for k in range(size)]
            yield f"{size}-{code}", [size, *nums], 0
    for seed in range(1, 61):
        nums = [v + 1 for v in draws(seed, 6 + seed % 9, 100)]
        yield f"random-{seed}", [len(nums), *nums], 0


def maximum_416():
    yield "all-hundred", [200, *([100] * 200)], 0
    yield "all-one", [200, *([1] * 200)], 0
    yield "even-blocked", [200, *([100] * 199), 2], 0
    for seed in (416, 417):
        yield f"random-{seed}", [200, *(v + 1 for v in draws(seed, 200, 100))], 0


def admit_647(data, parameter):
    s, = data
    if not 1 <= len(s) <= 1000 or any(not 97 <= c <= 122 for c in s):
        raise ValueError("string violates original bounds")


def palindromes_by_manacher(s):
    gapped = [None, *(v for c in s for v in (c, None))]
    radius, centre, reach = [0] * len(gapped), 0, 0
    for i in range(len(gapped)):
        if i < reach:
            radius[i] = min(reach - i, radius[2 * centre - i])
        while (0 <= i - radius[i] - 1 and i + radius[i] + 1 < len(gapped)
               and gapped[i - radius[i] - 1] == gapped[i + radius[i] + 1]):
            radius[i] += 1
        if i + radius[i] > reach:
            centre, reach = i, i + radius[i]
    return sum((r + 1) // 2 for r in radius)


def expect_647(data, parameter):
    s, = data
    if len(s) <= 14:
        return sum(s[i:j] == s[i:j][::-1] for i in range(len(s)) for j in range(i + 1, len(s) + 1))
    return palindromes_by_manacher(s)


def small_647():
    for size in range(1, 7):
        for word in product("ab", repeat=size):
            yield "".join(word), string_wire("".join(word)), 0
    for seed in range(1, 121):
        word = "".join(chr(97 + v) for v in draws(seed, 1 + seed % 14, 1 + seed % 4))
        yield f"random-{seed}", string_wire(word), 0
    for word in ("abc", "aaa", "racecar", "z"):
        yield f"named-{word}", string_wire(word), 0


def maximum_647():
    yield "one-letter", string_wire("a" * 1000), 0
    yield "two-letters", string_wire("ab" * 500), 0
    yield "three-cycle", string_wire("abc" * 333 + "a"), 0
    yield "random", string_wire("".join(chr(97 + v) for v in draws(647, 1000, 26))), 0
    yield "random-three", string_wire("".join(chr(97 + v) for v in draws(648, 1000, 3))), 0
    yield "endpoint-letters", string_wire("az" * 250 + "z" * 500), 0


PROBLEMS = {
    309: {"decode": one_vector, "admit": admit_309, "expect": expect_309, "encode": flat,
          "small": small_309, "maximum": maximum_309, "native": ([5, 1, 2, 3, 0, 2], 0)},
    518: {"decode": one_vector, "admit": admit_518, "expect": expect_518, "encode": flat,
          "small": small_518, "maximum": maximum_518, "native": ([3, 1, 2, 5], 5), "uses_parameter": True},
    494: {"decode": one_vector, "admit": admit_494, "expect": expect_494, "encode": flat,
          "small": small_494, "maximum": maximum_494, "native": ([5, 1, 1, 1, 1, 1], 3), "uses_parameter": True},
    115: {"decode": two_vectors, "admit": admit_115, "expect": expect_115, "encode": flat,
          "small": small_115, "maximum": maximum_115, "native": (string_wire("babgbag", "bag"), 0)},
    10: {"decode": two_vectors, "admit": admit_10, "expect": expect_10, "encode": flat,
         "small": small_10, "maximum": maximum_10, "native": (string_wire("aa", "a*"), 0)},
    312: {"decode": one_vector, "admit": admit_312, "expect": expect_312, "encode": flat,
          "small": small_312, "maximum": maximum_312, "native": ([4, 3, 1, 5, 8], 0)},
    329: {"decode": matrix, "admit": admit_329, "expect": expect_329, "encode": flat,
          "small": small_329, "maximum": maximum_329, "native": ([3, 3, 9, 9, 4, 6, 6, 8, 2, 1, 1], 0)},
    416: {"decode": one_vector, "admit": admit_416, "expect": expect_416, "encode": flat,
          "small": small_416, "maximum": maximum_416, "native": ([4, 1, 5, 11, 5], 0)},
    647: {"decode": one_vector, "admit": admit_647, "expect": expect_647, "encode": flat,
          "small": small_647, "maximum": maximum_647, "native": (string_wire("aaa"), 0)},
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

"""WZAUDIT: independent complete numeric, tuple and matrix expectations."""

from collections import Counter
from itertools import combinations_with_replacement, product
import math

from comparison_inputs import integer, materialize, strict

IDS = (4, 36, 54, 56, 57, 62, 66, 74, 84, 134, 136, 200, 202, 239, 338, 704, 973)
REQUIRED_HELPERS = {4: {"last_before", "exceeds", "larger", "smaller"},
                    36: {"first_conflict"}, 74: {"locate"},
                    200: {"sink"}, 202: {"squared_digits"}}
BOOL_OUTPUT = {36, 74, 202}
PAIR_OUTPUT = {56, 57, 973}
SCALAR_OUTPUT = {4, 36, 62, 74, 84, 134, 136, 200, 202, 704}
NATIVE_INPUTS = {
    4: ([2, 1, 3, 1, 2], 0),
    36: ([9, 9, *map(ord, "53..7....6..195....98....6.8...6...34..8.3..17...2...6.6....28....419..5....8..79")], 0),
    54: ([3, 3, *range(1, 10)], 0),
    56: ([4, 1, 2, 8, 15, 3, 6, 10, 18], 0),
    57: ([2, 5, 2, 1, 6, 3, 9], 0),
    62: ([7], 3), 66: ([2, 9, 9], 0),
    74: ([3, 4, 1, 3, 5, 7, 10, 11, 16, 20, 23, 30, 34, 60], 3),
    84: ([6, 2, 1, 5, 6, 2, 3], 0),
    134: ([5, 1, 2, 3, 4, 5, 3, 4, 5, 1, 2], 0),
    136: ([5, 4, 1, 2, 1, 2], 0),
    200: ([4, 5, *map(int, "11000110000010000011")], 0),
    202: ([], 19), 239: ([8, 1, 3, -1, -3, 5, 3, 6, 7], 3),
    338: ([], 5), 704: ([6, -1, 0, 3, 5, 9, 12], 9),
    973: ([2, 1, -2, 3, 2], 1),
}


def vector(values, cursor):
    if cursor >= len(values):
        raise ValueError("missing vector count")
    count = integer(values[cursor], "vector count")
    cursor += 1
    if count < 0 or count > len(values) - cursor:
        raise ValueError("invalid vector count")
    return values[cursor:cursor + count], cursor + count


def decode_input(problem, numbers):
    if type(problem) is not int or problem not in IDS or not isinstance(numbers, list):
        raise ValueError("unknown problem or invalid payload")
    for value in numbers:
        integer(value, "payload value")
    if problem in (202, 338):
        if numbers:
            raise ValueError("scalar problem has a payload")
        return ()
    if problem == 62:
        if len(numbers) != 1:
            raise ValueError("missing column dimension")
        return (numbers[0],)
    if problem in (36, 54, 74, 200):
        if len(numbers) < 2:
            raise ValueError("missing matrix dimensions")
        rows, cols = numbers[:2]
        if rows <= 0 or cols <= 0 or rows * cols != len(numbers) - 2:
            raise ValueError("invalid matrix dimensions")
        return ([numbers[2 + row * cols:2 + (row + 1) * cols] for row in range(rows)],)
    if problem in (56, 57, 973):
        cursor = 0
        extra = ()
        if problem == 57:
            if len(numbers) < 3:
                raise ValueError("missing added interval")
            extra = (tuple(numbers[:2]),)
            cursor = 2
        if cursor >= len(numbers):
            raise ValueError("missing pair count")
        count = numbers[cursor]
        cursor += 1
        if count < 0 or 2 * count != len(numbers) - cursor:
            raise ValueError("invalid pair count")
        return (list(zip(numbers[cursor:cursor + count], numbers[cursor + count:])), *extra)
    first, cursor = vector(numbers, 0)
    if problem == 4:
        second, cursor = vector(numbers, cursor)
        answer = (first, second)
    elif problem == 134:
        if len(numbers) - cursor != len(first):
            raise ValueError("gas/cost lengths differ")
        answer = (first, numbers[cursor:])
        cursor = len(numbers)
    else:
        answer = (first,)
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return answer


def feasible_starts(gas, cost):
    prefix = [0]
    for available, spent in zip(gas, cost):
        prefix.append(prefix[-1] + available - spent)
    suffix_min = [0] * len(prefix)
    suffix_min[-1] = prefix[-1]
    for index in range(len(prefix) - 2, -1, -1):
        suffix_min[index] = min(prefix[index], suffix_min[index + 1])
    before = 0
    answer = []
    for start in range(len(gas)):
        before = min(before, prefix[start])
        if suffix_min[start] >= prefix[start] and prefix[-1] + before >= prefix[start]:
            answer.append(start)
    return answer


def unique_point_answer(points, count):
    ranked = sorted((x * x + y * y, x, y) for x, y in points)
    boundary = ranked[count - 1][0]
    same_distance = [(x, y) for distance, x, y in ranked if distance == boundary]
    chosen = count - sum(distance < boundary for distance, _, _ in ranked)
    if chosen < len(same_distance) and len(set(same_distance)) > 1:
        raise ValueError("distinct-coordinate alternatives violate unique answer promise")
    return Counter((x, y) for _, x, y in ranked[:count])


def validate_input(problem, numbers, parameter, original=True):
    integer(parameter, "parameter")
    if original is not True:
        raise ValueError("this family declares only primary-domain cases")
    data = decode_input(problem, numbers)
    if problem not in (62, 74, 202, 239, 338, 704, 973) and parameter != 0:
        raise ValueError("unused parameter must be zero")
    if problem == 4:
        first, second = data
        if not 1 <= len(first) + len(second) <= 2000 or any(len(v) > 1000 or v != sorted(v) or any(not -1000000 <= n <= 1000000 for n in v) for v in data):
            raise ValueError("median input violates original domain")
    elif problem in (36, 54, 74, 200):
        matrix = data[0]
        rows, cols = len(matrix), len(matrix[0])
        if problem == 36:
            if (rows, cols) != (9, 9) or any(v not in (46, *range(49, 58)) for row in matrix for v in row):
                raise ValueError("Sudoku requires exactly 9x9 digit/dot cells")
        elif problem == 54:
            if max(rows, cols) > 10 or any(not -100 <= v <= 100 for row in matrix for v in row):
                raise ValueError("spiral matrix outside original bounds")
        elif problem == 74:
            if max(rows, cols) > 100 or not -10000 <= parameter <= 10000 or any(not -10000 <= v <= 10000 for row in matrix for v in row):
                raise ValueError("search matrix outside original bounds")
            if any(row != sorted(row) for row in matrix) or any(matrix[i][0] <= matrix[i - 1][-1] for i in range(1, rows)):
                raise ValueError("search matrix ordering promise violated")
        elif max(rows, cols) > 300 or any(v not in (0, 1) for row in matrix for v in row):
            raise ValueError("island grid outside original bounds")
    elif problem in (56, 57):
        intervals = data[0]
        limit = 10000 if problem == 56 else 100000
        if not (1 if problem == 56 else 0) <= len(intervals) <= 10000 or any(not 0 <= a <= b <= limit for a, b in intervals):
            raise ValueError("interval input outside original bounds")
        if problem == 57 and (not 0 <= data[1][0] <= data[1][1] <= limit or any(intervals[i - 1][1] >= intervals[i][0] for i in range(1, len(intervals)))):
            raise ValueError("insert intervals must be sorted and disjoint")
    elif problem == 62:
        cols = data[0]
        if not 1 <= parameter <= 100 or not 1 <= cols <= 100 or math.comb(parameter + cols - 2, parameter - 1) > 2000000000:
            raise ValueError("unique-path dimensions or answer cap violated")
    elif problem == 66:
        digits = data[0]
        if not 1 <= len(digits) <= 100 or any(not 0 <= v <= 9 for v in digits) or len(digits) > 1 and digits[0] == 0:
            raise ValueError("noncanonical decimal digits")
    elif problem == 84:
        if not 1 <= len(data[0]) <= 100000 or any(not 0 <= v <= 10000 for v in data[0]):
            raise ValueError("histogram outside original bounds")
    elif problem == 134:
        if not 1 <= len(data[0]) <= 100000 or any(not 0 <= v <= 10000 for values in data for v in values) or len(feasible_starts(*data)) > 1:
            raise ValueError("gas station bounds or unique-route promise violated")
    elif problem == 136:
        values = data[0]
        counts = Counter(values)
        if not 1 <= len(values) <= 30000 or any(not -30000 <= v <= 30000 for v in values) or sum(v == 1 for v in counts.values()) != 1 or any(v not in (1, 2) for v in counts.values()):
            raise ValueError("singleton multiplicity domain violated")
    elif problem == 202:
        if not 1 <= parameter <= 2147483647:
            raise ValueError("happy number outside original bound")
    elif problem in (239, 704):
        values = data[0]
        maximum = 100000 if problem == 239 else 10000
        if not 1 <= len(values) <= maximum or any(not -10000 <= v <= 10000 for v in values):
            raise ValueError("sequence outside original bounds")
        if problem == 239 and not 1 <= parameter <= len(values):
            raise ValueError("invalid sliding width")
        if problem == 704 and (not -10000 < parameter < 10000 or any(not -10000 < v < 10000 for v in values) or any(a >= b for a, b in zip(values, values[1:]))):
            raise ValueError("binary-search strict interior/ordering domain violated")
    elif problem == 338:
        if not 0 <= parameter <= 100000:
            raise ValueError("counting bits outside original bounds")
    elif problem == 973:
        points = data[0]
        if not 1 <= parameter <= len(points) <= 10000 or any(not -10000 <= value <= 10000 for point in points for value in point):
            raise ValueError("point domain violated")
        unique_point_answer(points, parameter)


def interval_union(intervals):
    largest = max(b for _, b in intervals)
    changes = [0] * (2 * largest + 2)
    for start, end in intervals:
        changes[2 * start] += 1
        changes[2 * end + 1] -= 1
    result = []
    active = 0
    opening = None
    for position, change in enumerate(changes):
        before = active
        active += change
        if not before and active:
            opening = position
        if before and not active:
            result.append((opening // 2, (position - 1) // 2))
    return result


def histogram_area(heights):
    if len(heights) <= 12:
        return max(min(heights[a:b]) * (b - a) for a in range(len(heights)) for b in range(a + 1, len(heights) + 1))
    parent = list(range(len(heights)))
    size = [1] * len(heights)
    active = [False] * len(heights)
    def find(index):
        while parent[index] != index:
            parent[index] = parent[parent[index]]
            index = parent[index]
        return index
    answer = 0
    for index in sorted(range(len(heights)), key=heights.__getitem__, reverse=True):
        active[index] = True
        for neighbor in (index - 1, index + 1):
            if 0 <= neighbor < len(heights) and active[neighbor]:
                a, b = find(index), find(neighbor)
                if a != b:
                    parent[b] = a
                    size[a] += size[b]
        answer = max(answer, heights[index] * size[find(index)])
    return answer


def island_components(matrix):
    rows, cols = len(matrix), len(matrix[0])
    parent = list(range(rows * cols))
    count = sum(map(sum, matrix))
    def find(index):
        while parent[index] != index:
            parent[index] = parent[parent[index]]
            index = parent[index]
        return index
    for r in range(rows):
        for c in range(cols):
            if not matrix[r][c]:
                continue
            for y, x in ((r - 1, c), (r, c - 1)):
                if y >= 0 and x >= 0 and matrix[y][x]:
                    a, b = find(r * cols + c), find(y * cols + x)
                    if a != b:
                        parent[b] = a
                        count -= 1
    return count


def expected(problem, numbers, parameter=0, analytic=None):
    if analytic is not None:
        raise ValueError("opaque analytic answers are not accepted")
    data = decode_input(problem, numbers)
    if problem == 4:
        values = sorted(data[0] + data[1])
        return values[(len(values) - 1) // 2] + values[len(values) // 2]
    if problem == 36:
        cells = [(r, c, value) for r, row in enumerate(data[0]) for c, value in enumerate(row) if value != 46]
        return not any(value == other and (r == y or c == x or (r // 3, c // 3) == (y // 3, x // 3)) for i, (r, c, value) in enumerate(cells) for y, x, other in cells[:i])
    if problem == 54:
        matrix = data[0]
        rows, cols = len(matrix), len(matrix[0])
        visited = set()
        directions = ((0, 1), (1, 0), (0, -1), (-1, 0))
        r = c = direction = 0
        answer = []
        for _ in range(rows * cols):
            answer.append(matrix[r][c])
            visited.add((r, c))
            dr, dc = directions[direction]
            y, x = r + dr, c + dc
            if not 0 <= y < rows or not 0 <= x < cols or (y, x) in visited:
                direction = (direction + 1) % 4
                dr, dc = directions[direction]
            r, c = r + dr, c + dc
        return answer
    if problem in (56, 57):
        return interval_union(data[0] + ([data[1]] if problem == 57 else []))
    if problem == 62:
        return math.comb(parameter + data[0] - 2, parameter - 1)
    if problem == 66:
        return list(map(int, str(int("".join(map(str, data[0]))) + 1)))
    if problem == 74:
        return any(parameter in row for row in data[0])
    if problem == 84:
        return histogram_area(data[0])
    if problem == 134:
        starts = feasible_starts(*data)
        return starts[0] if starts else -1
    if problem == 136:
        return next(v for v, count in Counter(data[0]).items() if count == 1)
    if problem == 200:
        return island_components(data[0])
    if problem == 202:
        seen = set()
        value = parameter
        while value != 1 and value not in seen:
            seen.add(value)
            value = sum(int(digit) ** 2 for digit in str(value))
        return value == 1
    if problem == 239:
        values = data[0]
        width = parameter
        before, after = [0] * len(values), [0] * len(values)
        for i, value in enumerate(values):
            before[i] = value if i % width == 0 else max(before[i - 1], value)
        for i in range(len(values) - 1, -1, -1):
            after[i] = values[i] if i == len(values) - 1 or (i + 1) % width == 0 else max(after[i + 1], values[i])
        return [max(after[i], before[i + width - 1]) for i in range(len(values) - width + 1)]
    if problem == 338:
        return [sum(digit == "1" for digit in bin(value)[2:]) for value in range(parameter + 1)]
    if problem == 704:
        return data[0].index(parameter) if parameter in data[0] else -1
    if problem == 973:
        return unique_point_answer(data[0], parameter)
    raise ValueError("unknown matrix/numeric oracle")


def validate_output(problem, numbers, parameter, output, *, original=True, analytic=None):
    if original is not True:
        raise ValueError("this family declares only primary-domain cases")
    if not isinstance(output, list) or any(type(value) is not int for value in output):
        raise ValueError("output must contain strict integers")
    want = expected(problem, numbers, parameter, analytic)
    if problem in PAIR_OUTPUT:
        if not output or output[0] < 0 or 2 * output[0] != len(output) - 1:
            raise ValueError("invalid returned pair count")
        pairs = list(zip(output[1::2], output[2::2]))
        if problem == 973:
            if Counter(pairs) != want:
                raise ValueError("wrong coordinate multiset or multiplicity")
        elif (pairs if problem == 57 else sorted(pairs)) != want:
            raise ValueError("wrong complete maximal interval union")
    elif problem in SCALAR_OUTPUT:
        if output != [int(want)]:
            raise ValueError("wrong scalar or Boolean answer")
    elif output != want:
        raise ValueError("wrong complete sequence answer")


def cases(document):
    strict(document, {"tag", "schema", "family", "cases", "small_domains", "native_diagnostics"}, "matrix/numeric cases")
    if document["tag"] != "WZAUDIT" or type(document["schema"]) is not int or document["schema"] != 1 or document["family"] != "matrix-numeric-algorithms":
        raise ValueError("unsupported matrix/numeric cases")
    if document["small_domains"] != list(IDS) or any(type(v) is not int for v in document["small_domains"]):
        raise ValueError("small domains must name the exact family")
    if not isinstance(document["cases"], list) or document["native_diagnostics"] != [f"lc{v}-native-primary-example" for v in IDS]:
        raise ValueError("native diagnostics must name the exact fixed population")
    names = set()
    answer = []
    for row in document["cases"]:
        strict(row, {"name", "problem", "domain", "parameter", "input"}, "matrix/numeric case")
        if not isinstance(row["name"], str) or not row["name"] or row["name"] in names or row["domain"] != "original":
            raise ValueError("invalid or duplicate primary case identity")
        values = materialize(row["input"])
        validate_input(row["problem"], values, row["parameter"])
        names.add(row["name"])
        answer.append(dict(row, numbers=values, analytic=None, native_diagnostic=row["name"] in document["native_diagnostics"]))
    if set(document["native_diagnostics"]) - names:
        raise ValueError("missing native diagnostic")
    by_name = {row["name"]: row for row in answer}
    for problem, (numbers, parameter) in NATIVE_INPUTS.items():
        row = by_name[f"lc{problem}-native-primary-example"]
        if row["problem"] != problem or row["parameter"] != parameter or row["numbers"] != numbers:
            raise ValueError("native diagnostic differs from exact authorized input")
    for problem in IDS:
        for index, (numbers, parameter) in enumerate(small_inputs(problem)):
            name = f"small-{problem}-{index}"
            if name in names:
                raise ValueError("duplicate generated identity")
            validate_input(problem, numbers, parameter)
            names.add(name)
            answer.append({"name": name, "problem": problem, "domain": "original", "parameter": parameter,
                           "numbers": numbers, "analytic": None, "native_diagnostic": False})
    return answer


def small_inputs(problem):
    if problem == 4:
        lists = [list(v) for n in range(4) for v in combinations_with_replacement((-1, 0, 1), n)]
        for a, b in product(lists, repeat=2):
            if a or b:
                yield [len(a), *a, len(b), *b], 0
    elif problem == 62:
        for rows, cols in product(range(1, 101), repeat=2):
            if math.comb(rows + cols - 2, rows - 1) <= 2000000000:
                yield [cols], rows
    elif problem == 202:
        for n in range(1, 10001):
            yield [], n
    elif problem in (84, 239):
        for n in range(1, 7):
            for values in product((0, 1, 2), repeat=n):
                for width in range(1, n + 1) if problem == 239 else (0,):
                    yield [n, *values], width
    elif problem == 200:
        for rows, cols in product(range(1, 4), repeat=2):
            for mask in range(1 << (rows * cols)):
                yield [rows, cols, *[(mask >> i) & 1 for i in range(rows * cols)]], 0
    elif problem == 66:
        for n in range(1000):
            digits = list(map(int, str(n)))
            yield [len(digits), *digits], 0
    elif problem == 338:
        for n in range(257):
            yield [], n
    elif problem == 36:
        for r, c in product(range(9), repeat=2):
            for digit in (49, 50):
                cells = [46] * 81
                cells[0] = 49
                cells[9 * r + c] = digit
                yield [9, 9, *cells], 0
    elif problem == 54:
        for rows, cols in product(range(1, 4), repeat=2):
            for mask in range(1 << (rows * cols)):
                yield [rows, cols, *[(mask >> i) & 1 for i in range(rows * cols)]], 0
    elif problem in (56, 57):
        intervals = [(a, b) for a in range(4) for b in range(a, 4)]
        for count in range(1 if problem == 56 else 0, 4):
            for chosen in combinations_with_replacement(intervals, count):
                if problem == 57 and any(a[1] >= b[0] for a, b in zip(chosen, chosen[1:])):
                    continue
                values = [count, *[v[0] for v in chosen], *[v[1] for v in chosen]]
                for added in intervals if problem == 57 else (None,):
                    yield [*added, *values] if added is not None else values, 0
                if problem == 56 and count > 1:
                    reversed_pairs = chosen[::-1]
                    yield [count, *[v[0] for v in reversed_pairs], *[v[1] for v in reversed_pairs]], 0
                    if count > 2:
                        rotated_pairs = chosen[1:] + chosen[:1]
                        yield [count, *[v[0] for v in rotated_pairs], *[v[1] for v in rotated_pairs]], 0
    elif problem == 74:
        for rows, cols in ((1, 1), (1, 3), (2, 2)):
            for values in combinations_with_replacement(range(-2, 3), rows * cols):
                if any(values[r * cols] <= values[r * cols - 1] for r in range(1, rows)):
                    continue
                for target in range(-3, 4):
                    yield [rows, cols, *values], target
    elif problem == 134:
        for count in range(1, 5):
            for changes in product((-1, 0, 1), repeat=count):
                gas = [max(v, 0) for v in changes]
                cost = [max(-v, 0) for v in changes]
                if len(feasible_starts(gas, cost)) <= 1:
                    yield [count, *gas, *cost], 0
    elif problem == 136:
        for count in range(3):
            for paired in combinations_with_replacement(range(-2, 3), count):
                if len(set(paired)) != count:
                    continue
                for singleton in set(range(-2, 3)) - set(paired):
                    values = [singleton, *paired, *paired]
                    yield [len(values), *values], 0
                    if len(values) > 1:
                        yield [len(values), *values[1:], values[0]], 0
    elif problem == 704:
        for count in range(1, 6):
            for values in combinations_with_replacement(range(-2, 3), count):
                if len(set(values)) != count:
                    continue
                for target in range(-3, 4):
                    yield [count, *values], target
    elif problem == 973:
        points = [(0, 0), (0, 1), (1, 0), (1, 1)]
        for count in range(1, 5):
            for chosen in combinations_with_replacement(points, count):
                values = [count, *[v[0] for v in chosen], *[v[1] for v in chosen]]
                for k in range(1, count + 1):
                    try:
                        unique_point_answer(chosen, k)
                    except ValueError:
                        continue
                    yield values, k

"""WZAUDIT: complete independent expectations for linked-list, trie and stack-design contracts."""

from bisect import bisect_left, insort
from collections import Counter
from itertools import product

from comparison_inputs import admitted, checked_output, expectation, identities, inventory, vector, vectors

FAMILY = "lists-and-tries"


def one_vector(numbers):
    values, cursor = vector(numbers, 0)
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return (values,)


def two_vectors(numbers):
    first, cursor = vector(numbers, 0)
    second, cursor = vector(numbers, cursor)
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return first, second


def flat(values):
    return list(values)


def admit_2(data, parameter):
    for digits in data:
        if not 1 <= len(digits) <= 100 or any(not 0 <= d <= 9 for d in digits):
            raise ValueError("digit list violates original bounds")
        if len(digits) > 1 and digits[-1] == 0:
            raise ValueError("original numbers have no leading zero")


def number(digits):
    return int("".join(map(str, reversed(digits))))


def expect_2(data, parameter):
    return [int(c) for c in reversed(str(number(data[0]) + number(data[1])))]


def small_2():
    numbers = [0, 1, 5, 9, 10, 19, 99, 100, 909, 999]
    for x in numbers:
        for y in numbers:
            a = [int(c) for c in reversed(str(x))]
            b = [int(c) for c in reversed(str(y))]
            yield f"{x}-{y}", [len(a), *a, len(b), *b], 0


def maximum_2():
    nines = [9] * 100
    yield "nines", [100, *nines, 100, *nines], 0
    yield "long-carry", [100, *nines, 1, 1], 0
    power = [0] * 99 + [1]
    yield "powers", [100, *power, 100, *power], 0
    mixed = [i % 10 for i in range(99)] + [7]
    yield "mixed", [100, *mixed, 1, 3], 0


def admit_206(data, parameter):
    values = data[0]
    if len(values) > 5000 or any(not -5000 <= v <= 5000 for v in values):
        raise ValueError("list violates original bounds")


def expect_206(data, parameter):
    return data[0][::-1]


def small_206():
    for size in range(5):
        for index in range(3 ** size):
            values, code = [], index
            for _ in range(size):
                values.append(code % 3 - 1)
                code //= 3
            yield f"{size}-{index}", [size, *values], 0
    yield "endpoints", [4, -5000, 5000, 0, -5000], 0


def maximum_206():
    yield "ramp", [5000, *range(-2500, 2500)], 0
    yield "endpoints", [5000, *([-5000, 5000] * 2500)], 0


def sorted_lists(values, longest):
    """Every nondecreasing list over `values` up to `longest` elements."""
    rows = [[]]
    for row in rows:
        if len(row) < longest:
            rows.extend(row + [v] for v in values if not row or v >= row[-1])
    return rows


def admit_21(data, parameter):
    for values in data:
        if len(values) > 50 or any(not -100 <= v <= 100 for v in values) or values != sorted(values):
            raise ValueError("list violates original size, value or order bounds")


def expect_21(data, parameter):
    return sorted(data[0] + data[1])


def small_21():
    lists = sorted_lists((-1, 0, 1), 3)
    for i, first in enumerate(lists):
        for j, second in enumerate(lists):
            yield f"{i}-{j}", [len(first), *first, len(second), *second], 0


def maximum_21():
    lows, highs = [-100] * 50, [100] * 50
    yield "extremes", [50, *highs, 50, *lows], 0
    yield "interleaved", [50, *range(-100, 100, 4), 50, *range(-98, 102, 4)], 0
    yield "equal", [50, *lows[:25], *highs[:25], 50, *lows[:25], *highs[:25]], 0
    yield "one-empty", [50, *range(-100, 100, 4), 0], 0


def list_of_vectors(numbers):
    rows, cursor = vectors(numbers, 0)
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return (rows,)


def admit_23(data, parameter):
    lists = data[0]
    if len(lists) > 10000 or sum(map(len, lists)) > 10000:
        raise ValueError("list count or total node count violates original bounds")
    for values in lists:
        if len(values) > 500 or any(not -10000 <= v <= 10000 for v in values) or values != sorted(values):
            raise ValueError("list violates original size, value or order bounds")


def expect_23(data, parameter):
    return sorted(v for values in data[0] for v in values)


def small_23():
    lists = sorted_lists((0, 1), 2)
    for k in range(4):
        for index, chosen in enumerate(product(lists, repeat=k)):
            yield f"{k}-{index}", [k, *[v for row in chosen for v in (len(row), *row)]], 0


def maximum_23():
    singles = [10000 - j if j % 2 == 0 else j - 10000 for j in range(10000)]
    yield "singles", [10000, *[v for value in singles for v in (1, value)]], 0
    rows = [list(range(-10000 + j, 10000, 40))[:500] for j in range(20)]
    yield "long-lists", [20, *[v for row in rows for v in (500, *row)]], 0
    yield "empties", [10000, *([0] * 10000)], 0
    yield "extremes", [2, 500, *([10000] * 500), 500, *([-10000] * 500)], 0
    yield "one-list", [1, 500, *range(-10000, 10000, 40)], 0
    yield "mixed-empty", [10000, *[v for j in range(10000) for v in ((2, j - 5000, j) if j % 2 else (0,))]], 0


def admit_19(data, parameter):
    values = data[0]
    if not 1 <= len(values) <= 30 or any(not 0 <= v <= 100 for v in values) or not 1 <= parameter <= len(values):
        raise ValueError("list or n violates original bounds")


def expect_19(data, parameter):
    values = list(data[0])
    del values[len(values) - parameter]
    return values


def small_19():
    for size in range(1, 6):
        for code in range(2 ** size):
            values = [100 if code >> bit & 1 else bit for bit in range(size)]
            for n in range(1, size + 1):
                yield f"{size}-{code}-{n}", [size, *values], n


def maximum_19():
    values = [0 if i % 2 == 0 else 100 for i in range(30)]
    for n in (1, 2, 15, 29, 30):
        yield f"extremes-{n}", [30, *values], n
    yield "ramp-middle", [30, *range(0, 90, 3)], 16


def admit_143(data, parameter):
    values = data[0]
    if not 1 <= len(values) <= 50000 or any(not 1 <= v <= 1000 for v in values):
        raise ValueError("list violates original bounds")


def expect_143(data, parameter):
    values, answer = data[0], []
    low, high = 0, len(data[0]) - 1
    while low <= high:
        answer.append(values[low])
        if low != high:
            answer.append(values[high])
        low, high = low + 1, high - 1
    return answer


def small_143():
    for size in range(1, 7):
        for code in range(3 ** size):
            values, rest = [], code
            for _ in range(size):
                values.append(rest % 3 + 1)
                rest //= 3
            if size <= 4 or code % 9 == 0:
                yield f"{size}-{code}", [size, *values], 0
    for size in range(7, 41):
        yield f"ramp-{size}", [size, *range(1, size + 1)], 0


def maximum_143():
    yield "even", [50000, *[i % 1000 + 1 for i in range(50000)]], 0
    yield "odd", [49999, *[i % 1000 + 1 for i in range(49999)]], 0
    yield "extremes", [50000, *[1 if i % 3 == 0 else 1000 for i in range(50000)]], 0
    yield "constant", [50000, *([1000] * 50000)], 0


def admit_287(data, parameter):
    nums = data[0]
    n = len(nums) - 1
    if not 1 <= n <= 100000 or any(not 1 <= v <= n for v in nums):
        raise ValueError("array violates original size or value bounds")
    if sum(count >= 2 for count in Counter(nums).values()) != 1:
        raise ValueError("original arrays repeat exactly one value")


def expect_287(data, parameter):
    return [value for value, count in Counter(data[0]).items() if count >= 2]


def small_287():
    for n in range(1, 5):
        for index, nums in enumerate(product(range(1, n + 1), repeat=n + 1)):
            if sum(count >= 2 for count in Counter(nums).values()) == 1 and (n < 4 or index % 4 == 0):
                yield f"{n}-{index}", [n + 1, *nums], 0


def maximum_287():
    n = 100000
    yield "last", [n + 1, *range(1, n + 1), n], 0
    yield "first", [n + 1, 1, *range(1, n + 1)], 0
    yield "permuted", [n + 1, *[i * 7919 % n + 1 for i in range(n)], 50000], 0
    yield "half-repeated", [n + 1, *[2 if i % 2 == 0 else i for i in range(n + 1)]], 0
    yield "constant", [n + 1, *([n] * (n + 1))], 0


def command_stream(numbers, widths):
    """A count, then commands: an opcode followed by its fixed number of integers, or by
    a counted string when its width is "string"."""
    if not numbers or numbers[0] < 0:
        raise ValueError("missing command count")
    commands, cursor = [], 1
    for _ in range(numbers[0]):
        if cursor >= len(numbers):
            raise ValueError("missing command")
        opcode = numbers[cursor]
        cursor += 1
        if opcode not in widths:
            raise ValueError("unknown command opcode")
        if widths[opcode] == "string":
            word, cursor = vector(numbers, cursor)
            commands.append((opcode, tuple(word)))
        else:
            if cursor + widths[opcode] > len(numbers):
                raise ValueError("missing command argument")
            commands.append((opcode, *numbers[cursor:cursor + widths[opcode]]))
            cursor += widths[opcode]
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return (commands,)


def results(answers):
    """One 0 per command without a result, or 1 and the result."""
    flat = [len(answers)]
    for value in answers:
        flat.extend((0,) if value is None else (1, int(value)))
    return flat


def decode_155(numbers):
    return command_stream(numbers, {0: 1, 1: 0, 2: 0, 3: 0})


def admit_155(data, parameter):
    commands, size = data[0], 0
    if len(commands) > 30000:
        raise ValueError("call count violates original maximum")
    for command in commands:
        if command[0] == 0:
            if not -2 ** 31 <= command[1] < 2 ** 31:
                raise ValueError("pushed value violates original bounds")
            size += 1
        elif size == 0:
            raise ValueError("original pop, top and getMin need a nonempty stack")
        elif command[0] == 1:
            size -= 1


def expect_155(data, parameter):
    stack, ordered, answers = [], [], []
    for command in data[0]:
        if command[0] == 0:
            stack.append(command[1])
            insort(ordered, command[1])
            answers.append(None)
        elif command[0] == 1:
            del ordered[bisect_left(ordered, stack.pop())]
            answers.append(None)
        else:
            answers.append(stack[-1] if command[0] == 2 else ordered[0])
    return answers


def small_155():
    operations = ((0, -1), (0, 0), (0, 1), (1,), (2,), (3,))
    for size in range(1, 6):
        for index, chosen in enumerate(product(operations, repeat=size)):
            depth, lawful = 0, True
            for command in chosen:
                if command[0] == 0:
                    depth += 1
                elif depth == 0:
                    lawful = False
                elif command[0] == 1:
                    depth -= 1
            if lawful and chosen[-1][0] in (2, 3) and (size < 4 or index // 6 % 4 == 0):
                yield f"{size}-{index}", [size, *[v for command in chosen for v in command]], 0
    low, high = -2 ** 31, 2 ** 31 - 1
    yield "extremes", [7, 0, high, 0, low, 3, 2, 1, 3, 2], 0


def maximum_155():
    low, high = -2 ** 31, 2 ** 31 - 1
    falling = [v for i in range(15000) for v in (0, high - i)] + [3, 1] * 7500
    yield "falling-then-pop", [30000, *falling], 0
    alternating = [v for i in range(10000) for v in (0, low if i % 2 else high, 3)]
    yield "alternating-extremes", [30000, *alternating, *([2] * 10000)], 0
    churn = [v for i in range(7500) for v in (0, (i * 7919) % 200001 - 100000, 3, 1, 2)]
    yield "push-pop-churn", [30000, 0, low, *churn[:-1]], 0
    duplicates = [v for i in range(10000) for v in (0, high if i % 3 == 2 else low, 3)]
    yield "duplicate-minimums", [30000, *duplicates, *([1, 3] * 5000)], 0


def word(text):
    return [len(text), *map(ord, text)]


def stream(commands):
    return [len(commands), *[v for opcode, text in commands for v in (opcode, *word(text))]]


def decode_208(numbers):
    return command_stream(numbers, {0: "string", 1: "string", 2: "string"})


def admit_208(data, parameter):
    commands = data[0]
    if len(commands) > 30000:
        raise ValueError("call count violates original maximum")
    if any(not 1 <= len(text) <= 2000 or any(not 97 <= c <= 122 for c in text) for _, text in commands):
        raise ValueError("word violates original length or lowercase bounds")


def expect_208(data, parameter):
    inserted, ordered, answers = set(), [], []
    for opcode, text in data[0]:
        if opcode == 0:
            if text not in inserted:
                inserted.add(text)
                insort(ordered, text)
            answers.append(None)
        elif opcode == 1:
            answers.append(text in inserted)
        else:
            at = bisect_left(ordered, text)
            answers.append(at < len(ordered) and ordered[at][:len(text)] == text)
    return answers


def small_208():
    words = ["a", "b", "aa", "ab", "ba", "bb"]
    subsets = [()] + [(w,) for w in words] + [pair for i, w in enumerate(words) for pair in ((w, v) for v in words[i + 1:])]
    for i, chosen in enumerate(subsets):
        for probe in words:
            yield f"{i}-{probe}", stream([*[(0, w) for w in chosen], (1, probe), (2, probe)]), 0
    for first in words:
        for second in words:
            commands = [(1, second), (2, second), (0, first), (1, second), (2, second), (0, first), (1, first)]
            yield f"order-{first}-{second}", stream(commands), 0


def pseudo_words(count, length, seed):
    state, out = seed, []
    for _ in range(count):
        letters = []
        for _ in range(length):
            state = (state * 1103515245 + 12345) % 2147483648
            letters.append(chr(97 + state // 65536 % 26))
        out.append("".join(letters))
    return out


def maximum_208():
    words = pseudo_words(15000, 10, 1)
    calls = [(0, w) for w in words[:10000]]
    calls += [(1, w) for w in words[5000:15000]]
    calls += [(2, w[:1 + i % 10]) for i, w in enumerate(words[:10000])]
    yield "calls", stream(calls), 0
    base = "z" * 1999
    longs = [base + chr(c) for c in range(97, 123)] + pseudo_words(30, 2000, 7)
    commands = [(0, w) for w in longs] + [(1, w) for w in longs] + [(1, base), (2, base)]
    commands += [(2, w[:1000]) for w in longs] + [(1, w[:1999] + "a") for w in longs[26:]]
    yield "longest-words", stream(commands), 0
    mixed = []
    for j, w in enumerate(pseudo_words(10000, 6, 3)):
        if j % 100 == 0:
            w = "ab" * 999 + chr(97 + j // 100 % 26) + chr(97 + j // 2600)
        mixed += [(0, w), (1, w if j % 2 == 0 else w[:-1]), (2, w[:max(1, len(w) // 2)] if j % 3 else w[::-1])]
    yield "calls-and-longest", stream(mixed), 0


def decode_211(numbers):
    return command_stream(numbers, {0: "string", 1: "string"})


def admit_211(data, parameter):
    commands = data[0]
    if len(commands) > 10000:
        raise ValueError("call count violates original maximum")
    for opcode, text in commands:
        if not 1 <= len(text) <= 25:
            raise ValueError("word violates original length bounds")
        if any(not 97 <= c <= 122 for c in text if not (opcode == 1 and c == 46)) or text.count(46) > 2:
            raise ValueError("word violates original letters or two-dot bound")


def expect_211(data, parameter):
    added, answers = set(), []
    for opcode, text in data[0]:
        if opcode == 0:
            added.add(text)
            answers.append(None)
            continue
        dots = [i for i, c in enumerate(text) if c == 46]
        found = False
        for letters in product(range(97, 123), repeat=len(dots)):
            candidate = list(text)
            for at, letter in zip(dots, letters):
                candidate[at] = letter
            if tuple(candidate) in added:
                found = True
                break
        answers.append(found)
    return answers


def small_211():
    added = ["a", "b", "ab", "ba", "aab"]
    probes = ["a", "c", ".", "..", "a.", ".b", "b..", "a.b", "..b", ".a.", "b", "aa."]
    for size in range(4):
        for index, chosen in enumerate(product(added, repeat=size)):
            for part in range(0, len(probes), 6):
                commands = [(0, w) for w in chosen] + [(1, p) for p in probes[part:part + 6]]
                yield f"{size}-{index}-{part}", stream(commands), 0
    yield "dot-before-add", stream([(1, "."), (0, "z"), (1, "."), (1, "z"), (1, ".z")]), 0


def maximum_211():
    words = pseudo_words(7500, 25, 11)
    commands = [(0, w) for w in words[:5000]]
    for i in range(2500):
        first, second = i % 25, (i * 7 + 3) % 25
        hit = list(words[i])
        hit[first] = hit[second] = "."
        miss = list(words[5000 + i])
        miss[0] = miss[24] = "."
        commands += [(1, "".join(hit)), (1, "".join(miss))]
    yield "two-dot-searches", stream(commands), 0
    fan = [(0, chr(97 + i // 26) + chr(97 + i % 26) + "z" * 23) for i in range(676)]
    fan += [(1, ".." + "z" * 22 + "y")] * 200 + [(1, ".." + "z" * 23), (1, "z." + "z" * 23)] * 4562
    yield "dense-fanout", stream(fan), 0
    singles = [(0, chr(97 + i % 26)) for i in range(26)] + [(1, ".")] * 4987 + [(1, "..")] * 4987
    yield "single-letters", stream(singles), 0


def admit_25(data, parameter):
    values = data[0]
    if not 1 <= len(values) <= 5000 or any(not 0 <= v <= 1000 for v in values) or not 1 <= parameter <= len(values):
        raise ValueError("list or k violates original bounds")


def expect_25(data, parameter):
    values, k = data[0], parameter
    full = len(values) // k * k
    return [v for start in range(0, full, k) for v in reversed(values[start:start + k])] + values[full:]


def small_25():
    for size in range(1, 13):
        for k in range(1, size + 1):
            yield f"ramp-{size}-{k}", [size, *range(size)], k
    for size in range(1, 6):
        for code in range(2 ** size):
            values = [1000 if code >> bit & 1 else bit for bit in range(size)]
            for k in range(1, size + 1):
                if code % 2 == 0 or k == 2:
                    yield f"{size}-{code}-{k}", [size, *values], k


def maximum_25():
    values = [1000 if i % 3 == 0 else i % 1000 for i in range(5000)]
    for k in (1, 2, 3, 7, 2499, 2500, 2501, 4999, 5000):
        yield f"extremes-{k}", [5000, *values], k
    yield "zeros", [5000, *([0] * 5000)], 64


def decode_212(numbers):
    if len(numbers) < 2 or numbers[0] < 0 or numbers[1] < 0:
        raise ValueError("missing board shape")
    rows, cols = numbers[0], numbers[1]
    cursor = 2 + rows * cols
    if cursor > len(numbers):
        raise ValueError("missing board cells")
    board = [tuple(numbers[2 + r * cols:2 + (r + 1) * cols]) for r in range(rows)]
    words, cursor = vectors(numbers, cursor)
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return board, [tuple(w) for w in words]


def admit_212(data, parameter):
    board, words = data
    if not 1 <= len(board) <= 12 or not 1 <= len(board[0]) <= 12:
        raise ValueError("board shape violates original bounds")
    if any(not 97 <= c <= 122 for row in board for c in row):
        raise ValueError("board holds a non-lowercase cell")
    if not 1 <= len(words) <= 30000 or len(set(words)) != len(words):
        raise ValueError("word list violates original size or uniqueness")
    if any(not 1 <= len(w) <= 10 or any(not 97 <= c <= 122 for c in w) for w in words):
        raise ValueError("word violates original length or lowercase bounds")


def spelled(board, word):
    """Per-word backtracking from every cell; no trie, no shared state between words."""
    rows, cols = len(board), len(board[0])
    if not set(word) <= {c for row in board for c in row}:
        return False

    def walk(at, row, col, used):
        if not (0 <= row < rows and 0 <= col < cols) or (row, col) in used or board[row][col] != word[at]:
            return False
        if at + 1 == len(word):
            return True
        used.add((row, col))
        hit = any(walk(at + 1, r, c, used) for r, c in ((row - 1, col), (row + 1, col), (row, col - 1), (row, col + 1)))
        used.discard((row, col))
        return hit

    return any(walk(0, row, col, set()) for row in range(rows) for col in range(cols))


def expect_212(data, parameter):
    board, words = data
    return sorted(w for w in words if spelled(board, w))


def check_212(data, parameter, output, want):
    if not output or output[0] < 0:
        raise ValueError("missing found-word count")
    found, cursor = vectors(output, 0)
    if cursor != len(output):
        raise ValueError("trailing output values")
    if len(set(map(tuple, found))) != len(found):
        raise ValueError("a word is reported twice")
    if sorted(map(tuple, found)) != want:
        raise ValueError("wrong set of found words")


def board_wire(rows, words):
    return [len(rows), len(rows[0]), *[ord(c) for row in rows for c in row], len(words),
            *[v for w in words for v in word(w)]]


def small_212():
    boards = [["a"], ["b"]] + [["".join(p)] for p in product("ab", repeat=3)]
    boards += [["".join(p[:2]), "".join(p[2:])] for p in product("ab", repeat=4)]
    boards += [["aba", "bab"], ["aab", "bba"], ["ab", "ba", "ab"]]
    words = ["".join(p) for n in range(1, 5) for p in product("ab", repeat=n)]
    for i, rows in enumerate(boards):
        for start in range(0, len(words), 3):
            yield f"{i}-{start}", board_wire(rows, words[start:start + 3]), 0
    yield "example-1", board_wire(["oaan", "etae", "ihkr", "iflv"], ["oath", "pea", "eat", "rain"]), 0
    yield "example-2", board_wire(["ab", "cd"], ["abcb"]), 0


def maximum_212():
    letters = "abcdefgh"
    board = ["".join(w) for w in pseudo_words(12, 12, 5)]
    board = ["".join(letters[ord(c) % 8] for c in row) for row in board]
    words = [a for a in letters] + [a + b for a in letters for b in letters]
    j = 0
    while len(words) < 30000:
        digits, rest = [], j
        for _ in range(5 + j % 6):
            digits.append(letters[rest % 8])
            rest //= 8
        words.append("".join(digits))
        j += 1
    yield "full-size", board_wire(board, words), 0
    dense = ["a" * 12] * 12
    deep = ["a" * n for n in range(1, 11)] + ["a" * 9 + c for c in "bcdefghijklmnopqrstuvwxyz"]
    yield "dense-paths", board_wire(dense, deep), 0
    rows = ["abcdefghijkl", "mnopqrstuvwx", "yzabcdefghij", "klmnopqrstuv", "wxyzabcdefgh", "ijklmnopqrst",
            "uvwxyzabcdef", "ghijklmnopqr", "stuvwxyzabcd", "efghijklmnop", "qrstuvwxyzab", "cdefghijklmn"]
    across = {rows[r][c0:c0 + 10] for r in range(12) for c0 in range(3)}
    down = {"".join(rows[r][c] for r in range(r0, r0 + 10)) for c in range(12) for r0 in range(3)}
    chosen = sorted(across | down)
    taken = set(chosen)
    for w in pseudo_words(40000, 10, 9):
        if len(chosen) == 30000:
            break
        if w not in taken:
            taken.add(w)
            chosen.append(w)
    yield "long-words", board_wire(rows, chosen), 0


PROBLEMS = {
    2: {"decode": two_vectors, "admit": admit_2, "expect": expect_2, "encode": flat,
        "small": small_2, "maximum": maximum_2, "native": ([3, 2, 4, 3, 3, 5, 6, 4], 0),
        "helpers": ("take_digit",), "declarations": (("enum", "ListNode"),)},
    206: {"decode": one_vector, "admit": admit_206, "expect": expect_206, "encode": flat,
          "small": small_206, "maximum": maximum_206, "native": ([5, 1, 2, 3, 4, 5], 0),
          "declarations": (("enum", "ListNode"),)},
    21: {"decode": two_vectors, "admit": admit_21, "expect": expect_21, "encode": flat,
         "small": small_21, "maximum": maximum_21, "native": ([3, 1, 2, 4, 3, 1, 3, 4], 0),
         "helpers": ("unwind_onto",), "declarations": (("enum", "ListNode"),)},
    23: {"decode": list_of_vectors, "admit": admit_23, "expect": expect_23, "encode": flat,
         "small": small_23, "maximum": maximum_23,
         "native": ([3, 3, 1, 4, 5, 3, 1, 3, 4, 2, 2, 6], 0),
         "helpers": ("from_list",), "declarations": (("enum", "ListNode"),)},
    19: {"decode": one_vector, "admit": admit_19, "expect": expect_19, "encode": flat,
         "small": small_19, "maximum": maximum_19, "native": ([5, 1, 2, 3, 4, 5], 2),
         "helpers": ("unwind_onto",), "declarations": (("enum", "ListNode"),), "uses_parameter": True},
    143: {"decode": one_vector, "admit": admit_143, "expect": expect_143, "encode": flat,
          "small": small_143, "maximum": maximum_143, "native": ([5, 1, 2, 3, 4, 5], 0),
          "declarations": (("enum", "ListNode"),)},
    287: {"decode": one_vector, "admit": admit_287, "expect": expect_287, "encode": flat,
          "small": small_287, "maximum": maximum_287, "native": ([5, 1, 3, 4, 2, 2], 0)},
    155: {"decode": decode_155, "admit": admit_155, "expect": expect_155, "encode": results,
          "small": small_155, "maximum": maximum_155,
          "native": ([7, 0, -2, 0, 0, 0, -3, 3, 1, 2, 3], 0),
          "helpers": ("push", "pop", "top", "get_min"),
          "declarations": (("struct", "Entry"), ("struct", "MinStack"))},
    208: {"decode": decode_208, "admit": admit_208, "expect": expect_208, "encode": results,
          "small": small_208, "maximum": maximum_208,
          "native": ([6, 0, 5, 97, 112, 112, 108, 101, 1, 5, 97, 112, 112, 108, 101, 1, 3, 97, 112, 112,
                      2, 3, 97, 112, 112, 0, 3, 97, 112, 112, 1, 3, 97, 112, 112], 0),
          "helpers": ("leaf", "add_child", "insert", "node_of", "search", "starts_with"),
          "declarations": (("struct", "Node"), ("struct", "Trie"))},
    211: {"decode": decode_211, "admit": admit_211, "expect": expect_211, "encode": results,
          "small": small_211, "maximum": maximum_211,
          "native": ([7, 0, 3, 98, 97, 100, 0, 3, 100, 97, 100, 0, 3, 109, 97, 100, 1, 3, 112, 97, 100,
                      1, 3, 98, 97, 100, 1, 3, 46, 97, 100, 1, 3, 98, 46, 46], 0),
          "helpers": ("leaf", "add_child", "add_word", "search", "matches"),
          "declarations": (("struct", "Node"), ("struct", "WordDictionary"))},
    25: {"decode": one_vector, "admit": admit_25, "expect": expect_25, "encode": flat,
         "small": small_25, "maximum": maximum_25, "native": ([5, 1, 2, 3, 4, 5], 2),
         "helpers": ("prepend_reversed",), "declarations": (("enum", "ListNode"),), "uses_parameter": True},
    212: {"decode": decode_212, "admit": admit_212, "expect": expect_212, "check": check_212,
          "small": small_212, "maximum": maximum_212,
          "native": ([2, 2, 97, 98, 99, 100, 1, 4, 97, 98, 99, 98], 0),
          "helpers": ("explore",), "declarations": (("struct", "TrieNode"), ("struct", "WordSearch"))},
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

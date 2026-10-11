"""WZAUDIT: independent original-domain numeric-sequence expectations."""

from collections import deque
from itertools import product
import math

from comparison_inputs import integer, materialize, strict

IDS = (33, 42, 45, 53, 55, 70, 121, 152, 153, 198, 213, 268, 300, 322, 739, 746, 875)
BOUNDS = {
    33: (1, 5000, -10000, 10000), 42: (1, 20000, 0, 100000),
    45: (1, 10000, 0, 1000), 53: (1, 100000, -10000, 10000),
    55: (1, 10000, 0, 100000), 70: (0, 0, 0, 0),
    121: (1, 100000, 0, 10000), 152: (1, 20000, -10, 10),
    153: (1, 5000, -5000, 5000), 198: (1, 100, 0, 400),
    213: (1, 100, 0, 1000), 268: (1, 10000, 0, 10000),
    300: (1, 2500, -10000, 10000), 322: (1, 12, 1, 2**31 - 1),
    739: (1, 100000, 30, 100), 746: (2, 1000, 0, 999),
    875: (1, 10000, 1, 10**9),
}


def graph_jumps(numbers):
    if not numbers:
        return None
    distance = {0: 0}
    queue = deque([0])
    while queue:
        at = queue.popleft()
        if at == len(numbers) - 1:
            return distance[at]
        for next_at in range(at + 1, min(len(numbers), at + numbers[at] + 1)):
            if next_at not in distance:
                distance[next_at] = distance[at] + 1
                if next_at == len(numbers) - 1:
                    return distance[next_at]
                queue.append(next_at)
    return None


def validate_product_promise(numbers):
    start = 0
    magnitude = 1
    for end in range(len(numbers) + 1):
        if end < len(numbers) and numbers[end] != 0:
            magnitude *= numbers[end]
            if not -(2**31) <= magnitude < 2**31:
                raise ValueError("LC152 segment prefix product outside signed32")
            continue
        if magnitude == -(2**31):
            first = start
            while first < end and abs(numbers[first]) == 1:
                if numbers[first] == -1:
                    raise ValueError("LC152 removing a leading unit exposes positive2^31")
                first += 1
            last = end - 1
            while last >= start and abs(numbers[last]) == 1:
                if numbers[last] == -1:
                    raise ValueError("LC152 removing a trailing unit exposes positive2^31")
                last -= 1
        start = end + 1
        magnitude = 1


def validate_input(problem, numbers, parameter, original=True):
    if type(problem) is not int or problem not in IDS or not isinstance(numbers, list):
        raise ValueError("unknown problem or non-list input")
    integer(parameter, "parameter")
    for value in numbers:
        integer(value, "numeric value")
    low_n, high_n, low, high = BOUNDS[problem]
    if problem == 70:
        if numbers or not 1 <= parameter <= 45:
            raise ValueError("LC70 requires empty payload and scalar stairs1..45")
        return
    if len(numbers) > high_n or any(not low <= value <= high for value in numbers):
        raise ValueError("numeric input outside maximum length/value bounds")
    if original and len(numbers) < low_n:
        raise ValueError("numeric input below original minimum length")
    if problem not in (33, 322, 875) and parameter != 0:
        raise ValueError("unused parameter must be zero")
    if problem == 33 and not -10000 <= parameter <= 10000:
        raise ValueError("search target outside original bounds")
    if problem in (33, 153) and numbers:
        if len(set(numbers)) != len(numbers):
            raise ValueError("rotated search requires distinct values")
        pivot = numbers.index(min(numbers))
        if numbers[pivot:] + numbers[:pivot] != sorted(numbers):
            raise ValueError("input is not a rotation of ascending values")
    if problem == 45 and graph_jumps(numbers) is None:
        raise ValueError("LC45 last index must be reachable")
    if problem == 152:
        if not numbers:
            raise ValueError("LC152 requires a nonempty interval")
        validate_product_promise(numbers)
    if problem == 268:
        if len(set(numbers)) != len(numbers) or any(not 0 <= value <= len(numbers) for value in numbers):
            raise ValueError("LC268 requires distinct members of0..n")
    if problem == 322 and (parameter > 10000 or parameter < 0 and original):
        raise ValueError("coin amount outside original0..10000")
    if problem == 875 and (not 0 <= parameter <= 10**9 or original and parameter < len(numbers)):
        raise ValueError("LC875 hours outside original n..1e9")
    if not original and not ((problem in (33, 42, 121, 153, 198, 268, 300, 739) and not numbers)
                             or problem == 322 and parameter < 0
                             or problem == 875 and (not numbers or parameter < len(numbers))):
        raise ValueError("undeclared numeric extension")


def reachable_sums(numbers, circular=False):
    if not numbers:
        return 0
    if len(numbers) == 1:
        return numbers[0]
    answers = 0
    for first in (False, True):
        skipped, taken = (1, 0) if not first else (0, 1 << numbers[0])
        for index, value in enumerate(numbers[1:], 1):
            next_skipped = skipped | taken
            next_taken = 0 if circular and first and index == len(numbers) - 1 else skipped << value
            skipped, taken = next_skipped, next_taken
        answers |= skipped | taken
    return answers.bit_length() - 1


def expected(problem, numbers, parameter=0, analytic=None):
    if problem == 33:
        return numbers.index(parameter) if parameter in numbers else None
    if problem == 42:
        left = []
        ceiling = 0
        for value in numbers:
            ceiling = max(ceiling, value)
            left.append(ceiling)
        right = []
        ceiling = 0
        for value in reversed(numbers):
            ceiling = max(ceiling, value)
            right.append(ceiling)
        return sum(min(a, b) - value for a, b, value in zip(left, reversed(right), numbers))
    if problem in (45, 55):
        jumps = graph_jumps(numbers)
        return jumps if problem == 45 else int(jumps is not None)
    if problem == 53:
        total = 0
        minimum = 0
        best = numbers[0]
        for value in numbers:
            total += value
            best = max(best, total - minimum)
            minimum = min(minimum, total)
        return best
    if problem == 70:
        return sum(math.comb(parameter - twos, twos) for twos in range(parameter // 2 + 1))
    if problem == 121:
        highest = 0
        best = 0
        for value in reversed(numbers):
            best = max(best, highest - value)
            highest = max(highest, value)
        return best
    if problem == 152:
        best = max(numbers)
        running = 1
        for value in numbers:
            running *= value
            best = max(best, running)
            if value == 0:
                running = 1
        running = 1
        for value in reversed(numbers):
            running *= value
            best = max(best, running)
            if value == 0:
                running = 1
        return best
    if problem == 153:
        return min(numbers) if numbers else None
    if problem in (198, 213):
        return reachable_sums(numbers, problem == 213)
    if problem == 268:
        return next(iter(set(range(len(numbers) + 1)) - set(numbers)))
    if problem == 300:
        ending = [1] * len(numbers)
        for index, value in enumerate(numbers):
            ending[index] = max((ending[earlier] + 1 for earlier in range(index)
                                 if numbers[earlier] < value), default=1)
        return max(ending, default=0)
    if problem == 322:
        if parameter < 0:
            return None
        reached = {0}
        queue = deque([(0, 0)])
        while queue:
            total, count = queue.popleft()
            if total == parameter:
                return count
            for coin in numbers:
                next_total = total + coin
                if next_total <= parameter and next_total not in reached:
                    reached.add(next_total)
                    queue.append((next_total, count + 1))
        return None
    if problem == 739:
        positions = [len(numbers)] * 71
        answer = [0] * len(numbers)
        for index in range(len(numbers) - 1, -1, -1):
            value = numbers[index]
            next_at = min(positions[value - 29:], default=len(numbers))
            if next_at < len(numbers):
                answer[index] = next_at - index
            positions[value - 30] = index
        return answer
    if problem == 746:
        distance = [math.inf] * (len(numbers) + 1)
        distance[0:2] = [0, 0]
        for index, value in enumerate(numbers):
            for next_at in (index + 1, index + 2):
                if next_at <= len(numbers):
                    distance[next_at] = min(distance[next_at], distance[index] + value)
        return distance[-1]
    if problem == 875:
        if parameter < len(numbers):
            return None
        if not numbers:
            return 1
        if max(numbers) <= 32:
            return next(speed for speed in range(1, max(numbers) + 1)
                        if sum((value + speed - 1) // speed for value in numbers) <= parameter)
        return None
    raise ValueError("unknown numeric problem")


def validate_output(problem, numbers, parameter, output, *, original=True, analytic=None):
    if output is not None and (not isinstance(output, list) or any(type(x) is not int for x in output)):
        raise ValueError("numeric output must be an integer list or none")
    if problem == 875 and numbers and parameter >= len(numbers):
        if output is None or len(output) != 1 or not 1 <= output[0] <= max(numbers):
            raise ValueError("missing or out-of-bounds banana speed")
        speed = output[0]
        if sum((value + speed - 1) // speed for value in numbers) > parameter:
            raise ValueError("banana speed is infeasible")
        if speed > 1 and sum((value + speed - 2) // (speed - 1) for value in numbers) <= parameter:
            raise ValueError("banana speed is not minimal")
        return
    want = expected(problem, numbers, parameter)
    flat = want if isinstance(want, list) else None if want is None else [want]
    if output != flat:
        raise ValueError("wrong complete numeric answer")


def cases(document):
    strict(document, {"tag", "schema", "family", "small_domains", "cases", "native_diagnostics"}, "numeric cases")
    if document["tag"] != "WZAUDIT" or type(document["schema"]) is not int or document["schema"] != 1 or document["family"] != "numeric-sequences":
        raise ValueError("unsupported numeric cases")
    if any(not isinstance(document[key], list) for key in ("small_domains", "cases", "native_diagnostics")):
        raise ValueError("numeric case inventories must be lists")
    answer = []
    names = set()
    for row in document["cases"]:
        strict(row, {"name", "problem", "domain", "parameter", "input", "analytic"}, "numeric case")
        if not isinstance(row["name"], str) or not row["name"] or row["name"] in names or row["domain"] not in ("original", "extension") or row["analytic"] is not None:
            raise ValueError("invalid numeric case identity or unused analytic expectation")
        values = materialize(row["input"])
        validate_input(row["problem"], values, row["parameter"], row["domain"] == "original")
        names.add(row["name"])
        answer.append(dict(row, numbers=values))
    domain_ids = set()
    for domain in document["small_domains"]:
        strict(domain, {"problem", "values", "lengths", "parameters"}, "numeric small domain")
        problem = integer(domain["problem"], "small problem")
        if problem not in IDS or problem in domain_ids:
            raise ValueError("unknown or duplicate numeric small domain")
        domain_ids.add(problem)
        for key in ("values", "lengths", "parameters"):
            if not isinstance(domain[key], list) or not domain[key]:
                raise ValueError("numeric small-domain lists must be nonempty and unique")
            for value in domain[key]:
                integer(value, key)
            if len(domain[key]) != len(set(domain[key])):
                raise ValueError("numeric small-domain lists must be unique")
        for length in domain["lengths"]:
            if not 0 <= length <= 8:
                raise ValueError("numeric small length outside bounded enumeration")
            for values in product(domain["values"], repeat=length):
                for parameter in domain["parameters"]:
                    try:
                        validate_input(problem, list(values), parameter)
                    except ValueError:
                        continue
                    name = f"small-{problem}-{length}-" + ",".join(map(str, values)) + f"-p{parameter}"
                    if name in names:
                        raise ValueError("duplicate numeric generated case")
                    names.add(name)
                    answer.append({"name": name, "problem": problem, "domain": "original", "parameter": parameter,
                                   "numbers": list(values), "analytic": None})
    if domain_ids != set(IDS) or {x["problem"] for x in answer} != set(IDS):
        raise ValueError("numeric cases must cover exactly seventeen domains")
    for problem in IDS:
        if not any(x["problem"] == problem and x["domain"] == "original"
                   and (x["parameter"] == 45 if problem == 70 else len(x["numbers"]) == BOUNDS[problem][1]) for x in answer):
            raise ValueError(f"LC{problem}: original maximum absent")
    native = document["native_diagnostics"]
    if any(not isinstance(name, str) or name not in names for name in native) or len(native) != len(set(native)):
        raise ValueError("unknown or duplicate native diagnostic case")
    selected = [x for x in answer if x["name"] in native]
    if len(selected) != len(IDS) or {x["problem"] for x in selected} != set(IDS) or any(x["domain"] != "original" or len(x["numbers"]) > 32 for x in selected):
        raise ValueError("native diagnostics require one bounded original case per problem")
    for row in answer:
        row["native_diagnostic"] = row["name"] in native
    return answer

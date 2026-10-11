"""WZAUDIT: independent original-domain cases and semantic array validators."""

from collections import Counter
from itertools import combinations, product
import math

IDS = (1, 11, 15, 128, 167, 217, 238, 347)
BOUNDS = {
    1: (2, 10_000, -10**9, 10**9),
    11: (2, 100_000, 0, 10_000),
    15: (3, 3_000, -100_000, 100_000),
    128: (0, 100_000, -10**9, 10**9),
    167: (2, 30_000, -1_000, 1_000),
    217: (1, 100_000, -10**9, 10**9),
    238: (2, 100_000, -30, 30),
    347: (1, 100_000, -10_000, 10_000),
}


def strict(value, keys, where):
    if not isinstance(value, dict) or set(value) != set(keys):
        raise ValueError(f"{where}: expected exactly {sorted(keys)}")
    return value


def integer(value, where):
    if type(value) is not int:
        raise ValueError(f"{where}: expected integer")
    return value


def pair_count(numbers, target):
    counts = Counter(numbers)
    return sum(count * (counts[target - value] - (value * 2 == target))
               for value, count in counts.items()) // 2


def products(numbers):
    zeros = numbers.count(0)
    nonzero = math.prod(value for value in numbers if value != 0)
    return [0 if zeros > 1 or zeros == 1 and value != 0
            else nonzero if value == 0 else nonzero // value
            for value in numbers]


def validate_input(problem, numbers, parameter, original=True):
    if problem not in IDS or not isinstance(numbers, list):
        raise ValueError("unknown problem or non-list input")
    for value in numbers:
        integer(value, "array value")
    integer(parameter, "parameter")
    low_n, high_n, low, high = BOUNDS[problem]
    if len(numbers) > high_n or any(not low <= x <= high for x in numbers):
        raise ValueError("input outside declared maximum length/value bounds")
    if problem not in (1, 167, 347) and parameter != 0:
        raise ValueError("unused parameter must be zero")
    if problem == 167 and numbers != sorted(numbers):
        raise ValueError("LC167 input must be nondecreasing")
    if problem == 238:
        for sequence in (numbers, reversed(numbers)):
            running = 1
            for value in sequence:
                running *= value
                if not -(2**31) <= running < 2**31:
                    raise ValueError("prefix/suffix product outside signed32")
        if any(not -(2**31) <= value < 2**31 for value in products(numbers)):
            raise ValueError("answer product outside signed32")
    if not original:
        if problem == 347 and not 0 <= parameter < 2**63:
            raise ValueError("k outside nonnegative signed64 extension")
        if problem in (1, 167) and not -(10**9 if problem == 1 else 1_000) <= parameter <= (10**9 if problem == 1 else 1_000):
            raise ValueError("extension target outside declared bounds")
        return
    if not low_n <= len(numbers) <= high_n or any(not low <= x <= high for x in numbers):
        raise ValueError("input outside original length/value bounds")
    if problem in (1, 167):
        limit = 10**9 if problem == 1 else 1_000
        if not -limit <= parameter <= limit or pair_count(numbers, parameter) != 1:
            raise ValueError("original pair contract requires one answer and bounded target")
        if problem == 167 and numbers != sorted(numbers):
            raise ValueError("LC167 input must be nondecreasing")
    elif problem == 347:
        frequencies = sorted(Counter(numbers).values(), reverse=True)
        if not 1 <= parameter <= len(frequencies):
            raise ValueError("original k outside distinct-value count")
        if parameter < len(frequencies) and frequencies[parameter - 1] == frequencies[parameter]:
            raise ValueError("original top-k answer set is not unique")
    else:
        if parameter != 0:
            raise ValueError("unused parameter must be zero")


def expected(problem, numbers, parameter=0, analytic=None):
    if problem in (1, 167):
        offset = problem == 167
        return [(i + offset, j + offset) for i, j in combinations(range(len(numbers)), 2)
                if numbers[i] + numbers[j] == parameter] if len(numbers) <= 32 else None
    if problem == 11:
        if analytic is not None:
            return analytic
        return max((min(numbers[i], numbers[j]) * (j - i)
                    for i, j in combinations(range(len(numbers)), 2)), default=0)
    if problem == 15:
        if len(numbers) <= 32:
            return {tuple(sorted(numbers[i] for i in indices))
                    for indices in combinations(range(len(numbers)), 3)
                    if sum(numbers[i] for i in indices) == 0}
        counts = Counter(numbers)
        values = sorted(counts)
        answers = set()
        for i, a in enumerate(values):
            for b in values[i:]:
                c = -a - b
                if c < b:
                    break
                if c in counts and all(counts[x] >= n for x, n in Counter((a, b, c)).items()):
                    answers.add((a, b, c))
        return answers
    if problem == 128:
        values = sorted(set(numbers))
        runs = [0]
        for i, value in enumerate(values):
            runs.append(runs[-1] + 1 if i and value == values[i - 1] + 1 else 1)
        return max(runs)
    if problem == 217:
        values = sorted(numbers)
        return int(any(a == b for a, b in zip(values, values[1:])))
    if problem == 238:
        return products(numbers)
    if problem == 347:
        counts = Counter(numbers)
        order = {value: i for i, value in reversed(list(enumerate(numbers)))}
        return sorted(counts, key=lambda x: (-counts[x], order[x]))[:parameter]
    raise ValueError("unknown problem")


def validate_output(problem, numbers, parameter, output, *, original=True, analytic=None):
    if output is not None and (not isinstance(output, list) or any(type(x) is not int for x in output)):
        raise ValueError("output must be integer list or none")
    if problem in (1, 167):
        pairs = expected(problem, numbers, parameter)
        exists = bool(pairs) if pairs is not None else pair_count(numbers, parameter) > 0
        if output is None:
            if exists:
                raise ValueError("missing valid pair")
            return
        if len(output) != 2:
            raise ValueError("pair requires two indices")
        i, j = (x - (problem == 167) for x in output)
        if problem == 167 and i >= j:
            raise ValueError("LC167 requires ascending indices")
        if not (0 <= i < len(numbers) and 0 <= j < len(numbers) and i != j):
            raise ValueError("pair indices must be distinct and in bounds")
        if numbers[i] + numbers[j] != parameter:
            raise ValueError("pair sum is wrong")
        if pairs is not None and tuple(sorted(output)) not in pairs:
            raise ValueError("pair disagrees with independent position enumeration")
        return
    if output is None:
        raise ValueError("non-pair result cannot be none")
    want = expected(problem, numbers, parameter, analytic)
    if problem in (11, 128, 217):
        if output != [want]:
            raise ValueError("wrong scalar answer")
    elif problem == 15:
        if len(output) % 3:
            raise ValueError("incomplete triplet")
        triples = [tuple(sorted(output[i:i + 3])) for i in range(0, len(output), 3)]
        if len(triples) != len(set(triples)) or set(triples) != want:
            raise ValueError("triplets contain duplicates, missing or invalid answers")
    elif problem == 238:
        if output != want:
            raise ValueError("wrong exclusion products")
    elif problem == 347:
        if original:
            if len(output) != len(set(output)) or set(output) != set(want):
                raise ValueError("wrong top-k answer set")
        elif output != want:
            raise ValueError("wrong first-appearance tie extension")


def materialize(recipe):
    if not isinstance(recipe, dict):
        raise ValueError("recipe must be an object")
    kind = recipe.get("kind")
    if kind == "literal":
        strict(recipe, {"kind", "values"}, "literal recipe")
        if not isinstance(recipe["values"], list):
            raise ValueError("literal values must be a list")
        return recipe["values"].copy()
    if kind == "repeat":
        strict(recipe, {"kind", "pattern", "count"}, "repeat recipe")
        count = integer(recipe["count"], "repeat count")
        if count < 0 or not isinstance(recipe["pattern"], list) or not recipe["pattern"]:
            raise ValueError("invalid repeat recipe")
        return recipe["pattern"] * count
    if kind == "range":
        strict(recipe, {"kind", "start", "stop", "step"}, "range recipe")
        for name in ("start", "stop", "step"):
            integer(recipe[name], name)
        if not recipe["step"]:
            raise ValueError("range step cannot be zero")
        return list(range(recipe["start"], recipe["stop"], recipe["step"]))
    if kind == "concat":
        strict(recipe, {"kind", "parts"}, "concat recipe")
        if not isinstance(recipe["parts"], list):
            raise ValueError("concat parts must be a list")
        return [value for part in recipe["parts"] for value in materialize(part)]
    raise ValueError("unknown recipe kind")


def cases(document):
    strict(document, {"tag", "schema", "small_domains", "cases"}, "cases document")
    if document["tag"] != "WZAUDIT" or type(document["schema"]) is not int or document["schema"] != 1:
        raise ValueError("unsupported cases document")
    if not isinstance(document["small_domains"], list) or not isinstance(document["cases"], list):
        raise ValueError("case inventories must be lists")
    answer = []
    names = set()
    domain_ids = []
    for row in document["cases"]:
        strict(row, {"name", "problem", "domain", "parameter", "input", "analytic"}, "case")
        problem = integer(row["problem"], "problem")
        if row["domain"] not in ("original", "extension") or not isinstance(row["name"], str) or not row["name"]:
            raise ValueError("invalid case identity/domain")
        if row["name"] in names:
            raise ValueError("duplicate case identity")
        names.add(row["name"])
        numbers = materialize(row["input"])
        original = row["domain"] == "original"
        validate_input(problem, numbers, row["parameter"], original)
        analytic = row["analytic"]
        if analytic is not None:
            strict(analytic, {"kind", "answer"}, "analytic expectation")
            integer(analytic["answer"], "analytic answer")
            if problem != 11 or len(numbers) < 2:
                raise ValueError("analytic owner is LC11")
            if analytic["kind"] == "equal-heights" and len(set(numbers)) == 1:
                want = numbers[0] * (len(numbers) - 1)
            elif analytic["kind"] == "endpoint-walls" and not any(numbers[1:-1]):
                want = min(numbers[0], numbers[-1]) * (len(numbers) - 1)
            else:
                raise ValueError("analytic shape does not establish its claim")
            if want != analytic["answer"]:
                raise ValueError("wrong analytic expectation")
        answer.append(dict(row, numbers=numbers))
    for domain in document["small_domains"]:
        strict(domain, {"problem", "values", "lengths", "parameters"}, "small domain")
        problem = integer(domain["problem"], "domain problem")
        if problem not in IDS:
            raise ValueError("unknown small-domain problem")
        if problem in domain_ids:
            raise ValueError("duplicate small-domain problem")
        domain_ids.append(problem)
        for key in ("values", "lengths", "parameters"):
            if not isinstance(domain[key], list) or not domain[key]:
                raise ValueError("small domain lists must be nonempty")
            for value in domain[key]:
                integer(value, key)
        for n in domain["lengths"]:
            if not 0 <= n <= 8:
                raise ValueError("small domain length outside bounded enumeration")
            for values in product(domain["values"], repeat=n):
                numbers = sorted(values) if problem == 167 else list(values)
                for parameter in domain["parameters"]:
                    try:
                        validate_input(problem, numbers, parameter)
                    except ValueError:
                        continue
                    name = f"small-{problem}-{len(answer)}"
                    if name in names:
                        raise ValueError("duplicate generated case identity")
                    names.add(name)
                    answer.append({"name": name, "problem": problem, "domain": "original",
                                   "parameter": parameter, "numbers": numbers, "analytic": None})
    if set(domain_ids) != set(IDS):
        raise ValueError("bounded small domains must cover all eight problems")
    if {row["problem"] for row in answer} != set(IDS):
        raise ValueError("cases must cover all eight problems")
    for problem in IDS:
        if not any(x["problem"] == problem and x["domain"] == "original"
                   and len(x["numbers"]) == BOUNDS[problem][1] for x in answer):
            raise ValueError(f"LC{problem}: original maximum absent")
    return answer

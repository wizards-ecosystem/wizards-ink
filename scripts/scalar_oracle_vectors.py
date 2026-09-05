"""Reproduce the bounded Int oracle from spec/03, without compiler dependencies."""
import argparse
import collections
import json
from pathlib import Path

MIN = -(2**63)
MAX = 2**63 - 1
SMALL = (-17, -2, -1, 0, 1, 2, 17)
NONZERO = (-17, -2, -1, 1, 2, 17)
EXTREME = (MIN, MIN + 1, -17, -1, 0, 1, 17, MAX - 1, MAX)
OUTPUT = Path(__file__).resolve().parents[1] / "crates/wizc/tests/fixtures/scalar-oracle.json"


def quotient(a, b):
    magnitude = abs(a) // abs(b)
    return -magnitude if (a < 0) != (b < 0) else magnitude


def answer(operation, arguments):
    a = arguments[0]
    b = arguments[1] if len(arguments) == 2 else None
    match operation:
        case "add": return a + b
        case "subtract": return a - b
        case "multiply": return a * b
        case "divide": return quotient(a, b)
        case "remainder": return a - quotient(a, b) * b
        case "equal": return a == b
        case "unequal": return a != b
        case "less": return a < b
        case "less_equal": return a <= b
        case "greater": return a > b
        case "greater_equal": return a >= b
        case "negate": return -a
        case "add_three": return a + 3
        case "subtract_three": return a - 3
        case "three_minus": return 3 - a
        case "multiply_three": return a * 3
        case "divide_three": return quotient(a, 3)
        case "three_divided_by": return quotient(3, a)
        case "remainder_three": return a - quotient(a, 3) * 3
        case "three_remainder": return 3 - quotient(3, a) * a
        case _: raise ValueError(operation)


def vectors():
    cases = {}

    def add(operation, *arguments):
        expected = answer(operation, arguments)
        assert all(MIN <= value <= MAX for value in arguments)
        assert isinstance(expected, bool) or MIN <= expected <= MAX
        cases[(operation, arguments)] = {
            "operation": operation, "arguments": arguments, "expected": expected,
        }

    for operation in ("add", "subtract", "multiply"):
        for a in SMALL:
            for b in SMALL:
                add(operation, a, b)
    for operation in ("divide", "remainder"):
        for a in SMALL:
            for b in NONZERO:
                add(operation, a, b)
    for operation in ("equal", "unequal", "less", "less_equal", "greater", "greater_equal"):
        for a in EXTREME:
            for b in EXTREME:
                add(operation, a, b)
    edges = {
        "add": ((MIN, 0), (MAX, 0), (MIN, MAX), (MAX, MIN), (MIN, 1), (MAX, -1)),
        "subtract": ((MIN, 0), (MAX, 0), (MIN, MIN), (MAX, MAX), (MIN, -1), (MAX, 1)),
        "multiply": ((MIN, 0), (MAX, 0), (MIN, 1), (MAX, 1), (MAX, -1), (-(2**31), 2**32)),
        "divide": ((MIN, 1), (MIN, 2), (MIN, -3), (MAX, -1), (MAX, 2), (MAX, MIN), (MIN, MAX)),
        "remainder": ((MIN, 1), (MIN, -1), (MIN, -3), (MAX, -1), (MAX, 2), (MAX, MIN), (MIN, MAX)),
    }
    for operation, pairs in edges.items():
        for a, b in pairs:
            add(operation, a, b)
    unary = {
        "negate": (*SMALL, MIN + 1, MAX),
        "add_three": (*SMALL, MIN, MAX - 3),
        "subtract_three": (*SMALL, MIN + 3, MAX),
        "three_minus": (*SMALL, -MAX + 3, MAX),
        "multiply_three": (*SMALL, -(2**61), 2**61),
        "divide_three": EXTREME,
        "three_divided_by": (*NONZERO, MIN, MAX),
        "remainder_three": EXTREME,
        "three_remainder": (*NONZERO, MIN, MAX),
    }
    for operation, arguments in unary.items():
        for a in arguments:
            add(operation, a)
    return list(cases.values())


def encoded():
    cases = vectors()
    counts = dict(sorted(collections.Counter(case["operation"] for case in cases).items()))
    assert len(cases) == 828 and len(counts) == 20
    assert quotient(-7, 2) == quotient(7, -2) == -3
    assert answer("remainder", (-7, 2)) == -1
    assert answer("remainder", (7, -2)) == 1
    return (json.dumps({"schema": 1, "counts": counts, "cases": cases}, indent=2) + "\n").encode("utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="require exact committed bytes")
    options = parser.parse_args()
    data = encoded()
    if options.check:
        if OUTPUT.read_bytes() != data:
            raise SystemExit("scalar oracle vectors differ; review and regenerate explicitly")
    else:
        OUTPUT.write_bytes(data)
    print("828 scalar vectors across 20 operations: " + ("verified" if options.check else "written"))

"""WZAUDIT: text solver and counted-scalar/observer scaffolding."""

import json
from pathlib import Path
import re
import sys
import tracemalloc

def eval_rpn(tokens):
    stack = []
    for token in tokens:
        if token not in ("+", "-", "*", "/"):
            digits = token[1:] if token[0] in "+-" else token
            value = int(digits.lstrip("0") or "0")
            stack.append(-value if token.startswith("-") else value)
            continue
        b, a = stack.pop(), stack.pop()
        if token == "+":
            value = a + b
        elif token == "-":
            value = a - b
        elif token == "*":
            value = a * b
        else:
            value = abs(a) // abs(b) * (-1 if (a < 0) != (b < 0) else 1)
        stack.append(value)
    return stack[0]


def read_strings(values):
    if not values or values[0] < 0 or values[0] > len(values) - 1:
        raise ValueError("invalid string count")
    texts, at = [], 1
    for _ in range(values[0]):
        if at >= len(values):
            raise ValueError("missing scalar count")
        length = values[at]
        at += 1
        if length < 0 or length > len(values) - at:
            raise ValueError("invalid scalar count")
        scalars = values[at:at + length]
        if any(not 0 <= value <= 0x10ffff or 0xd800 <= value <= 0xdfff for value in scalars):
            raise ValueError("invalid scalar")
        texts.append("".join(map(chr, scalars)))
        at += length
    if at != len(values):
        raise ValueError("trailing input values")
    return texts


def flatten_strings(texts):
    return [len(texts), *[value for text in texts for value in (len(text), *map(ord, text))]]


def main():
    if len(sys.argv) not in (2, 3) or len(sys.argv) == 3 and sys.argv[2] != "--observe":
        raise ValueError("usage: main.py CASES [--observe]")
    observe = len(sys.argv) == 3
    for index, line in enumerate(Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()):
        fields = line.split(" ")
        if any(not re.fullmatch(r"(0|-?[1-9][0-9]*)", field) for field in fields):
            raise ValueError("noncanonical integer input")
        parameter, *values = map(int, fields)
        texts = read_strings(values)
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        if observe:
            eval_rpn(texts)
            tracemalloc.start()
        try:
            answer = eval_rpn(texts)
            metrics = tracemalloc.get_traced_memory() if observe else None
        finally:
            if observe:
                tracemalloc.stop()
        if observe:
            print(json.dumps({"case": index, "current_tracked_bytes": metrics[0],
                              "peak_tracked_bytes": metrics[1],
                              "boundary": "solver after input construction (counted scalars); one unmeasured warmup"}), file=sys.stderr)
        flat = [int(answer)]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

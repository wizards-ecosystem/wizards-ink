"""WZAUDIT: text solver and counted-scalar/observer scaffolding."""

import json
from pathlib import Path
import re
import sys
import tracemalloc

def decode_ways(text):
    digits = [ord(char) - 48 for char in text]
    reachable = [False] * (len(digits) + 1)
    reachable[0] = True
    for index, digit in enumerate(digits):
        if not reachable[index] or digit == 0:
            continue
        reachable[index + 1] = True
        if index + 1 < len(digits) and digit * 10 + digits[index + 1] <= 26:
            reachable[index + 2] = True
    if not reachable[-1]:
        return 0
    ways = [0] * (len(digits) + 1)
    ways[-1] = 1
    for index in range(len(digits) - 1, -1, -1):
        if not reachable[index] or digits[index] == 0:
            continue
        ways[index] = ways[index + 1]
        if index + 1 < len(digits) and digits[index] * 10 + digits[index + 1] <= 26:
            ways[index] += ways[index + 2]
    return ways[0]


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
        if len(texts) != 1:
            raise ValueError("wrong string count")
        if observe:
            decode_ways(texts[0])
            tracemalloc.start()
        try:
            answer = decode_ways(texts[0])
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

"""WZAUDIT: concrete array solver; observer and protocol are separate scaffolding."""

import json
from pathlib import Path
import sys
import tracemalloc

def three_sum(numbers):
    xs = sorted(numbers)
    triples = []
    for i, value in enumerate(xs):
        if value > 0:
            break
        if i and value == xs[i - 1]:
            continue
        lo, hi = i + 1, len(xs) - 1
        while lo < hi:
            total = value + xs[lo] + xs[hi]
            if total < 0:
                lo += 1
            elif total > 0:
                hi -= 1
            else:
                triples.append((value, xs[lo], xs[hi]))
                lo += 1
                hi -= 1
                while lo < hi and xs[lo] == xs[lo - 1]:
                    lo += 1
                while lo < hi and xs[hi] == xs[hi + 1]:
                    hi -= 1
    return triples


def main():
    if len(sys.argv) not in (2, 3) or len(sys.argv) == 3 and sys.argv[2] != "--observe":
        raise ValueError("usage: main.py CASES [--observe]")
    observe = len(sys.argv) == 3
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for index, line in enumerate(rows):
        parameter, *numbers = map(int, line.split())
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        if observe:
            three_sum(numbers)
            tracemalloc.start()
        try:
            answer = three_sum(numbers)
            metrics = tracemalloc.get_traced_memory() if observe else None
        finally:
            if observe:
                tracemalloc.stop()
        if observe:
            print(json.dumps({"case": index, "current_tracked_bytes": metrics[0],
                              "peak_tracked_bytes": metrics[1],
                              "boundary": "solver after input construction; one unmeasured warmup"}), file=sys.stderr)
        flat = [value for triple in answer for value in triple]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

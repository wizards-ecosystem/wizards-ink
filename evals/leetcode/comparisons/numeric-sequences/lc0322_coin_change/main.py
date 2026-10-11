"""WZAUDIT: numeric solver with separate observer/protocol scaffolding."""

import json
from pathlib import Path
import sys
import tracemalloc

def coin_change(numbers, amount):
    if amount < 0:
        return None
    fewest = [None] * (amount + 1)
    fewest[0] = 0
    for total in range(1, amount + 1):
        best = None
        for coin in numbers:
            if coin <= total and fewest[total - coin] is not None:
                candidate = fewest[total - coin] + 1
                best = candidate if best is None else min(best, candidate)
        fewest[total] = best
    return fewest[amount]


def main():
    if len(sys.argv) not in (2, 3) or len(sys.argv) == 3 and sys.argv[2] != "--observe":
        raise ValueError("usage: main.py CASES [--observe]")
    observe = len(sys.argv) == 3
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for index, line in enumerate(rows):
        parameter, *numbers = map(int, line.split())
        if observe:
            coin_change(numbers, parameter)
            tracemalloc.start()
        try:
            answer = coin_change(numbers, parameter)
            metrics = tracemalloc.get_traced_memory() if observe else None
        finally:
            if observe:
                tracemalloc.stop()
        if observe:
            print(json.dumps({"case": index, "current_tracked_bytes": metrics[0],
                              "peak_tracked_bytes": metrics[1],
                              "boundary": "solver after input construction; one unmeasured warmup"}), file=sys.stderr)
        flat = None if answer is None else [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

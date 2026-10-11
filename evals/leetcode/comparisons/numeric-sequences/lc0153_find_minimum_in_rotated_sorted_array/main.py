"""WZAUDIT: numeric solver with separate observer/protocol scaffolding."""

import json
from pathlib import Path
import sys
import tracemalloc

def find_min(numbers):
    if not numbers:
        return None
    low, high = 0, len(numbers) - 1
    while low < high:
        middle = low + (high - low) // 2
        if numbers[middle] > numbers[high]:
            low = middle + 1
        else:
            high = middle
    return numbers[low]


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
            find_min(numbers)
            tracemalloc.start()
        try:
            answer = find_min(numbers)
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

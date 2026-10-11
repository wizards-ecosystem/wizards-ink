"""WZAUDIT: numeric solver with separate observer/protocol scaffolding."""

import json
from pathlib import Path
import sys
import tracemalloc

def trap(numbers):
    low, high = 0, len(numbers) - 1
    left_max = right_max = water = 0
    while low < high:
        if numbers[low] < numbers[high]:
            left_max = max(left_max, numbers[low])
            water += left_max - numbers[low]
            low += 1
        else:
            right_max = max(right_max, numbers[high])
            water += right_max - numbers[high]
            high -= 1
    return water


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
            trap(numbers)
            tracemalloc.start()
        try:
            answer = trap(numbers)
            metrics = tracemalloc.get_traced_memory() if observe else None
        finally:
            if observe:
                tracemalloc.stop()
        if observe:
            print(json.dumps({"case": index, "current_tracked_bytes": metrics[0],
                              "peak_tracked_bytes": metrics[1],
                              "boundary": "solver after input construction; one unmeasured warmup"}), file=sys.stderr)
        flat = [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

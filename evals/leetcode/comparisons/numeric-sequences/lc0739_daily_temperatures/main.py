"""WZAUDIT: numeric solver with separate observer/protocol scaffolding."""

import json
from pathlib import Path
import sys
import tracemalloc

def daily_temperatures(numbers):
    answer = [0] * len(numbers)
    pending = []
    for index, value in enumerate(numbers):
        while pending and numbers[pending[-1]] < value:
            earlier = pending.pop()
            answer[earlier] = index - earlier
        pending.append(index)
    return answer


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
            daily_temperatures(numbers)
            tracemalloc.start()
        try:
            answer = daily_temperatures(numbers)
            metrics = tracemalloc.get_traced_memory() if observe else None
        finally:
            if observe:
                tracemalloc.stop()
        if observe:
            print(json.dumps({"case": index, "current_tracked_bytes": metrics[0],
                              "peak_tracked_bytes": metrics[1],
                              "boundary": "solver after input construction; one unmeasured warmup"}), file=sys.stderr)
        flat = answer
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

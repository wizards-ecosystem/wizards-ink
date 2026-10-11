"""WZAUDIT: concrete array solver; observer and protocol are separate scaffolding."""

import json
from pathlib import Path
import sys
import tracemalloc

def top_k_frequent(numbers, k):
    counts = {}
    for value in numbers:
        counts[value] = counts.get(value, 0) + 1
    buckets = [[] for _ in range(len(numbers) + 1)]
    for value, count in counts.items():
        buckets[count].append(value)
    answer = []
    for count in range(len(numbers), 0, -1):
        for value in buckets[count]:
            if len(answer) == k:
                return answer
            answer.append(value)
    return answer


def main():
    if len(sys.argv) not in (2, 3) or len(sys.argv) == 3 and sys.argv[2] != "--observe":
        raise ValueError("usage: main.py CASES [--observe]")
    observe = len(sys.argv) == 3
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for index, line in enumerate(rows):
        parameter, *numbers = map(int, line.split())
        if parameter < 0:
            raise ValueError("negative k outside extension")
        if observe:
            top_k_frequent(numbers, parameter)
            tracemalloc.start()
        try:
            answer = top_k_frequent(numbers, parameter)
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

import json
import sys
import tracemalloc
import heapq
import math


class MedianFinder:
    def __init__(self):
        self.low, self.high = [], []

    def add_num(self, value):
        heapq.heappush(self.low, -value)
        heapq.heappush(self.high, -heapq.heappop(self.low))
        if len(self.high) > len(self.low):
            heapq.heappush(self.low, -heapq.heappop(self.high))

    def find_median(self):
        if len(self.low) > len(self.high):
            return float(-self.low[0])
        return (-self.low[0] + self.high[0]) / 2.0


def run_stream(commands):
    finder, answers = MedianFinder(), []
    for command in commands:
        if command[0] == 0:
            finder.add_num(command[1])
            answers.append(None)
        else:
            answers.append(finder.find_median())
    return answers


def main():
    assert len(sys.argv) == 2 or len(sys.argv) == 3 and sys.argv[2] == "--observe"
    observe = len(sys.argv) == 3
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for index, line in enumerate(lines):
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert numbers and numbers[0] >= 0
        commands, cursor = [], 1
        for _ in range(numbers[0]):
            assert cursor < len(numbers)
            opcode = numbers[cursor]
            cursor += 1
            assert opcode in (0, 1)
            width = 1 if opcode == 0 else 0
            assert cursor + width <= len(numbers)
            commands.append((opcode, *numbers[cursor:cursor + width]))
            cursor += width
        assert cursor == len(numbers)
        if observe:
            run_stream(commands)
            tracemalloc.start()
            answer = run_stream(commands)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = run_stream(commands)
        flat = [len(answer)]
        for value in answer:
            if value is None:
                flat.append(0)
            else:
                doubled = 2 * value
                assert math.isfinite(doubled) and doubled.is_integer()
                flat.extend((1, int(doubled)))
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

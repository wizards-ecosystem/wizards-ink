import json
import sys
import tracemalloc


class MinStack:
    def __init__(self):
        self.entries = []

    def push(self, val):
        floor = min(val, self.entries[-1][1]) if self.entries else val
        self.entries.append((val, floor))

    def pop(self):
        self.entries.pop()

    def top(self):
        return self.entries[-1][0]

    def get_min(self):
        return self.entries[-1][1]


def run_stack(commands):
    stack, answers = MinStack(), []
    for command in commands:
        if command[0] == 0:
            stack.push(command[1])
            answers.append(None)
        elif command[0] == 1:
            stack.pop()
            answers.append(None)
        elif command[0] == 2:
            answers.append(stack.top())
        else:
            answers.append(stack.get_min())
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
        assert parameter == 0
        assert numbers and numbers[0] >= 0
        commands, cursor = [], 1
        for _ in range(numbers[0]):
            assert cursor < len(numbers)
            opcode = numbers[cursor]
            cursor += 1
            assert opcode in (0, 1, 2, 3)
            width = 1 if opcode == 0 else 0
            assert cursor + width <= len(numbers)
            commands.append((opcode, *numbers[cursor:cursor + width]))
            cursor += width
        assert cursor == len(numbers)
        if observe:
            run_stack(commands)
            tracemalloc.start()
            answer = run_stack(commands)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = run_stack(commands)
        flat = [len(answer)]
        for value in answer:
            flat.extend((0,) if value is None else (1, value))
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

import json
import sys
import tracemalloc


class TrieNode:
    __slots__ = ("children", "terminal")

    def __init__(self):
        self.children = {}
        self.terminal = False


class WordDictionary:
    def __init__(self):
        self.root = TrieNode()

    def add_word(self, word):
        node = self.root
        for c in word:
            node = node.children.setdefault(c, TrieNode())
        node.terminal = True

    def search(self, word):
        def matches(node, at):
            if at == len(word):
                return node.terminal
            if word[at] == ".":
                return any(matches(child, at + 1) for child in node.children.values())
            child = node.children.get(word[at])
            return child is not None and matches(child, at + 1)

        return matches(self.root, 0)


def run_dictionary(commands):
    dictionary, answers = WordDictionary(), []
    for opcode, word in commands:
        if opcode == 0:
            dictionary.add_word(word)
            answers.append(None)
        else:
            answers.append(dictionary.search(word))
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
            assert cursor + 1 < len(numbers)
            opcode, size = numbers[cursor], numbers[cursor + 1]
            assert opcode in (0, 1) and 0 <= size <= len(numbers) - cursor - 2
            commands.append((opcode, "".join(map(chr, numbers[cursor + 2:cursor + 2 + size]))))
            cursor += size + 2
        assert cursor == len(numbers)
        if observe:
            run_dictionary(commands)
            tracemalloc.start()
            answer = run_dictionary(commands)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = run_dictionary(commands)
        flat = [len(answer)]
        for value in answer:
            flat.extend((0,) if value is None else (1, int(value)))
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

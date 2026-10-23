import json
import sys
import tracemalloc


class TrieNode:
    __slots__ = ("children", "word")

    def __init__(self):
        self.children = {}
        self.word = None


def find_words(board, words):
    root = TrieNode()
    for word in words:
        node = root
        for c in word:
            node = node.children.setdefault(c, TrieNode())
        node.word = word
    rows, cols, found = len(board), len(board[0]), []

    def explore(row, col, parent):
        letter = board[row][col]
        node = parent.children.get(letter)
        if node is None:
            return
        if node.word is not None:
            found.append(node.word)
            node.word = None
        board[row][col] = "#"
        for r, c in ((row - 1, col), (row + 1, col), (row, col - 1), (row, col + 1)):
            if 0 <= r < rows and 0 <= c < cols:
                explore(r, c, node)
        board[row][col] = letter
        if not node.children and node.word is None:
            del parent.children[letter]

    for row in range(rows):
        for col in range(cols):
            explore(row, col, root)
    return found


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
        assert len(numbers) >= 2
        rows, cols = numbers[0], numbers[1]
        assert rows >= 0 and cols >= 0 and 2 + rows * cols < len(numbers)
        board = [[chr(v) for v in numbers[2 + r * cols:2 + r * cols + cols]] for r in range(rows)]
        cursor = 2 + rows * cols
        count, cursor = numbers[cursor], cursor + 1
        assert count >= 0
        words = []
        for _ in range(count):
            assert cursor < len(numbers)
            size = numbers[cursor]
            assert 0 <= size <= len(numbers) - cursor - 1
            words.append("".join(map(chr, numbers[cursor + 1:cursor + 1 + size])))
            cursor += size + 1
        assert cursor == len(numbers)
        if observe:
            find_words([row[:] for row in board], words)
            tracemalloc.start()
            answer = find_words(board, words)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = find_words(board, words)
        flat = [len(answer)]
        for word in answer:
            flat.extend((len(word), *map(ord, word)))
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

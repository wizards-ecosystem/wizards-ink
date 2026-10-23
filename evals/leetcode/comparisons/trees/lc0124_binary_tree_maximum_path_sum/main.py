import json
import sys
import tracemalloc

sys.setrecursionlimit(40000)

class TreeNode:
    __slots__ = ("val", "left", "right")

    def __init__(self, val=0, left=None, right=None):
        self.val, self.left, self.right = val, left, right


def max_path_sum(root):
    best = root.val

    def max_gain(node):
        nonlocal best
        if node is None:
            return 0
        from_left = max(max_gain(node.left), 0)
        from_right = max(max_gain(node.right), 0)
        best = max(best, node.val + from_left + from_right)
        return node.val + max(from_left, from_right)

    max_gain(root)
    return best


def read_tree(values, cursor):
    assert cursor < len(values)
    size = values[cursor]
    cursor += 1
    assert 0 <= size <= len(values) - cursor
    slots, labels, available = [], [], 1
    for _ in range(size):
        assert available and cursor < len(values)
        tag = values[cursor]
        cursor += 1
        available -= 1
        if tag == 0:
            slots.append(None)
        else:
            assert tag == 1 and cursor < len(values)
            slots.append(len(labels))
            labels.append(values[cursor])
            cursor += 1
            available += 2
    assert not size or slots[0] is not None and slots[-1] is not None
    nodes = [None] * len(labels)
    for index in range(len(labels) - 1, -1, -1):
        children = [nodes[slots[s]] if s < size and slots[s] is not None else None for s in (2 * index + 1, 2 * index + 2)]
        nodes[index] = TreeNode(labels[index], *children)
    return (nodes[0] if nodes else None), cursor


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
        root, cursor = read_tree(numbers, 0)
        assert cursor == len(numbers)
        if observe:
            max_path_sum(root)
            tracemalloc.start()
            answer = max_path_sum(root)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = max_path_sum(root)
        print(f"R {answer}")


if __name__ == "__main__":
    main()

import json
import sys
import tracemalloc
from collections import deque


class TreeNode:
    __slots__ = ("val", "left", "right")

    def __init__(self, val=0, left=None, right=None):
        self.val, self.left, self.right = val, left, right


def right_side_view(root):
    if root is None:
        return []
    view, level = [], deque([root])
    while level:
        view.append(level[-1].val)
        for _ in range(len(level)):
            node = level.popleft()
            if node.left is not None:
                level.append(node.left)
            if node.right is not None:
                level.append(node.right)
    return view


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
            right_side_view(root)
            tracemalloc.start()
            answer = right_side_view(root)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = right_side_view(root)
        print("R" + "".join(f" {value}" for value in answer))


if __name__ == "__main__":
    main()

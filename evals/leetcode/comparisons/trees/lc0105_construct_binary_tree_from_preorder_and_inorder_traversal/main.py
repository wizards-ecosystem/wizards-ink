import json
import sys
import tracemalloc

sys.setrecursionlimit(10000)

class TreeNode:
    __slots__ = ("val", "left", "right")

    def __init__(self, val=0, left=None, right=None):
        self.val, self.left, self.right = val, left, right


def build_tree(preorder, inorder):
    position = {value: index for index, value in enumerate(inorder)}
    next_index = 0

    def build(low, high):
        nonlocal next_index
        if low == high:
            return None
        value = preorder[next_index]
        next_index += 1
        middle = position[value]
        left = build(low, middle)
        right = build(middle + 1, high)
        return TreeNode(value, left, right)

    return build(0, len(inorder))


def read_vector(values, cursor):
    assert cursor < len(values)
    size = values[cursor]
    cursor += 1
    assert 0 <= size <= len(values) - cursor
    return values[cursor:cursor + size], cursor + size


def write_tree(root):
    queue, slots = [root], []
    for node in queue:
        if node is None:
            slots.append((0,))
        else:
            slots.append((1, node.val))
            queue.extend((node.left, node.right))
    while slots and slots[-1] == (0,):
        slots.pop()
    return [len(slots), *[value for slot in slots for value in slot]]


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
        preorder, cursor = read_vector(numbers, 0)
        inorder, cursor = read_vector(numbers, cursor)
        assert cursor == len(numbers)
        if observe:
            build_tree(preorder, inorder)
            tracemalloc.start()
            answer = build_tree(preorder, inorder)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = build_tree(preorder, inorder)
        print("R " + " ".join(map(str, write_tree(answer))))


if __name__ == "__main__":
    main()

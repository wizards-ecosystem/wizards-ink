import sys


class CacheNode:
    __slots__ = ("key", "value", "previous", "next")
    def __init__(self, key, value):
        self.key, self.value = key, value
        self.previous = self.next = None


class LruCache:
    def __init__(self, capacity):
        self.capacity, self.nodes = capacity, {}
        self.front, self.back = CacheNode(0, 0), CacheNode(0, 0)
        self.front.next, self.back.previous = self.back, self.front

    def unlink(self, node):
        node.previous.next = node.next
        node.next.previous = node.previous

    def link_front(self, node):
        node.previous, node.next = self.front, self.front.next
        node.next.previous = node
        self.front.next = node

    def get(self, key):
        node = self.nodes.get(key)
        if node is None:
            return -1
        self.unlink(node)
        self.link_front(node)
        return node.value

    def put(self, key, value):
        node = self.nodes.get(key)
        if node is not None:
            node.value = value
            self.unlink(node)
        elif len(self.nodes) == self.capacity:
            node = self.back.previous
            self.unlink(node)
            del self.nodes[node.key]
            node.key, node.value = key, value
            self.nodes[key] = node
        else:
            node = CacheNode(key, value)
            self.nodes[key] = node
        self.link_front(node)


def run_cache(commands, capacity):
    cache, answers = LruCache(capacity), []
    for command in commands:
        if command[0] == 0:
            cache.put(command[1], command[2])
            answers.append(None)
        else:
            answers.append(cache.get(command[1]))
    return answers


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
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
            width = 2 if opcode == 0 else 1
            assert cursor + width <= len(numbers)
            commands.append((opcode, *numbers[cursor:cursor + width]))
            cursor += width
        assert cursor == len(numbers)
        answer = run_cache(commands, parameter)
        flat = [len(answer)]
        for value in answer:
            flat.extend((0,) if value is None else (1, value))
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

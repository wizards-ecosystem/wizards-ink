import sys
from collections import defaultdict

groups: defaultdict[str, list[str]] = defaultdict(list)
for word in sys.stdin.read().split():
    groups["".join(sorted(word.lower()))].append(word)
found = [group for group in groups.values() if len(group) > 1]
for group in sorted(found, key=lambda group: (-len(group), group[0])):
    print(*group)

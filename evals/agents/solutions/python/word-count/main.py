import sys
from collections import Counter

counts = Counter(sys.stdin.read().lower().split())
for word, count in sorted(counts.items(), key=lambda entry: (-entry[1], entry[0])):
    print(word, count)

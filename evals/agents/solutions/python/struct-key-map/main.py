from collections import Counter
from typing import NamedTuple


class Position(NamedTuple):
    x: int
    y: int


MOVES = {"U": (0, 1), "D": (0, -1), "L": (-1, 0), "R": (1, 0)}

at = Position(0, 0)
visits = Counter([at])
for move in input().strip():
    dx, dy = MOVES[move]
    at = Position(at.x + dx, at.y + dy)
    visits[at] += 1
for position, count in visits.items():
    print(f"{position.x},{position.y}: {count}")

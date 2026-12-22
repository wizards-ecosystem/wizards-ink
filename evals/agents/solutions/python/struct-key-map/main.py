import sys
from collections import defaultdict
from typing import NamedTuple


class Date(NamedTuple):
    month: int
    day: int


people: defaultdict[Date, list[str]] = defaultdict(list)
for line in sys.stdin:
    name, birthday = line.split()
    month, day = birthday.split("-")
    people[Date(int(month), int(day))].append(name)
for date, names in people.items():
    print(f"{date.month}-{date.day}: {', '.join(names)}")

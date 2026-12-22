import re
import sys
from collections.abc import Iterable


class BadDuration(Exception):
    def __init__(self, line: int, text: str) -> None:
        super().__init__(f"line {line}: bad duration: {text}")


def parse_line(number: int, text: str) -> int:
    match = re.fullmatch(r"(\d+):([0-5]\d)", text)
    if match is None:
        raise BadDuration(number, text)
    return int(match[1]) * 60 + int(match[2])


def total(lines: Iterable[str]) -> int:
    return sum(parse_line(number, text) for number, text in enumerate(lines, start=1))


def main() -> int:
    try:
        seconds = total(sys.stdin.read().splitlines())
    except BadDuration as error:
        print(error)
        return 1
    print(f"total: {seconds} seconds")
    return 0


if __name__ == "__main__":
    sys.exit(main())

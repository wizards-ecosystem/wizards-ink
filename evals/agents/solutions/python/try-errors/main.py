import sys
from collections.abc import Iterable


class NotANumber(Exception):
    def __init__(self, line: int, text: str) -> None:
        super().__init__(f"line {line}: not a number: {text}")


def parse_line(number: int, text: str) -> int:
    try:
        return int(text)
    except ValueError:
        raise NotANumber(number, text) from None


def sum_lines(lines: Iterable[str]) -> int:
    return sum(parse_line(number, text) for number, text in enumerate(lines, start=1))


def main() -> int:
    try:
        total = sum_lines(sys.stdin.read().splitlines())
    except NotANumber as error:
        print(error)
        return 1
    print(f"sum: {total}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

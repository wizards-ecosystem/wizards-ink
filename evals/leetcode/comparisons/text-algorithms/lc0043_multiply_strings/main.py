from pathlib import Path
import re
import sys

def multiply_strings(left, right):
    a = [ord(char) - 48 for char in left]
    b = [ord(char) - 48 for char in right]
    digits = [0] * (len(a) + len(b))
    for i in range(len(a) - 1, -1, -1):
        for j in range(len(b) - 1, -1, -1):
            value = a[i] * b[j] + digits[i + j + 1]
            digits[i + j + 1] = value % 10
            digits[i + j] += value // 10
    start = 0
    while start + 1 < len(digits) and digits[start] == 0:
        start += 1
    return "".join(str(digit) for digit in digits[start:])


def read_strings(values):
    if not values or values[0] < 0 or values[0] > len(values) - 1:
        raise ValueError("invalid string count")
    texts, at = [], 1
    for _ in range(values[0]):
        if at >= len(values):
            raise ValueError("missing scalar count")
        length = values[at]
        at += 1
        if length < 0 or length > len(values) - at:
            raise ValueError("invalid scalar count")
        scalars = values[at:at + length]
        if any(not 0 <= value <= 0x10ffff or 0xd800 <= value <= 0xdfff for value in scalars):
            raise ValueError("invalid scalar")
        texts.append("".join(map(chr, scalars)))
        at += length
    if at != len(values):
        raise ValueError("trailing input values")
    return texts


def flatten_strings(texts):
    return [len(texts), *[value for text in texts for value in (len(text), *map(ord, text))]]


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    for line in Path(sys.argv[1]).read_text(encoding="utf-8").splitlines():
        fields = line.split(" ")
        if any(not re.fullmatch(r"(0|-?[1-9][0-9]*)", field) for field in fields):
            raise ValueError("noncanonical integer input")
        parameter, *values = map(int, fields)
        texts = read_strings(values)
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        if len(texts) != 2:
            raise ValueError("wrong string count")
        answer = multiply_strings(texts[0], texts[1])
        flat = [len(answer), *map(ord, answer)]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()

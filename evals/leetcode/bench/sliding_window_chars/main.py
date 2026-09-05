# WZAUDIT: bench sliding_window_chars twin (Python). Same LCG text, dict of last positions,
# same checksum line as main.wzi.


def next_state(state):
    return (state * 48271) % 2147483647


def main():
    n = 1_000_000
    modulus = 1_000_000_007
    pieces = []
    state = 12345
    for _ in range(n):
        state = next_state(state)
        pieces.append(chr(97 + state % 26))
    text = "".join(pieces)
    chars = list(text)
    last = {}
    start = 0
    best = 0
    checksum = 0
    for i in range(len(chars)):
        c = chars[i]
        j = last.get(c, -1)
        if j >= start:
            start = j + 1
        last[c] = i
        width = i - start + 1
        if width > best:
            best = width
        checksum = (checksum * 31 + width) % modulus
    print(f"sliding_window_chars len={len(chars)} best={best} checksum={checksum}")


main()

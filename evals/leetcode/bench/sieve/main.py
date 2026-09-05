# WZAUDIT: bench sieve twin (Python). Same sieve to 10_000_000 with an explicit inner marking
# loop (range with a step), same checksum line as main.wzi.


def main():
    limit = 10_000_000
    modulus = 1_000_000_007
    composite = [False] * (limit + 1)
    count = 0
    checksum = 0
    for i in range(2, limit + 1):
        if not composite[i]:
            count += 1
            checksum = (checksum * 31 + i) % modulus
            if i * i <= limit:
                for j in range(i * i, limit + 1, i):
                    composite[j] = True
    print(f"sieve count={count} checksum={checksum}")


main()

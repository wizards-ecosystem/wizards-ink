# WZAUDIT: bench backtracking_permutations twin (Python). Same backtracking over 1..=9, each
# leaf appends a copy of the current list, same checksum line as main.wzi.


def permute(current, used, results, n):
    if len(current) == n:
        results.append(current[:])
        return
    for i in range(n):
        if used[i]:
            continue
        used[i] = True
        current.append(i + 1)
        permute(current, used, results, n)
        current.pop()
        used[i] = False


def main():
    n = 9
    modulus = 1_000_000_007
    current = []
    used = [False] * n
    results = []
    permute(current, used, results, n)
    checksum = 0
    for p in results:
        for x in p:
            checksum = (checksum * 31 + x) % modulus
    print(f"backtracking_permutations count={len(results)} checksum={checksum}")


main()

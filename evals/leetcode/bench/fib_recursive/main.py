# WZAUDIT: bench fib_recursive twin (Python). Naive fib(32), same line as main.wzi.


def fib(n):
    return n if n < 2 else fib(n - 1) + fib(n - 2)


def main():
    value = fib(32)
    modulus = 1_000_000_007
    print(f"fib_recursive fib32={value} checksum={value % modulus}")


main()

from types import TracebackType


class Short(Exception):
    pass


class Transaction:
    def __init__(self, name: str, balance: int) -> None:
        self.name = name
        self.balance = balance

    def __enter__(self) -> "Transaction":
        print(f"begin {self.name}")
        return self

    def __exit__(
        self, kind: type[BaseException] | None, error: BaseException | None, trace: TracebackType | None
    ) -> None:
        print(f"commit {self.name} at {self.balance}" if error is None else f"rollback {self.name}")

    def apply(self, amount: int) -> None:
        if self.balance + amount < 0:
            raise Short(f"short by {-(self.balance + amount)}")
        self.balance += amount


def transfer(name: str, balance: int, amounts: list[int]) -> int:
    with Transaction(name, balance) as transaction:
        for amount in amounts:
            transaction.apply(amount)
    return transaction.balance


def main() -> None:
    balance = 100
    for name, amounts in (("rent", [-30, 20]), ("trip", [-60, -50, 40])):
        try:
            balance = transfer(name, balance, amounts)
            print(f"{name} left {balance}")
        except Short as error:
            print(f"{name} failed: {error}")
    print(f"balance {balance}")


if __name__ == "__main__":
    main()

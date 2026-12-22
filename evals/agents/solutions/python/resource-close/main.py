from collections.abc import Iterator
from contextlib import contextmanager


class ConnectionFailure(Exception):
    pass


class Connection:
    def __init__(self, name: str) -> None:
        self.name = name
        self.sent: list[str] = []

    def send(self, message: str) -> None:
        if not message:
            raise ConnectionFailure(f"empty message on {self.name}")
        self.sent.append(message)


@contextmanager
def connect(name: str) -> Iterator[Connection]:
    if not name:
        raise ConnectionFailure("no name")
    print(f"opened {name}")
    connection = Connection(name)
    try:
        yield connection
    finally:
        print(f"closed {name} after {len(connection.sent)} messages")


def session(name: str, messages: list[str]) -> int:
    with connect(name) as connection:
        for message in messages:
            connection.send(message)
        return len(connection.sent)


def main() -> None:
    for name, messages in (("good", ["hi", "there"]), ("bad", ["hi", "", "never"])):
        try:
            print(f"{name} sent {session(name, messages)}")
        except ConnectionFailure as error:
            print(f"{name} failed: {error}")


if __name__ == "__main__":
    main()

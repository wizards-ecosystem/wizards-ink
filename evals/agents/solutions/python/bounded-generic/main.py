from dataclasses import dataclass, field
from enum import Enum
from typing import Protocol


class Priced(Protocol):
    @property
    def cents(self) -> int: ...


@dataclass(frozen=True)
class Book:
    title: str
    cents: int


class Size(Enum):
    SMALL = 250
    LARGE = 400


@dataclass(frozen=True)
class Coffee:
    size: Size

    @property
    def cents(self) -> int:
        return self.size.value


@dataclass
class Cart[T: Priced]:
    items: list[T] = field(default_factory=list)

    def add(self, item: T) -> None:
        self.items.append(item)


def total[T: Priced](cart: Cart[T]) -> int:
    return sum(item.cents for item in cart.items)


def main() -> None:
    books = Cart[Book]()
    books.add(Book("Dune", 1200))
    books.add(Book("Emma", 800))
    coffees = Cart[Coffee]()
    for size in (Size.SMALL, Size.LARGE, Size.LARGE):
        coffees.add(Coffee(size))
    print(f"books: {len(books.items)} items, {total(books)} cents")
    print(f"coffees: {len(coffees.items)} items, {total(coffees)} cents")


if __name__ == "__main__":
    main()

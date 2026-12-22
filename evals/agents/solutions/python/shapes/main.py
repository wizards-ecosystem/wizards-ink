from collections.abc import Sequence
from dataclasses import dataclass
from typing import Protocol


class Shape(Protocol):
    def area(self) -> float: ...

    def label(self) -> str: ...


@dataclass(frozen=True)
class Circle:
    radius: float

    def area(self) -> float:
        return 3.14159 * self.radius**2

    def label(self) -> str:
        return f"circle r={self.radius:.1f}"


@dataclass(frozen=True)
class Square:
    side: float

    def area(self) -> float:
        return self.side**2

    def label(self) -> str:
        return f"square s={self.side:.1f}"


def total_area[T: Shape](shapes: Sequence[T]) -> float:
    return sum(shape.area() for shape in shapes)


def biggest[T: Shape](shapes: Sequence[T]) -> str:
    return max(shapes, key=lambda shape: shape.area()).label()


circles = [Circle(1.0), Circle(2.0)]
squares = [Square(3.0), Square(1.5)]
print(f"circles: {total_area(circles):.2f}, biggest {biggest(circles)}")
print(f"squares: {total_area(squares):.2f}, biggest {biggest(squares)}")

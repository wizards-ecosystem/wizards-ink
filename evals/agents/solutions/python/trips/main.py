from collections.abc import Sequence
from dataclasses import dataclass
from typing import Protocol


class Trip(Protocol):
    def emission(self) -> float: ...

    def label(self) -> str: ...


@dataclass(frozen=True)
class Car:
    km: float

    def emission(self) -> float:
        return 0.17 * self.km

    def label(self) -> str:
        return f"car {self.km} km"


@dataclass(frozen=True)
class Train:
    km: float

    def emission(self) -> float:
        return 0.04 * self.km + 0.5

    def label(self) -> str:
        return f"train {self.km} km"


def total[T: Trip](trips: Sequence[T]) -> float:
    return sum(trip.emission() for trip in trips)


def highest[T: Trip](trips: Sequence[T]) -> str:
    return max(trips, key=lambda trip: trip.emission()).label()


cars = [Car(12.5), Car(30.5)]
trains = [Train(120.5), Train(80.5)]
print(f"cars: {total(cars):.2f} kg, highest {highest(cars)}")
print(f"trains: {total(trains):.2f} kg, highest {highest(trains)}")

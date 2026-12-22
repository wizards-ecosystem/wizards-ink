from dataclasses import dataclass
from typing import assert_never


@dataclass(frozen=True)
class Clear:
    pass


@dataclass(frozen=True)
class Rain:
    millimetres: int


@dataclass(frozen=True)
class Snow:
    centimetres: int


type Report = Clear | Rain | Snow


def advice(report: Report) -> str:
    match report:
        case Clear():
            return "sunglasses"
        case Rain(mm):
            return "umbrella" if mm < 10 else "raincoat"
        case Snow(cm):
            return f"boots, {cm} cm"
        case _:
            assert_never(report)


reports: list[Report] = [Clear(), Rain(4), Rain(25), Snow(12)]
for report in reports:
    print(advice(report))

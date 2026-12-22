import pytest

import stats


def test_mean_and_median() -> None:
    assert stats.mean([2.0, 9.0, 4.0, 7.0]) == 5.5
    assert stats.median([2.0, 9.0, 4.0, 7.0]) == 5.5
    assert stats.median([9.0, 2.0, 4.0]) == 4.0


def test_an_empty_sample_is_refused() -> None:
    with pytest.raises(ValueError):
        stats.mean([])
    with pytest.raises(ValueError):
        stats.median([])

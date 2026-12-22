package stats

import (
	"errors"
	"testing"
)

func TestMeanAndMedian(t *testing.T) {
	xs := []float64{2, 9, 4, 7}
	if got, err := Mean(xs); got != 5.5 || err != nil {
		t.Errorf("Mean(%v) = %v, %v", xs, got, err)
	}
	if got, err := Median(xs); got != 5.5 || err != nil {
		t.Errorf("Median(%v) = %v, %v", xs, got, err)
	}
	if got, err := Median(xs[:3]); got != 4 || err != nil {
		t.Errorf("Median(%v) = %v, %v", xs[:3], got, err)
	}
}

func TestEmptySample(t *testing.T) {
	if _, err := Mean(nil); !errors.Is(err, ErrEmpty) {
		t.Errorf("Mean(nil) gave %v", err)
	}
	if _, err := Median(nil); !errors.Is(err, ErrEmpty) {
		t.Errorf("Median(nil) gave %v", err)
	}
}

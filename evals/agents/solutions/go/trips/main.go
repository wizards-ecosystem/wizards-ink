package main

import "fmt"

type Trip interface {
	Emission() float64
	Label() string
}

type Car struct{ Km float64 }

func (c Car) Emission() float64 { return 0.17 * c.Km }
func (c Car) Label() string     { return fmt.Sprintf("car %v km", c.Km) }

type Train struct{ Km float64 }

func (t Train) Emission() float64 { return 0.04*t.Km + 0.5 }
func (t Train) Label() string     { return fmt.Sprintf("train %v km", t.Km) }

func Total[T Trip](trips []T) float64 {
	kg := 0.0
	for _, trip := range trips {
		kg += trip.Emission()
	}
	return kg
}

func Highest[T Trip](trips []T) string {
	top := trips[0]
	for _, trip := range trips[1:] {
		if trip.Emission() > top.Emission() {
			top = trip
		}
	}
	return top.Label()
}

func main() {
	cars := []Car{{12.5}, {30.5}}
	trains := []Train{{120.5}, {80.5}}
	fmt.Printf("cars: %.2f kg, highest %s\n", Total(cars), Highest(cars))
	fmt.Printf("trains: %.2f kg, highest %s\n", Total(trains), Highest(trains))
}

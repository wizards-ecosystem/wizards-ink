package main

import "fmt"

type Shape interface {
	Area() float64
	Label() string
}

type Circle struct{ Radius float64 }

func (c Circle) Area() float64 { return 3.14159 * c.Radius * c.Radius }
func (c Circle) Label() string { return fmt.Sprintf("circle r=%.1f", c.Radius) }

type Square struct{ Side float64 }

func (s Square) Area() float64 { return s.Side * s.Side }
func (s Square) Label() string { return fmt.Sprintf("square s=%.1f", s.Side) }

func TotalArea[T Shape](shapes []T) float64 {
	total := 0.0
	for _, shape := range shapes {
		total += shape.Area()
	}
	return total
}

func Biggest[T Shape](shapes []T) string {
	best := shapes[0]
	for _, shape := range shapes[1:] {
		if shape.Area() > best.Area() {
			best = shape
		}
	}
	return best.Label()
}

func main() {
	circles := []Circle{{1}, {2}}
	squares := []Square{{3}, {1.5}}
	fmt.Printf("circles: %.2f, biggest %s\n", TotalArea(circles), Biggest(circles))
	fmt.Printf("squares: %.2f, biggest %s\n", TotalArea(squares), Biggest(squares))
}

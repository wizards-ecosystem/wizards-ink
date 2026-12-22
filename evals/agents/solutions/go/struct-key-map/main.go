package main

import "fmt"

type Position struct{ X, Y int }

func (p Position) Step(move rune) Position {
	switch move {
	case 'U':
		p.Y++
	case 'D':
		p.Y--
	case 'L':
		p.X--
	case 'R':
		p.X++
	}
	return p
}

func main() {
	var moves string
	fmt.Scanln(&moves)
	var at Position
	visits := map[Position]int{at: 1}
	order := []Position{at}
	for _, move := range moves {
		at = at.Step(move)
		if visits[at] == 0 {
			order = append(order, at)
		}
		visits[at]++
	}
	for _, position := range order {
		fmt.Printf("%d,%d: %d\n", position.X, position.Y, visits[position])
	}
}

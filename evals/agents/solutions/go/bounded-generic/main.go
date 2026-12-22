package main

import "fmt"

type Priced interface {
	Cents() int
}

type Book struct {
	Title string
	Price int
}

func (b Book) Cents() int { return b.Price }

type Size int

const (
	Small Size = iota
	Large
)

type Coffee struct {
	Size Size
}

func (c Coffee) Cents() int {
	if c.Size == Small {
		return 250
	}
	return 400
}

type Cart[T Priced] struct {
	Items []T
}

func (c *Cart[T]) Add(item T) {
	c.Items = append(c.Items, item)
}

func Total[T Priced](cart Cart[T]) int {
	total := 0
	for _, item := range cart.Items {
		total += item.Cents()
	}
	return total
}

func main() {
	var books Cart[Book]
	books.Add(Book{"Dune", 1200})
	books.Add(Book{"Emma", 800})
	var coffees Cart[Coffee]
	coffees.Add(Coffee{Small})
	coffees.Add(Coffee{Large})
	coffees.Add(Coffee{Large})
	fmt.Printf("books: %d items, %d cents\n", len(books.Items), Total(books))
	fmt.Printf("coffees: %d items, %d cents\n", len(coffees.Items), Total(coffees))
}

package main

import "fmt"

func produce(out chan<- int, last int) {
	defer close(out)
	for n := 1; n <= last; n++ {
		out <- n
	}
}

func consume(in <-chan int) int {
	total := 0
	for n := range in {
		total += n
	}
	return total
}

func sumTo(last int) int {
	numbers := make(chan int, 4)
	total := make(chan int)
	go produce(numbers, last)
	go func() { total <- consume(numbers) }()
	return <-total
}

func main() {
	fmt.Printf("sum of first 10: %d\n", sumTo(10))
}

package main

import (
	"context"
	"fmt"
	"sync"
)

func readForever(ctx context.Context, out chan<- int) {
	defer fmt.Println("probe released")
	for reading := 12; ; reading += 3 {
		select {
		case out <- reading:
		case <-ctx.Done():
			return
		}
	}
}

func firstAbove(limit int) int {
	ctx, cancel := context.WithCancel(context.Background())
	readings := make(chan int, 2)
	var probe sync.WaitGroup
	probe.Go(func() { readForever(ctx, readings) })
	reading := <-readings
	for reading <= limit {
		reading = <-readings
	}
	cancel()
	probe.Wait()
	return reading
}

func main() {
	fmt.Printf("first above 40: %d\n", firstAbove(40))
}

package main

import (
	"context"
	"fmt"
	"sync"
)

func naturals(ctx context.Context, out chan<- int) {
	for n := 1; ; n++ {
		select {
		case out <- n:
		case <-ctx.Done():
			return
		}
	}
}

func sumFirst(count int) int {
	ctx, cancel := context.WithCancel(context.Background())
	numbers := make(chan int, 4)
	var producer sync.WaitGroup
	producer.Go(func() { naturals(ctx, numbers) })
	total := 0
	for range count {
		total += <-numbers
	}
	cancel()
	producer.Wait()
	return total
}

func main() {
	fmt.Printf("sum of first 10: %d\n", sumFirst(10))
}

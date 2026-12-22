package main

import (
	"fmt"
	"sync"
)

type Group struct {
	Gate string
	Size int
}

type Count struct{ Visitors, Groups int }

func admit(gate string, sizes []int, out chan<- Group) {
	for _, size := range sizes {
		out <- Group{gate, size}
	}
}

func count(arrivals <-chan Group) map[string]Count {
	counts := map[string]Count{}
	for group := range arrivals {
		c := counts[group.Gate]
		counts[group.Gate] = Count{c.Visitors + group.Size, c.Groups + 1}
	}
	return counts
}

func main() {
	arrivals := make(chan Group, 2)
	var gates sync.WaitGroup
	gates.Go(func() { admit("north", []int{3, 5, 2}, arrivals) })
	gates.Go(func() { admit("south", []int{4, 1, 6, 7}, arrivals) })
	go func() {
		gates.Wait()
		close(arrivals)
	}()
	counts := count(arrivals)
	north, south := counts["north"], counts["south"]
	fmt.Printf("north %d in %d groups, south %d in %d groups\n",
		north.Visitors, north.Groups, south.Visitors, south.Groups)
}

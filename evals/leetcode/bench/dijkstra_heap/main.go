// WZAUDIT: bench dijkstra_heap twin (Go). Same LCG graph, container/heap of (distance, node)
// items with lazy deletion, same checksum line as main.wzi.
package main

import (
	"container/heap"
	"fmt"
)

func nextState(state int) int {
	return (state * 48271) % 2147483647
}

type item struct {
	d int
	u int
}

type edge struct {
	v int
	w int
}

type minHeap []item

func (h minHeap) Len() int { return len(h) }
func (h minHeap) Less(i, j int) bool {
	return h[i].d < h[j].d || (h[i].d == h[j].d && h[i].u < h[j].u)
}
func (h minHeap) Swap(i, j int)       { h[i], h[j] = h[j], h[i] }
func (h *minHeap) Push(x interface{}) { *h = append(*h, x.(item)) }
func (h *minHeap) Pop() interface{} {
	old := *h
	n := len(old)
	x := old[n-1]
	*h = old[:n-1]
	return x
}

func main() {
	n := 100_000
	m := 500_000
	modulus := 1_000_000_007
	inf := 1_000_000_000_000
	adj := make([][]edge, n)
	state := 12345
	for k := 0; k < m; k++ {
		state = nextState(state)
		u := state % n
		state = nextState(state)
		v := state % n
		state = nextState(state)
		w := state%1000 + 1
		adj[u] = append(adj[u], edge{v, w})
		adj[v] = append(adj[v], edge{u, w})
	}
	dist := make([]int, n)
	for i := range dist {
		dist[i] = inf
	}
	h := &minHeap{}
	dist[0] = 0
	heap.Push(h, item{0, 0})
	for h.Len() > 0 {
		top := heap.Pop(h).(item)
		d := top.d
		u := top.u
		if d > dist[u] {
			continue
		}
		for _, e := range adj[u] {
			nd := d + e.w
			if nd < dist[e.v] {
				dist[e.v] = nd
				heap.Push(h, item{nd, e.v})
			}
		}
	}
	reached := 0
	checksum := 0
	for _, d := range dist {
		if d < inf {
			reached++
			checksum = (checksum*31 + d) % modulus
		}
	}
	fmt.Printf("dijkstra_heap reached=%d checksum=%d\n", reached, checksum)
}

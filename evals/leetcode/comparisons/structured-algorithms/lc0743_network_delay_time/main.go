package main

import (
	"bufio"
	"container/heap"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

type Edge struct {
	to     int64
	weight int64
}
type Visit struct{ elapsed, node int64 }
type VisitHeap []Visit

func (h VisitHeap) Len() int           { return len(h) }
func (h VisitHeap) Less(i, j int) bool { return h[i].elapsed < h[j].elapsed }
func (h VisitHeap) Swap(i, j int)      { h[i], h[j] = h[j], h[i] }
func (h *VisitHeap) Push(value any)    { *h = append(*h, value.(Visit)) }
func (h *VisitHeap) Pop() any          { end := len(*h) - 1; value := (*h)[end]; *h = (*h)[:end]; return value }
func networkDelayTime(edges [][]int64, count, source int64) int64 {
	followers, distance := make([][]Edge, count), make([]int64, count)
	for _, edge := range edges {
		followers[edge[0]-1] = append(followers[edge[0]-1], Edge{edge[1] - 1, edge[2]})
	}
	for index := range distance {
		distance[index] = 1 << 60
	}
	distance[source-1] = 0
	queue := VisitHeap{{0, source - 1}}
	for queue.Len() > 0 {
		visit := heap.Pop(&queue).(Visit)
		if visit.elapsed != distance[visit.node] {
			continue
		}
		for _, edge := range followers[visit.node] {
			candidate := visit.elapsed + edge.weight
			if candidate < distance[edge.to] {
				distance[edge.to] = candidate
				heap.Push(&queue, Visit{candidate, edge.to})
			}
		}
	}
	answer := int64(0)
	for _, value := range distance {
		if value == 1<<60 {
			return -1
		}
		answer = max(answer, value)
	}
	return answer
}

func main() {
	if len(os.Args) != 2 && !(len(os.Args) == 3 && os.Args[2] == "--observe") {
		panic("usage: driver CASES [--observe]")
	}
	observe := len(os.Args) == 3
	file, err := os.Open(os.Args[1])
	if err != nil {
		panic(err)
	}
	defer file.Close()
	scanner := bufio.NewScanner(file)
	scanner.Buffer(make([]byte, 4096), 64*1024*1024)
	output, index := bufio.NewWriter(os.Stdout), 0
	for scanner.Scan() {
		tokens := strings.Split(scanner.Text(), " ")
		parsed := make([]int64, len(tokens))
		for j, token := range tokens {
			value, err := strconv.ParseInt(token, 10, 64)
			if err != nil || strconv.FormatInt(value, 10) != token {
				panic("noncanonical integer")
			}
			parsed[j] = value
		}
		parameter, numbers := parsed[0], parsed[1:]
		_ = parameter
		if len(numbers) < 2 {
			panic("missing edge count")
		}
		count, edgeCount, cursor := numbers[0], numbers[1], 2
		if edgeCount < 0 || edgeCount > int64((len(numbers)-cursor)/3) || edgeCount*3 != int64(len(numbers)-cursor) {
			panic("invalid edge framing")
		}
		edges := [][]int64{}
		for cursor < len(numbers) {
			edges = append(edges, numbers[cursor:cursor+3])
			cursor += 3
		}
		if observe {
			runtime.KeepAlive(networkDelayTime(edges, count, parameter))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := networkDelayTime(edges, count, parameter)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			runtime.KeepAlive(edges)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		flat := []int64{answer}
		fmt.Fprint(output, "R")
		for _, value := range flat {
			fmt.Fprintf(output, " %d", value)
		}
		fmt.Fprintln(output)
		runtime.KeepAlive(answer)
		index++
	}
	if err := scanner.Err(); err != nil {
		panic(err)
	}
	if err := output.Flush(); err != nil {
		panic(err)
	}
}

// WZAUDIT: original numeric/matrix solver and explicit allocation interval.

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

type rankedPoint struct{ distance, x, y int64 }
type farthestHeap []rankedPoint

func (h farthestHeap) Len() int           { return len(h) }
func (h farthestHeap) Less(i, j int) bool { return h[i].distance > h[j].distance }
func (h farthestHeap) Swap(i, j int)      { h[i], h[j] = h[j], h[i] }
func (h *farthestHeap) Push(value any)    { *h = append(*h, value.(rankedPoint)) }
func (h *farthestHeap) Pop() any {
	old := *h
	last := old[len(old)-1]
	*h = old[:len(old)-1]
	return last
}

func closest(points [][2]int64, count int64) [][2]int64 {
	farthest := &farthestHeap{}
	for _, point := range points {
		x, y := point[0], point[1]
		heap.Push(farthest, rankedPoint{x*x + y*y, x, y})
		if int64(farthest.Len()) > count {
			heap.Pop(farthest)
		}
	}
	answer := make([][2]int64, farthest.Len())
	for i := len(answer) - 1; i >= 0; i-- {
		point := heap.Pop(farthest).(rankedPoint)
		answer[i] = [2]int64{point.x, point.y}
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
	output := bufio.NewWriter(os.Stdout)
	index := 0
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
		if len(numbers) < 1 {
			panic("pair count")
		}
		count := numbers[0]
		if count < 0 || count > int64((len(numbers)-1)/2) || 2*count != int64(len(numbers)-1) {
			panic("invalid pair count")
		}
		pairs := make([][2]int64, int(count))
		for j := range pairs {
			pairs[j] = [2]int64{numbers[1+j], numbers[1+int(count)+j]}
		}
		if observe {
			runtime.KeepAlive(closest(pairs, parameter))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := closest(pairs, parameter)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			runtime.KeepAlive(pairs)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		flat := []int64{int64(len(answer))}
		for _, pair := range answer {
			flat = append(flat, pair[0], pair[1])
		}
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

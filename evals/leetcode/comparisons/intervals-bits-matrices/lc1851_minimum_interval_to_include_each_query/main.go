package main

import (
	"bufio"
	"container/heap"
	"fmt"
	"os"
	"runtime"
	"sort"
	"strconv"
	"strings"
)

type openHeap [][2]int64

func (h openHeap) Len() int { return len(h) }
func (h openHeap) Less(i, j int) bool {
	return h[i][0] < h[j][0] || h[i][0] == h[j][0] && h[i][1] < h[j][1]
}
func (h openHeap) Swap(i, j int) { h[i], h[j] = h[j], h[i] }
func (h *openHeap) Push(x any)   { *h = append(*h, x.([2]int64)) }
func (h *openHeap) Pop() any {
	old := *h
	top := old[len(old)-1]
	*h = old[:len(old)-1]
	return top
}

func minInterval(intervals [][]int64, queries []int64) []int64 {
	sort.Slice(intervals, func(i, j int) bool { return intervals[i][0] < intervals[j][0] })
	order := make([]int, len(queries))
	for i := range order {
		order[i] = i
	}
	sort.Slice(order, func(a, b int) bool { return queries[order[a]] < queries[order[b]] })
	answer := make([]int64, len(queries))
	open := &openHeap{}
	taken := 0
	for _, i := range order {
		point := queries[i]
		for taken < len(intervals) && intervals[taken][0] <= point {
			left, right := intervals[taken][0], intervals[taken][1]
			heap.Push(open, [2]int64{right - left + 1, right})
			taken++
		}
		for open.Len() > 0 && (*open)[0][1] < point {
			heap.Pop(open)
		}
		answer[i] = -1
		if open.Len() > 0 {
			answer[i] = (*open)[0][0]
		}
	}
	return answer
}

func readPairs(values []int64, cursor int) ([]int64, int) {
	if cursor >= len(values) {
		panic("missing pair count")
	}
	count := values[cursor]
	cursor++
	if count < 0 || 2*count > int64(len(values)-cursor) {
		panic("invalid pair count")
	}
	return values[cursor : cursor+2*int(count)], cursor + 2*int(count)
}

func readVector(values []int64, cursor int) ([]int64, int) {
	if cursor >= len(values) {
		panic("missing vector count")
	}
	size := values[cursor]
	cursor++
	if size < 0 || size > int64(len(values)-cursor) {
		panic("invalid vector count")
	}
	return values[cursor : cursor+int(size)], cursor + int(size)
}

func build(flat []int64) [][]int64 {
	intervals := make([][]int64, len(flat)/2)
	for k := range intervals {
		intervals[k] = []int64{flat[2*k], flat[2*k+1]}
	}
	return intervals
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
		if parsed[0] != 0 {
			panic("unused parameter must be zero")
		}
		numbers := parsed[1:]
		flat, cursor := readPairs(numbers, 0)
		queries, cursor := readVector(numbers, cursor)
		if cursor != len(numbers) {
			panic("trailing payload")
		}
		if observe {
			runtime.KeepAlive(minInterval(build(flat), queries))
			runtime.GC()
		}
		intervals := build(flat)
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := minInterval(intervals, queries)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(intervals)
			runtime.KeepAlive(queries)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		fmt.Fprint(output, "R")
		for _, value := range answer {
			fmt.Fprintf(output, " %d", value)
		}
		fmt.Fprintln(output)
		index++
	}
	if err := scanner.Err(); err != nil {
		panic(err)
	}
	if err := output.Flush(); err != nil {
		panic(err)
	}
}

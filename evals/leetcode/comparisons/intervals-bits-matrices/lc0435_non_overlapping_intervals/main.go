package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"sort"
	"strconv"
	"strings"
)

func eraseOverlapIntervals(intervals [][]int64) int64 {
	sort.Slice(intervals, func(i, j int) bool { return intervals[i][1] < intervals[j][1] })
	keptEnd, removed := intervals[0][1], int64(0)
	for _, interval := range intervals[1:] {
		if interval[0] < keptEnd {
			removed++
		} else {
			keptEnd = interval[1]
		}
	}
	return removed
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
		if cursor != len(numbers) {
			panic("trailing pair payload")
		}
		if observe {
			runtime.KeepAlive(eraseOverlapIntervals(build(flat)))
			runtime.GC()
		}
		intervals := build(flat)
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := eraseOverlapIntervals(intervals)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(intervals)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		fmt.Fprintf(output, "R %d\n", answer)
		index++
	}
	if err := scanner.Err(); err != nil {
		panic(err)
	}
	if err := output.Flush(); err != nil {
		panic(err)
	}
}

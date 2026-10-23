package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func minCostConnectPoints(points [][]int64) int64 {
	n := len(points)
	joined, distance := make([]bool, n), make([]int64, n)
	for i, point := range points {
		distance[i] = manhattan(points[0], point)
	}
	joined[0] = true
	var total int64
	for range n - 1 {
		next := -1
		for i := range n {
			if !joined[i] && (next < 0 || distance[i] < distance[next]) {
				next = i
			}
		}
		joined[next] = true
		total += distance[next]
		for i := range n {
			if !joined[i] {
				distance[i] = min(distance[i], manhattan(points[next], points[i]))
			}
		}
	}
	return total
}

func manhattan(a, b []int64) int64 {
	dx, dy := a[0]-b[0], a[1]-b[1]
	if dx < 0 {
		dx = -dx
	}
	if dy < 0 {
		dy = -dy
	}
	return dx + dy
}

func readTuples(numbers []int64, width int) [][]int64 {
	if len(numbers) < 1 || numbers[0] < 0 || numbers[0] > int64(len(numbers)) || numbers[0]*int64(width) != int64(len(numbers)-1) {
		panic("invalid tuple framing")
	}
	points := make([][]int64, numbers[0])
	for i := range points {
		points[i] = numbers[1+i*width : 1+(i+1)*width]
	}
	return points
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
		points := readTuples(parsed[1:], 2)
		if observe {
			runtime.KeepAlive(minCostConnectPoints(points))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := minCostConnectPoints(points)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(points)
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

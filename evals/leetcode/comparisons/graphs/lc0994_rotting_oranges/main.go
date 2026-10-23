package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func orangesRotting(grid [][]int64) int64 {
	rows, cols := len(grid), len(grid[0])
	cells := make([][]int64, rows)
	for r := range grid {
		cells[r] = append([]int64(nil), grid[r]...)
	}
	fresh, frontier := 0, [][2]int{}
	for r := range rows {
		for c := range cols {
			if cells[r][c] == 1 {
				fresh++
			} else if cells[r][c] == 2 {
				frontier = append(frontier, [2]int{r, c})
			}
		}
	}
	var minutes int64
	for fresh > 0 && len(frontier) > 0 {
		minutes++
		next := [][2]int{}
		for _, point := range frontier {
			for _, step := range [4][2]int{{-1, 0}, {1, 0}, {0, -1}, {0, 1}} {
				y, x := point[0]+step[0], point[1]+step[1]
				if y >= 0 && y < rows && x >= 0 && x < cols && cells[y][x] == 1 {
					cells[y][x] = 2
					fresh--
					next = append(next, [2]int{y, x})
				}
			}
		}
		frontier = next
	}
	if fresh > 0 {
		return -1
	}
	return minutes
}

func readGrid(numbers []int64) [][]int64 {
	if len(numbers) < 2 {
		panic("missing grid dimensions")
	}
	rows, cols := numbers[0], numbers[1]
	if rows <= 0 || cols <= 0 || rows > int64(len(numbers)) || cols > int64(len(numbers)) || rows*cols != int64(len(numbers)-2) {
		panic("invalid grid dimensions")
	}
	grid := make([][]int64, rows)
	for r := range grid {
		grid[r] = numbers[2+r*int(cols) : 2+(r+1)*int(cols)]
	}
	return grid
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
		grid := readGrid(parsed[1:])
		if observe {
			runtime.KeepAlive(orangesRotting(grid))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := orangesRotting(grid)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(grid)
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

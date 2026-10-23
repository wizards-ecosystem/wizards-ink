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

type cell struct {
	height int64
	r, c   int
}

type frontier []cell

func (f frontier) Len() int           { return len(f) }
func (f frontier) Less(i, j int) bool { return f[i].height < f[j].height }
func (f frontier) Swap(i, j int)      { f[i], f[j] = f[j], f[i] }
func (f *frontier) Push(x any)        { *f = append(*f, x.(cell)) }
func (f *frontier) Pop() any {
	old := *f
	last := old[len(old)-1]
	*f = old[:len(old)-1]
	return last
}

func swimInWater(grid [][]int64) int64 {
	n := len(grid)
	seen := make([][]bool, n)
	for r := range seen {
		seen[r] = make([]bool, n)
	}
	seen[0][0] = true
	pending := &frontier{{grid[0][0], 0, 0}}
	var level int64
	for pending.Len() > 0 {
		next := heap.Pop(pending).(cell)
		level = max(level, next.height)
		if next.r == n-1 && next.c == n-1 {
			break
		}
		for _, step := range [4][2]int{{-1, 0}, {1, 0}, {0, -1}, {0, 1}} {
			y, x := next.r+step[0], next.c+step[1]
			if y >= 0 && y < n && x >= 0 && x < n && !seen[y][x] {
				seen[y][x] = true
				heap.Push(pending, cell{grid[y][x], y, x})
			}
		}
	}
	return level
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
			runtime.KeepAlive(swimInWater(grid))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := swimInWater(grid)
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

package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func longestIncreasingPath(matrix [][]int64) int64 {
	rows, cols := len(matrix), len(matrix[0])
	steps := [4][2]int{{-1, 0}, {1, 0}, {0, -1}, {0, 1}}
	higher := make([][]int, rows)
	var layer [][2]int
	for r := range rows {
		higher[r] = make([]int, cols)
		for c := range cols {
			for _, step := range steps {
				nr, nc := r+step[0], c+step[1]
				if nr >= 0 && nr < rows && nc >= 0 && nc < cols && matrix[nr][nc] > matrix[r][c] {
					higher[r][c]++
				}
			}
			if higher[r][c] == 0 {
				layer = append(layer, [2]int{r, c})
			}
		}
	}
	var length int64
	for len(layer) > 0 {
		length++
		var next [][2]int
		for _, cell := range layer {
			r, c := cell[0], cell[1]
			for _, step := range steps {
				nr, nc := r+step[0], c+step[1]
				if nr >= 0 && nr < rows && nc >= 0 && nc < cols && matrix[nr][nc] < matrix[r][c] {
					higher[nr][nc]--
					if higher[nr][nc] == 0 {
						next = append(next, [2]int{nr, nc})
					}
				}
			}
		}
		layer = next
	}
	return length
}

func readMatrix(values []int64) [][]int64 {
	if len(values) < 2 {
		panic("missing matrix dimensions")
	}
	rows, cols := values[0], values[1]
	if rows <= 0 || cols <= 0 || rows*cols != int64(len(values)-2) {
		panic("matrix dimensions disagree with payload")
	}
	matrix := make([][]int64, rows)
	for r := range matrix {
		matrix[r] = values[2+int64(r)*cols : 2+int64(r+1)*cols]
	}
	return matrix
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
		matrix := readMatrix(parsed[1:])
		if observe {
			runtime.KeepAlive(longestIncreasingPath(matrix))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := longestIncreasingPath(matrix)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(matrix)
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

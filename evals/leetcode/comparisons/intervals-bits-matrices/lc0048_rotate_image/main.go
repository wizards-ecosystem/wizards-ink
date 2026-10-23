package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"slices"
	"strconv"
	"strings"
)

func rotate(matrix [][]int64) {
	n := len(matrix)
	for i := range n {
		for j := range i {
			matrix[i][j], matrix[j][i] = matrix[j][i], matrix[i][j]
		}
	}
	for _, row := range matrix {
		slices.Reverse(row)
	}
}

func readMatrix(values []int64, cursor int) ([][]int64, int) {
	if cursor+2 > len(values) {
		panic("missing matrix dimensions")
	}
	rows, cols := values[cursor], values[cursor+1]
	cursor += 2
	if rows <= 0 || cols <= 0 || rows > int64(len(values)-cursor) || cols > int64(len(values)-cursor) || rows*cols > int64(len(values)-cursor) {
		panic("invalid matrix dimensions")
	}
	matrix := make([][]int64, int(rows))
	for r := range matrix {
		matrix[r] = append([]int64(nil), values[cursor+r*int(cols):cursor+(r+1)*int(cols)]...)
	}
	return matrix, cursor + int(rows*cols)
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
		if observe {
			warm, _ := readMatrix(numbers, 0)
			rotate(warm)
			runtime.KeepAlive(warm)
			runtime.GC()
		}
		matrix, cursor := readMatrix(numbers, 0)
		if cursor != len(numbers) {
			panic("trailing matrix payload")
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		rotate(matrix)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(matrix)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		fmt.Fprintf(output, "R %d", len(matrix))
		for _, row := range matrix {
			fmt.Fprintf(output, " %d", len(row))
			for _, value := range row {
				fmt.Fprintf(output, " %d", value)
			}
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

package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func solveNQueens(size int64) [][]string {
	answers, path := [][]string{}, []int{}
	columns, rising, falling := make([]bool, size), make([]bool, 2*size), make([]bool, 2*size)
	var visit func(int)
	visit = func(row int) {
		if row == int(size) {
			board := make([]string, size)
			for r, col := range path {
				board[r] = strings.Repeat(".", col) + "Q" + strings.Repeat(".", int(size)-col-1)
			}
			answers = append(answers, board)
			return
		}
		for col := 0; col < int(size); col++ {
			up, down := row+col, row-col+int(size)
			if columns[col] || rising[up] || falling[down] {
				continue
			}
			columns[col], rising[up], falling[down] = true, true, true
			path = append(path, col)
			visit(row + 1)
			path = path[:len(path)-1]
			columns[col], rising[up], falling[down] = false, false, false
		}
	}
	visit(0)
	return answers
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
		if len(numbers) != 0 {
			panic("unexpected payload")
		}
		if observe {
			runtime.KeepAlive(solveNQueens(parameter))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := solveNQueens(parameter)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		flat := []int64{int64(len(answer))}
		for _, board := range answer {
			flat = append(flat, int64(len(board)))
			for _, row := range board {
				flat = append(flat, int64(len(row)))
				for _, value := range row {
					flat = append(flat, int64(value))
				}
			}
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

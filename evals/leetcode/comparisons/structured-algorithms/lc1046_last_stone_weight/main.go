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

type IntHeap []int64

func (h IntHeap) Len() int           { return len(h) }
func (h IntHeap) Less(i, j int) bool { return h[i] < h[j] }
func (h IntHeap) Swap(i, j int)      { h[i], h[j] = h[j], h[i] }
func (h *IntHeap) Push(value any)    { *h = append(*h, value.(int64)) }
func (h *IntHeap) Pop() any          { end := len(*h) - 1; value := (*h)[end]; *h = (*h)[:end]; return value }

func lastStoneWeight(values []int64) int64 {
	stones := make(IntHeap, len(values))
	for index, value := range values {
		stones[index] = -value
	}
	heap.Init(&stones)
	for stones.Len() > 1 {
		first, second := -heap.Pop(&stones).(int64), -heap.Pop(&stones).(int64)
		if first != second {
			heap.Push(&stones, second-first)
		}
	}
	if stones.Len() == 0 {
		return 0
	}
	return -stones[0]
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

func main() {
	if len(os.Args) != 2 {
		panic("usage: driver CASES")
	}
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
		values, cursor := readVector(numbers, 0)
		if cursor != len(numbers) {
			panic("trailing vector payload")
		}
		answer := lastStoneWeight(values)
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

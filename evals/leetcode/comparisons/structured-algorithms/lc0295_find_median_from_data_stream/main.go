package main

import (
	"bufio"
	"container/heap"
	"fmt"
	"math"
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

type MedianFinder struct{ low, high IntHeap }
type Result struct {
	query bool
	value float64
}

func (finder *MedianFinder) addNum(value int64) {
	heap.Push(&finder.low, -value)
	heap.Push(&finder.high, -heap.Pop(&finder.low).(int64))
	if finder.high.Len() > finder.low.Len() {
		heap.Push(&finder.low, -heap.Pop(&finder.high).(int64))
	}
}
func (finder *MedianFinder) findMedian() float64 {
	if finder.low.Len() > finder.high.Len() {
		return float64(-finder.low[0])
	}
	return float64(-finder.low[0]+finder.high[0]) / 2.0
}
func runStream(commands [][]int64) []Result {
	finder, answers := MedianFinder{}, make([]Result, len(commands))
	for index, command := range commands {
		if command[0] == 0 {
			finder.addNum(command[1])
		} else {
			answers[index] = Result{true, finder.findMedian()}
		}
	}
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
		if len(numbers) == 0 || numbers[0] < 0 {
			panic("missing command count")
		}
		commands, cursor := [][]int64{}, 1
		for i := int64(0); i < numbers[0]; i++ {
			if cursor >= len(numbers) {
				panic("missing command")
			}
			opcode := numbers[cursor]
			cursor++
			if opcode != 0 && opcode != 1 {
				panic("unknown command opcode")
			}
			width := 0
			if opcode == 0 {
				width = 1
			}
			if cursor+width > len(numbers) {
				panic("missing command argument")
			}
			commands = append(commands, append([]int64{opcode}, numbers[cursor:cursor+width]...))
			cursor += width
		}
		if cursor != len(numbers) {
			panic("trailing command payload")
		}
		if observe {
			runtime.KeepAlive(runStream(commands))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := runStream(commands)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			runtime.KeepAlive(commands)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		flat := []int64{int64(len(answer))}
		for _, value := range answer {
			if !value.query {
				flat = append(flat, 0)
			} else {
				doubled := 2 * value.value
				if math.IsNaN(doubled) || math.IsInf(doubled, 0) || math.Trunc(doubled) != doubled {
					panic("inexact median Float")
				}
				flat = append(flat, 1, int64(doubled))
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

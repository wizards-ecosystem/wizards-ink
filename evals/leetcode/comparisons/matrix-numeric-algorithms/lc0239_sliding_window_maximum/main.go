// WZAUDIT: original numeric/matrix solver and explicit allocation interval.

package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func slidingMaximum(numbers []int64, width int64) []int64 {
	capacity := int(width)
	queue := make([]int, capacity)
	head, size := 0, 0
	answer := make([]int64, 0)
	for index, value := range numbers {
		if size > 0 && queue[head] <= index-capacity {
			head = (head + 1) % capacity
			size--
		}
		for size > 0 && numbers[queue[(head+size-1)%capacity]] <= value {
			size--
		}
		queue[(head+size)%capacity] = index
		size++
		if index+1 >= capacity {
			answer = append(answer, numbers[queue[head]])
		}
	}
	return answer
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
	output := bufio.NewWriter(os.Stdout)
	index := 0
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
		if len(numbers) < 1 || numbers[0] < 0 || numbers[0] > int64(len(numbers)-1) {
			panic("vector count")
		}
		count := int(numbers[0])
		values := numbers[1 : 1+count]
		if len(numbers) != 1+count {
			panic("trailing values")
		}
		if observe {
			runtime.KeepAlive(slidingMaximum(values, parameter))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := slidingMaximum(values, parameter)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			runtime.KeepAlive(values)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		flat := answer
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

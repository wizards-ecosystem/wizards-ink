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

func insertInterval(intervals [][2]int64, added [2]int64) [][2]int64 {
	left, right, index := added[0], added[1], 0
	answer := make([][2]int64, 0)
	for index < len(intervals) && intervals[index][1] < left {
		answer = append(answer, intervals[index])
		index++
	}
	for index < len(intervals) && intervals[index][0] <= right {
		left = min(left, intervals[index][0])
		right = max(right, intervals[index][1])
		index++
	}
	answer = append(answer, [2]int64{left, right})
	return append(answer, intervals[index:]...)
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
		if len(numbers) < 3 {
			panic("pair count")
		}
		count := numbers[2]
		if count < 0 || count > int64((len(numbers)-3)/2) || 2*count != int64(len(numbers)-3) {
			panic("invalid pair count")
		}
		pairs := make([][2]int64, int(count))
		for j := range pairs {
			pairs[j] = [2]int64{numbers[3+j], numbers[3+int(count)+j]}
		}
		if parameter != 0 {
			panic("unused parameter")
		}
		if observe {
			runtime.KeepAlive(insertInterval(pairs, [2]int64{numbers[0], numbers[1]}))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := insertInterval(pairs, [2]int64{numbers[0], numbers[1]})
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			runtime.KeepAlive(pairs)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		flat := []int64{int64(len(answer))}
		for _, pair := range answer {
			flat = append(flat, pair[0], pair[1])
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
